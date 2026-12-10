//! 桌面控制台的 HTTP 客户端：交给 GPUI 加载远程海报等图片资源。
//!
//! 浏览器入口由平台自带客户端，这里只补桌面端。请求响应整体读进内存：
//! 图片都经过 GPUI 的图片缓存与尺寸上限，海报尺寸固定，不做流式下载。

use std::sync::Arc;

use anyhow::{Context, Result};
use futures_util::{future::BoxFuture, io::AsyncReadExt as _};
use gpui_kit::http_client::http::{HeaderValue, StatusCode};
use gpui_kit::http_client::{AsyncBody, HttpClient, Request, Response, Url};

/// 把 reqwest 包成 GPUI 需要的客户端。
pub struct ReqwestHttpClient {
    client: reqwest::Client,
    /// GPUI 的异步执行器不是 Tokio 运行时，请求放到自己的运行时里跑，
    /// 再用 oneshot 把结果接回调用方的 future。
    runtime: tokio::runtime::Runtime,
}

impl ReqwestHttpClient {
    /// 创建一个带连接复用和超时的客户端。
    ///
    /// # Errors
    /// TLS 后端初始化失败时返回错误，此时控制台图片加载不可用。
    pub fn new() -> Result<Self> {
        let client = reqwest::Client::builder()
            .user_agent(concat!("guyu-console/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(20))
            .build()
            .context("初始化控制台 HTTP 客户端失败")?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .context("初始化控制台 HTTP 运行时失败")?;
        Ok(Self { client, runtime })
    }

    /// 供应用启动时装进 GPUI。
    pub fn shared() -> Result<Arc<dyn HttpClient>> {
        Ok(Arc::new(Self::new()?))
    }
}

impl HttpClient for ReqwestHttpClient {
    fn user_agent(&self) -> Option<&HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&Url> {
        None
    }

    fn send(&self, request: Request<AsyncBody>) -> BoxFuture<'static, Result<Response<AsyncBody>>> {
        let client = self.client.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        self.runtime.spawn(async move {
            let result = run_request(client, request).await;
            let _ = sender.send(result);
        });
        Box::pin(async move {
            receiver
                .await
                .map_err(|_| anyhow::anyhow!("HTTP 请求任务已取消"))?
        })
    }
}

async fn run_request(
    client: reqwest::Client,
    request: Request<AsyncBody>,
) -> Result<Response<AsyncBody>> {
    let (parts, mut body) = request.into_parts();
    // 图片加载只用 GET，没有请求体；其他调用方若带 body 也一并读出。
    let mut payload = Vec::new();
    let mut buffer = [0u8; 8 * 1024];
    loop {
        let read = body.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        payload.extend_from_slice(&buffer[..read]);
        if payload.len() > 8 * 1024 * 1024 {
            anyhow::bail!("请求体超过 8 MiB 上限");
        }
    }

    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())?;
    let mut builder = client.request(method, parts.uri.to_string());
    for (name, value) in parts.headers.iter() {
        builder = builder.header(name.as_str(), value.as_bytes());
    }
    if !payload.is_empty() {
        builder = builder.body(payload);
    }
    let response = builder.send().await?;
    let status = StatusCode::from_u16(response.status().as_u16())?;
    let headers = response.headers().clone();
    let bytes = response.bytes().await?;
    let mut builder = Response::builder().status(status);
    for (name, value) in headers.iter() {
        builder = builder.header(name.as_str(), value.as_bytes());
    }
    builder
        .body(AsyncBody::from(bytes.to_vec()))
        .context("构造 HTTP 响应失败")
}

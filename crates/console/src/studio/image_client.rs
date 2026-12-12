#![cfg(not(target_arch = "wasm32"))]

//! 桌面端图片下载：GPUI 的 `img` 通过它加载远程海报。
//!
//! GPUI 默认的 HTTP 客户端是空实现，`img` 指向 URL 时什么都不会下载；这里用
//! `reqwest`（rustls）补上，控制台才显示得了 TMDb 的海报图。浏览器端由
//! gpui-web 自己的 `fetch` 实现处理，不经过这里。
//!
//! 下载跑在自建的 Tokio runtime 上：GPUI 的执行器不是 Tokio，直接在这里建
//! `reqwest` 客户端或发请求会撞上「there is no reactor running」。

use std::{sync::OnceLock, time::Duration};

use gpui_kit::{
    App,
    http_client::{AsyncBody, HttpClient, Request, Response},
};

/// 给 GPUI 装上能下载远程图片的 HTTP 客户端。
///
/// # Errors
///
/// 创建 Tokio runtime 或 `reqwest` 客户端失败时返回错误；调用方可以照常运行，
/// 只是没有海报图。
pub fn install(cx: &mut App) -> anyhow::Result<()> {
    cx.set_http_client(std::sync::Arc::new(ReqwestImageClient::new()?));
    Ok(())
}

fn runtime() -> anyhow::Result<&'static tokio::runtime::Runtime> {
    static RUNTIME: OnceLock<std::io::Result<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("guyu-console-image")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|error| anyhow::anyhow!("创建图片下载 runtime 失败：{error}"))
}

struct ReqwestImageClient {
    client: reqwest::Client,
    handle: tokio::runtime::Handle,
}

impl ReqwestImageClient {
    fn new() -> anyhow::Result<Self> {
        let runtime = runtime()?;
        let client = {
            // 连接池会在建客户端时向当前 runtime 注册后台任务，必须先进 runtime。
            let _guard = runtime.enter();
            reqwest::Client::builder()
                .user_agent("guyu-console/0.1")
                .timeout(Duration::from_secs(20))
                .build()?
        };
        Ok(Self {
            client,
            handle: runtime.handle().clone(),
        })
    }
}

impl HttpClient for ReqwestImageClient {
    fn user_agent(&self) -> Option<&gpui_kit::http_client::http::HeaderValue> {
        None
    }

    fn proxy(&self) -> Option<&gpui_kit::http_client::Url> {
        None
    }

    fn send(
        &self,
        request: Request<AsyncBody>,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = anyhow::Result<Response<AsyncBody>>> + Send + 'static>,
    > {
        let client = self.client.clone();
        let handle = self.handle.clone();
        Box::pin(async move {
            let (sender, receiver) = tokio::sync::oneshot::channel();
            handle.spawn(async move {
                let _ = sender.send(fetch(client, request).await);
            });
            receiver
                .await
                .map_err(|_| anyhow::anyhow!("图片下载任务已取消"))?
        })
    }
}

async fn fetch(
    client: reqwest::Client,
    request: Request<AsyncBody>,
) -> anyhow::Result<Response<AsyncBody>> {
    let (parts, _body) = request.into_parts();
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())?;
    let mut request = client.request(method, parts.uri.to_string());
    for (name, value) in parts.headers.iter() {
        request = request.header(name.as_str(), value.as_bytes());
    }

    let response = request.send().await?;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let bytes = response.bytes().await?;

    let mut outgoing = Response::builder().status(status);
    for (name, value) in headers.iter() {
        outgoing = outgoing.header(name.as_str(), value.as_bytes());
    }
    Ok(outgoing.body(AsyncBody::from_bytes(bytes))?)
}

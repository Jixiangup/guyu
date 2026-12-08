//! Webhook 出站：把阶段变更与终态事件 POST 给已配置或已注册的回调地址。
//!
//! 投递是尽力而为：失败按退避重试，仍失败只记 `warn`，绝不反向影响任务执行。

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use tokio::{sync::broadcast::error::RecvError, task::JoinHandle};
use tracing::{debug, warn};

use guyu_core::TaskEvent;

use crate::{events::EventBus, state::State};

/// 签名请求头。值形如 `sha256=<hex>`。
pub const SIGNATURE_HEADER: &str = "X-Guyu-Signature";

/// 对 `body` 原始字节做 HMAC-SHA256，返回 `sha256=<小写 hex>`。
///
/// 接收方必须对收到的原始字节验签，不能先解析再重新序列化，否则字段顺序或空白差异会让签名对不上。
///
/// # Examples
///
/// ```rust
/// let signature = guyu_host::webhook::sign("a-secret-of-16-chars", b"{}");
/// assert!(signature.starts_with("sha256="));
/// assert_eq!(signature.len(), "sha256=".len() + 64);
/// ```
pub fn sign(secret: &str, body: &[u8]) -> String {
    // HMAC 接受任意长度的 key，new_from_slice 对 Hmac<Sha256> 不会失败；
    // 保留错误分支只是为了不使用 expect。
    let mut mac = match Hmac::<Sha256>::new_from_slice(secret.as_bytes()) {
        Ok(mac) => mac,
        Err(error) => {
            warn!("HMAC 初始化失败：{error}");
            return String::new();
        }
    };
    mac.update(body);
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

/// 一个投递目标。
#[derive(Debug, Clone)]
pub struct WebhookTarget {
    pub url: String,
    pub secret: String,
}

/// 投递参数。默认值是对外承诺的行为：失败后依次等 1s、5s、30s 重试，共最多 3 次重试。
#[derive(Debug, Clone)]
pub struct WebhookOptions {
    pub retry_delays: Vec<Duration>,
    pub request_timeout: Duration,
}

impl Default for WebhookOptions {
    fn default() -> Self {
        Self {
            retry_delays: vec![
                Duration::from_secs(1),
                Duration::from_secs(5),
                Duration::from_secs(30),
            ],
            request_timeout: Duration::from_secs(10),
        }
    }
}

/// 启动分发器：订阅总线，对每条「阶段变更或终态」事件向所有目标投递。
/// 目标 = 配置里的全局目标（每次事件读共享槽位，设置页修改后立即生效）+ 运行时注册
/// （每条事件重新读库，注册后立即生效）。
///
/// # Errors
///
/// 创建 HTTP 客户端失败时返回错误。
pub fn spawn_dispatcher(
    bus: &EventBus,
    state: Arc<State>,
    global_target: Arc<tokio::sync::RwLock<Option<WebhookTarget>>>,
    options: WebhookOptions,
) -> Result<JoinHandle<()>> {
    let client = reqwest::Client::builder()
        .user_agent("guyu-webhook/0.1")
        .timeout(options.request_timeout)
        .build()
        .context("创建 webhook HTTP 客户端失败")?;
    let mut receiver = bus.subscribe_published();
    let options = Arc::new(options);

    Ok(tokio::spawn(async move {
        loop {
            let published = match receiver.recv().await {
                Ok(published) => published,
                Err(RecvError::Lagged(skipped)) => {
                    warn!(skipped, "webhook 分发落后，丢失部分事件");
                    continue;
                }
                Err(RecvError::Closed) => break,
            };
            if !published.stage_changed {
                continue;
            }

            let mut targets: Vec<WebhookTarget> =
                global_target.read().await.iter().cloned().collect();
            let registered = {
                let state = state.clone();
                tokio::task::spawn_blocking(move || state.webhook_list()).await
            };
            match registered {
                Ok(Ok(records)) => {
                    targets.extend(records.into_iter().map(|record| WebhookTarget {
                        url: record.url,
                        secret: record.secret,
                    }))
                }
                Ok(Err(error)) => warn!("读取已注册 webhook 失败：{error:#}"),
                Err(error) => warn!("读取已注册 webhook 的线程异常退出：{error}"),
            }

            let body = match serde_json::to_vec(&published.event) {
                Ok(body) => Arc::new(body),
                Err(error) => {
                    warn!("webhook 事件序列化失败：{error}");
                    continue;
                }
            };
            for target in targets {
                tokio::spawn(deliver(
                    client.clone(),
                    target,
                    published.event.clone(),
                    body.clone(),
                    options.clone(),
                ));
            }
        }
    }))
}

async fn deliver(
    client: reqwest::Client,
    target: WebhookTarget,
    event: TaskEvent,
    body: Arc<Vec<u8>>,
    options: Arc<WebhookOptions>,
) {
    // URL 里可能带令牌，日志只记 host。
    let host = url::Url::parse(&target.url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string))
        .unwrap_or_else(|| "<无效地址>".into());
    let signature = sign(&target.secret, &body);

    let attempts = options.retry_delays.len() + 1;
    for attempt in 0..attempts {
        let result = client
            .post(&target.url)
            .header("Content-Type", "application/json")
            .header("X-Guyu-Event", "task")
            .header(SIGNATURE_HEADER, &signature)
            .body(body.as_ref().clone())
            .send()
            .await;

        let failure = match result {
            Ok(response) if response.status().is_success() => {
                debug!(%host, task_id = %event.task_id, stage = event.stage.as_str(), "webhook 投递成功");
                return;
            }
            Ok(response) => format!("对方返回 HTTP {}", response.status()),
            Err(error) => format!("请求失败：{}", error.without_url()),
        };

        match options.retry_delays.get(attempt) {
            Some(delay) => {
                debug!(%host, attempt = attempt + 1, "webhook 投递失败，{failure}，{delay:?} 后重试");
                tokio::time::sleep(*delay).await;
            }
            None => warn!(
                %host,
                task_id = %event.task_id,
                stage = event.stage.as_str(),
                "webhook 投递失败，已重试 {} 次仍未成功：{failure}",
                attempts - 1
            ),
        }
    }
}

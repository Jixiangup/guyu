//! 宿主的 HTTP 客户端：批量建任务、读任务列表、确认候选、取消与重试。
//!
//! bot 不直接跑流水线，所有业务都走宿主的 `/api/v1/*` 接口（Bearer Key）。
//! 错误统一翻译成可直接展示给用户的中文，而不是透传底层错误。

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use guyu_core::{EpisodeItem, MediaKind, RunStatus};
use serde::{Deserialize, Serialize};

/// 列表轮询一次读取的任务数，与宿主 `batch-create` 的单次上限一致。
const LIST_LIMIT: usize = 100;

/// 单个 HTTP 请求的超时。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// 批量创建里的一条任务请求。
#[derive(Debug, Clone, Serialize)]
pub struct CreateTask {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
    /// 一次任务里的多集。有值时不再为每一集单独建任务。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub episodes: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<MediaKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_strategy: Option<String>,
    /// 强制重新下载并替换媒体库里已有的集；false/缺省时已存在的集会被宿主跳过。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub force: Option<bool>,
    /// 直接指定的分享链接（跳过搜索）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub share_url: Option<String>,
}

/// 任务视图，只取 bot 用得到的字段。
#[derive(Debug, Clone, Deserialize)]
pub struct TaskView {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub episode: Option<u32>,
    /// 方案里当前步骤的扩展名。没有时界面退回阶段名。
    #[serde(default)]
    pub step: Option<String>,
    #[serde(default)]
    pub step_label: Option<String>,
    #[serde(default)]
    pub episodes: Vec<u32>,
    #[serde(default)]
    pub items: Vec<EpisodeItem>,
    pub kind: MediaKind,
    pub status: RunStatus,
    pub progress: u8,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub error: Option<String>,
}

/// 候选资源，只取按钮与文案需要的字段。
#[derive(Debug, Clone, Deserialize)]
pub struct Candidate {
    pub id: String,
    pub title: String,
    pub source: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// 批量创建的结果：成功的 `(集号, 任务 id)` 与逐条失败原因。
#[derive(Debug, Default)]
pub struct BatchOutcome {
    pub created: Vec<(Option<u32>, String)>,
    pub failures: Vec<String>,
}

/// 宿主的 HTTP 客户端，克隆时共享连接池。
#[derive(Debug, Clone)]
pub struct HostClient {
    base: String,
    api_key: String,
    http: reqwest::Client,
}

impl HostClient {
    pub fn new(base: String, api_key: String) -> Self {
        let http = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_default();
        Self {
            base,
            api_key,
            http,
        }
    }

    /// `POST /api/v1/tasks/batch-create`：一次提交整个区间，逐条返回结果。
    ///
    /// `idempotency_key` 传 Telegram 的 update_id 派生键，长轮询重投同一消息不会重复建任务。
    pub async fn batch_create(
        &self,
        items: Vec<CreateTask>,
        idempotency_key: Option<&str>,
    ) -> Result<BatchOutcome> {
        #[derive(Deserialize)]
        struct BatchItem {
            #[serde(default)]
            id: Option<String>,
            status: u16,
            #[serde(default)]
            error: Option<ErrorObject>,
        }
        #[derive(Deserialize)]
        struct BatchResponse {
            results: Vec<BatchItem>,
        }

        let episodes: Vec<Option<u32>> = items.iter().map(|item| item.episode).collect();
        let mut request = self
            .http
            .post(format!("{}/api/v1/tasks/batch-create", self.base))
            .bearer_auth(&self.api_key)
            .json(&serde_json::json!({ "items": items }));
        if let Some(key) = idempotency_key {
            request = request.header("Idempotency-Key", key);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("连不上宿主（{}）：请先启动 server", self.base))?;
        let parsed: BatchResponse = parse_response(response).await?;

        let mut outcome = BatchOutcome::default();
        for (index, item) in parsed.results.into_iter().enumerate() {
            match (item.id, item.error) {
                (Some(id), _) => match self.start_task(&id).await {
                    Ok(()) => outcome.created.push((episodes[index], id)),
                    Err(error) => outcome.failures.push(format!(
                        "任务 {id} 开始失败：{error:#}；草稿已保存，可在控制台任务 {id} 里修正后重新开始"
                    )),
                },
                (None, Some(error)) => outcome.failures.push(format!(
                    "第 {} 项创建失败：{}",
                    index + 1,
                    error
                        .message
                        .unwrap_or_else(|| format!("HTTP {}", item.status))
                )),
                (None, None) => outcome.failures.push(format!(
                    "第 {} 项创建失败：HTTP {}",
                    index + 1,
                    item.status
                )),
            }
        }
        Ok(outcome)
    }

    /// `POST /api/v1/tasks/{task_id}/start`：显式开始一条草稿。
    pub async fn start_task(&self, task_id: &str) -> Result<()> {
        let response = self
            .http
            .post(format!("{}/api/v1/tasks/{task_id}/start", self.base))
            .bearer_auth(&self.api_key)
            .send()
            .await
            .with_context(|| format!("连不上宿主（{}）", self.base))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            anyhow::bail!("宿主返回 {status}：{}", truncate(&body, 200));
        }
        Ok(())
    }

    /// `GET /api/v1/tasks?limit=100`：最近一页任务，按创建时间倒序。
    pub async fn list_tasks(&self) -> Result<Vec<TaskView>> {
        #[derive(Deserialize)]
        struct Page<T> {
            items: Vec<T>,
        }

        let response = self
            .http
            .get(format!("{}/api/v1/tasks?limit={LIST_LIMIT}", self.base))
            .bearer_auth(&self.api_key)
            .send()
            .await
            .with_context(|| format!("连不上宿主（{}）：请先启动 server", self.base))?;
        let page: Page<TaskView> = parse_response(response).await?;
        Ok(page.items)
    }

    /// `POST /api/v1/tasks/{task_id}/candidates/{candidate_id}/confirm`：确认候选。
    pub async fn confirm(&self, task_id: &str, candidate_id: &str) -> Result<()> {
        let response = self
            .http
            .post(format!(
                "{}/api/v1/tasks/{task_id}/candidates/{candidate_id}/confirm",
                self.base
            ))
            .bearer_auth(&self.api_key)
            .send()
            .await
            .with_context(|| format!("连不上宿主（{}）：请先启动 server", self.base))?;
        parse_response::<serde_json::Value>(response)
            .await
            .map(|_| ())
    }

    /// `POST /api/v1/tasks/{task_id}/cancel`：取消任务。
    pub async fn cancel(&self, task_id: &str) -> Result<()> {
        let response = self
            .http
            .post(format!("{}/api/v1/tasks/{task_id}/cancel", self.base))
            .bearer_auth(&self.api_key)
            .send()
            .await
            .with_context(|| format!("连不上宿主（{}）：请先启动 server", self.base))?;
        parse_response::<serde_json::Value>(response)
            .await
            .map(|_| ())
    }

    /// `POST /api/v1/tasks/{task_id}/retry`：重试失败任务或已结束任务的失败分集。
    pub async fn retry(&self, task_id: &str) -> Result<()> {
        let response = self
            .http
            .post(format!("{}/api/v1/tasks/{task_id}/retry", self.base))
            .bearer_auth(&self.api_key)
            .send()
            .await
            .with_context(|| format!("连不上宿主（{}）：请先启动 server", self.base))?;
        parse_response::<serde_json::Value>(response)
            .await
            .map(|_| ())
    }
}

/// 批量结果里单条错误，只需要给用户看的说明。
#[derive(Debug, Deserialize)]
struct ErrorObject {
    #[serde(default)]
    message: Option<String>,
}

/// 解析宿主响应；非 2xx 按 `error.code` 分支翻成用户能看懂的话。
async fn parse_response<T: serde::de::DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    let status = response.status();
    let body = response.text().await.context("读取宿主响应体失败")?;
    if status.is_success() {
        return serde_json::from_str(&body)
            .with_context(|| format!("宿主响应不是预期的 JSON：{}", truncate(&body, 200)));
    }
    Err(action_error(status.as_u16(), &body))
}

/// 把非 2xx 响应翻成用户可读的错误；常见业务 code 有专门文案。
fn action_error(status: u16, body: &str) -> anyhow::Error {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|value| value.pointer("/error/code"))
        .and_then(serde_json::Value::as_str);
    let message = parsed
        .as_ref()
        .and_then(|value| value.pointer("/error/message"))
        .and_then(serde_json::Value::as_str);

    match code {
        Some("candidate_already_chosen") => anyhow!("候选已被别人选走"),
        Some("task_finished") => anyhow!("任务已结束，无法操作"),
        Some("task_not_failed") => anyhow!("只有失败的任务才能重试"),
        Some("task_not_deciding") => anyhow!("任务已不在等待选择阶段"),
        Some("task_not_found") | Some("candidate_not_found") => anyhow!("任务或候选不存在"),
        Some("unauthorized") => {
            anyhow!("宿主拒绝了 bot 的凭据，请检查 GUYU_API_KEY 是否与宿主一致")
        }
        _ => {
            if status == 0 || status == 429 || status >= 500 {
                anyhow!("宿主暂时不可用，稍后再试（HTTP {status}）")
            } else {
                match message {
                    Some(message) => anyhow!("{message}"),
                    None => anyhow!("宿主返回 HTTP {status}"),
                }
            }
        }
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…")
}

//! 草稿的真实元数据查询：按标题、媒体类型和显式媒体 ID 向已激活的 metadata 扩展查询，
//! 结果只用于展示（海报、年份、简介、匹配标题），执行仍以用户输入为准。
//!
//! 查询在独立线程里进行，不阻塞 HTTP 请求，也不占用任务 worker。结果写回时带输入版本，
//! 旧请求晚到不会覆盖新输入或新结果。

use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use sha2::{Digest, Sha256};
use tracing::{debug, warn};

use guyu_api::{MetadataStatus, TaskEvent, TaskMetadata};
use guyu_core::{ExtensionKind, LookupStatus, MediaInfo, TaskRequest};

use crate::{
    events::event_of,
    extension::ExtensionSnapshot,
    state::{State, now_ms},
};

/// 一次查询的输入版本：标题、媒体类型和显式媒体 ID 决定它。只改集号等字段不影响版本。
pub fn input_version(req: &TaskRequest) -> String {
    let explicit =
        serde_json::from_str::<serde_json::Value>(req.decision_params.as_deref().unwrap_or("{}"))
            .ok()
            .and_then(|value| value.get("tmdb_id").and_then(serde_json::Value::as_u64));
    let mut hasher = Sha256::new();
    hasher.update(req.title.as_bytes());
    hasher.update(b"\0");
    hasher.update(req.kind.as_str().as_bytes());
    hasher.update(b"\0");
    hasher.update(
        explicit
            .map(|id| id.to_string())
            .unwrap_or_default()
            .as_bytes(),
    );
    hex::encode(hasher.finalize())[..16].to_string()
}

/// 查询结果转换成展示元数据。
pub fn to_metadata(info: MediaInfo) -> TaskMetadata {
    let matched = info.status == LookupStatus::Matched;
    TaskMetadata {
        status: if matched {
            MetadataStatus::Matched
        } else {
            MetadataStatus::NoMatch
        },
        source: info.source,
        media_id: info.media_id,
        matched_title: info.title,
        year: info.year,
        overview: info.overview,
        poster_url: info.poster_url,
        season: (info.season > 0).then_some(info.season),
        latest_aired: info.latest_aired,
        aired: info.aired,
        error: None,
    }
}

type EventSink = Arc<dyn Fn(TaskEvent) + Send + Sync>;

/// 在后台线程里查一次元数据并把结果写回任务。
///
/// 没有可用的 metadata 扩展时立即写 `no_extension`，不创建线程。
pub fn request(
    state: Arc<State>,
    snapshot: Arc<ExtensionSnapshot>,
    sink: Option<EventSink>,
    req: TaskRequest,
    id: String,
) {
    let version = input_version(&req);
    if let Err(error) = state.begin_metadata(&id, &version) {
        warn!(task_id = %id, %error, "写入元数据查询状态失败");
        return;
    }
    if snapshot.by_kind(ExtensionKind::Metadata).is_empty() {
        finish(
            &state,
            sink,
            &id,
            &version,
            TaskMetadata {
                status: MetadataStatus::NoExtension,
                ..TaskMetadata::default()
            },
        );
        return;
    }

    std::thread::spawn(move || {
        let result = snapshot
            .require(ExtensionKind::Metadata, None)
            .map_err(|error| error.to_string())
            .and_then(|extension| {
                let params = req.decision_params.as_deref().unwrap_or("{}");
                extension
                    .call_lookup(&req.title, req.kind, req.season, params)
                    .map_err(|error| format!("{error:#}"))
            });
        let metadata = match result {
            Ok(info) => to_metadata(info),
            Err(message) => {
                debug!(task_id = %id, %message, "元数据查询失败");
                TaskMetadata {
                    status: MetadataStatus::Failed,
                    error: Some(message),
                    ..TaskMetadata::default()
                }
            }
        };
        finish(&state, sink, &id, &version, metadata);
    });
}

fn finish(state: &State, sink: Option<EventSink>, id: &str, version: &str, metadata: TaskMetadata) {
    match state.finish_metadata(id, version, &metadata) {
        Ok(true) => {
            if let (Some(sink), Ok(Some(record))) = (sink, state.get_task(id)) {
                sink(event_of(&record, now_ms()));
            }
        }
        Ok(false) => debug!(task_id = id, "元数据结果已过期或任务已删除，丢弃"),
        Err(error) => warn!(task_id = id, %error, "写入元数据结果失败"),
    }
}

/// 启动时恢复被中断的查询：把状态拉回可重试，并返回这些任务 ID。
pub fn recover(state: &State) -> Result<Vec<String>> {
    state
        .reset_interrupted_metadata()
        .context("恢复中断的元数据查询失败")
}

/// 供引擎校验显式媒体 ID 的 JSON 是否可解析；解析失败返回带原文的错误。
pub fn explicit_media_id(params: &str) -> Result<Option<u64>> {
    if params.trim().is_empty() {
        return Ok(None);
    }
    let value: serde_json::Value = serde_json::from_str(params)
        .map_err(|error| anyhow!("decision_params 不是合法 JSON：{error}"))?;
    let Some(id) = value.get("tmdb_id") else {
        return Ok(None);
    };
    id.as_u64()
        .map(Some)
        .ok_or_else(|| anyhow!("decision_params.tmdb_id 必须是正整数"))
}

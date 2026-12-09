//! 扩展目录实时通道与本地发布接口：SSE 下发目录快照/增量，显式发布与重载让扩展在
//! 不重启宿主的情况下完成预检和激活。

use std::{collections::HashMap, convert::Infallible, time::Duration};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::stream;
use guyu_api::{
    ExtensionCatalogChange, ExtensionCatalogSnapshot, ExtensionSummary, PublishExtensionRequest,
    PublishExtensionResult,
};
use guyu_core::ExtensionManifest;
use serde::Serialize;
use serde_json::json;
use tracing::{info, warn};

use crate::{
    extension::{CandidatePackage, PackageSource, PublishError},
    installer::{MANIFEST_LIMIT, WASM_LIMIT},
};

use super::{AppState, QueryParams, RawBody, error::ApiError, parse_json};

/// 目录 SSE 的心跳间隔，和任务 SSE 保持一致。
const CATALOG_HEARTBEAT: Duration = Duration::from_secs(15);

/// 本地发布请求的请求体上限：完整 WASM 包 + base64 膨胀 + JSON 字段。
pub(super) const PUBLISH_BODY_LIMIT: usize = 64 * 1024 * 1024;

/// 所有扩展相关响应回写当前目录修订号；写请求用同名头或 `revision` 查询参数做前置检查。
pub(crate) const CATALOG_REVISION_HEADER: &str = "x-guyu-catalog-revision";

/// `GET /api/v1/extensions/events/stream`：鉴权 SSE。首帧是完整目录快照，之后只发
/// [`ExtensionCatalogChange`]；`changed`/`removed` 由服务端比较前后两个快照得出。
///
/// 连接建立时先订阅再读快照，保证不丢订阅之后的任何变更；只发送公开摘要。
pub(super) async fn catalog_events(State(app): State<AppState>) -> Result<Response, ApiError> {
    let mut receiver = app.engine.registry.subscribe();
    let initial = receiver.borrow_and_update().clone();
    let events = stream::unfold(
        (receiver, initial, true, 1u64),
        |(mut receiver, mut previous, first, sequence)| async move {
            if first {
                let message = catalog_event(&CatalogEvent::Snapshot(&previous), sequence);
                return Some((
                    Ok::<_, Infallible>(message),
                    (receiver, previous, false, sequence),
                ));
            }
            loop {
                if receiver.changed().await.is_err() {
                    // 注册表已关闭（服务正在关停）。
                    return None;
                }
                let current = receiver.borrow_and_update().clone();
                if current.revision <= previous.revision {
                    continue;
                }
                let change = catalog_change(&previous, &current);
                previous = current;
                let sequence = sequence + 1;
                let message = catalog_event(&CatalogEvent::Change(&change), sequence);
                return Some((Ok(message), (receiver, previous, false, sequence)));
            }
        },
    );

    info!("扩展目录 SSE 连接建立");
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::new().interval(CATALOG_HEARTBEAT))
        .into_response())
}

#[derive(Serialize)]
#[serde(untagged)]
enum CatalogEvent<'a> {
    Snapshot(&'a ExtensionCatalogSnapshot),
    Change(&'a ExtensionCatalogChange),
}

fn catalog_event(event: &CatalogEvent<'_>, sequence: u64) -> Event {
    Event::default()
        .event("catalog")
        .id(sequence.to_string())
        .json_data(event)
        .unwrap_or_else(|error| {
            warn!("扩展目录事件序列化失败，已替换为注释：{error}");
            Event::default()
                .event("catalog")
                .comment("event serialization failed")
        })
}

/// 比较相邻两个快照：新增或字段变化的扩展进 `changed`，消失的进 `removed`。
fn catalog_change(
    previous: &ExtensionCatalogSnapshot,
    current: &ExtensionCatalogSnapshot,
) -> ExtensionCatalogChange {
    let previous_by_name: HashMap<&str, &ExtensionSummary> = previous
        .extensions
        .iter()
        .map(|summary| (summary.name.as_str(), summary))
        .collect();
    let current_by_name: HashMap<&str, &ExtensionSummary> = current
        .extensions
        .iter()
        .map(|summary| (summary.name.as_str(), summary))
        .collect();

    let changed = current
        .extensions
        .iter()
        .filter(|summary| {
            previous_by_name
                .get(summary.name.as_str())
                .is_none_or(|before| **before != **summary)
        })
        .map(|summary| summary.name.clone())
        .collect();
    let removed = previous
        .extensions
        .iter()
        .filter(|summary| !current_by_name.contains_key(summary.name.as_str()))
        .map(|summary| summary.name.clone())
        .collect();

    ExtensionCatalogChange {
        revision: current.revision,
        changed,
        removed,
    }
}

/// `POST /api/v1/extensions/publish`：本地完整包发布。请求体上限为
/// [`PUBLISH_BODY_LIMIT`]，`wasm` 是标准 base64；预检通过后先落盘再激活。
///
/// 已落盘但激活失败时仍返回 201，`activated == false` 且带 `error`。
pub(super) async fn publish_extension(
    State(app): State<AppState>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let request: PublishExtensionRequest = parse_json(&body)?;
    let revision = app.engine.registry.snapshot().revision();
    if let Some(provided) = request_revision(&headers)? {
        ensure_revision(Some(provided), revision)?;
    }

    let wasm = STANDARD
        .decode(request.wasm.as_bytes())
        .map_err(|error| ApiError::invalid_field(format!("wasm 不是合法的标准 base64：{error}")))?;
    if request.manifest.len() as u64 > MANIFEST_LIMIT {
        return Err(ApiError::unprocessable(
            "invalid_package",
            format!("manifest 超过 {MANIFEST_LIMIT} 字节上限"),
        ));
    }
    if wasm.is_empty() || wasm.len() as u64 > WASM_LIMIT {
        return Err(ApiError::unprocessable(
            "invalid_package",
            format!("wasm 大小必须在 1 到 {WASM_LIMIT} 字节之间"),
        ));
    }
    let manifest = request.manifest;
    let version = request.version;
    let package = CandidatePackage {
        manifest: manifest.clone().into_bytes(),
        wasm,
        version: version.clone(),
        source: PackageSource::Local,
    };
    let content_hash = package.content_hash();
    let registry = app.engine.registry.clone();
    let outcome = tokio::task::spawn_blocking(move || registry.publish_local(package))
        .await
        .map_err(|error| ApiError::internal(format!("发布任务线程异常退出：{error}")))?;

    match outcome {
        Ok(result) => {
            info!(extension = %result.name, revision = result.revision, "本地扩展已发布");
            created_response(result.name.clone(), result.revision, Json(result))
        }
        Err(PublishError::PublishedNotActive { message, .. }) => {
            // 磁盘已换、内存未激活：仍返回结果，让客户端展示失败原因。
            let current = app.engine.registry.snapshot().revision();
            let name = ExtensionManifest::parse(&manifest)
                .map(|manifest| manifest.declaration.name)
                .unwrap_or_else(|_| "unknown".to_string());
            warn!(extension = %name, "本地扩展已落盘但未激活：{message}");
            created_response(
                name.clone(),
                current,
                Json(PublishExtensionResult {
                    name,
                    version,
                    content_hash,
                    revision: current,
                    activated: false,
                    changed: true,
                    error: Some(message),
                }),
            )
        }
        Err(error) => Err(publish_error(error)),
    }
}

/// `POST /api/v1/extensions/reload`：重扫安装目录并激活磁盘版本。
/// 没有变化时 `extensions` 为空、修订号不变；接受可选的目录修订号请求头。
pub(super) async fn reload_extensions(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if let Some(provided) = request_revision(&headers)? {
        ensure_revision(Some(provided), app.engine.registry.snapshot().revision())?;
    }

    let registry = app.engine.registry.clone();
    let outcome = tokio::task::spawn_blocking(move || registry.reload_from_disk())
        .await
        .map_err(|error| ApiError::internal(format!("重载任务线程异常退出：{error}")))?;
    match outcome {
        Ok(result) => {
            let revision = result.revision;
            let response = (StatusCode::OK, Json(result)).into_response();
            Ok(with_catalog_revision(revision, response))
        }
        Err(error) => Err(publish_error(error)),
    }
}

fn created_response<T: IntoResponse>(
    name: String,
    revision: u64,
    body: T,
) -> Result<Response, ApiError> {
    let location = format!("/api/v1/extensions/{name}");
    let mut response = (StatusCode::CREATED, body).into_response();
    insert_header(&mut response, header::LOCATION, &location)?;
    Ok(with_catalog_revision(revision, response))
}

fn insert_header(response: &mut Response, name: HeaderName, value: &str) -> Result<(), ApiError> {
    let value = HeaderValue::from_str(value)
        .map_err(|error| ApiError::internal(format!("响应头取值非法：{error}")))?;
    response.headers_mut().insert(name, value);
    Ok(())
}

/// 把 `PublishError` 映射成 HTTP 错误：预检冲突按 code 区分 409 与 422，
/// 存储故障只进日志并返回 500。
pub(crate) fn publish_error(error: PublishError) -> ApiError {
    match error {
        PublishError::Rejected { code, message } => rejected_error(code, message),
        PublishError::PublishedNotActive { message, .. } => {
            ApiError::unprocessable("inactive_extension", message)
        }
        PublishError::Storage(message) => ApiError::internal(message),
    }
}

fn rejected_error(code: &'static str, message: String) -> ApiError {
    match code {
        "duplicate_extension" | "extension_catalog_changed" => ApiError::conflict(code, message),
        _ => ApiError::unprocessable(code, message),
    }
}

/// 读可选的 `x-guyu-catalog-revision` 请求头；非数字按 400 处理。
pub(crate) fn request_revision(headers: &HeaderMap) -> Result<Option<u64>, ApiError> {
    let Some(value) = headers.get(CATALOG_REVISION_HEADER) else {
        return Ok(None);
    };
    let raw = value
        .to_str()
        .map_err(|_| ApiError::invalid_field("x-guyu-catalog-revision 必须是 ASCII 数字"))?;
    raw.trim()
        .parse::<u64>()
        .map(Some)
        .map_err(|_| ApiError::invalid_field("x-guyu-catalog-revision 必须是非负整数修订号"))
}

/// 读可选的 `?revision=` 查询参数；与请求头语义一致。
pub(crate) fn query_revision(params: &QueryParams) -> Result<Option<u64>, ApiError> {
    params
        .get("revision")
        .map(|raw| {
            raw.parse::<u64>()
                .map_err(|_| ApiError::invalid_field("revision 必须是非负整数修订号"))
        })
        .transpose()
}

/// 客户端声明了修订号但已落后时返回 409 `extension_catalog_changed`。
pub(crate) fn ensure_revision(provided: Option<u64>, current: u64) -> Result<(), ApiError> {
    if provided.is_some_and(|provided| provided != current) {
        return Err(ApiError::conflict(
            "extension_catalog_changed",
            format!("扩展目录已更新（当前修订 {current}），请重新读取扩展列表后重试"),
        )
        .with_details(json!({ "current_revision": current })));
    }
    Ok(())
}

/// 给响应加上当前目录修订号响应头。
pub(crate) fn with_catalog_revision<T: IntoResponse>(revision: u64, body: T) -> Response {
    let mut response = body.into_response();
    if let Ok(value) = HeaderValue::from_str(&revision.to_string()) {
        response
            .headers_mut()
            .insert(HeaderName::from_static(CATALOG_REVISION_HEADER), value);
    } else {
        // u64 的十进制表示不可能不是合法头值；真发生了就记日志并继续返回响应。
        tracing::error!(revision, "无法把目录修订号写入响应头");
    }
    response
}

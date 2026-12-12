//! 扩展目录实时通道与本地发布接口：SSE 始终下发完整目录快照，显式发布与重载让扩展在
//! 不重启宿主的情况下完成预检和激活。
//!
//! 目录版本由宿主进程实例号与进程内修订号组成。所有扩展相关响应都回写两个响应头；写请求
//! 可携带同名请求头做前置检查，版本不一致返回 409，而不是继续按旧目录写入。

use std::{convert::Infallible, time::Duration};

use std::io::Read as _;

use axum::{
    Json,
    body::Bytes,
    extract::State,
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use futures_util::stream;
use guyu_api::{CatalogVersion, ErrorCode, ExtensionCatalogSnapshot, PublishExtensionRequest};
use serde_json::json;
use tracing::{info, warn};

use crate::{
    extension::{CandidatePackage, PackageSource, PublishError},
    installer::{MANIFEST_LIMIT, WASM_LIMIT},
};
use zip::ZipArchive;

use super::{AppState, PublishBody, QueryParams, error::ApiError, parse_json};

/// 目录 SSE 的心跳间隔，和任务 SSE 保持一致。
const CATALOG_HEARTBEAT: Duration = Duration::from_secs(15);

/// 本地发布请求的请求体上限：完整 WASM 包 + base64 膨胀 + JSON 字段。
pub(super) const PUBLISH_BODY_LIMIT: usize = 64 * 1024 * 1024;

/// 目录版本的两个组成部分：宿主进程实例号与进程内修订号。
pub(crate) const CATALOG_INSTANCE_HEADER: &str = "x-guyu-catalog-instance";
/// 见 [`CATALOG_INSTANCE_HEADER`]；两个请求头必须一起提供。
pub(crate) const CATALOG_REVISION_HEADER: &str = "x-guyu-catalog-revision";

/// `GET /api/v1/extensions/events/stream`：鉴权 SSE。首连、重连和每次目录变化都发送
/// 完整快照；客户端按 `(instance_id, revision)` 去重，旧实例的修订号不能拒绝新快照。
///
/// 连接建立时先订阅再读快照，保证不丢订阅之后的任何变更；只发送公开摘要。
pub(super) async fn catalog_events(State(app): State<AppState>) -> Result<Response, ApiError> {
    let mut receiver = app.engine.registry.subscribe();
    let initial = receiver.borrow_and_update().clone();
    let events = stream::unfold(
        (receiver, initial, true),
        |(mut receiver, previous, first)| async move {
            if first {
                // 首帧无条件发送完整快照；重连也是新连接，同样从快照开始。
                return Some((
                    Ok::<_, Infallible>(catalog_snapshot_event(&previous)),
                    (receiver, previous, false),
                ));
            }
            loop {
                let current = receiver.borrow_and_update().clone();
                if current.instance_id != previous.instance_id
                    || current.revision > previous.revision
                {
                    let message = catalog_snapshot_event(&current);
                    return Some((Ok::<_, Infallible>(message), (receiver, current, false)));
                }
                if receiver.changed().await.is_err() {
                    // 注册表已关闭（服务正在关停）。
                    return None;
                }
            }
        },
    );

    info!("扩展目录 SSE 连接建立");
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::new().interval(CATALOG_HEARTBEAT))
        .into_response())
}

fn catalog_snapshot_event(snapshot: &ExtensionCatalogSnapshot) -> Event {
    Event::default()
        .event("catalog")
        .json_data(snapshot)
        .unwrap_or_else(|error| {
            warn!("扩展目录事件序列化失败，已替换为注释：{error}");
            Event::default()
                .event("catalog")
                .comment("event serialization failed")
        })
}

/// `POST /api/v1/extensions/publish`：本地完整包发布。请求体上限为
/// [`PUBLISH_BODY_LIMIT`]，`wasm` 是标准 base64。
///
/// 只有磁盘与内存都提交成功才返回 201；失败会回滚到上一版并返回 409/422/500。
pub(super) async fn publish_extension(
    State(app): State<AppState>,
    headers: HeaderMap,
    PublishBody(body): PublishBody,
) -> Result<Response, ApiError> {
    let request: PublishExtensionRequest = parse_json(&body)?;
    let expected = request_catalog_version(&headers)?;

    let wasm = STANDARD
        .decode(request.wasm.as_bytes())
        .map_err(|error| ApiError::invalid_field(format!("wasm 不是合法的标准 base64：{error}")))?;
    if request.manifest.len() as u64 > MANIFEST_LIMIT {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidPackage,
            format!("manifest 超过 {MANIFEST_LIMIT} 字节上限"),
        ));
    }
    if wasm.is_empty() || wasm.len() as u64 > WASM_LIMIT {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidPackage,
            format!("wasm 大小必须在 1 到 {WASM_LIMIT} 字节之间"),
        ));
    }
    let package = CandidatePackage {
        manifest: request.manifest.clone().into_bytes(),
        wasm,
        version: request.version.clone(),
        source: PackageSource::Local,
    };
    let registry = app.engine.registry.clone();
    let outcome =
        tokio::task::spawn_blocking(move || registry.publish_local(package, expected.as_ref()))
            .await
            .map_err(|error| ApiError::internal(format!("发布任务线程异常退出：{error}")))?;
    let result = outcome.map_err(publish_error)?;
    info!(
        extension = %result.name,
        revision = result.revision,
        "本地扩展已发布并激活"
    );
    created_response(result.name.clone(), result.version(), Json(result))
}

/// `POST /api/v1/extensions/reload`：重扫安装目录并激活磁盘版本。
/// 没有变化时 `extensions` 为空、修订号不变；接受可选的目录版本请求头。
pub(super) async fn reload_extensions(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let expected = request_catalog_version(&headers)?;
    let registry = app.engine.registry.clone();
    let outcome = tokio::task::spawn_blocking(move || registry.reload_from_disk(expected.as_ref()))
        .await
        .map_err(|error| ApiError::internal(format!("重载任务线程异常退出：{error}")))?;
    let result = outcome.map_err(publish_error)?;
    let version = result.version();
    let response = (StatusCode::OK, Json(result)).into_response();
    Ok(with_catalog_version(&version, response))
}

fn created_response<T: IntoResponse>(
    name: String,
    version: CatalogVersion,
    body: T,
) -> Result<Response, ApiError> {
    let location = format!("/api/v1/extensions/{name}");
    let mut response = (StatusCode::CREATED, body).into_response();
    insert_header(&mut response, header::LOCATION, &location)?;
    Ok(with_catalog_version(&version, response))
}

fn insert_header(response: &mut Response, name: HeaderName, value: &str) -> Result<(), ApiError> {
    let value = HeaderValue::from_str(value)
        .map_err(|error| ApiError::internal(format!("响应头取值非法：{error}")))?;
    response.headers_mut().insert(name, value);
    Ok(())
}

/// 把 `PublishError` 映射成 HTTP 错误：目录冲突与重名返回 409，其余预检失败 422，
/// 存储或回滚失败返回 500。发布失败时磁盘已回滚到上一版（回滚也失败时 500 会说明现场）。
pub(crate) fn publish_error(error: PublishError) -> ApiError {
    match error {
        PublishError::Rejected { code, message } => rejected_error(code, message),
        PublishError::CatalogChanged {
            instance_id,
            revision,
        } => ApiError::conflict(
            ErrorCode::ExtensionCatalogChanged,
            format!(
                "扩展目录已变化（当前实例 {instance_id} 修订 {revision}），请重新读取目录后重试"
            ),
        )
        .with_details(json!({ "instance_id": instance_id, "revision": revision })),
        PublishError::Storage(message) => ApiError::internal(message),
    }
}

fn rejected_error(code: ErrorCode, message: String) -> ApiError {
    match code {
        ErrorCode::DuplicateExtension | ErrorCode::ExtensionCatalogChanged => {
            ApiError::conflict(code, message)
        }
        _ => ApiError::unprocessable(code, message),
    }
}

/// 读可选的目录版本请求头。实例号与修订号必须同时提供或同时省略。
pub(crate) fn request_catalog_version(
    headers: &HeaderMap,
) -> Result<Option<CatalogVersion>, ApiError> {
    let instance = headers
        .get(CATALOG_INSTANCE_HEADER)
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .map_err(|_| ApiError::invalid_field("x-guyu-catalog-instance 必须是可见 ASCII"))
        })
        .transpose()?;
    let revision = headers
        .get(CATALOG_REVISION_HEADER)
        .map(|value| {
            value
                .to_str()
                .map(str::to_owned)
                .map_err(|_| ApiError::invalid_field("x-guyu-catalog-revision 必须是 ASCII 数字"))
        })
        .transpose()?;
    parse_catalog_version(instance, revision)
}

/// 读可选的 `?instance=` / `?revision=` 查询参数；与请求头语义一致。
pub(crate) fn query_catalog_version(
    params: &QueryParams,
) -> Result<Option<CatalogVersion>, ApiError> {
    parse_catalog_version(
        params.get("instance").map(str::to_owned),
        params.get("revision").map(str::to_owned),
    )
}

fn parse_catalog_version(
    instance: Option<String>,
    revision: Option<String>,
) -> Result<Option<CatalogVersion>, ApiError> {
    match (instance, revision) {
        (None, None) => Ok(None),
        (Some(_), None) | (None, Some(_)) => Err(ApiError::invalid_field(
            "目录版本必须同时提供 instance 与 revision（请求头或查询参数），不能只给一个",
        )),
        (Some(instance), Some(revision)) => {
            let instance = instance.trim();
            if instance.is_empty()
                || instance.len() > 64
                || !instance
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            {
                return Err(ApiError::invalid_field(
                    "instance 必须是非空、最长 64 的 ASCII 字母数字/-/_ 字符串",
                ));
            }
            let revision = revision
                .trim()
                .parse::<u64>()
                .map_err(|_| ApiError::invalid_field("revision 必须是非负整数"))?;
            Ok(Some(CatalogVersion {
                instance_id: instance.to_owned(),
                revision,
            }))
        }
    }
}

/// 客户端声明的目录版本与当前快照不一致时返回 409 `extension_catalog_changed`。
pub(crate) fn ensure_catalog_version(
    provided: Option<&CatalogVersion>,
    current: &CatalogVersion,
) -> Result<(), ApiError> {
    if provided.is_some_and(|provided| provided != current) {
        return Err(ApiError::conflict(
            ErrorCode::ExtensionCatalogChanged,
            format!(
                "扩展目录已变化（当前实例 {} 修订 {}），请重新读取扩展列表后重试",
                current.instance_id, current.revision
            ),
        )
        .with_details(json!({
            "instance_id": current.instance_id,
            "revision": current.revision,
        })));
    }
    Ok(())
}

/// 给响应加上当前目录版本的两个响应头。
pub(crate) fn with_catalog_version<T: IntoResponse>(version: &CatalogVersion, body: T) -> Response {
    let mut response = body.into_response();
    let revision = version.revision.to_string();
    for (name, value) in [
        (CATALOG_INSTANCE_HEADER, version.instance_id.as_str()),
        (CATALOG_REVISION_HEADER, revision.as_str()),
    ] {
        match HeaderValue::from_str(value) {
            Ok(value) => {
                response
                    .headers_mut()
                    .insert(HeaderName::from_static(name), value);
            }
            Err(error) => tracing::error!(%error, header = name, "无法把目录版本写入响应头"),
        }
    }
    response
}

/// `POST /api/v1/extensions/install-package`：离线安装一个扩展压缩包。
///
/// 请求体是 zip 字节（`application/octet-stream`），包内需要 `manifest.yaml`
/// 与至少一个 `.wasm`。解压与校验都在宿主完成：客户端只负责把文件原样上传，
/// 不解析包结构，避免两边对包格式的理解不一致。
///
/// 与本地发布走同一条激活路径（原子替换、失败回滚），只是输入的字节来自上传。
pub(super) async fn install_package(
    State(app): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let expected = request_catalog_version(&headers)?;
    if body.is_empty() {
        return Err(ApiError::invalid_field("请求体是空的，需要一个 zip 压缩包"));
    }
    if body.len() as u64 > PUBLISH_BODY_LIMIT as u64 {
        return Err(ApiError::payload_too_large(PUBLISH_BODY_LIMIT));
    }

    let package = extract_package(&body)?;
    let registry = app.engine.registry.clone();
    let outcome =
        tokio::task::spawn_blocking(move || registry.publish_local(package, expected.as_ref()))
            .await
            .map_err(|error| ApiError::internal(format!("安装任务线程异常退出：{error}")))?;
    let result = outcome.map_err(publish_error)?;
    info!(
        extension = %result.name,
        revision = %result.revision,
        "离线扩展包已安装并激活"
    );
    created_response(result.name.clone(), result.version(), Json(result))
}

/// 从 zip 字节里取出 `manifest.yaml` 与唯一的 `.wasm`。
///
/// 包内其它文件（README、LICENSE 等）忽略；有两个以上 wasm 时拒绝，避免装错组件。
fn extract_package(bytes: &[u8]) -> Result<CandidatePackage, ApiError> {
    let reader = std::io::Cursor::new(bytes);
    let mut archive = ZipArchive::new(reader).map_err(|error| {
        ApiError::unprocessable(
            ErrorCode::InvalidPackage,
            format!("不是合法的 zip 压缩包：{error}"),
        )
    })?;

    let mut manifest: Option<Vec<u8>> = None;
    let mut wasm: Option<Vec<u8>> = None;
    let mut wasm_count = 0;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|error| {
            ApiError::unprocessable(
                ErrorCode::InvalidPackage,
                format!("读取压缩包条目失败：{error}"),
            )
        })?;
        if entry.is_dir() {
            continue;
        }
        // 压缩包可能带一层目录前缀，按文件名判断。
        let name = entry
            .enclosed_name()
            .and_then(|path| path.file_name().map(|name| name.to_owned()))
            .map(|name| name.to_string_lossy().to_lowercase())
            .unwrap_or_default();

        if name == "manifest.yaml" || name == "manifest.yml" {
            let mut buffer = Vec::new();
            entry.read_to_end(&mut buffer).map_err(|error| {
                ApiError::unprocessable(
                    ErrorCode::InvalidPackage,
                    format!("读取 manifest 失败：{error}"),
                )
            })?;
            manifest = Some(buffer);
        } else if name.ends_with(".wasm") {
            wasm_count += 1;
            if wasm_count > 1 {
                return Err(ApiError::unprocessable(
                    ErrorCode::InvalidPackage,
                    "压缩包里只能有一个 .wasm 组件",
                ));
            }
            let mut buffer = Vec::new();
            entry.read_to_end(&mut buffer).map_err(|error| {
                ApiError::unprocessable(
                    ErrorCode::InvalidPackage,
                    format!("读取 wasm 失败：{error}"),
                )
            })?;
            wasm = Some(buffer);
        }
    }

    let manifest = manifest.ok_or_else(|| {
        ApiError::unprocessable(ErrorCode::InvalidPackage, "压缩包里没有 manifest.yaml")
    })?;
    let wasm = wasm.ok_or_else(|| {
        ApiError::unprocessable(ErrorCode::InvalidPackage, "压缩包里没有 .wasm 组件")
    })?;

    if manifest.len() as u64 > MANIFEST_LIMIT {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidPackage,
            format!("manifest 超过 {MANIFEST_LIMIT} 字节上限"),
        ));
    }
    if wasm.len() as u64 > WASM_LIMIT {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidPackage,
            format!("wasm 超过 {WASM_LIMIT} 字节上限"),
        ));
    }

    Ok(CandidatePackage {
        manifest,
        wasm,
        version: None,
        source: PackageSource::Local,
    })
}

#[cfg(test)]
mod package_tests {
    use super::extract_package;
    use zip::{ZipWriter, write::SimpleFileOptions};

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        for (name, body) in entries {
            writer.start_file(*name, options).expect("应能写入条目");
            use std::io::Write as _;
            writer.write_all(body).expect("应能写入内容");
        }
        writer.finish().expect("应能完成压缩包").into_inner()
    }

    #[test]
    fn extracts_manifest_and_component() {
        let bytes = archive(&[
            ("demo/manifest.yaml", b"name: demo\n"),
            ("demo/demo.wasm", b"\0asm"),
        ]);
        let package = extract_package(&bytes).expect("应能解出包");
        assert_eq!(package.manifest, b"name: demo\n");
        assert_eq!(package.wasm, b"\0asm");
    }

    #[test]
    fn rejects_archive_without_manifest() {
        let bytes = archive(&[("demo/demo.wasm", b"\0asm")]);
        let error = extract_package(&bytes).expect_err("缺 manifest 应被拒绝");
        assert!(
            error.message().contains("manifest"),
            "应说明缺的是 manifest"
        );
    }

    #[test]
    fn rejects_archive_without_component() {
        let bytes = archive(&[("manifest.yaml", b"name: demo\n")]);
        let error = extract_package(&bytes).expect_err("缺 wasm 应被拒绝");
        assert!(error.message().contains("wasm"), "应说明缺的是 wasm");
    }

    #[test]
    fn rejects_multiple_components() {
        let bytes = archive(&[
            ("manifest.yaml", b"name: demo\n"),
            ("a.wasm", b"\0asm"),
            ("b.wasm", b"\0asm"),
        ]);
        let error = extract_package(&bytes).expect_err("多个 wasm 应被拒绝");
        assert!(error.message().contains("只能有一个"));
    }

    #[test]
    fn rejects_non_zip_bytes() {
        let error = extract_package(b"not a zip").expect_err("非 zip 应被拒绝");
        assert!(error.message().contains("zip"));
    }
}

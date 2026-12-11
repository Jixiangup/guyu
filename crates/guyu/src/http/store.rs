//! 官方目录列表与扩展安装接口。

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use guyu_api::{ErrorCode, InstallRequest, StoreExtension};

use crate::{
    config::Config,
    extension::ExtensionRegistry,
    installer::{self, InstallerError},
};

use super::{
    ApiPath, AppState, QueryParams, RawBody, catalog::with_catalog_version, error::ApiError,
    parse_json, tasks::Page,
};

const CURSOR_PREFIX: &str = "v1:store-extensions:name:";

fn store_error(error: InstallerError) -> ApiError {
    match error {
        InstallerError::InvalidSelection(message) => ApiError::invalid_field(message),
        InstallerError::NotFound(message) => {
            ApiError::not_found(ErrorCode::StoreExtensionNotFound, message)
        }
        InstallerError::Incompatible(message) => {
            ApiError::unprocessable(ErrorCode::IncompatibleExtension, message)
        }
        InstallerError::AlreadyInstalled(message) => {
            ApiError::conflict(ErrorCode::ExtensionAlreadyInstalled, message)
        }
        InstallerError::Source(_)
        | InstallerError::InvalidIndex(_)
        | InstallerError::InvalidPackage(_) => {
            tracing::warn!(%error, "官方扩展目录或产物不可用");
            ApiError::upstream_unavailable(
                StatusCode::BAD_GATEWAY,
                "官方扩展目录或发布产物暂时不可用",
                Some(30),
            )
        }
        InstallerError::Storage(_) => ApiError::internal(error),
    }
}

fn read_config(engine: &crate::Engine) -> Result<Config, ApiError> {
    engine
        .config
        .read()
        .map(|config| config.clone())
        .map_err(|_| ApiError::internal("无法读取扩展安装目录"))
}

/// 已激活的扩展才是已安装。磁盘上未被激活的目录不算安装完成，避免控制台显示不可用的扩展。
fn installed(registry: &ExtensionRegistry, name: &str) -> bool {
    registry.snapshot().get(name).is_some()
}

pub(super) async fn list_extensions(
    State(app): State<AppState>,
    params: QueryParams,
) -> Result<Json<Page<StoreExtension>>, ApiError> {
    let limit = match params.get("limit") {
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|value| *value > 0)
            .map(|value| value.min(100))
            .ok_or_else(|| ApiError::invalid_field("limit 必须是正整数"))?,
        None => 20,
    };
    let cursor = params.get("cursor").map(str::to_owned);
    let after = cursor.as_deref().map(decode_cursor).transpose()?;
    app.blocking(move |engine| {
        let config = read_config(engine)?;
        let mut entries = installer::available(&config).map_err(store_error)?;
        entries.sort_unstable_by(|left, right| left.name.cmp(&right.name));
        let mut items: Vec<_> = entries
            .into_iter()
            .filter(|entry| after.as_ref().is_none_or(|name| &entry.name > name))
            .take(limit + 1)
            .collect();
        let next_cursor = if items.len() > limit {
            items.truncate(limit);
            items
                .last()
                .map(|entry| hex::encode(format!("{CURSOR_PREFIX}{}", entry.name)))
        } else {
            None
        };
        for entry in &mut items {
            entry.installed = installed(&engine.registry, &entry.name);
        }
        Ok(Json(Page {
            items,
            limit,
            cursor,
            next_cursor,
        }))
    })
    .await
}

fn decode_cursor(cursor: &str) -> Result<String, ApiError> {
    let decoded = hex::decode(cursor)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(ApiError::invalid_cursor)?;
    decoded
        .strip_prefix(CURSOR_PREFIX)
        .filter(|name| {
            !name.is_empty()
                && name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
        .map(str::to_owned)
        .ok_or_else(ApiError::invalid_cursor)
}

pub(super) async fn get_extension(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Json<StoreExtension>, ApiError> {
    app.blocking(move |engine| {
        let config = read_config(engine)?;
        let mut entry = installer::available(&config)
            .map_err(store_error)?
            .into_iter()
            .find(|entry| entry.name == extension_id)
            .ok_or_else(|| {
                ApiError::not_found(
                    ErrorCode::StoreExtensionNotFound,
                    format!("官方目录中没有扩展 {extension_id}"),
                )
            })?;
        entry.installed = installed(&engine.registry, &entry.name);
        Ok(Json(entry))
    })
    .await
}

/// 下载并校验完整包后交给注册表落盘并立即激活；只有磁盘与内存都提交成功才返回 201，
/// 失败会回滚到上一版并返回 409/422/500。
pub(super) async fn install_extension(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let request: InstallRequest = parse_json(&body)?;
    let expected = super::catalog::request_catalog_version(&headers)?;
    let result = app
        .blocking(move |engine| {
            let config = read_config(engine)?;
            let package =
                installer::fetch_store_package_official(&config, &extension_id, &request.version)
                    .map_err(store_error)?;
            engine
                .registry
                .install_store_package(package, expected.as_ref())
                .map_err(super::catalog::publish_error)
        })
        .await?;
    let location = format!("/api/v1/store-extensions/{}", result.name);
    let version = guyu_api::CatalogVersion {
        instance_id: result.instance_id.clone(),
        revision: result.revision,
    };
    let response = (
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(result),
    )
        .into_response();
    Ok(with_catalog_version(&version, response))
}

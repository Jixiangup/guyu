//! 宿主配置、扩展配置、运行方案与连通性测试接口。

use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use axum::{
    Json,
    extract::State,
    http::HeaderMap,
    response::{IntoResponse, Response},
};
use guyu_api::{
    ActionResult, ConfigPatch, ConfigService, ConfigTestRequest, ConfigTestResponse, ErrorCode,
    ExtensionCatalogPage, ExtensionGrants,
};
pub use guyu_api::{ConfigView, ExtensionConfigStatus};
use guyu_core::{ConfigValueType, Profile};
use serde_json::{Map, Value};

use crate::{
    config::{DEFAULT_API_KEY, DEFAULT_COMPLETE_LIMIT, SETTABLE_KEYS},
    extension::{ExtensionSnapshot, LoadedExtension, validate_grants},
    http::{
        ApiPath, AppState, QueryParams, RawBody,
        catalog::{
            ensure_catalog_version, query_catalog_version, request_catalog_version,
            with_catalog_version,
        },
        error::{ApiError, field_details},
        parse_json,
    },
    webhook::WebhookTarget,
};

/// 连通性测试的超时：外部服务在内网或公网，10 秒足够给出明确结论。
const TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// TMDb 的默认地址，扩展侧同样使用这个默认值。
const DEFAULT_TMDB_BASE_URL: &str = "https://api.themoviedb.org";
/// TMDb 的默认元数据语言。
const DEFAULT_TMDB_LANGUAGE: &str = "zh-CN";

fn config_view(engine: &crate::engine::Engine) -> Result<ConfigView, ApiError> {
    let stored = engine
        .state
        .config_all()
        .map_err(ApiError::from)?
        .into_iter()
        .filter(|(key, _)| SETTABLE_KEYS.contains(&key.as_str()))
        .collect();

    let config = engine
        .config
        .read()
        .map_err(|_| ApiError::internal("读取生效配置失败"))?;
    let env_overrides = SETTABLE_KEYS
        .iter()
        .filter_map(|key| {
            config
                .env_override(key)
                .map(|value| ((*key).to_string(), value.to_string()))
        })
        .collect();

    let defaults = BTreeMap::from([
        ("GUYU_API_KEY".to_string(), DEFAULT_API_KEY.to_string()),
        (
            "GUYU_COMPLETE_LIMIT".to_string(),
            DEFAULT_COMPLETE_LIMIT.to_string(),
        ),
        (
            "GUYU_CLEANUP_PUBLISHED_LOCAL".to_string(),
            "false".to_string(),
        ),
        (
            "TMDB_BASE_URL".to_string(),
            DEFAULT_TMDB_BASE_URL.to_string(),
        ),
        (
            "TMDB_LANGUAGE".to_string(),
            DEFAULT_TMDB_LANGUAGE.to_string(),
        ),
    ]);

    Ok(ConfigView {
        stored,
        env_overrides,
        defaults,
    })
}

fn require_extension(
    snapshot: &ExtensionSnapshot,
    extension_id: &str,
) -> Result<Arc<LoadedExtension>, ApiError> {
    snapshot.get(extension_id).ok_or_else(|| {
        ApiError::not_found(
            ErrorCode::ExtensionNotFound,
            format!("扩展 {extension_id} 未加载"),
        )
    })
}

const EXTENSION_CURSOR_PREFIX: &str = "v1:extensions:name:";

fn decode_extension_cursor(cursor: &str) -> Result<String, ApiError> {
    let decoded = hex::decode(cursor)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(ApiError::invalid_cursor)?;
    decoded
        .strip_prefix(EXTENSION_CURSOR_PREFIX)
        .filter(|name| !name.is_empty() && !name.contains(char::is_whitespace))
        .map(str::to_owned)
        .ok_or_else(ApiError::invalid_cursor)
}

/// `GET /api/v1/extensions` 按扩展名升序读取已加载的清单声明，不含生效配置。
/// 默认每页 20 条，最多 100 条。`cursor` 原样使用上一页的 `next_cursor`；
/// 响应带当前目录版本，`?instance=&revision=` 与当前值不一致时返回 409。
///
/// # Errors
/// `limit` 不是正整数、`cursor` 无效或修订号已过期时返回 400 / 409。
pub async fn list_extensions(
    State(app): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let limit = match params.get("limit") {
        Some(raw) => raw
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit > 0)
            .map(|limit| limit.min(100))
            .ok_or_else(|| ApiError::invalid_field("limit 必须是正整数"))?,
        None => 20,
    };
    let cursor = params.get("cursor").map(str::to_owned);
    let after = cursor.as_deref().map(decode_extension_cursor).transpose()?;
    let requested_version = query_catalog_version(&params)?;

    let snapshot = app.engine.registry.snapshot();
    let version = snapshot.catalog_version();
    ensure_catalog_version(requested_version.as_ref(), &version)?;

    // 能力范围必须和 `PUT grants` 校验用的那份一致：`http.fetch` 允许的域名可能来自
    // 扩展的 `url` 类型配置，只回显清单原文会让客户端拿到空范围，批准永远 422。
    let mut items = Vec::with_capacity(limit + 1);
    for (name, mut declaration) in snapshot.declarations() {
        if after.as_ref().is_some_and(|after| &name <= after) {
            continue;
        }
        if let Some(extension) = snapshot.get(&name) {
            declaration.capabilities = extension.capabilities().map_err(ApiError::from)?;
        }
        items.push(declaration);
        if items.len() > limit {
            break;
        }
    }
    let next_cursor = if items.len() > limit {
        items.truncate(limit);
        items.last().map(|declaration| {
            hex::encode(format!("{EXTENSION_CURSOR_PREFIX}{}", declaration.name))
        })
    } else {
        None
    };

    let page = ExtensionCatalogPage {
        items,
        limit,
        cursor,
        next_cursor,
        instance_id: version.instance_id.clone(),
        revision: version.revision,
    };
    Ok(with_catalog_version(&version, Json(page)))
}

/// `GET /api/v1/extensions/{extension_id}`：读取扩展声明及当前可批准的范围。
/// 支持 `?instance=&revision=` 一致性检查，响应带当前目录版本。
pub async fn get_extension(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let requested_version = query_catalog_version(&params)?;
    let (version, declaration) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            ensure_catalog_version(requested_version.as_ref(), &snapshot.catalog_version())?;
            let extension = require_extension(&snapshot, &extension_id)?;
            let mut declaration = extension.manifest.declaration.clone();
            declaration.capabilities = extension.capabilities().map_err(ApiError::from)?;
            Ok((snapshot.catalog_version(), declaration))
        })
        .await?;
    Ok(with_catalog_version(&version, Json(declaration)))
}

fn extension_config_status(
    extension: &LoadedExtension,
    saved: &HashMap<String, String>,
) -> Result<ExtensionConfigStatus, ApiError> {
    let mut values = extension.configured_values(saved).map_err(ApiError::from)?;
    let mut configured_secrets = BTreeMap::new();
    for field in &extension.manifest.declaration.config {
        if field.value_type == ConfigValueType::Secret {
            let configured = values.remove(&field.key).is_some();
            configured_secrets.insert(field.key.clone(), configured);
        }
    }
    Ok(ExtensionConfigStatus {
        values,
        configured_secrets,
    })
}

fn visible_extension_config(
    extension: &LoadedExtension,
    saved: &HashMap<String, String>,
) -> Result<Json<Map<String, Value>>, ApiError> {
    extension_config_status(extension, saved).map(|status| Json(status.values))
}

/// `GET /api/v1/extensions/{extension_id}/config-status`：读取非秘密生效值与每个秘密字段的存在状态。
/// 状态包含兼容配置来源。扩展未加载时返回 404，响应带当前目录版本。
pub async fn get_extension_config_status(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let (version, status) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            let extension = require_extension(&snapshot, &extension_id)?;
            let saved = engine
                .state
                .extension_settings(&extension_id)
                .map_err(ApiError::from)?;
            let status = extension_config_status(&extension, &saved)?;
            Ok((snapshot.catalog_version(), status))
        })
        .await?;
    Ok(with_catalog_version(&version, Json(status)))
}

/// `GET /api/v1/extensions/{extension_id}/config`：读取生效配置，不返回秘密值。
/// 响应带当前目录版本。
pub async fn get_extension_config(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let (version, config) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            let extension = require_extension(&snapshot, &extension_id)?;
            let saved = engine
                .state
                .extension_settings(&extension_id)
                .map_err(ApiError::from)?;
            let config = visible_extension_config(&extension, &saved)?;
            Ok((snapshot.catalog_version(), config))
        })
        .await?;
    Ok(with_catalog_version(&version, config))
}

/// `PUT /api/v1/extensions/{extension_id}/config`：整体替换已保存配置。
/// 未提供的字段和空值回到默认或兼容配置来源，响应不会返回秘密值。
pub async fn put_extension_config(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let incoming = parse_json::<Map<String, Value>>(&body)?;
    let requested_version = request_catalog_version(&headers)?;
    let (version, response) = app
        .write_extension_config(move |engine| {
            let snapshot = engine.registry.snapshot();
            ensure_catalog_version(requested_version.as_ref(), &snapshot.catalog_version())?;
            let extension = require_extension(&snapshot, &extension_id)?;
            let mut saved = HashMap::new();
            for (key, value) in incoming {
                let field = extension
                    .manifest
                    .declaration
                    .config
                    .iter()
                    .find(|field| field.key == key)
                    .ok_or_else(|| ApiError::invalid_field(format!("未声明的配置项:{key}")))?;
                if value.is_null() || value.as_str() == Some("") {
                    continue;
                }
                field.matches(&value).map_err(|error| {
                    ApiError::unprocessable(ErrorCode::InvalidConfig, error.to_string())
                })?;
                let raw = value
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| value.to_string());
                saved.insert(key, raw);
            }
            let response = visible_extension_config(&extension, &saved)?;
            engine
                .state
                .extension_settings_replace(&extension_id, &saved)
                .map_err(ApiError::from)?;
            Ok((snapshot.catalog_version(), response))
        })
        .await?;
    Ok(with_catalog_version(&version, response))
}

/// `PATCH /api/v1/extensions/{extension_id}/config` 局部修改保存值并返回生效配置状态。
/// 省略字段保留保存值，`null` 移除该字段的保存值，恢复默认值或兼容配置来源。
/// 空对象不写入。任何字段校验失败时，不保存本次请求中的任何修改。
///
/// # Errors
/// JSON 或字段类型错误时返回 400，扩展未加载时返回 404，未声明字段或值不符合声明时返回 422。
pub async fn patch_extension_config(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let incoming = parse_json::<Map<String, Value>>(&body)?;
    let requested_version = request_catalog_version(&headers)?;
    let (version, status) = app
        .write_extension_config(move |engine| {
            let snapshot = engine.registry.snapshot();
            ensure_catalog_version(requested_version.as_ref(), &snapshot.catalog_version())?;
            let extension = require_extension(&snapshot, &extension_id)?;
            let mut saved = engine
                .state
                .extension_settings(&extension_id)
                .map_err(ApiError::from)?;
            if incoming.is_empty() {
                let status = extension_config_status(&extension, &saved)?;
                return Ok((snapshot.catalog_version(), status));
            }

            for (key, value) in incoming {
                let field = extension
                    .manifest
                    .declaration
                    .config
                    .iter()
                    .find(|field| field.key == key)
                    .ok_or_else(|| {
                        ApiError::unprocessable(
                            ErrorCode::UnknownConfigKey,
                            format!("未声明的配置项:{key}"),
                        )
                    })?;
                if value.is_null() {
                    saved.remove(&key);
                    continue;
                }

                let has_declared_type = match field.value_type {
                    ConfigValueType::String
                    | ConfigValueType::Secret
                    | ConfigValueType::Url
                    | ConfigValueType::Enum => value.is_string(),
                    ConfigValueType::Number => value.is_number(),
                    ConfigValueType::Bool => value.is_boolean(),
                };
                field.matches(&value).map_err(|error| {
                    let message = error.to_string();
                    let error = if has_declared_type {
                        ApiError::unprocessable(ErrorCode::InvalidConfig, &message)
                    } else {
                        ApiError::invalid_field(&message)
                    };
                    error.with_details(field_details(&key, &message))
                })?;
                let raw = match value {
                    Value::String(text) => text,
                    other => other.to_string(),
                };
                saved.insert(key, raw);
            }

            let status = extension_config_status(&extension, &saved)?;
            engine
                .state
                .extension_settings_replace(&extension_id, &saved)
                .map_err(ApiError::from)?;
            Ok((snapshot.catalog_version(), status))
        })
        .await?;
    Ok(with_catalog_version(&version, Json(status)))
}

/// `GET /api/v1/extensions/{extension_id}/grants`：读取用户已经保存的批准。
/// 响应带当前目录版本。
pub async fn get_extension_grants(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let (version, grants) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            require_extension(&snapshot, &extension_id)?;
            let grants = engine
                .state
                .grants_for(&extension_id)
                .map_err(ApiError::from)?;
            Ok((snapshot.catalog_version(), grants))
        })
        .await?;
    Ok(with_catalog_version(&version, Json(grants)))
}

/// `PUT /api/v1/extensions/{extension_id}/grants`：整体替换批准，拒绝超出声明的条目。
/// 接受可选的 `x-guyu-catalog-instance` 与 `x-guyu-catalog-revision`：目录已变化时返回 409。
pub async fn put_extension_grants(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let grants = parse_json::<ExtensionGrants>(&body)?;
    let requested_version = request_catalog_version(&headers)?;
    let (version, grants) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            ensure_catalog_version(requested_version.as_ref(), &snapshot.catalog_version())?;
            let extension = require_extension(&snapshot, &extension_id)?;
            let capabilities = extension.capabilities().map_err(ApiError::from)?;
            validate_grants(&capabilities, &grants).map_err(|error| {
                ApiError::unprocessable(ErrorCode::InvalidGrant, error.to_string())
            })?;
            engine
                .state
                .grants_replace(&extension_id, &grants)
                .map_err(ApiError::from)?;
            Ok((snapshot.catalog_version(), grants))
        })
        .await?;
    Ok(with_catalog_version(&version, Json(grants)))
}

/// `POST /api/v1/extensions/{extension_id}/actions/{action_id}`：执行扩展声明的动作。
/// 每次请求只取一份 `Arc<LoadedExtension>` 快照，避免执行中途目录切换导致动作来自不同版本。
pub async fn run_extension_action(
    State(app): State<AppState>,
    ApiPath((extension_id, action_id)): ApiPath<(String, String)>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let requested_version = request_catalog_version(&headers)?;
    let (version, result) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            ensure_catalog_version(requested_version.as_ref(), &snapshot.catalog_version())?;
            let extension = require_extension(&snapshot, &extension_id)?;
            if !extension
                .manifest
                .declaration
                .actions
                .iter()
                .any(|action| action.id == action_id)
            {
                return Err(ApiError::not_found(
                    ErrorCode::ActionNotFound,
                    format!("扩展 {extension_id} 未声明动作 {action_id}"),
                ));
            }
            let result = extension.call_action(&action_id).map_err(|error| {
                ApiError::unprocessable(ErrorCode::ActionFailed, error.to_string())
            })?;
            Ok((snapshot.catalog_version(), result))
        })
        .await?;
    Ok(with_catalog_version(
        &version,
        Json(ActionResult { result }),
    ))
}

/// `GET /api/v1/profile`：读取当前默认方案。
pub async fn get_profile(State(app): State<AppState>) -> Result<Json<Profile>, ApiError> {
    let profile = app
        .blocking(|engine| {
            engine
                .state
                .default_profile()
                .map_err(ApiError::from)?
                .ok_or_else(|| ApiError::internal("没有默认方案"))
        })
        .await?;
    Ok(Json(profile))
}

/// `PUT /api/v1/profile`：整体替换默认方案。重复提交同一份方案没有额外效果。
pub async fn put_profile(
    State(app): State<AppState>,
    RawBody(body): RawBody,
) -> Result<Json<Profile>, ApiError> {
    let value = parse_json::<serde_json::Value>(&body)?;
    let yaml = serde_yaml::to_string(&value).map_err(|error| {
        ApiError::unprocessable(ErrorCode::InvalidField, format!("方案无法解析:{error}"))
    })?;
    let profile = Profile::parse(&yaml)
        .map_err(|error| ApiError::unprocessable(ErrorCode::InvalidField, error.to_string()))?;
    app.blocking(move |engine| {
        let snapshot = engine.registry.snapshot();
        profile.check(&snapshot.declarations()).map_err(|error| {
            ApiError::unprocessable(ErrorCode::InvalidProfile, error.to_string())
        })?;
        engine
            .state
            .save_profile(&profile, true)
            .map_err(ApiError::from)?;
        Ok(Json(profile))
    })
    .await
}

/// `GET /api/v1/config`：读取当前配置视图。
pub async fn get_config(State(app): State<AppState>) -> Result<Json<ConfigView>, ApiError> {
    let view = app.blocking(move |engine| config_view(engine)).await?;
    Ok(Json(view))
}

/// `PATCH /api/v1/config`：局部更新宿主配置；写空值删除对应条目。**保存即生效**：
/// 落库后立刻热更新生效配置（API Key、补全上限、动画片名等下一次读取即新值），
/// 同时刷新官方扩展的兼容配置来源，不变更能力批准。
///
/// 保存前把新值合并进当前配置做一次整体校验，非法配置（越界的补全上限、
/// 不成对的 webhook 等）直接 422，不会留到运行时炸。
pub async fn patch_config(
    State(app): State<AppState>,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let patch: ConfigPatch = parse_json(&body)?;
    if patch.values.is_empty() {
        return Err(ApiError::missing_field("values 不能为空")
            .with_details(field_details("values", "至少包含一个配置键")));
    }
    if let Some(unknown) = patch
        .values
        .keys()
        .find(|key| !SETTABLE_KEYS.contains(&key.as_str()))
    {
        return Err(ApiError::unprocessable(
            ErrorCode::UnknownConfigKey,
            format!("未知配置键:{unknown}"),
        )
        .with_details(field_details(
            "values",
            &format!("{unknown} 不在可配置清单里"),
        )));
    }

    let prospective = app
        .blocking(move |engine| {
            let current_stored = engine.state.config_all().map_err(ApiError::from)?;
            let mut next_stored = current_stored;
            for (key, value) in &patch.values {
                if value.is_empty() {
                    next_stored.remove(key);
                } else {
                    next_stored.insert(key.clone(), value.clone());
                }
            }

            // 预演合并校验：非法配置直接 422，不留到运行时炸。
            // 读锁只在这个块里存活：RwLock 不可重入，同线程持读锁取写锁会死锁，
            // 所以先让读锁随块结束释放，再落库、取写锁热更新。
            let prospective = {
                let current = engine
                    .config
                    .read()
                    .map_err(|_| ApiError::internal("读取生效配置失败"))?;
                let prospective = current.with_stored(&next_stored).map_err(|error| {
                    ApiError::unprocessable(
                        ErrorCode::InvalidConfig,
                        format!("配置校验失败：{error:#}"),
                    )
                })?;
                if let Err(error) = prospective.webhook_target() {
                    return Err(ApiError::unprocessable(
                        ErrorCode::InvalidConfig,
                        format!("配置校验失败：{error:#}"),
                    ));
                }
                prospective
            };

            // 落库后热更新宿主和官方扩展的生效配置。
            let stored_values = patch.values.into_iter().collect();
            engine
                .state
                .config_set(&stored_values)
                .map_err(ApiError::from)?;
            *engine
                .config
                .write()
                .map_err(|_| ApiError::internal("写入生效配置失败"))? = prospective.clone();
            engine
                .registry
                .update_config(&prospective)
                .map_err(ApiError::from)?;
            Ok(prospective)
        })
        .await?;

    // 全局 webhook 目标热更新（成对性已在上面校验过）。
    match prospective.webhook_target() {
        Ok(Some((url, secret))) => {
            *app.webhook_target.write().await = Some(WebhookTarget {
                url: url.to_string(),
                secret: secret.to_string(),
            });
        }
        Ok(None) => *app.webhook_target.write().await = None,
        Err(error) => {
            return Err(ApiError::internal(format!(
                "webhook 目标重建失败：{error:#}"
            )));
        }
    }

    get_config(State(app))
        .await
        .map(IntoResponse::into_response)
}

// ---------- 连通性测试 ----------

/// 每个服务测试时必填的键；缺了直接 422，不发起请求。
fn required_keys(service: ConfigService) -> &'static [&'static str] {
    match service {
        ConfigService::Pansou => &["PANSOU_BASE_URL", "PANSOU_USER", "PANSOU_PASSWORD"],
        ConfigService::Openlist => &["OPENLIST_URL"],
        ConfigService::Tmdb => &["TMDB_API_KEY"],
        ConfigService::Jellyfin => &["JELLYFIN_URL", "JELLYFIN_API_KEY"],
        ConfigService::Quark => &["QUARK_COOKIE"],
    }
}

fn value_of<'a>(config: &'a HashMap<String, String>, key: &str) -> &'a str {
    config.get(key).map(String::as_str).unwrap_or_default()
}

fn ok(message: impl Into<String>) -> ConfigTestResponse {
    ConfigTestResponse {
        ok: true,
        message: message.into(),
        suggestions: BTreeMap::new(),
    }
}

fn failed(message: impl Into<String>) -> ConfigTestResponse {
    ConfigTestResponse {
        ok: false,
        message: message.into(),
        suggestions: BTreeMap::new(),
    }
}

fn network_error(error: &reqwest::Error) -> String {
    if error.is_timeout() {
        "请求超时".to_string()
    } else {
        "无法连接".to_string()
    }
}

/// `POST /api/v1/config/test`：用表单当前值（合并到生效配置之上）做一次连通性测试。
///
/// 测试请求由宿主代发：浏览器直接调外部服务会被 CORS 拦住。结果永远以 200 返回，
/// 连不上、凭据错误等都在 `ok` / `message` 里表达；`service` 不是声明过的服务时
/// 请求体解析失败，返回 400 `invalid_field`。
pub async fn test_config(
    State(app): State<AppState>,
    RawBody(body): RawBody,
) -> Result<Json<ConfigTestResponse>, ApiError> {
    let request: ConfigTestRequest = parse_json(&body)?;
    let required = required_keys(request.service);

    // 生效配置 = 当前 envs（已合并 SQLite 保存值与 .env）+ 请求提供的值。
    let mut effective = app
        .engine
        .config
        .read()
        .map_err(|_| ApiError::internal("读取生效配置失败"))?
        .envs
        .clone();
    for (key, value) in &request.values {
        if SETTABLE_KEYS.contains(&key.as_str()) {
            effective.insert(key.clone(), value.clone());
        }
    }

    let missing: Vec<&str> = required
        .iter()
        .copied()
        .filter(|key| value_of(&effective, key).is_empty())
        .collect();
    if !missing.is_empty() {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidField,
            format!("缺少必填配置:{}", missing.join("、")),
        )
        .with_details(field_details(
            "values",
            &format!("{} 未填写", missing.join("、")),
        )));
    }

    let client = reqwest::Client::builder()
        .timeout(TEST_TIMEOUT)
        .build()
        .unwrap_or_default();
    let started = std::time::Instant::now();
    let mut result = match request.service {
        ConfigService::Pansou => test_pansou(&client, &effective).await,
        ConfigService::Openlist => test_openlist(&client, &effective).await,
        ConfigService::Tmdb => test_tmdb(&client, &effective).await,
        ConfigService::Jellyfin => test_jellyfin(&client, &effective).await,
        ConfigService::Quark => test_quark(&client, &effective).await,
    };
    result.message = format!("{}（{}ms）", result.message, started.elapsed().as_millis());
    Ok(Json(result))
}

/// PanSou：试一次登录（与 search-pansou 扩展同一接口），响应带 `token` 才算通过。
async fn test_pansou(
    client: &reqwest::Client,
    config: &HashMap<String, String>,
) -> ConfigTestResponse {
    let base = value_of(config, "PANSOU_BASE_URL").trim_end_matches('/');
    let body = serde_json::json!({
        "username": value_of(config, "PANSOU_USER"),
        "password": value_of(config, "PANSOU_PASSWORD"),
    });
    let response = match client
        .post(format!("{base}/api/auth/login"))
        .json(&body)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return failed(format!("PanSou 登录：{}", network_error(&error))),
    };
    if !response.status().is_success() {
        return failed(format!(
            "PanSou 登录失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    match response.json::<serde_json::Value>().await {
        Ok(json) if json.get("token").is_some() => ok("PanSou 登录成功"),
        Ok(_) => failed("登录响应缺少 token，地址可能不是 PanSou"),
        Err(_) => failed("登录响应不是 JSON，地址可能不是 PanSou"),
    }
}

/// OpenList：列根目录一次（与 downloader-openlist 扩展同一接口）。令牌可留空（未开认证的实例）。
async fn test_openlist(
    client: &reqwest::Client,
    config: &HashMap<String, String>,
) -> ConfigTestResponse {
    let base = value_of(config, "OPENLIST_URL").trim_end_matches('/');
    let body = serde_json::json!({ "path": "/", "page": 1, "per_page": 1, "refresh": false });
    let mut request = client.post(format!("{base}/api/fs/list")).json(&body);
    let token = value_of(config, "OPENLIST_TOKEN");
    if !token.is_empty() {
        request = request.header("Authorization", token);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => return failed(format!("OpenList 列目录：{}", network_error(&error))),
    };
    let status = response.status();
    if status.is_success() {
        return ok("OpenList 连接成功");
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return failed("OpenList 拒绝访问，请核对 OPENLIST_TOKEN");
    }
    failed(format!("OpenList 列目录失败（HTTP {}）", status.as_u16()))
}

/// TMDb：查一次配置接口；v3 Key 放查询参数，v4 读取令牌（eyJ 开头）放 Bearer 头。
async fn test_tmdb(
    client: &reqwest::Client,
    config: &HashMap<String, String>,
) -> ConfigTestResponse {
    let base = value_of(config, "TMDB_BASE_URL");
    let base = if base.is_empty() {
        DEFAULT_TMDB_BASE_URL
    } else {
        base
    }
    .trim_end_matches('/');
    let key = value_of(config, "TMDB_API_KEY");

    let mut request = client.get(format!("{base}/3/configuration"));
    if key.starts_with("eyJ") {
        request = request.bearer_auth(key);
    } else {
        request = request.query(&[("api_key", key)]);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(error) => return failed(format!("TMDb 查询：{}", network_error(&error))),
    };
    let status = response.status();
    if status.is_success() {
        return ok("TMDb 连接成功");
    }
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return failed("TMDb 拒绝了凭据，请核对 TMDB_API_KEY");
    }
    failed(format!("TMDb 查询失败（HTTP {}）", status.as_u16()))
}

/// Jellyfin：`/System/Info` 验证连通，`/Library/VirtualFolders` 取媒体目录的公共前缀
/// 作为 `JELLYFIN_MEDIA_ROOT` 的回填建议。
///
/// Jellyfin 12 起不再接受 `X-Emby-Token` 头，认证统一用 `Authorization: MediaBrowser Token="…"`。
async fn test_jellyfin(
    client: &reqwest::Client,
    config: &HashMap<String, String>,
) -> ConfigTestResponse {
    let base = value_of(config, "JELLYFIN_URL").trim_end_matches('/');
    let key = value_of(config, "JELLYFIN_API_KEY");
    let auth = format!(r#"MediaBrowser Token="{key}""#);

    let info = match client
        .get(format!("{base}/System/Info"))
        .header("Authorization", &auth)
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return failed(format!("Jellyfin 查询：{}", network_error(&error))),
    };
    if info.status() == reqwest::StatusCode::UNAUTHORIZED {
        return failed("Jellyfin 拒绝了凭据，请核对 JELLYFIN_API_KEY");
    }
    if !info.status().is_success() {
        return failed(format!(
            "Jellyfin 查询失败（HTTP {}）",
            info.status().as_u16()
        ));
    }
    let version = info
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|json| {
            json.get("Version")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        });

    let mut result = ok(match version {
        Some(version) => format!("Jellyfin 连接成功（{version}）"),
        None => "Jellyfin 连接成功".to_string(),
    });

    // 媒体根回填：各媒体库目录的公共前缀，例如 /media/tv 与 /media/movies → /media。
    let folders = match client
        .get(format!("{base}/Library/VirtualFolders"))
        .header("Authorization", &auth)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => response,
        _ => return result,
    };
    let locations: Vec<String> = match folders.json::<serde_json::Value>().await {
        Ok(json) => json
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|folder| folder.get("Locations"))
            .filter_map(serde_json::Value::as_array)
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_string)
            .collect(),
        Err(_) => return result,
    };
    if let Some(root) = common_media_root(&locations) {
        result
            .suggestions
            .insert("JELLYFIN_MEDIA_ROOT".to_string(), root);
    }
    result
}

/// 夸克：查一次账户信息，Cookie 无效时接口返回非 200 的 status。
async fn test_quark(
    client: &reqwest::Client,
    config: &HashMap<String, String>,
) -> ConfigTestResponse {
    let response = match client
        .get("https://pan.quark.cn/account/info")
        .header("Cookie", value_of(config, "QUARK_COOKIE"))
        .header("Referer", "https://pan.quark.cn/")
        .send()
        .await
    {
        Ok(response) => response,
        Err(error) => return failed(format!("夸克查询：{}", network_error(&error))),
    };
    if !response.status().is_success() {
        return failed(format!(
            "夸克查询失败（HTTP {}），Cookie 可能已过期",
            response.status().as_u16()
        ));
    }
    match response.json::<serde_json::Value>().await {
        Ok(json) if json.get("status").and_then(serde_json::Value::as_i64) == Some(200) => {
            ok("夸克连接成功，Cookie 有效")
        }
        Ok(_) => failed("夸克返回了异常状态，Cookie 可能已过期"),
        Err(_) => failed("夸克响应不是 JSON，Cookie 可能已过期"),
    }
}

/// 求媒体根：各媒体库目录的**公共父目录**。宿主的相对路径带 `tv/`、`movies/` 等库名前缀
/// （notifier 校验时拼成 `{根}/{相对路径}`），所以根必须是库目录的上一级：
/// `/media/tv` 与 `/media/movies` → `/media`；只有一个库 `/media/tv` 时同样 → `/media`。
/// 公共根是 `/`（或无法确定）时返回 `None`，交给 notifier 的「以相对路径结尾」兜底比对。
fn common_media_root(locations: &[String]) -> Option<String> {
    let first = locations.first()?.trim_end_matches('/');
    let mut root = first.to_string();
    for location in locations.iter().skip(1) {
        let location = location.trim_end_matches('/');
        while !location.starts_with(&root) {
            let cut = root.rfind('/')?;
            if cut == 0 {
                return None;
            }
            root.truncate(cut);
        }
    }
    // 公共前缀若正好是某个库目录本身（只有一个库，或某个库嵌套在另一个库下），
    // 说明前缀还带着库名，根要再上一级：/media/tv → /media。
    if locations
        .iter()
        .any(|location| location.trim_end_matches('/') == root)
    {
        let cut = root.rfind('/')?;
        root.truncate(cut);
    }
    if root.is_empty() {
        return None;
    }
    Some(root)
}

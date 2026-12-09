//! 配置接口与设置页：`GET/PATCH /api/v1/config` + `/settings` 浏览器界面。
//!
//! 配置目录（哪些键可编辑、如何分组与展示）只在这一处维护，键必须在
//! [`SETTABLE_KEYS`] 白名单里；保存进 SQLite 的 config 表，server 启动时由
//! [`crate::Config::apply_stored`] 合并，保存后热更新生效。
//!
//! 浏览器不能带 `Authorization` 头，所以设置页用「输 API Key 登录 → 会话 Cookie」
//! 的方式认证：Cookie 的值就是 API Key（百分号编码往返），配置接口同时接受
//! Bearer 与 Cookie 两种凭据。

use std::collections::{BTreeMap, HashMap};

use askama::Template;
use axum::{
    Form, Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Redirect, Response},
};
use guyu_core::{ConfigValueType, ExtensionDeclaration, Grant, Profile};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    config::{DEFAULT_API_KEY, DEFAULT_COMPLETE_LIMIT, SETTABLE_KEYS},
    extension::{LoadedExtension, validate_grants},
    http::{
        ApiPath, AppState, RawBody, SESSION_COOKIE,
        error::{ApiError, field_details},
        parse_json, session_key,
    },
    webhook::WebhookTarget,
};

// ---------- 配置目录 ----------

/// 设置页字段目录：`key` 必须在 [`SETTABLE_KEYS`] 白名单里，`secret` 决定密码框。
struct FieldSpec {
    key: &'static str,
    label: &'static str,
    description: &'static str,
    group: &'static str,
    secret: bool,
}

/// 字段目录，分组顺序与字段顺序共同决定页面布局。
const FIELDS: &[FieldSpec] = &[
    FieldSpec {
        key: "GUYU_API_KEY",
        label: "API Key",
        description: "访问全部接口与设置页的密钥；修改立即生效，保存后要用新 Key 重新登录",
        group: "访问",
        secret: true,
    },
    FieldSpec {
        key: "PANSOU_BASE_URL",
        label: "PanSou 地址",
        description: "搜索与校验扩展使用",
        group: "搜索",
        secret: false,
    },
    FieldSpec {
        key: "PANSOU_USER",
        label: "PanSou 用户名",
        description: "登录 PanSou 换 JWT 用",
        group: "搜索",
        secret: false,
    },
    FieldSpec {
        key: "PANSOU_PASSWORD",
        label: "PanSou 密码",
        description: "登录 PanSou 换 JWT 用",
        group: "搜索",
        secret: true,
    },
    FieldSpec {
        key: "QUARK_COOKIE",
        label: "夸克 Cookie",
        description: "浏览器登录夸克网页版，F12 网络面板里取",
        group: "转存",
        secret: true,
    },
    FieldSpec {
        key: "QUARK_STAGE_FID",
        label: "夸克中转目录",
        description: "留空 = 自动在网盘根下创建 guyu-staging",
        group: "转存",
        secret: false,
    },
    FieldSpec {
        key: "OPENLIST_URL",
        label: "OpenList 地址",
        description: "下载扩展使用，形如 http://192.0.2.10:5244",
        group: "下载",
        secret: false,
    },
    FieldSpec {
        key: "OPENLIST_TOKEN",
        label: "OpenList 令牌",
        description: "OpenList「设置 → 其它」里的 API 令牌；未开启认证时留空",
        group: "下载",
        secret: true,
    },
    FieldSpec {
        key: "OPENLIST_ROOT",
        label: "OpenList 根目录",
        description: "OpenList 里夸克网盘挂载点的路径（左侧挂载名，如 /quark-tv）：转存文件在夸克网盘根下的 guyu-staging 里，宿主用它拼下载路径",
        group: "下载",
        secret: false,
    },
    FieldSpec {
        key: "TMDB_API_KEY",
        label: "TMDb Key",
        description: "补全缺集必需：TMDb 账号设置 → API 里申请",
        group: "元数据",
        secret: true,
    },
    FieldSpec {
        key: "TMDB_BASE_URL",
        label: "TMDb 地址",
        description: "可选镜像或代理地址",
        group: "元数据",
        secret: false,
    },
    FieldSpec {
        key: "TMDB_LANGUAGE",
        label: "TMDb 语言",
        description: "元数据语言，如 zh-CN",
        group: "元数据",
        secret: false,
    },
    FieldSpec {
        key: "GUYU_COMPLETE_LIMIT",
        label: "补全上限",
        description: "一次补全任务最多补几集（1 到 100）",
        group: "补全",
        secret: false,
    },
    FieldSpec {
        key: "PUBLISH_OPENLIST_ROOT",
        label: "发布目录",
        description: "宿主与媒体库不在同一台机器时填，如 /nas-media",
        group: "发布",
        secret: false,
    },
    FieldSpec {
        key: "JELLYFIN_URL",
        label: "Jellyfin 地址",
        description: "通知扩展扫描与验证用",
        group: "通知",
        secret: false,
    },
    FieldSpec {
        key: "JELLYFIN_API_KEY",
        label: "Jellyfin Key",
        description: "Jellyfin 控制台「API 密钥」新建",
        group: "通知",
        secret: true,
    },
    FieldSpec {
        key: "JELLYFIN_MEDIA_ROOT",
        label: "Jellyfin 媒体根",
        description: "与 MEDIA_ROOT 一致时留空",
        group: "通知",
        secret: false,
    },
    FieldSpec {
        key: "AI_BASE_URL",
        label: "AI 地址",
        description: "decider-ai 用的 OpenAI 兼容接口",
        group: "决策",
        secret: false,
    },
    FieldSpec {
        key: "AI_API_KEY",
        label: "AI Key",
        description: "decider-ai 的密钥",
        group: "决策",
        secret: true,
    },
    FieldSpec {
        key: "AI_MODEL",
        label: "AI 模型",
        description: "decider-ai 使用的模型名",
        group: "决策",
        secret: false,
    },
    FieldSpec {
        key: "GUYU_WEBHOOK_URL",
        label: "Webhook 地址",
        description: "事件推送目标；与 Webhook 密钥必须成对配置",
        group: "其它",
        secret: false,
    },
    FieldSpec {
        key: "GUYU_WEBHOOK_SECRET",
        label: "Webhook 密钥",
        description: "HMAC-SHA256 签名密钥",
        group: "其它",
        secret: true,
    },
    FieldSpec {
        key: "ANIME_TITLES",
        label: "动画片名",
        description: "逗号分隔片名，建任务时自动归为 anime",
        group: "其它",
        secret: false,
    },
];

// ---------- 配置接口 ----------

/// 连通性测试的超时：外部服务在内网或公网，10 秒足够给出明确结论。
const TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// TMDb 的默认镜像地址（设置页预填用，扩展侧同样有这个默认值）。
const DEFAULT_TMDB_BASE_URL: &str = "https://api.themoviedb.org";
/// TMDb 的默认元数据语言。
const DEFAULT_TMDB_LANGUAGE: &str = "zh-CN";

/// `GET /api/v1/config` 的响应：设置页保存的值、被真实环境变量覆盖的键、内置默认值。
#[derive(Debug, Serialize)]
pub struct ConfigView {
    stored: HashMap<String, String>,
    env_overrides: HashMap<String, String>,
    defaults: HashMap<String, String>,
}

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

    let defaults = HashMap::from([
        ("GUYU_API_KEY".to_string(), DEFAULT_API_KEY.to_string()),
        (
            "GUYU_COMPLETE_LIMIT".to_string(),
            DEFAULT_COMPLETE_LIMIT.to_string(),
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

fn require_extension<'a>(
    registry: &'a crate::extension::ExtensionRegistry,
    extension_id: &str,
) -> Result<&'a LoadedExtension, ApiError> {
    registry.get(extension_id).ok_or_else(|| {
        ApiError::not_found("extension_not_found", format!("扩展 {extension_id} 未加载"))
    })
}

/// `GET /api/v1/extensions/{extension_id}`：读取扩展声明及当前可批准的范围。
pub async fn get_extension(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Json<ExtensionDeclaration>, ApiError> {
    app.blocking(move |engine| {
        let extension = require_extension(&engine.registry, &extension_id)?;
        let mut declaration = extension.manifest.declaration.clone();
        declaration.capabilities = extension.capabilities().map_err(ApiError::from)?;
        Ok(Json(declaration))
    })
    .await
}

fn visible_extension_config(
    extension: &LoadedExtension,
    saved: &HashMap<String, String>,
) -> Result<Json<Map<String, Value>>, ApiError> {
    let mut values = extension.configured_values(saved).map_err(ApiError::from)?;
    for field in &extension.manifest.declaration.config {
        if field.value_type == ConfigValueType::Secret {
            values.remove(&field.key);
        }
    }
    Ok(Json(values))
}

/// `GET /api/v1/extensions/{extension_id}/config`：读取生效配置，不返回秘密值。
pub async fn get_extension_config(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Json<Map<String, Value>>, ApiError> {
    app.blocking(move |engine| {
        let extension = require_extension(&engine.registry, &extension_id)?;
        let saved = engine
            .state
            .extension_settings(&extension_id)
            .map_err(ApiError::from)?;
        visible_extension_config(extension, &saved)
    })
    .await
}

/// `PUT /api/v1/extensions/{extension_id}/config`：整体替换已保存配置。
/// 未提供的字段和空值回到默认或兼容配置来源，响应不会返回秘密值。
pub async fn put_extension_config(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    RawBody(body): RawBody,
) -> Result<Json<Map<String, Value>>, ApiError> {
    let incoming = parse_json::<Map<String, Value>>(&body)?;
    app.blocking(move |engine| {
        let extension = require_extension(&engine.registry, &extension_id)?;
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
            field
                .matches(&value)
                .map_err(|error| ApiError::unprocessable("invalid_config", error.to_string()))?;
            let raw = value
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| value.to_string());
            saved.insert(key, raw);
        }
        let response = visible_extension_config(extension, &saved)?;
        engine
            .state
            .extension_settings_replace(&extension_id, &saved)
            .map_err(ApiError::from)?;
        Ok(response)
    })
    .await
}

/// `GET /api/v1/extensions/{extension_id}/grants`：读取用户已经保存的批准。
pub async fn get_extension_grants(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
) -> Result<Json<BTreeMap<String, Grant>>, ApiError> {
    app.blocking(move |engine| {
        require_extension(&engine.registry, &extension_id)?;
        engine
            .state
            .grants_for(&extension_id)
            .map(Json)
            .map_err(ApiError::from)
    })
    .await
}

/// `PUT /api/v1/extensions/{extension_id}/grants`：整体替换批准，拒绝超出声明的条目。
pub async fn put_extension_grants(
    State(app): State<AppState>,
    ApiPath(extension_id): ApiPath<String>,
    RawBody(body): RawBody,
) -> Result<Json<BTreeMap<String, Grant>>, ApiError> {
    let grants = parse_json::<BTreeMap<String, Grant>>(&body)?;
    app.blocking(move |engine| {
        let extension = require_extension(&engine.registry, &extension_id)?;
        let capabilities = extension.capabilities().map_err(ApiError::from)?;
        validate_grants(&capabilities, &grants)
            .map_err(|error| ApiError::unprocessable("invalid_grant", error.to_string()))?;
        engine
            .state
            .grants_replace(&extension_id, &grants)
            .map_err(ApiError::from)?;
        Ok(Json(grants))
    })
    .await
}

/// `POST /api/v1/extensions/{extension_id}/actions/{action_id}`：执行扩展声明的动作。
pub async fn run_extension_action(
    State(app): State<AppState>,
    ApiPath((extension_id, action_id)): ApiPath<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    app.blocking(move |engine| {
        let extension = require_extension(&engine.registry, &extension_id)?;
        if !extension
            .manifest
            .declaration
            .actions
            .iter()
            .any(|action| action.id == action_id)
        {
            return Err(ApiError::not_found(
                "action_not_found",
                format!("扩展 {extension_id} 未声明动作 {action_id}"),
            ));
        }
        let result = extension
            .call_action(&action_id)
            .map_err(|error| ApiError::unprocessable("action_failed", error.to_string()))?;
        Ok(Json(serde_json::json!({ "result": result })))
    })
    .await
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
        ApiError::unprocessable("invalid_field", format!("方案无法解析:{error}"))
    })?;
    let profile = Profile::parse(&yaml)
        .map_err(|error| ApiError::unprocessable("invalid_field", error.to_string()))?;
    app.blocking(move |engine| {
        profile
            .check(&engine.registry.declarations())
            .map_err(|error| ApiError::unprocessable("invalid_profile", error.to_string()))?;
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

#[derive(Deserialize)]
struct ConfigPatch {
    values: HashMap<String, String>,
}

/// `PATCH /api/v1/config`：局部更新设置页配置；写空值删除对应条目。**保存即生效**：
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
        return Err(
            ApiError::unprocessable("unknown_config_key", format!("未知配置键:{unknown}"))
                .with_details(field_details(
                    "values",
                    &format!("{unknown} 不在可配置清单里"),
                )),
        );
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
                    ApiError::unprocessable("invalid_config", format!("配置校验失败：{error:#}"))
                })?;
                if let Err(error) = prospective.webhook_target() {
                    return Err(ApiError::unprocessable(
                        "invalid_config",
                        format!("配置校验失败：{error:#}"),
                    ));
                }
                prospective
            };

            // 落库后热更新宿主和官方扩展的生效配置。
            engine
                .state
                .config_set(&patch.values)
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

// ---------- 设置页 ----------

/// `GET /settings` 的登录页。
#[derive(Template)]
#[template(path = "login.html")]
struct LoginPage {
    error: Option<String>,
}

/// `GET /settings` 的配置表单页。
#[derive(Template)]
#[template(path = "settings.html")]
struct SettingsPage {
    groups: Vec<FieldGroup>,
}

struct FieldGroup {
    title: String,
    /// 该组对应的连通性测试服务；没有可测服务的组为 `None`。
    service: Option<&'static str>,
    fields: Vec<FieldView>,
}

struct FieldView {
    key: &'static str,
    label: &'static str,
    secret: bool,
    /// 输入框里的值：环境变量覆盖值 > 已保存值 > 内置默认值。
    value: String,
    /// 被真实环境变量覆盖时禁用输入框。
    disabled: bool,
    /// 输入框下方的说明。
    note: String,
    /// 占位符：内置默认值（只有部分键有）。
    placeholder: String,
}

/// 分组 → 连通性测试服务；`POST /api/v1/config/test` 支持的服务与页面按钮保持一致。
const GROUP_SERVICES: &[(&str, &str)] = &[
    ("搜索", "pansou"),
    ("转存", "quark"),
    ("下载", "openlist"),
    ("元数据", "tmdb"),
    ("通知", "jellyfin"),
];

fn service_for(group: &str) -> Option<&'static str> {
    GROUP_SERVICES
        .iter()
        .find(|(title, _)| *title == group)
        .map(|(_, service)| *service)
}

/// 把配置视图组装成按组渲染的表单模型。
fn build_settings_page(view: &ConfigView) -> SettingsPage {
    let mut groups: Vec<FieldGroup> = Vec::new();
    for spec in FIELDS {
        let overridden = view.env_overrides.get(spec.key).cloned();
        let field = FieldView {
            key: spec.key,
            label: spec.label,
            secret: spec.secret,
            value: overridden
                .clone()
                .or_else(|| view.stored.get(spec.key).cloned())
                .or_else(|| view.defaults.get(spec.key).cloned())
                .unwrap_or_default(),
            disabled: overridden.is_some(),
            note: match overridden {
                Some(_) => "被环境变量覆盖（环境变量优先），编辑无效".to_string(),
                None => spec.description.to_string(),
            },
            placeholder: view.defaults.get(spec.key).cloned().unwrap_or_default(),
        };
        match groups.iter_mut().find(|group| group.title == spec.group) {
            Some(group) => group.fields.push(field),
            None => groups.push(FieldGroup {
                title: spec.group.to_string(),
                service: service_for(spec.group),
                fields: vec![field],
            }),
        }
    }
    SettingsPage { groups }
}

/// `GET /settings`：有会话就渲染配置表单，否则渲染登录页。
pub async fn settings_page(
    State(app): State<AppState>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    if !session_key(&headers).is_some_and(|key| app.key_matches(&key)) {
        let html = LoginPage { error: None }
            .render()
            .map_err(ApiError::internal)?;
        return Ok(Html(html).into_response());
    }

    let view = app.blocking(move |engine| config_view(engine)).await?;
    let html = build_settings_page(&view)
        .render()
        .map_err(ApiError::internal)?;
    Ok(Html(html).into_response())
}

/// `POST /settings/login`：校验 API Key，通过后种会话 Cookie 并跳转设置页。
pub async fn login(
    State(app): State<AppState>,
    Form(form): Form<HashMap<String, String>>,
) -> Result<Response, ApiError> {
    let presented = form.get("api_key").cloned().unwrap_or_default();
    if !app.key_matches(&presented) {
        let html = LoginPage {
            error: Some("API Key 不正确".to_string()),
        }
        .render()
        .map_err(ApiError::internal)?;
        return Ok((StatusCode::UNAUTHORIZED, Html(html)).into_response());
    }

    let encoded: String = url::form_urlencoded::byte_serialize(presented.as_bytes()).collect();
    let value =
        format!("{SESSION_COOKIE}={encoded}; HttpOnly; SameSite=Lax; Path=/; Max-Age=604800");
    let mut response = Redirect::to("/settings").into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        HeaderValue::from_str(&value).map_err(ApiError::internal)?,
    );
    Ok(response)
}

/// `POST /settings/logout`：清除会话 Cookie。
pub async fn logout() -> Response {
    let mut response = Redirect::to("/settings").into_response();
    let value = format!("{SESSION_COOKIE}=; HttpOnly; SameSite=Lax; Path=/; Max-Age=0");
    match HeaderValue::from_str(&value) {
        Ok(value) => {
            response.headers_mut().insert(header::SET_COOKIE, value);
        }
        Err(error) => tracing::debug!("构造注销 Cookie 失败：{error}"),
    }
    response
}

// ---------- 连通性测试 ----------

/// 连通性测试请求：`service` 是服务名，`values` 是表单上当前填写的值（不落库）。
#[derive(Deserialize)]
struct TestRequest {
    service: String,
    #[serde(default)]
    values: HashMap<String, String>,
}

/// 连通性测试结果：`suggestions` 是可选的回填建议（例如 Jellyfin 的媒体根）。
#[derive(Debug, Serialize)]
pub struct TestResponse {
    ok: bool,
    message: String,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    suggestions: HashMap<String, String>,
}

/// 每个服务测试时必填的键；缺了直接 422，不发起请求。
fn required_keys(service: &str) -> Option<&'static [&'static str]> {
    match service {
        "pansou" => Some(&["PANSOU_BASE_URL", "PANSOU_USER", "PANSOU_PASSWORD"]),
        "openlist" => Some(&["OPENLIST_URL"]),
        "tmdb" => Some(&["TMDB_API_KEY"]),
        "jellyfin" => Some(&["JELLYFIN_URL", "JELLYFIN_API_KEY"]),
        "quark" => Some(&["QUARK_COOKIE"]),
        _ => None,
    }
}

fn value_of<'a>(config: &'a HashMap<String, String>, key: &str) -> &'a str {
    config.get(key).map(String::as_str).unwrap_or_default()
}

fn ok(message: impl Into<String>) -> TestResponse {
    TestResponse {
        ok: true,
        message: message.into(),
        suggestions: HashMap::new(),
    }
}

fn failed(message: impl Into<String>) -> TestResponse {
    TestResponse {
        ok: false,
        message: message.into(),
        suggestions: HashMap::new(),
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
/// 连不上、凭据错误等都在 `ok` / `message` 里表达，未知服务才用 422。
pub async fn test_config(
    State(app): State<AppState>,
    RawBody(body): RawBody,
) -> Result<Json<TestResponse>, ApiError> {
    let request: TestRequest = parse_json(&body)?;
    let required = required_keys(&request.service).ok_or_else(|| {
        ApiError::unprocessable(
            "unknown_service",
            format!(
                "未知服务:{}（可选 pansou / openlist / tmdb / jellyfin / quark）",
                request.service
            ),
        )
    })?;

    // 生效配置 = 当前 envs（已合并设置页与 .env）+ 表单当前值。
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
            "invalid_field",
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
    let mut result = match request.service.as_str() {
        "pansou" => test_pansou(&client, &effective).await,
        "openlist" => test_openlist(&client, &effective).await,
        "tmdb" => test_tmdb(&client, &effective).await,
        "jellyfin" => test_jellyfin(&client, &effective).await,
        "quark" => test_quark(&client, &effective).await,
        _ => failed("未知服务"),
    };
    result.message = format!("{}（{}ms）", result.message, started.elapsed().as_millis());
    Ok(Json(result))
}

/// PanSou：试一次登录（与 search-pansou 扩展同一接口），响应带 `token` 才算通过。
async fn test_pansou(client: &reqwest::Client, config: &HashMap<String, String>) -> TestResponse {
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
async fn test_openlist(client: &reqwest::Client, config: &HashMap<String, String>) -> TestResponse {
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
async fn test_tmdb(client: &reqwest::Client, config: &HashMap<String, String>) -> TestResponse {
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
async fn test_jellyfin(client: &reqwest::Client, config: &HashMap<String, String>) -> TestResponse {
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
async fn test_quark(client: &reqwest::Client, config: &HashMap<String, String>) -> TestResponse {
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

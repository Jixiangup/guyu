//! HTTP 边界：路由组装、鉴权、限流与共享 extractor。
//!
//! 接口形状以 `website/src/openapi/openapi.yaml` 为准，约定见 `.agents/rules/http-api-conventions.md`。
//! 宿主不关心谁在调用：Telegram bot、社区前端、脚本都是同样的外部客户端。
//!
//! # Examples
//!
//! 用 `tower::ServiceExt::oneshot` 不监听端口即可调用路由，见 `crates/guyu/tests/`。

mod catalog;
pub mod error;
pub mod media;
pub mod settings;
mod store;
pub mod stream;
pub mod tasks;
pub mod webhooks;

use std::{
    collections::HashMap,
    convert::Infallible,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Bytes,
    extract::{DefaultBodyLimit, FromRequest, FromRequestParts, Request, State},
    http::{HeaderMap, HeaderValue, header, request::Parts},
    middleware::{self, Next},
    response::Response,
    routing::{get, post},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tracing::Instrument;

use crate::{engine::Engine, events::EventBus, webhook::WebhookTarget};

use self::error::ApiError;

/// 请求体上限。
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// 响应头里回写追踪 ID，错误体里也会带同一份。
pub const TRACE_ID_HEADER: &str = "x-request-id";

tokio::task_local! {
    /// 当前请求的追踪 ID。错误对象在请求作用域里构造，因此能取到它；
    /// 日志和错误体用同一个值，用户报问题时可以直接对照。
    static TRACE_ID: String;
}

/// 当前请求的追踪 ID；不在请求作用域里（例如单元测试直接构造错误）时返回 `None`。
pub(crate) fn current_trace_id() -> Option<String> {
    TRACE_ID.try_with(|trace_id| trace_id.clone()).ok()
}

/// 默认限流：每个令牌每 60 秒 600 次，批量接口里每个元素单独计一次。
pub const DEFAULT_RATE_LIMIT: u32 = 600;
pub const DEFAULT_RATE_WINDOW: Duration = Duration::from_secs(60);

/// 固定窗口限流器。当前只有一个令牌，所以「按身份」等价于全局一个桶。
pub struct RateLimiter {
    limit: u32,
    window: Duration,
    bucket: Mutex<(Instant, u32)>,
}

impl RateLimiter {
    pub fn new(limit: u32, window: Duration) -> Self {
        Self {
            limit,
            window,
            bucket: Mutex::new((Instant::now(), 0)),
        }
    }

    /// 取一个名额。超限时返回建议等待的秒数（至少 1）。
    pub fn try_acquire(&self) -> Result<(), u64> {
        let mut bucket = self.bucket.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        if now.duration_since(bucket.0) >= self.window {
            *bucket = (now, 0);
        }
        if bucket.1 >= self.limit {
            let remaining = self.window.saturating_sub(now.duration_since(bucket.0));
            return Err(remaining.as_secs().max(1));
        }
        bucket.1 += 1;
        Ok(())
    }
}

/// 路由共享状态。
#[derive(Clone)]
pub struct AppState {
    pub engine: Arc<Engine>,
    pub bus: Arc<EventBus>,
    /// 全局 webhook 目标，配置接口修改 `GUYU_WEBHOOK_URL`/`SECRET` 后热更新。
    pub webhook_target: Arc<tokio::sync::RwLock<Option<WebhookTarget>>>,
    pub limiter: Arc<RateLimiter>,
    /// 带 Idempotency-Key 的请求串行执行，避免同键并发请求都判定「没见过」而重复创建。
    idempotency_gate: Arc<tokio::sync::Mutex<()>>,
    extension_config_write_gate: Arc<tokio::sync::Mutex<()>>,
}

impl AppState {
    pub fn new(
        engine: Arc<Engine>,
        bus: Arc<EventBus>,
        webhook_target: Arc<tokio::sync::RwLock<Option<WebhookTarget>>>,
    ) -> Self {
        Self {
            engine,
            bus,
            webhook_target,
            limiter: Arc::new(RateLimiter::new(DEFAULT_RATE_LIMIT, DEFAULT_RATE_WINDOW)),
            idempotency_gate: Arc::new(tokio::sync::Mutex::new(())),
            extension_config_write_gate: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    /// 替换限流参数，测试里用来快速触达 429。
    pub fn with_rate_limit(mut self, limit: u32, window: Duration) -> Self {
        self.limiter = Arc::new(RateLimiter::new(limit, window));
        self
    }

    /// 在阻塞线程里访问引擎。状态库与扩展调用都是同步阻塞的，不能占着异步运行时的工作线程。
    pub async fn blocking<T, F>(&self, work: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&Engine) -> Result<T, ApiError> + Send + 'static,
    {
        let engine = self.engine.clone();
        let trace_id = current_trace_id();
        tokio::task::spawn_blocking(move || match trace_id {
            Some(trace_id) => TRACE_ID.sync_scope(trace_id, || work(&engine)),
            None => work(&engine),
        })
        .await
        .map_err(|error| ApiError::internal(format!("阻塞任务线程异常退出:{error}")))?
    }

    async fn write_extension_config<T, F>(&self, work: F) -> Result<T, ApiError>
    where
        T: Send + 'static,
        F: FnOnce(&Engine) -> Result<T, ApiError> + Send + 'static,
    {
        let guard = self.extension_config_write_gate.clone().lock_owned().await;
        // 请求取消时，仍由实际执行写入的线程持锁，避免覆盖并发更新。
        self.blocking(move |engine| {
            let _guard = guard;
            work(engine)
        })
        .await
    }

    /// 比对 API Key：从生效配置取当前值（通过配置接口修改后立即生效），
    /// 比较摘要而不是原文，且不提前返回，避免通过耗时差异逐字节猜密钥。
    pub fn key_matches(&self, presented: &str) -> bool {
        let Ok(config) = self.engine.config.read() else {
            return false;
        };
        let presented_digest: [u8; 32] = Sha256::digest(presented.as_bytes()).into();
        let current_digest: [u8; 32] = Sha256::digest(config.effective_api_key().as_bytes()).into();
        presented_digest
            .iter()
            .zip(current_digest.iter())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
    }
}

/// 组装公开的 `/healthz` 和要求 Bearer 认证的 `/api/v1/*`。
pub fn router(app: AppState) -> Router {
    let api = Router::new()
        .route("/media", get(media::list_media).post(media::add_media))
        .route("/media/search", get(media::search_media))
        .route("/media/{media_id}", get(media::get_media))
        .route(
            "/media/sources/{source}/{kind}/{external_id}",
            get(media::get_media_source),
        )
        .route("/tasks", get(tasks::list_tasks).post(tasks::create_task))
        .route("/tasks/batch-create", post(tasks::batch_create))
        .route("/tasks/batch-update", post(tasks::batch_update))
        .route("/tasks/batch-delete", post(tasks::batch_delete))
        .route(
            "/tasks/{task_id}",
            get(tasks::get_task)
                .patch(tasks::update_task)
                .delete(tasks::delete_task),
        )
        .route("/tasks/{task_id}/start", post(tasks::start_task))
        .route("/tasks/{task_id}/unqueue", post(tasks::unqueue_task))
        .route(
            "/tasks/{task_id}/revert-to-draft",
            post(tasks::revert_to_draft),
        )
        .route("/tasks/{task_id}/copy", post(tasks::copy_task))
        .route(
            "/tasks/{task_id}/metadata/refresh",
            post(tasks::refresh_metadata),
        )
        .route("/tasks/{task_id}/retry", post(tasks::retry_task))
        .route("/tasks/{task_id}/cancel", post(tasks::cancel_task))
        .route("/tasks/{task_id}/candidates", get(tasks::list_candidates))
        .route(
            "/tasks/{task_id}/candidates/{candidate_id}/confirm",
            post(tasks::confirm_candidate),
        )
        .route(
            "/config",
            get(settings::get_config).patch(settings::patch_config),
        )
        .route(
            "/profile",
            get(settings::get_profile).put(settings::put_profile),
        )
        .route("/extensions", get(settings::list_extensions))
        // 静态段路由放在参数段之前：axum 0.8 本身优先匹配静态段，显式顺序留作意图说明。
        .route("/extensions/events/stream", get(catalog::catalog_events))
        .route(
            "/extensions/publish",
            post(catalog::publish_extension)
                .layer(DefaultBodyLimit::max(catalog::PUBLISH_BODY_LIMIT)),
        )
        .route(
            "/extensions/install-package",
            post(catalog::install_package)
                .layer(DefaultBodyLimit::max(catalog::PUBLISH_BODY_LIMIT)),
        )
        .route("/extensions/reload", post(catalog::reload_extensions))
        .route("/store-extensions", get(store::list_extensions))
        .route(
            "/store-extensions/{extension_id}",
            get(store::get_extension),
        )
        .route(
            "/store-extensions/{extension_id}/install",
            post(store::install_extension),
        )
        .route("/extensions/{extension_id}", get(settings::get_extension))
        .route(
            "/extensions/{extension_id}/config",
            get(settings::get_extension_config)
                .put(settings::put_extension_config)
                .patch(settings::patch_extension_config),
        )
        .route(
            "/extensions/{extension_id}/config-status",
            get(settings::get_extension_config_status),
        )
        .route(
            "/extensions/{extension_id}/actions/{action_id}",
            post(settings::run_extension_action),
        )
        .route(
            "/extensions/{extension_id}/grants",
            get(settings::get_extension_grants).put(settings::put_extension_grants),
        )
        .route("/config/test", post(settings::test_config))
        .route("/events", get(stream::events_ws))
        .route("/events/stream", get(stream::events_sse))
        .route("/webhooks", post(webhooks::create_webhook))
        .route(
            "/webhooks/{webhook_id}",
            get(webhooks::get_webhook).delete(webhooks::delete_webhook),
        )
        // 后加的 layer 在外层：先鉴权，再限流，未认证的请求不消耗限流额度。
        .route_layer(middleware::from_fn_with_state(app.clone(), rate_limit))
        .route_layer(middleware::from_fn_with_state(app.clone(), authenticate));

    Router::new()
        .route("/healthz", get(healthz))
        .nest("/api/v1", api)
        .fallback(error::route_not_found)
        .method_not_allowed_fallback(error::method_not_allowed)
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn(with_trace_id))
        .with_state(app)
}

async fn healthz() -> Json<Value> {
    Json(json!({"status": "ok"}))
}

async fn authenticate(
    State(app): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let presented = request
        .headers()
        .get(header::AUTHORIZATION)
        .ok_or_else(|| ApiError::unauthorized("请发送 Authorization: Bearer <GUYU_API_KEY>"))?
        .to_str()
        .map_err(|_| ApiError::unauthorized("Authorization 头不是合法文本"))?;
    let key = presented
        .split_once(' ')
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
        .map(|(_, key)| key.trim())
        .ok_or_else(|| ApiError::unauthorized("Authorization 必须是 Bearer API Key"))?;
    if !app.key_matches(key) {
        return Err(ApiError::unauthorized("API Key 无效"));
    }
    Ok(next.run(request).await)
}

/// 给每个请求分配追踪 ID：客户端带了合法的 `x-request-id` 就沿用，否则新生成。
/// 响应头回写同一个值，错误体里再带一份，每个请求完成时留一行访问日志。
///
/// 请求本身跑在带 `trace_id` 的 span 里，所以 handler 里打的日志都会自动带上它；
/// 默认级别下每个请求记一行 `info` 访问日志（状态码在 `status` 字段里），健康检查只记 `debug`。
async fn with_trace_id(request: Request, next: Next) -> Response {
    let trace_id = request
        .headers()
        .get(TRACE_ID_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| is_valid_trace_id(value))
        .map(str::to_owned)
        .unwrap_or_else(new_trace_id);

    let method = request.method().clone();
    let path = request.uri().path().to_owned();
    let started = Instant::now();

    let span = tracing::info_span!(
        "request",
        trace_id = %trace_id,
        method = %method,
        path = %path,
    );
    let mut response = TRACE_ID
        .scope(trace_id.clone(), next.run(request).instrument(span))
        .await;

    if let Ok(value) = HeaderValue::from_str(&trace_id) {
        response.headers_mut().insert(TRACE_ID_HEADER, value);
    }

    let status = response.status().as_u16();
    let elapsed_ms = started.elapsed().as_millis() as u64;
    if path == "/healthz" {
        tracing::debug!(trace_id = %trace_id, %method, %path, status, elapsed_ms, "请求完成");
    } else {
        tracing::info!(trace_id = %trace_id, %method, %path, status, elapsed_ms, "请求完成");
    }
    response
}

/// 只接受 ASCII 字母、数字和 `-_.`，长度 1 到 64：够用，也不会把控制字符写进日志。
fn is_valid_trace_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn new_trace_id() -> String {
    format!("{:016x}", fastrand::u64(..))
}

async fn rate_limit(
    State(app): State<AppState>,
    request: Request,
    next: Next,
) -> Result<Response, ApiError> {
    app.limiter
        .try_acquire()
        .map_err(ApiError::too_many_requests)?;
    Ok(next.run(request).await)
}

/// 请求体原始字节。幂等键要对原始字节取指纹，所以 handler 自己解析 JSON，
/// 这样 400 / 413 的形状也能统一。
pub struct RawBody(pub Bytes);

impl<S: Send + Sync> FromRequest<S> for RawBody {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        Bytes::from_request(request, state)
            .await
            .map(RawBody)
            .map_err(ApiError::from)
    }
}

/// 扩展发布请求体。路由上单独放了 64 MiB 上限，这里按该上限生成 413 文案，
/// 避免默认的 1 MiB 提示与实际允许的请求体不一致。
pub struct PublishBody(pub Bytes);

impl<S: Send + Sync> FromRequest<S> for PublishBody {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &S) -> Result<Self, ApiError> {
        Bytes::from_request(request, state)
            .await
            .map(PublishBody)
            .map_err(|rejection| {
                if rejection.status() == axum::http::StatusCode::PAYLOAD_TOO_LARGE {
                    ApiError::payload_too_large(catalog::PUBLISH_BODY_LIMIT)
                } else {
                    ApiError::from(rejection)
                }
            })
    }
}

/// 把请求体解析成 `T`；错误按 400 的三种 code 归类。
pub fn parse_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, ApiError> {
    if body.is_empty() {
        return Err(ApiError::invalid_json("请求体为空，需要 JSON 对象"));
    }
    serde_json::from_slice(body).map_err(|error| error::json_error(&error))
}

/// 路径参数，解析失败走统一错误结构。
#[derive(FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(ApiError))]
pub struct ApiPath<T>(pub T);

/// 查询参数。同名参数只取第一个值；空字符串与不传等价，两者都读作 `None`。
pub struct QueryParams(HashMap<String, String>);

impl QueryParams {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0
            .get(name)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }
}

/// 游标是不透明字符串：十六进制编码的载荷，客户端不得解析，只能原样回传。
pub fn encode_cursor(payload: &str) -> String {
    hex::encode(payload)
}

/// 解码客户端回传的游标；不是本服务签发的值返回 `None`。
pub fn decode_cursor(cursor: &str) -> Option<String> {
    String::from_utf8(hex::decode(cursor).ok()?).ok()
}

impl<S: Send + Sync> FromRequestParts<S> for QueryParams {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Infallible> {
        let mut values = HashMap::new();
        if let Some(query) = parts.uri.query() {
            for (name, value) in url::form_urlencoded::parse(query.as_bytes()) {
                values
                    .entry(name.into_owned())
                    .or_insert(value.into_owned());
            }
        }
        Ok(QueryParams(values))
    }
}

/// 读取并校验 `Idempotency-Key` 头。
pub fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(value) = headers.get("Idempotency-Key") else {
        return Ok(None);
    };
    let key = value
        .to_str()
        .map_err(|_| ApiError::invalid_field("Idempotency-Key 必须是可见 ASCII 字符"))?;
    if key.is_empty() || key.len() > 255 {
        return Err(ApiError::invalid_field(
            "Idempotency-Key 长度必须在 1 到 255 个字符之间",
        ));
    }
    Ok(Some(key.to_string()))
}

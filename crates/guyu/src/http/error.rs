//! 业务错误到 HTTP 响应的统一映射。
//!
//! 响应体形状遵循仓库接口规范：`{"error": {"code", "message", "details"}}`。
//! handler 返回的错误、extractor 的 rejection、未知路由和不支持的方法都经过这里，
//! 否则后三类会漏出 axum 默认的纯文本或空响应体。

use axum::{
    Json,
    extract::{
        Request,
        rejection::{BytesRejection, PathRejection},
    },
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
pub use guyu_api::ErrorObject;
use guyu_api::{ErrorCode, ErrorEnvelope};
use serde_json::{Map, Value};
use tracing::error;

use crate::{engine::RequestRejected, state::TaskError};

/// HTTP 层的业务错误。
///
/// 状态码与 `code` 的对应写死在构造函数里，调用方按语义选构造函数，不手写状态码。
#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    object: ErrorObject,
    retry_after: Option<u64>,
    challenge: bool,
}

impl ApiError {
    fn new(status: StatusCode, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            status,
            object: ErrorObject {
                code,
                message: message.into(),
                details: None,
                trace_id: crate::http::current_trace_id(),
            },
            retry_after: None,
            challenge: false,
        }
    }

    /// 错误说明，供测试与日志断言。
    pub fn message(&self) -> &str {
        &self.object.message
    }

    pub fn with_details(mut self, details: Value) -> Self {
        self.object.details = Some(details);
        self
    }

    /// 400：请求体不是合法 JSON。
    pub fn invalid_json(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidJson, message)
    }

    /// 400：字段类型错误、取值不合法或查询参数无法解析。
    pub fn invalid_field(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::InvalidField, message)
    }

    /// 400：必填字段缺失。
    pub fn missing_field(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, ErrorCode::MissingField, message)
    }

    /// 400：游标不是本服务签发的，或与当前排序不匹配。
    pub fn invalid_cursor() -> Self {
        Self::new(
            StatusCode::BAD_REQUEST,
            ErrorCode::InvalidCursor,
            "cursor 无效，请使用上一页响应里的 next_cursor 原样回传",
        )
    }

    /// 401：缺少或无效的凭据，带 `WWW-Authenticate: Bearer`。
    pub fn unauthorized(message: impl Into<String>) -> Self {
        let mut error = Self::new(StatusCode::UNAUTHORIZED, ErrorCode::Unauthorized, message);
        error.challenge = true;
        error
    }

    /// 403：已认证但无权限。
    pub fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, ErrorCode::Forbidden, message)
    }

    /// 404：指定资源不存在，`code` 形如 `task_not_found`。
    pub fn not_found(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, code, message)
    }

    /// 404：未知路径。消息由兜底 handler 带上请求行与入口提示。
    pub fn route_not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, ErrorCode::RouteNotFound, message)
    }

    /// 405：路径存在但方法不支持。`Allow` 头由 axum 的路由层补上。
    pub fn method_not_allowed(message: impl Into<String>) -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            ErrorCode::MethodNotAllowed,
            message,
        )
    }

    /// 400 / 426：WebSocket 握手不合法。`status` 取自 axum 的握手 rejection。
    pub fn invalid_handshake(status: StatusCode, message: impl Into<String>) -> Self {
        Self::new(status, ErrorCode::InvalidWebsocketHandshake, message)
    }

    /// 409：与资源当前状态冲突。
    pub fn conflict(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }

    /// 413：请求体超过该接口允许的上限。`limit` 必须是接口实际生效的字节数。
    pub fn payload_too_large(limit: usize) -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            ErrorCode::PayloadTooLarge,
            format!("请求体超过 {} 上限", human_body_limit(limit)),
        )
    }

    /// 422：格式正确但违反业务规则。
    pub fn unprocessable(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, code, message)
    }

    /// 429：触发限流，`retry_after` 为建议等待的秒数。
    pub fn too_many_requests(retry_after: u64) -> Self {
        let mut error = Self::new(
            StatusCode::TOO_MANY_REQUESTS,
            ErrorCode::TooManyRequests,
            "请求过于频繁",
        );
        error.retry_after = Some(retry_after);
        error
    }

    /// 502 / 503：下游依赖不可用。`status` 只应传 502 或 503，其它值按 503 处理。
    pub fn upstream_unavailable(
        status: StatusCode,
        message: impl Into<String>,
        retry_after: Option<u64>,
    ) -> Self {
        let status = if status == StatusCode::BAD_GATEWAY {
            status
        } else {
            StatusCode::SERVICE_UNAVAILABLE
        };
        let mut error = Self::new(status, ErrorCode::UpstreamUnavailable, message);
        error.retry_after = retry_after;
        error
    }

    /// 500：未预期的服务端故障。细节只进日志，响应里不暴露堆栈、SQL 和内部路径。
    pub fn internal(cause: impl std::fmt::Display) -> Self {
        let trace_id = crate::http::current_trace_id();
        error!(
            trace_id = trace_id.as_deref().unwrap_or("-"),
            "请求处理失败:{cause}"
        );
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            ErrorCode::InternalError,
            "服务端处理失败",
        )
    }

    /// 只读查询失败时的映射：这类调用没有任务语义，存储故障统一按 500 处理。
    pub fn from_storage(error: TaskError) -> Self {
        match error {
            TaskError::Storage(error) => Self::internal(error),
            other => Self::internal(anyhow::Error::msg(other.to_string())),
        }
    }

    /// 把任务状态转换错误映射为对应的 404 / 409，`task_id` 只用于生成给人看的 message。
    pub fn from_task(error: TaskError, task_id: &str) -> Self {
        match error {
            TaskError::NotFound => {
                Self::not_found(ErrorCode::TaskNotFound, format!("任务 {task_id} 不存在"))
            }
            TaskError::Running => Self::conflict(
                ErrorCode::TaskRunning,
                format!("任务 {task_id} 正在执行，当前不允许该操作"),
            ),
            TaskError::Finished => Self::conflict(
                ErrorCode::TaskFinished,
                format!("任务 {task_id} 已结束，不能执行该操作"),
            ),
            TaskError::NotFailed => Self::conflict(
                ErrorCode::TaskNotFailed,
                format!("任务 {task_id} 只有在失败或部分成功后才能重试"),
            ),
            TaskError::NotDeciding => Self::conflict(
                ErrorCode::TaskNotDeciding,
                format!("任务 {task_id} 不在 deciding 阶段，不能确认候选"),
            ),
            TaskError::AlreadyChosen => Self::conflict(
                ErrorCode::CandidateAlreadyChosen,
                format!("任务 {task_id} 已经选定候选"),
            ),
            TaskError::CandidateNotFound => Self::not_found(
                ErrorCode::CandidateNotFound,
                format!("候选不在任务 {task_id} 的候选列表里"),
            ),
            TaskError::NotDraft => Self::conflict(
                ErrorCode::TaskNotDraft,
                format!("任务 {task_id} 不是草稿，执行参数已锁定；需要改参请复制成新草稿"),
            ),
            TaskError::NotQueued => Self::conflict(
                ErrorCode::TaskNotQueued,
                format!("任务 {task_id} 不在排队中，不能取消排队"),
            ),
            TaskError::Claimed => Self::conflict(
                ErrorCode::TaskClaimed,
                format!("任务 {task_id} 已经被 worker 领取，不能取消排队"),
            ),
            TaskError::NotRevertible => Self::conflict(
                ErrorCode::TaskNotRevertible,
                format!("任务 {task_id} 只有取消排队且从未执行过才能转回草稿"),
            ),
            TaskError::ProfileNotFound(name) => Self::conflict(
                ErrorCode::ProfileNotFound,
                format!("方案「{name}」不存在，请选择已保存的方案"),
            ),
            TaskError::Storage(cause) => Self::internal(format!("{cause:#}")),
        }
    }

    pub fn status(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> ErrorCode {
        self.object.code
    }

    pub fn retry_after(&self) -> Option<u64> {
        self.retry_after
    }

    /// 取出错误对象，批量接口把它放进单条结果。
    pub fn into_object(self) -> ErrorObject {
        self.object
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response =
            (self.status, Json(ErrorEnvelope { error: self.object })).into_response();
        let headers = response.headers_mut();
        if let Some(seconds) = self.retry_after
            && let Ok(value) = HeaderValue::from_str(&seconds.to_string())
        {
            headers.insert(header::RETRY_AFTER, value);
        }
        if self.challenge {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        response
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(cause: anyhow::Error) -> Self {
        if let Some(rejected) = cause.downcast_ref::<RequestRejected>() {
            return Self::unprocessable(rejected.code, rejected.message.clone());
        }
        Self::internal(format!("{cause:#}"))
    }
}

impl From<PathRejection> for ApiError {
    fn from(rejection: PathRejection) -> Self {
        match rejection {
            PathRejection::FailedToDeserializePathParams(_) => {
                Self::invalid_field("路径参数无法解析")
            }
            other => Self::internal(other),
        }
    }
}

impl From<BytesRejection> for ApiError {
    fn from(rejection: BytesRejection) -> Self {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Self::payload_too_large(super::MAX_BODY_BYTES)
        } else {
            Self::invalid_json("无法读取请求体")
        }
    }
}

/// 把字节上限写成人类可读形式：整 MiB 用 MiB，其余用字节。
fn human_body_limit(limit: usize) -> String {
    const MIB: usize = 1024 * 1024;
    if limit >= MIB && limit.is_multiple_of(MIB) {
        format!("{} MiB", limit / MIB)
    } else if limit >= 1024 && limit.is_multiple_of(1024) {
        format!("{} KiB", limit / 1024)
    } else {
        format!("{limit} 字节")
    }
}

/// 未知路径的兜底 handler：按 HTTP 的常规说法回「资源不存在」，带上请求行便于定位。
pub async fn route_not_found(request: Request) -> ApiError {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    ApiError::route_not_found(format!("资源不存在：{method} {path}"))
}

/// 方法不支持的兜底 handler；响应经过 axum 路由层时会自动补 `Allow` 头。
pub async fn method_not_allowed(request: Request) -> ApiError {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    ApiError::method_not_allowed(format!("方法不允许：{method} {path}"))
}

/// 把 serde_json 的反序列化错误分成 400 的三类。
pub fn json_error(error: &serde_json::Error) -> ApiError {
    use serde_json::error::Category;

    match error.classify() {
        Category::Syntax | Category::Eof => ApiError::invalid_json("请求体不是合法 JSON"),
        Category::Io => ApiError::invalid_json("无法读取请求体"),
        Category::Data => {
            let text = error.to_string();
            if text.contains("missing field") {
                ApiError::missing_field(text)
            } else {
                ApiError::invalid_field(text)
            }
        }
    }
}

/// 构造 `details`：键为字段名，值为原因。
pub fn field_details(field: &str, reason: &str) -> Value {
    let mut map = Map::new();
    map.insert(field.to_string(), Value::String(reason.to_string()));
    Value::Object(map)
}

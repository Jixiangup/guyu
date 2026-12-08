//! Webhook 注册接口（可选能力）：注册、读取、删除回调地址。
//!
//! 密钥只在注册时提交，之后任何接口都不回显。

use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use tracing::info;

use crate::state::WebhookRecord;

use super::{
    ApiPath, AppState, RawBody,
    error::{ApiError, field_details},
    parse_json,
    tasks::Reply,
};

/// 密钥最短长度。太短的密钥让 HMAC 形同虚设。
const MIN_SECRET_CHARS: usize = 16;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WebhookCreate {
    url: String,
    secret: String,
}

/// 注册结果。没有 `secret` 字段：密钥提交后不再回显。
#[derive(Debug, Serialize)]
pub struct WebhookView {
    pub id: String,
    pub url: String,
    pub created_at: i64,
}

impl From<&WebhookRecord> for WebhookView {
    fn from(record: &WebhookRecord) -> Self {
        Self {
            id: record.id.clone(),
            url: record.url.clone(),
            created_at: record.created_at,
        }
    }
}

fn validate_create(create: &WebhookCreate) -> Result<(), ApiError> {
    let parsed = url::Url::parse(&create.url)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
    let Some(parsed) = parsed else {
        return Err(
            ApiError::unprocessable("invalid_field", "url 必须是 http 或 https 地址")
                .with_details(field_details("url", "不是合法的 http(s) 地址")),
        );
    };
    // 注册响应会回显 url，不允许内嵌凭据，免得密码出现在响应与日志里。
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(
            ApiError::unprocessable("invalid_field", "url 不允许包含用户名或密码")
                .with_details(field_details("url", "不允许内嵌凭据")),
        );
    }
    if create.secret.chars().count() < MIN_SECRET_CHARS {
        return Err(ApiError::unprocessable(
            "invalid_field",
            format!("secret 至少 {MIN_SECRET_CHARS} 个字符"),
        )
        .with_details(field_details("secret", "太短")));
    }
    Ok(())
}

fn webhook_not_found(id: &str) -> ApiError {
    ApiError::not_found("webhook_not_found", format!("webhook {id} 不存在"))
}

/// `POST /api/v1/webhooks`
pub async fn create_webhook(
    State(app): State<AppState>,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let create: WebhookCreate = parse_json(&body)?;
    validate_create(&create)?;

    let record = app
        .blocking(move |engine| {
            engine
                .state
                .webhook_add(&create.url, &create.secret)
                .map_err(ApiError::from)
        })
        .await?;
    info!(webhook_id = %record.id, "webhook 已注册");

    Reply::json(
        StatusCode::CREATED,
        Some(format!("/api/v1/webhooks/{}", record.id)),
        &WebhookView::from(&record),
    )
    .map(IntoResponse::into_response)
}

/// `GET /api/v1/webhooks/{webhook_id}`
pub async fn get_webhook(
    State(app): State<AppState>,
    ApiPath(webhook_id): ApiPath<String>,
) -> Result<Json<WebhookView>, ApiError> {
    let id = webhook_id.clone();
    let record = app
        .blocking(move |engine| engine.state.webhook_get(&id).map_err(ApiError::from))
        .await?
        .ok_or_else(|| webhook_not_found(&webhook_id))?;
    Ok(Json(WebhookView::from(&record)))
}

/// `DELETE /api/v1/webhooks/{webhook_id}`：不存在也返回 204。
pub async fn delete_webhook(
    State(app): State<AppState>,
    ApiPath(webhook_id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = webhook_id.clone();
    let existed = app
        .blocking(move |engine| engine.state.webhook_delete(&id).map_err(ApiError::from))
        .await?;
    info!(webhook_id = %webhook_id, existed, "webhook 已删除");
    Ok(StatusCode::NO_CONTENT)
}

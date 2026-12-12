//! 媒体库读取接口。
//!
//! 宿主是媒体数据的唯一来源：控制台从这里读，不做本地副本。
//!
//! 目前媒体由任务上的元数据聚合而来（`State::list_media`）。等宿主有了独立的
//! 媒体表与入库流程，只需要换掉 `State::list_media` 的实现，接口契约不变。

use axum::{
    Json,
    extract::{Path, State},
    response::IntoResponse,
};

use guyu_api::MediaList;

use super::{AppState, error::ApiError};

/// 列出片库里的媒体。
pub async fn list_media(State(app): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let media = app
        .blocking(|engine| engine.state.list_media().map_err(ApiError::from_storage))
        .await
        .map_err(ApiError::from)?;
    Ok(Json(MediaList { items: media }))
}

/// 读取一部媒体。
pub async fn get_media(
    State(app): State<AppState>,
    Path(media_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let media = app
        .blocking(|engine| engine.state.list_media().map_err(ApiError::from_storage))
        .await
        .map_err(ApiError::from)?;

    media
        .into_iter()
        .find(|record| record.id == media_id)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(guyu_api::ErrorCode::MediaNotFound, "没有这部媒体"))
}

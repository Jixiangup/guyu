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

use guyu_api::{MediaList, MetadataPreviewRequest, TaskMetadata};

use super::{AppState, error::ApiError};
use guyu_core::ExtensionKind;

/// 列出片库里的媒体。
pub async fn list_media(State(app): State<AppState>) -> Result<impl IntoResponse, ApiError> {
    let media = app
        .blocking(|engine| engine.state.list_media().map_err(ApiError::from_storage))
        .await?;
    Ok(Json(MediaList { items: media }))
}

/// 读取一部媒体。
pub async fn get_media(
    State(app): State<AppState>,
    Path(media_id): Path<String>,
) -> Result<impl IntoResponse, ApiError> {
    let media = app
        .blocking(|engine| engine.state.list_media().map_err(ApiError::from_storage))
        .await?;

    media
        .into_iter()
        .find(|record| record.id == media_id)
        .map(Json)
        .ok_or_else(|| ApiError::not_found(guyu_api::ErrorCode::MediaNotFound, "没有这部媒体"))
}

/// 在创建任务之前预查一次元数据。
///
/// 走的是和任务元数据查询相同的扩展调用，所以结果与创建后的展示一致；
/// 区别是不写任务、不入队，纯粹用来给用户看「数据源匹配到了什么」。
pub async fn preview_metadata(
    State(app): State<AppState>,
    Json(request): Json<MetadataPreviewRequest>,
) -> Result<impl IntoResponse, ApiError> {
    if request.title.trim().is_empty() {
        return Err(ApiError::invalid_field("title 不能为空"));
    }

    let metadata: TaskMetadata = app
        .blocking(move |engine| -> Result<TaskMetadata, ApiError> {
            let snapshot = engine.registry.snapshot();
            if snapshot.by_kind(ExtensionKind::Metadata).is_empty() {
                return Ok(TaskMetadata {
                    status: guyu_api::MetadataStatus::NoExtension,
                    ..TaskMetadata::default()
                });
            }
            let kind = request.kind.unwrap_or(guyu_api::MediaKind::Tv);
            let result = snapshot
                .require(ExtensionKind::Metadata, None)
                .map_err(|error| error.to_string())
                .and_then(|extension| {
                    extension
                        .call_lookup(request.title.trim(), kind, request.season, "{}")
                        .map_err(|error| format!("{error:#}"))
                });
            Ok(match result {
                Ok(info) => crate::metadata::to_metadata(info),
                Err(message) => TaskMetadata {
                    status: guyu_api::MetadataStatus::Failed,
                    error: Some(message),
                    ..TaskMetadata::default()
                },
            })
        })
        .await?;

    Ok(Json(metadata))
}

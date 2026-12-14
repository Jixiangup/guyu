//! 媒体库与数据源接口。
//!
//! # 职责
//!
//! 宿主是媒体数据的唯一来源：控制台、CLI、bot 都只通过这里读片库、搜作品。
//! 外部数据源只用来「发现」与「取事实」，媒体一旦加入就有宿主自己的 ID。
//!
//! # 为什么是 `/media/search` 而不是 `/search`
//!
//! 路径第一段必须是资源。`/search` 没有说明搜什么，以后加任务搜索、扩展搜索时
//! 无法区分；`/media/search` 一眼能看出搜的是作品，也不是集合上带 query 的
//! 隐式切换语义。

use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use guyu_api::{
    AddMediaRequest, MediaFound, MediaKind, MediaRecord, MediaRef, MediaSource, Page, SourceSeason,
};
use guyu_core::{ExtensionKind, MediaInfo};

use super::{AppState, QueryParams, decode_cursor, encode_cursor, error::ApiError};

/// 数据源每种结构类型一整页最多返回多少条。
///
/// 不限类型时剧集与电影各返回一整页，合并后是两倍；两边的结果各自整页返回
/// 再交替合并，不能在合并后截断——被截掉的条目翻页时再也取不到。
const SEARCH_PAGE: usize = 20;
/// 片库列表默认与上限。
const MEDIA_DEFAULT_LIMIT: usize = 20;
const MEDIA_MAX_LIMIT: usize = 100;

/// `GET /api/v1/media`：按标题升序分页读取片库。
///
/// # Errors
///
/// `limit`、`cursor` 不合法时返回 400。
pub async fn list_media(
    State(app): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let limit = media_limit(&params)?;
    let cursor = params.get("cursor").map(str::to_owned);
    let after = cursor
        .as_deref()
        .map(|cursor| {
            decode_cursor(cursor)
                .and_then(|value| split_media_cursor(&value))
                .ok_or_else(ApiError::invalid_cursor)
        })
        .transpose()?;

    let (items, next_cursor) = app
        .blocking(move |engine| {
            let after = after
                .as_ref()
                .map(|(title, id)| (title.as_str(), id.as_str()));
            let rows = engine
                .state
                .list_media(after, limit + 1)
                .map_err(ApiError::internal)?;
            let has_more = rows.len() > limit;
            let items: Vec<MediaRecord> = rows.into_iter().take(limit).collect();
            let next_cursor = has_more
                .then(|| {
                    items
                        .last()
                        .map(|media| encode_cursor(&media_cursor(&media.title, &media.id)))
                })
                .flatten();
            Ok((items, next_cursor))
        })
        .await?;

    Ok(Json(Page {
        items,
        limit,
        cursor,
        next_cursor,
    })
    .into_response())
}

/// `GET /api/v1/media/{media_id}`：读取一部媒体。
///
/// # Errors
///
/// 媒体不存在时返回 404。
pub async fn get_media(
    State(app): State<AppState>,
    Path(media_id): Path<String>,
) -> Result<Response, ApiError> {
    let media = app
        .blocking(move |engine| {
            engine
                .state
                .get_media(&media_id)
                .map_err(ApiError::internal)
        })
        .await?;
    media
        .map(|media| Json(media).into_response())
        .ok_or_else(|| ApiError::not_found(guyu_api::ErrorCode::MediaNotFound, "没有这部媒体"))
}

/// `GET /api/v1/media/search`：在数据源里按片名搜索作品。
///
/// 搜索结果不落库，`media_id` 只在作品已经在库时出现。
///
/// # Errors
///
/// `query` 为空返回 400；没有可用的元数据扩展返回 503。
pub async fn search_media(
    State(app): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let text = params
        .get("query")
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| ApiError::invalid_field("query 不能为空"))?
        .to_owned();
    let kind = match params.get("kind").filter(|kind| !kind.is_empty()) {
        Some(raw) => Some(
            MediaKind::parse(raw)
                .ok_or_else(|| ApiError::invalid_field("kind 只能是 series 或 movie"))?,
        ),
        None => None,
    };
    // 翻页只认游标：数据源页码是内部细节，换了数据源也不改变客户端契约。
    let cursor = params.get("cursor").map(str::to_owned);
    let page = match cursor.as_deref() {
        Some(raw) => decode_cursor(raw)
            .and_then(|value| value.strip_prefix("page:")?.parse::<u32>().ok())
            .filter(|page| *page > 0)
            .ok_or_else(ApiError::invalid_cursor)?,
        None => 1,
    };

    let (found, index) = app
        .blocking(move |engine| {
            let snapshot = engine.registry.snapshot();
            if snapshot.by_kind(ExtensionKind::Metadata).is_empty() {
                return Err(ApiError::upstream_unavailable(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "宿主没有安装元数据扩展，无法搜索作品",
                    None,
                ));
            }
            let page = snapshot
                .require(ExtensionKind::Metadata, None)
                .map_err(|error| {
                    ApiError::upstream_unavailable(
                        StatusCode::SERVICE_UNAVAILABLE,
                        error.to_string(),
                        None,
                    )
                })?
                .call_discover(&text, kind, page, "{}")
                .map_err(|error| {
                    ApiError::upstream_unavailable(
                        StatusCode::BAD_GATEWAY,
                        format!("数据源搜索失败：{error:#}"),
                        None,
                    )
                })?;
            let index = engine.state.media_index().map_err(ApiError::internal)?;
            Ok((page, index))
        })
        .await?;

    let items: Vec<MediaFound> = found
        .items
        .into_iter()
        .map(|info| found_from(info, &index))
        .collect();
    let next_cursor = found
        .has_more
        .then(|| encode_cursor(&format!("page:{}", page + 1)));

    let limit = if kind.is_some() {
        SEARCH_PAGE
    } else {
        SEARCH_PAGE * 2
    };
    Ok(Json(Page {
        items,
        limit,
        cursor,
        next_cursor,
    })
    .into_response())
}

/// `GET /api/v1/media/sources/{source}/{kind}/{external_id}`：读取数据源详情。
///
/// # Errors
///
/// 类型不合法返回 400；数据源读不到这部作品返回 502。
pub async fn get_media_source(
    State(app): State<AppState>,
    Path((source, kind, external_id)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let kind = MediaKind::parse(&kind)
        .ok_or_else(|| ApiError::invalid_field("kind 只能是 series 或 movie"))?;
    let reference = MediaRef {
        source,
        kind,
        external_id,
    };
    let detail = app
        .blocking({
            let reference = reference.clone();
            move |engine| {
                let snapshot = engine.registry.snapshot();
                let extension = metadata_extension(&snapshot)?;
                let info = extension.call_media_detail(&reference).map_err(|error| {
                    ApiError::upstream_unavailable(
                        StatusCode::BAD_GATEWAY,
                        format!("读取数据源详情失败：{error:#}"),
                        None,
                    )
                })?;
                let media_id = engine
                    .state
                    .find_media(&reference)
                    .map_err(ApiError::internal)?;
                Ok((info, media_id))
            }
        })
        .await?;

    let (info, media_id) = detail;
    if info.status != guyu_core::LookupStatus::Matched {
        return Err(ApiError::not_found(
            guyu_api::ErrorCode::MediaNotFound,
            "数据源里没有这部作品",
        ));
    }
    Ok(Json(source_from(info, media_id)).into_response())
}

/// `POST /api/v1/media`：把数据源里的一部作品加入媒体库。
///
/// 重复加入返回已有的媒体，不新建记录。
///
/// # Errors
///
/// 字段缺失或类型不合法返回 400；数据源读不到作品返回 502。
pub async fn add_media(
    State(app): State<AppState>,
    Json(request): Json<AddMediaRequest>,
) -> Result<Response, ApiError> {
    let reference = MediaRef {
        source: request.source.trim().to_owned(),
        kind: request.kind,
        external_id: request.external_id.trim().to_owned(),
    };
    if reference.source.is_empty() || reference.external_id.is_empty() {
        return Err(ApiError::invalid_field("source 与 external_id 不能为空"));
    }

    let (media, created) = app
        .blocking({
            let reference = reference.clone();
            move |engine| {
                let existing = engine
                    .state
                    .find_media(&reference)
                    .map_err(ApiError::internal)?;
                let snapshot = engine.registry.snapshot();
                let extension = metadata_extension(&snapshot)?;
                let info: MediaInfo = extension.call_media_detail(&reference).map_err(|error| {
                    ApiError::upstream_unavailable(
                        StatusCode::BAD_GATEWAY,
                        format!("读取数据源详情失败：{error:#}"),
                        None,
                    )
                })?;
                if info.status != guyu_core::LookupStatus::Matched {
                    return Err(ApiError::not_found(
                        guyu_api::ErrorCode::MediaNotFound,
                        "数据源里没有这部作品",
                    ));
                }

                let id = match existing {
                    Some(id) => {
                        engine
                            .state
                            .refresh_media(&id, &info)
                            .map_err(ApiError::internal)?;
                        (id, false)
                    }
                    None => (
                        engine.state.add_media(&info).map_err(ApiError::internal)?,
                        true,
                    ),
                };
                let media = engine
                    .state
                    .get_media(&id.0)
                    .map_err(ApiError::internal)?
                    .ok_or_else(|| ApiError::internal("媒体写入后读不到"))?;
                Ok((media, id.1))
            }
        })
        .await?;

    let location = format!("/api/v1/media/{}", media.id);
    let status = if created {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    Ok((
        status,
        [(axum::http::header::LOCATION, location)],
        Json(media),
    )
        .into_response())
}

fn found_from(info: MediaInfo, index: &[(MediaRef, String)]) -> MediaFound {
    let reference = MediaRef {
        source: info.source,
        kind: info.kind,
        external_id: info.external_id,
    };
    let media_id = index
        .iter()
        .find(|(candidate, _)| candidate == &reference)
        .map(|(_, id)| id.clone());
    MediaFound {
        media: reference,
        title: info.title,
        original_title: info.original_title,
        year: info.year,
        overview: info.overview,
        poster_url: info.poster_url,
        backdrop_url: info.backdrop_url,
        categories: info.categories,
        media_id,
    }
}

fn source_from(info: MediaInfo, media_id: Option<String>) -> MediaSource {
    MediaSource {
        media: MediaRef {
            source: info.source,
            kind: info.kind,
            external_id: info.external_id,
        },
        title: info.title,
        original_title: info.original_title,
        year: info.year,
        overview: info.overview,
        poster_url: info.poster_url,
        backdrop_url: info.backdrop_url,
        categories: info.categories,
        seasons: info
            .seasons
            .into_iter()
            .map(|season| SourceSeason {
                number: season.number,
                episode_count: season.episode_count,
                air_date: season.air_date,
            })
            .collect(),
        media_id,
    }
}

/// 片库游标：标题与媒体 ID 的组合，与 SQL 的排序键一致。
fn media_cursor(title: &str, id: &str) -> String {
    format!("{title}\u{1f}{id}")
}

fn split_media_cursor(cursor: &str) -> Option<(String, String)> {
    let (title, id) = cursor.split_once('\u{1f}')?;
    (!title.is_empty() && !id.is_empty()).then(|| (title.to_owned(), id.to_owned()))
}

/// 读取详情或加入媒体库时用的元数据扩展。
///
/// `source` 是数据源标识（例如 `tmdb`），不是扩展名（扩展叫 `metadata-tmdb`），
/// 所以不能拿它按名字找扩展；这里用默认元数据扩展，由扩展自己校验它认不认识
/// 这个数据源。多个数据源扩展共存时，改成由清单声明各自提供的数据源标识。
fn metadata_extension(
    snapshot: &crate::extension::ExtensionSnapshot,
) -> Result<std::sync::Arc<crate::extension::LoadedExtension>, ApiError> {
    if snapshot.by_kind(ExtensionKind::Metadata).is_empty() {
        return Err(ApiError::upstream_unavailable(
            StatusCode::SERVICE_UNAVAILABLE,
            "宿主没有安装元数据扩展，无法读取数据源",
            None,
        ));
    }
    snapshot
        .require(ExtensionKind::Metadata, None)
        .map_err(|error| {
            ApiError::upstream_unavailable(
                StatusCode::SERVICE_UNAVAILABLE,
                format!("元数据扩展不可用：{error}"),
                None,
            )
        })
}

/// 片库分页大小：默认 20，超过 100 按 100 处理而不是报错。
fn media_limit(params: &QueryParams) -> Result<usize, ApiError> {
    let Some(raw) = params.get("limit") else {
        return Ok(MEDIA_DEFAULT_LIMIT);
    };
    let limit: usize = raw
        .parse()
        .map_err(|_| ApiError::invalid_field("limit 必须是正整数"))?;
    if limit == 0 {
        return Err(ApiError::invalid_field("limit 必须是正整数"));
    }
    Ok(limit.min(MEDIA_MAX_LIMIT))
}

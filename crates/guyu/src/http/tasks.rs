//! 任务接口：创建、查询、重试、取消、候选确认与批量操作。

use std::{collections::HashSet, future::Future};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tracing::info;

use guyu_api::{
    BatchItemResult, BatchResult, BatchSummary, BatchUpdateItem, ErrorCode, UpdateTaskRequest,
};
pub use guyu_api::{Page, TaskRow as TaskView};
use guyu_core::{
    Candidate, EpisodeItem, ItemStatus, MediaKind, RunStatus, ScheduleStatus, TaskRequest,
    run_status, split_season_suffix,
};

use crate::{
    engine::{Engine, StartFailure},
    state::{SortField, StoredResponse, TaskListQuery, TaskRecord},
};

use super::{
    ApiPath, AppState, QueryParams, RawBody, decode_cursor, encode_cursor,
    error::{ApiError, field_details, json_error},
    idempotency_key, parse_json,
};

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
const MAX_BATCH_ITEMS: usize = 100;
const MAX_TITLE_CHARS: usize = 200;
const MAX_EPISODE: u32 = 9999;
const MAX_SEASON: u32 = 99;

fn task_status(record: &TaskRecord) -> RunStatus {
    let items = if record.items.is_empty() {
        episode_items(record)
    } else {
        record.items.clone()
    };
    run_status(record.schedule, &items)
}

fn episode_items(record: &TaskRecord) -> Vec<EpisodeItem> {
    let status = match record.schedule {
        ScheduleStatus::Done => ItemStatus::Done,
        ScheduleStatus::Failed | ScheduleStatus::Cancelled => ItemStatus::Failed,
        ScheduleStatus::Draft | ScheduleStatus::Queued => ItemStatus::Pending,
        ScheduleStatus::Running | ScheduleStatus::Parked => ItemStatus::Running,
    };
    let error = match status {
        ItemStatus::Failed => record.error.clone(),
        _ => None,
    };
    record
        .req
        .episodes
        .iter()
        .map(|episode| EpisodeItem {
            episode: *episode,
            status,
            error: error.clone(),
        })
        .collect()
}

impl From<&TaskRecord> for TaskView {
    fn from(record: &TaskRecord) -> Self {
        Self {
            id: record.id.clone(),
            media_id: record.req.media_id.clone(),
            title: record.req.title.clone(),
            episodes: record.req.episodes.clone(),
            season: record.req.season,
            items: if record.items.is_empty() {
                episode_items(record)
            } else {
                record.items.clone()
            },
            kind: record.req.kind,
            status: task_status(record),
            progress: record.progress,
            message: record.message.clone(),
            candidates: record.candidates.clone(),
            chosen: record.chosen.clone(),
            error: record.error.clone(),
            step: record.step.clone(),
            step_label: record.step_label.clone(),
            attempts: record.attempts.clone(),
            created_at: record.created_at,
            updated_at: record.updated_at,
            profile: record.profile.name.clone(),
            share_url: record.req.share_url.clone(),
            decision_strategy: record.req.decision_strategy.clone(),
            decision_params: record.req.decision_params.clone(),
            force: record.req.force,
            metadata: (record.metadata.status != guyu_api::MetadataStatus::Idle)
                .then(|| record.metadata.clone()),
            actions: record.actions(),
        }
    }
}

fn task_location(id: &str) -> String {
    format!("/api/v1/tasks/{id}")
}

/// 一个可重放的成功响应。
pub struct Reply {
    status: StatusCode,
    location: Option<String>,
    body: String,
}

impl Reply {
    pub fn json(
        status: StatusCode,
        location: Option<String>,
        value: &impl Serialize,
    ) -> Result<Self, ApiError> {
        let body = serde_json::to_string(value).map_err(ApiError::internal)?;
        Ok(Self {
            status,
            location,
            body,
        })
    }

    fn into_response_with(self, replayed: bool) -> Response {
        let mut response = (self.status, self.body).into_response();
        let headers = response.headers_mut();
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        if let Some(location) = self.location
            && let Ok(value) = HeaderValue::from_str(&location)
        {
            headers.insert(header::LOCATION, value);
        }
        if replayed {
            headers.insert("Idempotent-Replayed", HeaderValue::from_static("true"));
        }
        response
    }
}

impl IntoResponse for Reply {
    fn into_response(self) -> Response {
        self.into_response_with(false)
    }
}

/// 带幂等键时：24 小时内同键同请求体返回首次响应，同键不同请求体报 409。
/// 只缓存成功响应，这样客户端修正请求后可以继续用同一个键重试。
pub async fn idempotent<F, Fut>(
    app: &AppState,
    scope: &'static str,
    key: Option<String>,
    body: &[u8],
    run: F,
) -> Result<Response, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<Reply, ApiError>>,
{
    let Some(key) = key else {
        return Ok(run().await?.into_response());
    };

    let _gate = app.idempotency_gate.lock().await;
    let fingerprint = hex::encode(Sha256::digest(body));

    let lookup = {
        let (scope, key) = (scope.to_string(), key.clone());
        app.blocking(move |engine| {
            engine
                .state
                .idempotency_lookup(&scope, &key)
                .map_err(ApiError::from)
        })
        .await?
    };
    if let Some(previous) = lookup {
        if previous.fingerprint != fingerprint {
            return Err(ApiError::conflict(
                ErrorCode::IdempotencyKeyReused,
                "该 Idempotency-Key 已用于另一个请求",
            ));
        }
        let status = StatusCode::from_u16(previous.status).map_err(ApiError::internal)?;
        return Ok(Reply {
            status,
            location: previous.location,
            body: previous.body,
        }
        .into_response_with(true));
    }

    let reply = run().await?;
    let stored = StoredResponse {
        fingerprint,
        status: reply.status.as_u16(),
        location: reply.location.clone(),
        body: reply.body.clone(),
    };
    let scope = scope.to_string();
    app.blocking(move |engine| {
        engine
            .state
            .idempotency_store(&scope, &key, &stored)
            .map_err(ApiError::from)
    })
    .await?;
    Ok(reply.into_response())
}

// ---------- 创建 ----------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskCreate {
    /// 把任务挂到已有媒体上；指定后片名与类型由宿主补齐。
    #[serde(default)]
    media_id: Option<String>,
    #[serde(default)]
    title: String,
    kind: Option<MediaKind>,
    /// 任务目标集号集合；省略或空数组表示未指定。
    #[serde(default)]
    episodes: Vec<u32>,
    /// 任务目标季；省略时按标题里的季后缀推断，再缺省为第 1 季。
    season: Option<u32>,
    decision_strategy: Option<String>,
    share_url: Option<String>,
    decision_params: Option<String>,
    /// 强制重新下载并替换媒体库里已有的集；缺省 false（已存在直接跳过）
    force: Option<bool>,
    /// 方案名；缺省使用当前默认方案。
    profile: Option<String>,
}

fn validate_title(title: &str) -> Result<String, ApiError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(
            ApiError::unprocessable(ErrorCode::InvalidField, "title 不能为空")
                .with_details(field_details("title", "不能为空")),
        );
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(
            ApiError::unprocessable(ErrorCode::InvalidField, "title 过长").with_details(
                field_details("title", &format!("最多 {MAX_TITLE_CHARS} 个字符")),
            ),
        );
    }
    Ok(title.to_string())
}

fn validate_episode(episode: u32) -> Result<u32, ApiError> {
    if episode > MAX_EPISODE {
        return Err(ApiError::unprocessable(
            ErrorCode::EpisodeOutOfRange,
            format!("episodes 里的集号必须在 0 到 {MAX_EPISODE} 之间"),
        )
        .with_details(field_details("episodes", "超出有效范围")));
    }
    Ok(episode)
}

/// 校验并规范化目标集号集合：空列表合法，表示未指定集号。
fn normalize_episodes(episodes: Vec<u32>) -> Result<Vec<u32>, ApiError> {
    if episodes.len() > MAX_BATCH_ITEMS {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidField,
            format!("episodes 最多 {MAX_BATCH_ITEMS} 集"),
        )
        .with_details(field_details("episodes", "超出单次上限")));
    }
    let mut numbers = Vec::with_capacity(episodes.len());
    for episode in episodes {
        numbers.push(validate_episode(episode)?);
    }
    numbers.sort_unstable();
    numbers.dedup();
    Ok(numbers)
}

/// 把任务挂到媒体上：片名与类型以媒体为准，忽略请求里传的值。
///
/// 媒体是主体、任务只是执行记录，因此不允许任务自称属于另一部片子。
fn attach_media(engine: &Engine, mut request: TaskRequest) -> Result<TaskRequest, ApiError> {
    let Some(media_id) = request.media_id.clone() else {
        return Ok(request);
    };
    let media = engine
        .state
        .get_media(&media_id)
        .map_err(ApiError::internal)?
        .ok_or_else(|| {
            ApiError::not_found(
                ErrorCode::MediaNotFound,
                format!("媒体 {media_id} 不存在，请先加入媒体库"),
            )
        })?;
    request.title = media.title;
    request.kind = media.kind;
    request.categories = media.categories;
    Ok(request)
}

fn validate_create(create: TaskCreate) -> Result<(TaskRequest, Option<String>), ApiError> {
    let episodes = normalize_episodes(create.episodes)?;
    let media_id = create
        .media_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty());
    // 挂了媒体的任务由宿主补齐片名与类型；没挂媒体的仍按片名走，片名必填。
    let title = match &media_id {
        Some(_) if create.title.trim().is_empty() => String::new(),
        _ => validate_title(&create.title)?,
    };
    let kind = create.kind.unwrap_or(MediaKind::Series);
    let force = create.force.unwrap_or(false);

    if let Some(url) = &create.share_url {
        let valid = url::Url::parse(url)
            .map(|parsed| matches!(parsed.scheme(), "http" | "https"))
            .unwrap_or(false);
        if !valid {
            return Err(ApiError::unprocessable(
                ErrorCode::InvalidField,
                "share_url 必须是 http 或 https 链接",
            )
            .with_details(field_details("share_url", "不是合法的 http(s) 链接")));
        }
    }
    if let Some(params) = &create.decision_params
        && serde_json::from_str::<Value>(params).is_err()
    {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidField,
            "decision_params 必须是 JSON 字符串",
        )
        .with_details(field_details("decision_params", "不是合法的 JSON")));
    }
    if create
        .decision_strategy
        .as_deref()
        .is_some_and(|strategy| strategy.trim().is_empty())
    {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidField,
            "decision_strategy 不能为空字符串",
        )
        .with_details(field_details("decision_strategy", "不能为空")));
    }

    Ok((
        TaskRequest {
            title,
            episodes,
            season: create.season,
            kind,
            categories: Vec::new(),
            media_id,
            decision_strategy: create.decision_strategy,
            share_url: create.share_url,
            decision_params: create.decision_params,
            force,
        },
        create.profile,
    ))
}

/// 校验一份完整执行参数。创建、草稿编辑和开始前都走同一份校验。
///
/// 标题末尾的「第 X 季」在这里拆成季号并从标题里去掉：媒体库按 `Season 07` 分层，
/// 剧名里再带季后缀会让目录重复表达同一件事。
fn validate_request(mut req: TaskRequest) -> Result<TaskRequest, ApiError> {
    // 挂了媒体的任务，片名由宿主从媒体补齐，这里不校验也不做季后缀推断。
    if req.media_id.is_none() {
        let (title, parsed_season) = split_season_suffix(&req.title);
        req.title = validate_title(&title)?;
        if req.season.is_none() {
            req.season = parsed_season;
        }
    }
    if let Some(season) = req.season
        && !(1..=MAX_SEASON).contains(&season)
    {
        return Err(ApiError::unprocessable(
            ErrorCode::InvalidField,
            format!("season 必须在 1 到 {MAX_SEASON} 之间"),
        )
        .with_details(field_details("season", "超出有效范围")));
    }
    req.episodes = normalize_episodes(std::mem::take(&mut req.episodes))?;
    if let Some(url) = req
        .share_url
        .as_deref()
        .filter(|url| !url.trim().is_empty())
    {
        let valid = url::Url::parse(url)
            .map(|parsed| matches!(parsed.scheme(), "http" | "https"))
            .unwrap_or(false);
        if !valid {
            return Err(ApiError::unprocessable(
                ErrorCode::InvalidField,
                "share_url 必须是 http 或 https 链接",
            )
            .with_details(field_details("share_url", "不是合法的 http(s) 链接")));
        }
    }
    if req
        .share_url
        .as_deref()
        .is_some_and(|url| url.trim().is_empty())
    {
        req.share_url = None;
    }
    if let Some(params) = req.decision_params.as_deref() {
        if params.trim().is_empty() {
            req.decision_params = None;
        } else {
            crate::metadata::explicit_media_id(params).map_err(|error| {
                ApiError::unprocessable(ErrorCode::InvalidField, format!("{error:#}"))
                    .with_details(field_details("decision_params", "不是合法的参数 JSON"))
            })?;
        }
    }
    if let Some(strategy) = req.decision_strategy.as_deref() {
        if strategy.trim().is_empty() {
            req.decision_strategy = None;
        } else if strategy.trim() != strategy {
            req.decision_strategy = Some(strategy.trim().to_string());
        }
    }
    Ok(req)
}

/// 把草稿编辑补丁合并到现有请求上。缺省字段保持原值，空字符串清空可清空字段。
fn merge_update(
    current: &TaskRequest,
    patch: UpdateTaskRequest,
) -> Result<(TaskRequest, Option<String>), ApiError> {
    let mut req = current.clone();
    if let Some(title) = patch.title {
        req.title = title;
    }
    if let Some(kind) = patch.kind {
        req.kind = kind;
    }
    if let Some(episodes) = patch.episodes {
        req.episodes = episodes;
    }
    if let Some(season) = patch.season {
        req.season = season;
    }
    if let Some(strategy) = patch.decision_strategy {
        req.decision_strategy = strategy.filter(|value| !value.trim().is_empty());
    }
    if let Some(share_url) = patch.share_url {
        req.share_url = (!share_url.trim().is_empty()).then_some(share_url);
    }
    if let Some(decision_params) = patch.decision_params {
        req.decision_params = (!decision_params.trim().is_empty()).then_some(decision_params);
    }
    if let Some(force) = patch.force {
        req.force = force;
    }
    Ok((validate_request(req)?, patch.profile))
}

async fn load_draft_request(app: &AppState, id: &str) -> Result<TaskRecord, ApiError> {
    let id_owned = id.to_string();
    let record = app
        .blocking(move |engine| engine.state.get_task(&id_owned).map_err(ApiError::from))
        .await?
        .ok_or_else(|| ApiError::from_task(crate::state::TaskError::NotFound, id))?;
    if record.schedule != ScheduleStatus::Draft {
        return Err(ApiError::from_task(crate::state::TaskError::NotDraft, id));
    }
    Ok(record)
}

/// `POST /api/v1/tasks`
pub async fn create_task(
    State(app): State<AppState>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let key = idempotency_key(&headers)?;
    idempotent(&app, "POST /api/v1/tasks", key, &body, || async {
        // 读锁在块内释放：RwLockReadGuard 不 Send，不能跨 .await 存活。
        let (request, profile) = {
            let (request, profile) = validate_create(parse_json(&body)?)?;
            (validate_request(request)?, profile)
        };
        let record = app
            .blocking(move |engine| {
                let request = attach_media(engine, request)?;
                engine
                    .create_draft(request, profile.as_deref())
                    .map_err(ApiError::from)
            })
            .await?;
        info!(task_id = %record.id, "任务已创建");
        Reply::json(
            StatusCode::CREATED,
            Some(task_location(&record.id)),
            &TaskView::from(&record),
        )
    })
    .await
}

// ---------- 查询 ----------

fn parse_limit(params: &QueryParams) -> Result<usize, ApiError> {
    let Some(raw) = params.get("limit") else {
        return Ok(DEFAULT_LIMIT);
    };
    let limit: usize = raw
        .parse()
        .map_err(|_| ApiError::invalid_field("limit 必须是正整数"))?;
    if limit == 0 {
        return Err(ApiError::invalid_field("limit 必须是正整数"));
    }
    Ok(limit.min(MAX_LIMIT))
}

/// 未列出的排序字段按默认排序处理，不报错。
fn parse_sort(params: &QueryParams) -> (SortField, bool) {
    let raw = params.get("sort").unwrap_or("-created_at");
    let (descending, name) = match raw.strip_prefix('-') {
        Some(name) => (true, name),
        None => (false, raw),
    };
    match name {
        "created_at" => (SortField::CreatedAt, descending),
        "updated_at" => (SortField::UpdatedAt, descending),
        _ => (SortField::CreatedAt, true),
    }
}

fn sort_label(sort: SortField, descending: bool) -> String {
    let name = match sort {
        SortField::CreatedAt => "created_at",
        SortField::UpdatedAt => "updated_at",
    };
    format!("{name}:{}", if descending { "desc" } else { "asc" })
}

/// 游标内容为 `v1:<排序字段>:<方向>:<排序值>:<内部主键>`，再做 hex 编码。
/// 带上排序信息是为了拒绝「换了排序还拿旧游标」这种会静默漏数据的用法。
fn decode_task_cursor(
    cursor: &str,
    sort: SortField,
    descending: bool,
) -> Result<(i64, i64), ApiError> {
    let payload = decode_cursor(cursor).ok_or_else(ApiError::invalid_cursor)?;
    let rest = payload
        .strip_prefix("v1:")
        .ok_or_else(ApiError::invalid_cursor)?;
    let expected = format!("{}:", sort_label(sort, descending));
    let rest = rest
        .strip_prefix(&expected)
        .ok_or_else(ApiError::invalid_cursor)?;
    let (value, id) = rest.split_once(':').ok_or_else(ApiError::invalid_cursor)?;
    Ok((
        value.parse().map_err(|_| ApiError::invalid_cursor())?,
        id.parse().map_err(|_| ApiError::invalid_cursor())?,
    ))
}

/// `GET /api/v1/tasks`
pub async fn list_tasks(
    State(app): State<AppState>,
    params: QueryParams,
) -> Result<Json<Page<TaskView>>, ApiError> {
    let limit = parse_limit(&params)?;
    let (sort, descending) = parse_sort(&params);
    if params.get("stage").is_some() {
        return Err(ApiError::invalid_field("stage 已不再使用，请改用 status"));
    }
    let status = params
        .get("status")
        .map(|raw| {
            raw.parse::<RunStatus>()
                .map_err(|error| ApiError::invalid_field(error.to_string()))
        })
        .transpose()?;
    let cursor = params.get("cursor").map(str::to_string);
    let after = cursor
        .as_deref()
        .map(|raw| decode_task_cursor(raw, sort, descending))
        .transpose()?;

    let query = TaskListQuery {
        status,
        title_contains: params.get("title").map(str::to_string),
        sort,
        descending,
        after,
        limit: limit + 1,
    };
    let mut records = app
        .blocking(move |engine| engine.state.list_tasks(&query).map_err(ApiError::from))
        .await?;

    let next_cursor = if records.len() > limit {
        records.truncate(limit);
        records.last().and_then(|last| {
            let value = match sort {
                SortField::CreatedAt => last.created_at,
                SortField::UpdatedAt => last.updated_at,
            };
            Some(encode_cursor(&format!(
                "v1:{}:{value}:{}",
                sort_label(sort, descending),
                last.id
            )))
        })
    } else {
        None
    };

    Ok(Json(Page {
        items: records.iter().map(TaskView::from).collect(),
        limit,
        cursor,
        next_cursor,
    }))
}

async fn load_task(app: &AppState, id: &str) -> Result<TaskRecord, ApiError> {
    let lookup = id.to_string();
    app.blocking(move |engine| engine.state.get_task(&lookup).map_err(ApiError::from))
        .await?
        .ok_or_else(|| ApiError::from_task(crate::state::TaskError::NotFound, id))
}

/// `GET /api/v1/tasks/{task_id}`
pub async fn get_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Json<TaskView>, ApiError> {
    let record = load_task(&app, &task_id).await?;
    Ok(Json(TaskView::from(&record)))
}

/// `DELETE /api/v1/tasks/{task_id}`：软删除，任务不存在也返回 204。
pub async fn delete_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<StatusCode, ApiError> {
    let id = task_id.clone();
    let existed = app
        .blocking(move |engine| engine.delete_task(&id).map_err(ApiError::from))
        .await?;
    info!(task_id = %task_id, existed, "任务已删除");
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /api/v1/tasks/{task_id}/retry`。对已结束的 partial 任务，只重新排队失败分集。
pub async fn retry_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine
                .retry_task(&id)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, "任务已重新入队");
    Reply::json(
        StatusCode::ACCEPTED,
        Some(task_location(&record.id)),
        &TaskView::from(&record),
    )
    .map(IntoResponse::into_response)
}

/// `POST /api/v1/tasks/{task_id}/cancel`
pub async fn cancel_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Json<TaskView>, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine
                .cancel_task(&id)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, "任务已取消");
    Ok(Json(TaskView::from(&record)))
}

/// `PATCH /api/v1/tasks/{task_id}`：编辑草稿的执行参数。入队后返回 409 `task_not_draft`。
pub async fn update_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
    RawBody(body): RawBody,
) -> Result<Json<TaskView>, ApiError> {
    let patch: UpdateTaskRequest = parse_json(&body)?;
    let record = load_draft_request(&app, &task_id).await?;
    let (request, profile) = merge_update(&record.req, patch)?;
    let id = task_id.clone();
    let updated = app
        .blocking(move |engine| {
            engine
                .update_draft(&id, request, profile.as_deref())
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, "草稿已更新");
    Ok(Json(TaskView::from(&updated)))
}

/// `POST /api/v1/tasks/{task_id}/start`：显式把草稿入队。重复开始只入队一次。
pub async fn start_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine.start_task(&id).map_err(|failure| match failure {
                StartFailure::Rejected(rejected) => match rejected.code {
                    // 「这些集已在媒体库」是状态冲突，不是字段错误。
                    ErrorCode::EpisodeExists => ApiError::conflict(rejected.code, rejected.message),
                    _ => ApiError::unprocessable(rejected.code, rejected.message),
                },
                StartFailure::Task(error) => ApiError::from_task(error, &id),
            })
        })
        .await?;
    info!(task_id = %task_id, "任务已开始");
    Reply::json(
        StatusCode::ACCEPTED,
        Some(task_location(&record.id)),
        &TaskView::from(&record),
    )
    .map(IntoResponse::into_response)
}

/// `POST /api/v1/tasks/{task_id}/unqueue`：取消从未被领取的排队任务。
pub async fn unqueue_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Json<TaskView>, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine
                .unqueue_task(&id)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, "任务已取消排队");
    Ok(Json(TaskView::from(&record)))
}

/// `POST /api/v1/tasks/{task_id}/revert-to-draft`：把取消排队的任务转回草稿。
pub async fn revert_to_draft(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Json<TaskView>, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine
                .revert_to_draft(&id)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, "任务已转回草稿");
    Ok(Json(TaskView::from(&record)))
}

/// `POST /api/v1/tasks/{task_id}/copy`：复制任务的可编辑输入成新草稿。
pub async fn copy_task(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine
                .copy_to_draft(&id)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, new_task_id = %record.id, "任务已复制成草稿");
    Reply::json(
        StatusCode::CREATED,
        Some(task_location(&record.id)),
        &TaskView::from(&record),
    )
    .map(IntoResponse::into_response)
}

/// `POST /api/v1/tasks/{task_id}/metadata/refresh`：重新查询展示元数据。
pub async fn refresh_metadata(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
) -> Result<Response, ApiError> {
    let id = task_id.clone();
    let record = app
        .blocking(move |engine| {
            engine
                .refresh_metadata(&id)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, "已重新查询任务元数据");
    Reply::json(
        StatusCode::ACCEPTED,
        Some(task_location(&record.id)),
        &TaskView::from(&record),
    )
    .map(IntoResponse::into_response)
}

/// `GET /api/v1/tasks/{task_id}/candidates`
pub async fn list_candidates(
    State(app): State<AppState>,
    ApiPath(task_id): ApiPath<String>,
    params: QueryParams,
) -> Result<Json<Page<Candidate>>, ApiError> {
    let limit = parse_limit(&params)?;
    let cursor = params.get("cursor").map(str::to_string);
    let offset: usize = match cursor.as_deref() {
        None => 0,
        Some(raw) => decode_cursor(raw)
            .and_then(|payload| payload.strip_prefix("v1:offset:")?.parse().ok())
            .ok_or_else(ApiError::invalid_cursor)?,
    };

    let record = load_task(&app, &task_id).await?;
    let items: Vec<Candidate> = record
        .candidates
        .iter()
        .skip(offset)
        .take(limit)
        .cloned()
        .collect();
    let next_offset = offset + items.len();
    let next_cursor = (next_offset < record.candidates.len())
        .then(|| encode_cursor(&format!("v1:offset:{next_offset}")));

    Ok(Json(Page {
        items,
        limit,
        cursor,
        next_cursor,
    }))
}

/// `POST /api/v1/tasks/{task_id}/candidates/{candidate_id}/confirm`
pub async fn confirm_candidate(
    State(app): State<AppState>,
    ApiPath((task_id, candidate_id)): ApiPath<(String, String)>,
) -> Result<Response, ApiError> {
    let (id, candidate) = (task_id.clone(), candidate_id.clone());
    let record = app
        .blocking(move |engine| {
            engine
                .confirm_candidate(&id, &candidate)
                .map_err(|error| ApiError::from_task(error, &id))
        })
        .await?;
    info!(task_id = %task_id, candidate_id = %candidate_id, "候选已确认");
    Reply::json(
        StatusCode::ACCEPTED,
        Some(task_location(&record.id)),
        &TaskView::from(&record),
    )
    .map(IntoResponse::into_response)
}

// ---------- 批量 ----------

fn batch_success(index: usize, id: Option<String>, status: StatusCode) -> BatchItemResult {
    BatchItemResult {
        index,
        id,
        status: status.as_u16(),
        error: None,
    }
}

fn batch_failure(index: usize, id: Option<String>, error: ApiError) -> BatchItemResult {
    let status = error.status().as_u16();
    let retry_after = error.retry_after();
    let mut object = error.into_object();
    // 批量结果里没有响应头可放 Retry-After，改放进 details。
    if let Some(seconds) = retry_after {
        object.details = Some(serde_json::json!({ "retry_after": seconds }));
    }
    BatchItemResult {
        index,
        id,
        status,
        error: Some(object),
    }
}

fn finish_batch(results: Vec<BatchItemResult>) -> Result<Reply, ApiError> {
    let mut summary = BatchSummary::default();
    for result in &results {
        match result.status {
            200..=299 => summary.succeeded += 1,
            404 => summary.skipped += 1,
            _ => summary.failed += 1,
        }
    }
    Reply::json(StatusCode::OK, None, &BatchResult { results, summary })
}

#[derive(Debug, Deserialize)]
struct BatchEnvelope {
    items: Vec<Value>,
}

/// 整个请求层面的检查：空、超限。
fn parse_envelope(body: &[u8]) -> Result<Vec<Value>, ApiError> {
    let envelope: BatchEnvelope = parse_json(body)?;
    if envelope.items.is_empty() {
        return Err(
            ApiError::unprocessable(ErrorCode::InvalidField, "items 不能为空")
                .with_details(field_details("items", "至少需要 1 条")),
        );
    }
    if envelope.items.len() > MAX_BATCH_ITEMS {
        return Err(ApiError::unprocessable(
            ErrorCode::BatchTooLarge,
            format!(
                "一次最多 {MAX_BATCH_ITEMS} 条，请求包含 {} 条",
                envelope.items.len()
            ),
        ));
    }
    Ok(envelope.items)
}

/// 取元素里的 `id`，同时检查整批范围内不重复。
fn collect_ids(items: &[Value]) -> Result<Vec<String>, ApiError> {
    let mut seen = HashSet::new();
    let mut ids = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let id = match item.get("id") {
            Some(Value::String(id)) if !id.is_empty() => id.clone(),
            Some(_) => {
                return Err(ApiError::invalid_field("id 必须是非空字符串").with_details(
                    field_details(&format!("items[{index}].id"), "必须是非空字符串"),
                ));
            }
            None => {
                return Err(ApiError::missing_field("元素缺少 id")
                    .with_details(field_details(&format!("items[{index}].id"), "必填")));
            }
        };
        if !seen.insert(id.clone()) {
            return Err(ApiError::unprocessable(
                ErrorCode::DuplicateId,
                format!("id {id} 在同一请求里重复出现"),
            )
            .with_details(field_details(&format!("items[{index}].id"), "重复")));
        }
        ids.push(id);
    }
    Ok(ids)
}

fn charge_element(app: &AppState) -> Result<(), ApiError> {
    app.limiter
        .try_acquire()
        .map_err(ApiError::too_many_requests)
}

/// `POST /api/v1/tasks/batch-create`
pub async fn batch_create(
    State(app): State<AppState>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let key = idempotency_key(&headers)?;
    idempotent(
        &app,
        "POST /api/v1/tasks/batch-create",
        key,
        &body,
        || async {
            let items = parse_envelope(&body)?;
            if let Some(index) = items.iter().position(|item| item.get("id").is_some()) {
                return Err(ApiError::unprocessable(
                    ErrorCode::IdNotAllowed,
                    "批量创建不允许客户端指定 id，id 由服务端生成",
                )
                .with_details(field_details(&format!("items[{index}].id"), "不允许")));
            }

            let limiter_app = app.clone();
            let results = app
                .blocking(move |engine| {
                    Ok(items
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| create_one(engine, &limiter_app, index, item))
                        .collect::<Vec<_>>())
                })
                .await?;
            finish_batch(results)
        },
    )
    .await
}

fn create_one(engine: &Engine, app: &AppState, index: usize, item: Value) -> BatchItemResult {
    let outcome = charge_element(app).and_then(|()| {
        let create: TaskCreate = serde_json::from_value(item)
            .map_err(|error| ApiError::unprocessable(ErrorCode::InvalidField, error.to_string()))?;
        let (request, profile) = validate_create(create)?;
        let request = validate_request(request)?;
        let request = attach_media(engine, request)?;
        engine
            .create_draft(request, profile.as_deref())
            .map_err(ApiError::from)
    });
    match outcome {
        Ok(record) => batch_success(index, Some(record.id), StatusCode::CREATED),
        Err(error) => batch_failure(index, None, error),
    }
}

/// batch-update 允许改的字段。状态机字段不在其中，必须走 `/retry`、`/cancel`。
const BATCHABLE_FIELDS: [&str; 2] = ["title", "episodes"];

/// `POST /api/v1/tasks/batch-update`
pub async fn batch_update(
    State(app): State<AppState>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let key = idempotency_key(&headers)?;
    idempotent(
        &app,
        "POST /api/v1/tasks/batch-update",
        key,
        &body,
        || async {
            let raw_items = parse_envelope(&body)?;
            collect_ids(&raw_items)?;
            let items = raw_items
                .iter()
                .enumerate()
                .map(|(index, item)| batch_update_item(index, item))
                .collect::<Result<Vec<_>, _>>()?;

            let limiter_app = app.clone();
            let results = app
                .blocking(move |engine| {
                    Ok(items
                        .into_iter()
                        .enumerate()
                        .map(|(index, item)| update_one(engine, &limiter_app, index, item))
                        .collect::<Vec<_>>())
                })
                .await?;
            finish_batch(results)
        },
    )
    .await
}

/// 把原始元素转成共享的 [`BatchUpdateItem`]。结构错误整请求失败，
/// 业务校验（片名为空、集号越界）留给逐条处理。
fn batch_update_item(index: usize, item: &Value) -> Result<BatchUpdateItem, ApiError> {
    validate_batch_fields(index, item)?;
    serde_json::from_value(item.clone()).map_err(|error| {
        json_error(&error).with_details(field_details(
            &format!("items[{index}]"),
            &error.to_string(),
        ))
    })
}

fn validate_batch_fields(index: usize, item: &Value) -> Result<(), ApiError> {
    let path = format!("items[{index}].fields");
    let fields = match item.get("fields") {
        None => {
            return Err(ApiError::missing_field("元素缺少 fields")
                .with_details(field_details(&path, "必填")));
        }
        Some(Value::Object(fields)) => fields,
        Some(_) => {
            return Err(ApiError::invalid_field("fields 必须是对象")
                .with_details(field_details(&path, "必须是对象")));
        }
    };
    if fields.is_empty() {
        return Err(
            ApiError::unprocessable(ErrorCode::InvalidField, "fields 不能为空")
                .with_details(field_details(&path, "至少包含一个字段")),
        );
    }
    if let Some(name) = fields
        .keys()
        .find(|name| !BATCHABLE_FIELDS.contains(&name.as_str()))
    {
        return Err(ApiError::unprocessable(
            ErrorCode::FieldNotBatchable,
            format!("字段 {name} 不允许批量修改，可修改的字段:{BATCHABLE_FIELDS:?}"),
        )
        .with_details(field_details(&format!("{path}.{name}"), "不在批量白名单内")));
    }
    Ok(())
}

fn update_one(
    engine: &Engine,
    app: &AppState,
    index: usize,
    item: BatchUpdateItem,
) -> BatchItemResult {
    let id = item.id;
    let outcome = charge_element(app).and_then(|()| {
        let episodes = match item.fields.episodes {
            Some(numbers) => Some(
                numbers
                    .into_iter()
                    .map(validate_episode)
                    .collect::<Result<Vec<_>, _>>()?,
            ),
            None => None,
        };
        let patch = UpdateTaskRequest {
            title: item.fields.title,
            episodes,
            ..UpdateTaskRequest::default()
        };
        let record = engine
            .state
            .get_task(&id)
            .map_err(ApiError::from)?
            .ok_or_else(|| ApiError::from_task(crate::state::TaskError::NotFound, &id))?;
        let (request, profile) = merge_update(&record.req, patch)?;
        engine
            .update_draft(&id, request, profile.as_deref())
            .map_err(|error| ApiError::from_task(error, &id))
    });
    match outcome {
        Ok(_) => batch_success(index, Some(id), StatusCode::OK),
        Err(error) => batch_failure(index, Some(id), error),
    }
}

/// `POST /api/v1/tasks/batch-delete`
pub async fn batch_delete(
    State(app): State<AppState>,
    headers: HeaderMap,
    RawBody(body): RawBody,
) -> Result<Response, ApiError> {
    let key = idempotency_key(&headers)?;
    idempotent(
        &app,
        "POST /api/v1/tasks/batch-delete",
        key,
        &body,
        || async {
            let items = parse_envelope(&body)?;
            let ids = collect_ids(&items)?;

            let limiter_app = app.clone();
            let results = app
                .blocking(move |engine| {
                    Ok(ids
                        .into_iter()
                        .enumerate()
                        .map(|(index, id)| delete_one(engine, &limiter_app, index, id))
                        .collect::<Vec<_>>())
                })
                .await?;
            finish_batch(results)
        },
    )
    .await
}

fn delete_one(engine: &Engine, app: &AppState, index: usize, id: String) -> BatchItemResult {
    match charge_element(app).and_then(|()| engine.delete_task(&id).map_err(ApiError::from)) {
        Ok(true) => batch_success(index, Some(id), StatusCode::NO_CONTENT),
        Ok(false) => {
            let error = ApiError::from_task(crate::state::TaskError::NotFound, &id);
            batch_failure(index, Some(id), error)
        }
        Err(error) => batch_failure(index, Some(id), error),
    }
}

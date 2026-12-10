//! 任务接口：创建、查询、重试、取消、候选确认与批量操作。

use std::{collections::HashSet, future::Future};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use tracing::info;

use guyu_api::UpdateTaskRequest;
pub use guyu_api::{Page, TaskRow as TaskView};
use guyu_core::{
    Candidate, EpisodeItem, ItemStatus, MediaKind, RunStatus, ScheduleStatus, TaskRequest,
    run_status,
};

use crate::{
    config::Config,
    engine::{Engine, StartFailure},
    state::{SortField, StoredResponse, TaskListQuery, TaskRecord},
};

use super::{
    ApiPath, AppState, QueryParams, RawBody,
    error::{ApiError, ErrorObject, field_details},
    idempotency_key, parse_json,
};

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 100;
const MAX_BATCH_ITEMS: usize = 100;
const MAX_TITLE_CHARS: usize = 200;
const MAX_EPISODE: u32 = 9999;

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
            title: record.req.title.clone(),
            episode: record.req.episode,
            episodes: record.req.episodes.clone(),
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
                "idempotency_key_reused",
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
    title: String,
    kind: Option<MediaKind>,
    episode: Option<u32>,
    episodes: Option<Vec<u32>>,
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
        return Err(ApiError::unprocessable("invalid_field", "title 不能为空")
            .with_details(field_details("title", "不能为空")));
    }
    if title.chars().count() > MAX_TITLE_CHARS {
        return Err(
            ApiError::unprocessable("invalid_field", "title 过长").with_details(field_details(
                "title",
                &format!("最多 {MAX_TITLE_CHARS} 个字符"),
            )),
        );
    }
    Ok(title.to_string())
}

fn validate_episode(episode: u32) -> Result<u32, ApiError> {
    if episode > MAX_EPISODE {
        return Err(ApiError::unprocessable(
            "episode_out_of_range",
            format!("episode 必须在 0 到 {MAX_EPISODE} 之间"),
        )
        .with_details(field_details("episode", "超出有效范围")));
    }
    Ok(episode)
}

fn normalize_episodes(
    episode: Option<u32>,
    episodes: Option<Vec<u32>>,
) -> Result<Vec<u32>, ApiError> {
    if episode.is_some() && episodes.is_some() {
        return Err(
            ApiError::unprocessable("invalid_field", "episode 和 episodes 只能填一个")
                .with_details(field_details("episodes", "与 episode 重复")),
        );
    }
    let mut numbers = Vec::new();
    if let Some(episode) = episode {
        numbers.push(validate_episode(episode)?);
    }
    if let Some(episodes) = episodes {
        if episodes.is_empty() {
            return Err(
                ApiError::unprocessable("invalid_field", "episodes 不能是空列表")
                    .with_details(field_details("episodes", "至少要有一集")),
            );
        }
        if episodes.len() > MAX_BATCH_ITEMS {
            return Err(ApiError::unprocessable(
                "invalid_field",
                format!("episodes 最多 {MAX_BATCH_ITEMS} 集"),
            )
            .with_details(field_details("episodes", "超出单次上限")));
        }
        for episode in episodes {
            numbers.push(validate_episode(episode)?);
        }
    }
    numbers.sort_unstable();
    numbers.dedup();
    Ok(numbers)
}

fn validate_create(
    create: TaskCreate,
    config: &Config,
) -> Result<(TaskRequest, Option<String>), ApiError> {
    let title = validate_title(&create.title)?;
    let episodes = normalize_episodes(create.episode, create.episodes)?;
    let kind = create.kind.unwrap_or_else(|| config.media_kind_for(&title));
    let force = create.force.unwrap_or(false);
    let episode = if episodes.len() == 1 {
        Some(episodes[0])
    } else {
        None
    };

    if let Some(url) = &create.share_url {
        let valid = url::Url::parse(url)
            .map(|parsed| matches!(parsed.scheme(), "http" | "https"))
            .unwrap_or(false);
        if !valid {
            return Err(ApiError::unprocessable(
                "invalid_field",
                "share_url 必须是 http 或 https 链接",
            )
            .with_details(field_details("share_url", "不是合法的 http(s) 链接")));
        }
    }
    if let Some(params) = &create.decision_params
        && serde_json::from_str::<Value>(params).is_err()
    {
        return Err(
            ApiError::unprocessable("invalid_field", "decision_params 必须是 JSON 字符串")
                .with_details(field_details("decision_params", "不是合法的 JSON")),
        );
    }
    if create
        .decision_strategy
        .as_deref()
        .is_some_and(|strategy| strategy.trim().is_empty())
    {
        return Err(
            ApiError::unprocessable("invalid_field", "decision_strategy 不能为空字符串")
                .with_details(field_details("decision_strategy", "不能为空")),
        );
    }

    Ok((
        TaskRequest {
            title,
            episode,
            episodes,
            kind,
            decision_strategy: create.decision_strategy,
            share_url: create.share_url,
            decision_params: create.decision_params,
            force,
        },
        create.profile,
    ))
}

/// 校验一份完整执行参数。创建、草稿编辑和开始前都走同一份校验。
fn validate_request(mut req: TaskRequest) -> Result<TaskRequest, ApiError> {
    req.title = validate_title(&req.title)?;
    if req.episodes.len() > MAX_BATCH_ITEMS {
        return Err(ApiError::unprocessable("invalid_field", "episodes 过多")
            .with_details(field_details("episodes", "超出单次上限")));
    }
    for episode in &req.episodes {
        validate_episode(*episode)?;
    }
    req.episodes.sort_unstable();
    req.episodes.dedup();
    if req.episodes.len() == 1 {
        req.episode = req.episodes.first().copied();
    } else if !req.episodes.is_empty() {
        req.episode = None;
    } else if let Some(episode) = req.episode {
        req.episodes = vec![episode];
    }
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
                "invalid_field",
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
                ApiError::unprocessable("invalid_field", format!("{error:#}"))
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
    match patch.episode {
        Some(None) => {
            req.episode = None;
            req.episodes.clear();
        }
        Some(Some(episode)) => {
            req.episode = Some(episode);
            req.episodes = vec![episode];
        }
        None => {}
    }
    if let Some(episodes) = patch.episodes {
        req.episodes = episodes;
        req.episode = None;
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
            let config = app
                .engine
                .config
                .read()
                .map_err(|_| ApiError::internal("读取生效配置失败"))?;
            let (request, profile) = validate_create(parse_json(&body)?, &config)?;
            (validate_request(request)?, profile)
        };
        let record = app
            .blocking(move |engine| {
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

fn encode_cursor(payload: &str) -> String {
    hex::encode(payload)
}

fn decode_cursor(cursor: &str) -> Option<String> {
    String::from_utf8(hex::decode(cursor).ok()?).ok()
}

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
                    "episode_exists" => ApiError::conflict(rejected.code, rejected.message),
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

#[derive(Debug, Serialize)]
struct BatchItemResult {
    index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<String>,
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<ErrorObject>,
}

#[derive(Debug, Default, Serialize)]
struct BatchSummary {
    succeeded: usize,
    failed: usize,
    skipped: usize,
}

#[derive(Debug, Serialize)]
struct BatchResponse {
    results: Vec<BatchItemResult>,
    summary: BatchSummary,
}

impl BatchItemResult {
    fn success(index: usize, id: Option<String>, status: StatusCode) -> Self {
        Self {
            index,
            id,
            status: status.as_u16(),
            error: None,
        }
    }

    fn failure(index: usize, id: Option<String>, error: ApiError) -> Self {
        let status = error.status().as_u16();
        let retry_after = error.retry_after();
        let mut object = error.into_object();
        // 批量结果里没有响应头可放 Retry-After，改放进 details。
        if let Some(seconds) = retry_after {
            object.details = Some(serde_json::json!({ "retry_after": seconds }));
        }
        Self {
            index,
            id,
            status,
            error: Some(object),
        }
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
    Reply::json(StatusCode::OK, None, &BatchResponse { results, summary })
}

#[derive(Debug, Deserialize)]
struct BatchEnvelope {
    items: Vec<Value>,
}

/// 整个请求层面的检查：空、超限。
fn parse_envelope(body: &[u8]) -> Result<Vec<Value>, ApiError> {
    let envelope: BatchEnvelope = parse_json(body)?;
    if envelope.items.is_empty() {
        return Err(ApiError::unprocessable("invalid_field", "items 不能为空")
            .with_details(field_details("items", "至少需要 1 条")));
    }
    if envelope.items.len() > MAX_BATCH_ITEMS {
        return Err(ApiError::unprocessable(
            "batch_too_large",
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
                "duplicate_id",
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
                    "id_not_allowed",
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
            .map_err(|error| ApiError::unprocessable("invalid_field", error.to_string()))?;
        let config = engine
            .config
            .read()
            .map_err(|_| ApiError::internal("读取生效配置失败"))?;
        let (request, profile) = validate_create(create, &config)?;
        let request = validate_request(request)?;
        engine
            .create_draft(request, profile.as_deref())
            .map_err(ApiError::from)
    });
    match outcome {
        Ok(record) => BatchItemResult::success(index, Some(record.id), StatusCode::CREATED),
        Err(error) => BatchItemResult::failure(index, None, error),
    }
}

/// batch-update 允许改的字段。状态机字段不在其中，必须走 `/retry`、`/cancel`。
const BATCHABLE_FIELDS: [&str; 2] = ["title", "episode"];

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
            let items = parse_envelope(&body)?;
            let ids = collect_ids(&items)?;
            let mut fields = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                fields.push(batch_fields(index, item)?);
            }

            let limiter_app = app.clone();
            let results = app
                .blocking(move |engine| {
                    Ok(ids
                        .into_iter()
                        .zip(fields)
                        .enumerate()
                        .map(|(index, (id, fields))| {
                            update_one(engine, &limiter_app, index, id, &fields)
                        })
                        .collect::<Vec<_>>())
                })
                .await?;
            finish_batch(results)
        },
    )
    .await
}

fn batch_fields(index: usize, item: &Value) -> Result<Map<String, Value>, ApiError> {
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
        return Err(ApiError::unprocessable("invalid_field", "fields 不能为空")
            .with_details(field_details(&path, "至少包含一个字段")));
    }
    if let Some(name) = fields
        .keys()
        .find(|name| !BATCHABLE_FIELDS.contains(&name.as_str()))
    {
        return Err(ApiError::unprocessable(
            "field_not_batchable",
            format!("字段 {name} 不允许批量修改，可修改的字段:{BATCHABLE_FIELDS:?}"),
        )
        .with_details(field_details(&format!("{path}.{name}"), "不在批量白名单内")));
    }
    Ok(fields.clone())
}

fn update_one(
    engine: &Engine,
    app: &AppState,
    index: usize,
    id: String,
    fields: &Map<String, Value>,
) -> BatchItemResult {
    let outcome = charge_element(app).and_then(|()| {
        let patch = UpdateTaskRequest {
            title: match fields.get("title") {
                None => None,
                Some(Value::String(title)) => Some(title.clone()),
                Some(_) => {
                    return Err(ApiError::unprocessable(
                        "invalid_field",
                        "title 必须是字符串",
                    ));
                }
            },
            episode: match fields.get("episode") {
                None => None,
                Some(value) => {
                    let number = value
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            ApiError::unprocessable("invalid_field", "episode 必须是非负整数")
                        })?;
                    Some(Some(validate_episode(number)?))
                }
            },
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
        Ok(_) => BatchItemResult::success(index, Some(id), StatusCode::OK),
        Err(error) => BatchItemResult::failure(index, Some(id), error),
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
        Ok(true) => BatchItemResult::success(index, Some(id), StatusCode::NO_CONTENT),
        Ok(false) => {
            let error = ApiError::from_task(crate::state::TaskError::NotFound, &id);
            BatchItemResult::failure(index, Some(id), error)
        }
        Err(error) => BatchItemResult::failure(index, Some(id), error),
    }
}

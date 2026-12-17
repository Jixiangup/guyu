//! SQLite 状态：任务/候选/kv/幂等记录/webhook 注册（断点恢复 + 扩展 kv 隔离）。
//!
//! 所有对外状态转换（取消、重试、确认候选、改字段）都在一次持锁内完成「检查 + 写入」，
//! 并发请求因此先到先得，后到者拿到明确的 [`TaskError`]，不会出现两个调用方都认为自己成功。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params, types::Value};

use guyu_api::{CandidateAttempt, MetadataStatus, TaskActions, TaskMetadata, TransferInfo};
use guyu_core::{
    Candidate, CloudFile, DownloadedFile, EpisodeItem, Grant, ItemStatus, MediaKind, Profile,
    PublishedFile, RunStatus, ScheduleStatus, TaskRequest, episode_ref, run_status,
    split_season_suffix,
};

/// 任务记录（含对外展示用的时间戳）。
#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub id: String,
    pub req: TaskRequest,
    /// 记下的调度事实。对外的 `partial` 不在这里，读的时候用 [`run_status`] 汇总。
    pub schedule: ScheduleStatus,
    pub progress: u8,
    pub message: Option<String>,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<String>,
    pub error: Option<String>,
    /// 创建时间，Unix epoch 毫秒
    pub created_at: i64,
    /// 最近更新时间，Unix epoch 毫秒
    pub updated_at: i64,
    /// 创建时保存的方案，供执行、断点恢复和重试使用。
    pub profile: Profile,
    /// 当前步骤在方案中的下标，从零开始。旧任务可能只有扩展名。
    pub step_index: Option<usize>,
    /// 最近一个已经保存产物的方案步骤下标，从零开始。
    pub completed_step: Option<usize>,
    /// 方案里当前这一步的扩展名。没有推进到具体步骤时为空。
    pub step: Option<String>,
    /// 当前扩展在 manifest 中声明的展示名。
    pub step_label: Option<String>,
    /// 每一集的状态。没有分集时为空。
    pub items: Vec<EpisodeItem>,
    /// 转存得到的云端路径。下载续跑用它，不再重做转存。
    pub files: Vec<CloudFile>,
    /// 下载得到的暂存文件。整理续跑用它，不再重新下载。
    pub local_files: Vec<DownloadedFile>,
    /// 发布步骤返回的媒体库文件，通知与断点恢复用。
    pub published_files: Vec<PublishedFile>,
    /// worker 第一次领取这条任务的时间。跨重启保留，用来判断任务是否真的执行过。
    pub first_claimed_at: Option<i64>,
    /// 取消来源。只有「取消排队」取消的任务才允许转回草稿。
    pub cancel_source: Option<CancelSource>,
    /// 展示用媒体元数据。
    pub metadata: TaskMetadata,
    /// 产生当前元数据结果的那次输入版本。
    pub metadata_version: String,
    /// 候选尝试与换源记录，按时间升序。
    pub attempts: Vec<CandidateAttempt>,
    /// `chosen` 的来源：自动决策还是人工确认。
    pub chosen_source: Option<ChoiceSource>,
    /// 当前执行轮次；重试时递增，用来区分本轮尝试与历史记录。
    pub attempt_round: u32,
    /// 最近一次文件传输的结构化信息，随任务快照一起下发。
    pub transfer: Option<TransferInfo>,
}

/// 候选选择的来源。人工选择的候选失败时回到选择，自动选择的按换源处理。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChoiceSource {
    /// 决策扩展自动选定。
    Auto,
    /// 用户通过确认接口选定。
    User,
}

impl ChoiceSource {
    /// 写入数据库的字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            ChoiceSource::Auto => "auto",
            ChoiceSource::User => "user",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(ChoiceSource::Auto),
            "user" => Some(ChoiceSource::User),
            _ => None,
        }
    }
}

/// 任务被取消的来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelSource {
    /// 用户取消了从未被领取的排队任务，可以转回草稿。
    Unqueued,
    /// 普通取消（运行中取消或已执行过的任务取消）。
    Cancelled,
}

impl CancelSource {
    /// 写入数据库的字符串。
    pub fn as_str(self) -> &'static str {
        match self {
            CancelSource::Unqueued => "unqueued",
            CancelSource::Cancelled => "cancelled",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        match value {
            "unqueued" => Some(CancelSource::Unqueued),
            "cancelled" => Some(CancelSource::Cancelled),
            _ => None,
        }
    }
}

impl TaskRecord {
    /// 任务是否已经被 worker 领取过。跨重启/重试都保留。
    pub fn claimed(&self) -> bool {
        self.first_claimed_at.is_some()
    }

    /// 本轮执行里已经尝试过的候选 ID。
    pub fn attempted_this_round(&self) -> Vec<String> {
        self.attempts
            .iter()
            .filter(|attempt| attempt.is_round(self.attempt_round))
            .map(|attempt| attempt.candidate_id.clone())
            .collect()
    }

    /// 宿主允许的操作。界面与客户端都按这里展示按钮，不各自推导状态。
    pub fn actions(&self) -> TaskActions {
        let claimed = self.claimed();
        TaskActions {
            edit: self.schedule == ScheduleStatus::Draft,
            start: self.schedule == ScheduleStatus::Draft,
            copy: true,
            unqueue: self.schedule == ScheduleStatus::Queued && !claimed,
            revert_to_draft: self.schedule == ScheduleStatus::Cancelled
                && !claimed
                && self.cancel_source == Some(CancelSource::Unqueued),
        }
    }
}

/// 方案一步执行完成后要与位置一起提交的产物。
pub enum TaskStepOutput {
    /// 搜索或校验返回的候选。
    Candidates(Vec<Candidate>),
    /// 决策选中的候选标识。
    Choice(String),
    /// 转存得到的云端文件。
    RemoteFiles(Vec<CloudFile>),
    /// 下载得到的暂存文件。
    LocalFiles(Vec<DownloadedFile>),
    /// 已发布的媒体库文件。
    LibraryFiles(Vec<PublishedFile>),
    /// 通知步骤使用的媒体库文件，也可能来自宿主整理。
    Indexed(Vec<PublishedFile>),
}

/// 状态转换被拒绝的原因。HTTP 层把它们映射成 404 / 409，不同变体对应不同的错误码。
#[derive(Debug)]
pub enum TaskError {
    /// 任务不存在、已被软删除，或 id 不是合法的任务标识
    NotFound,
    /// 任务正在执行，当前操作不允许
    Running,
    /// 任务已结束，当前操作不允许
    Finished,
    /// 只有 failed 和已结束的 partial 任务可以重试。保持 HTTP 错误码 `task_not_failed`。
    NotFailed,
    /// 只有 deciding 阶段可以确认候选
    NotDeciding,
    /// 已有客户端选定了候选
    AlreadyChosen,
    /// 候选 id 不在任务的候选列表里
    CandidateNotFound,
    /// 任务不是草稿，执行参数已锁定
    NotDraft,
    /// 任务从未入队或当前状态不允许取消排队
    NotQueued,
    /// 任务已经被 worker 领取，不能再取消排队
    Claimed,
    /// 任务不是「取消排队」取消的，不能转回草稿
    NotRevertible,
    /// 草稿仍引用了不存在的方案
    ProfileNotFound(String),
    /// 数据库或序列化故障，细节只进日志
    Storage(anyhow::Error),
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TaskError::NotFound => write!(f, "任务不存在"),
            TaskError::Running => write!(f, "任务正在执行"),
            TaskError::Finished => write!(f, "任务已结束或已取消"),
            TaskError::NotFailed => write!(f, "只有失败或部分成功的终态任务可以重试"),
            TaskError::NotDeciding => write!(f, "任务不在决策阶段"),
            TaskError::AlreadyChosen => write!(f, "任务已选定候选"),
            TaskError::CandidateNotFound => write!(f, "候选不在任务的候选列表里"),
            TaskError::NotDraft => write!(f, "任务不是草稿，执行参数已锁定"),
            TaskError::NotQueued => write!(f, "任务不在排队中，不能取消排队"),
            TaskError::Claimed => write!(f, "任务已经被 worker 领取，不能取消排队"),
            TaskError::NotRevertible => write!(f, "只有取消排队且从未执行的任务能转回草稿"),
            TaskError::ProfileNotFound(name) => write!(f, "方案 {name} 不存在"),
            TaskError::Storage(error) => write!(f, "状态存储失败:{error:#}"),
        }
    }
}

impl std::error::Error for TaskError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            TaskError::Storage(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl From<anyhow::Error> for TaskError {
    fn from(error: anyhow::Error) -> Self {
        TaskError::Storage(error)
    }
}

impl From<rusqlite::Error> for TaskError {
    fn from(error: rusqlite::Error) -> Self {
        TaskError::Storage(anyhow::Error::new(error).context("状态数据库操作失败"))
    }
}

/// 任务列表可排序的字段。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortField {
    CreatedAt,
    UpdatedAt,
}

/// 列表查询。`after` 是上一页最后一条的 `(排序字段值, 内部主键)`，用来做键集分页。
#[derive(Debug, Clone)]
pub struct TaskListQuery {
    /// 对外状态。`partial` 表示分集有成功也有失败。
    pub status: Option<RunStatus>,
    pub title_contains: Option<String>,
    pub sort: SortField,
    pub descending: bool,
    pub after: Option<(i64, i64)>,
    pub limit: usize,
}

/// 幂等记录里保存的首次响应。
#[derive(Debug, Clone)]
pub struct StoredResponse {
    /// 首次请求体的 sha256，用来识别「同键不同请求」
    pub fingerprint: String,
    pub status: u16,
    pub location: Option<String>,
    pub body: String,
}

/// 幂等键的有效期：24 小时。
pub const IDEMPOTENCY_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// 运行时注册的 webhook 目标。
#[derive(Debug, Clone)]
pub struct WebhookRecord {
    pub id: String,
    pub url: String,
    pub secret: String,
    pub created_at: i64,
}

pub struct State {
    conn: Mutex<Connection>,
}

const DEFAULT_PROFILE_YAML: &str = "\
name: 默认
steps:
  - search-pansou
  - validator-pansou
  - decider-user-choice
  - transfer-quark
  - downloader-openlist
  - notifier-jellyfin
";

fn seed_default_profile(conn: &Connection) -> Result<()> {
    let exists = conn
        .query_row(
            "SELECT COUNT(*) FROM profile WHERE is_default = 1",
            [],
            |row| row.get::<_, i64>(0),
        )
        .context("检查默认方案失败")?;
    if exists > 0 {
        return Ok(());
    }
    let profile =
        Profile::parse(DEFAULT_PROFILE_YAML).map_err(|error| anyhow::anyhow!("{error}"))?;
    let body = serde_yaml::to_string(&profile).context("序列化默认方案失败")?;
    conn.execute(
        "INSERT INTO profile(name, body, is_default) VALUES(?1, ?2, 1)",
        params![profile.name, body],
    )
    .context("写入默认方案失败")?;
    Ok(())
}

/// 当前时间，Unix epoch 毫秒。
pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

const TASK_COLUMNS: &str = "id, req_json, stage, progress, message, candidates_json, chosen, error, created_at, updated_at, step, items_json, schedule, files_json, local_json, profile_yaml, step_index, completed_step, published_json, step_label, first_claimed_at, cancel_source, metadata_status, metadata_json, metadata_version, attempts_json, chosen_source, attempt_round, transfer_json";

const DEFAULT_PROFILE_BODY: &str =
    "SELECT body FROM profile WHERE is_default = 1 ORDER BY name LIMIT 1";

/// 与 [`run_status`] 一致：只有已结束且未取消的任务可以派生 partial。
const SPLIT_ITEMS_SQL: &str = "schedule IN ('done', 'failed')
    AND items_json LIKE '%\"status\":\"done\"%' AND items_json LIKE '%\"status\":\"failed\"%'";

/// 对外任务 id 必须是规范的十进制数字串，避免 `042`、`+42` 这类别名指向同一任务。
fn parse_id(id: &str) -> Option<i64> {
    let value: i64 = id.parse().ok()?;
    (value.to_string() == id).then_some(value)
}

fn status_condition(status: RunStatus) -> String {
    match status {
        RunStatus::Partial => format!("({SPLIT_ITEMS_SQL})"),
        RunStatus::Draft => schedule_column(ScheduleStatus::Draft),
        RunStatus::Queued => schedule_column(ScheduleStatus::Queued),
        RunStatus::Running => schedule_column(ScheduleStatus::Running),
        RunStatus::Parked => schedule_column(ScheduleStatus::Parked),
        RunStatus::Done => schedule_column(ScheduleStatus::Done),
        RunStatus::Failed => schedule_column(ScheduleStatus::Failed),
        RunStatus::Cancelled => schedule_column(ScheduleStatus::Cancelled),
    }
}

fn schedule_column(schedule: ScheduleStatus) -> String {
    format!(
        "schedule = '{}' AND NOT ({SPLIT_ITEMS_SQL})",
        schedule.as_str()
    )
}

fn record_matches_status(record: &TaskRecord, status: RunStatus) -> bool {
    run_status(record.schedule, &record.items) == status
}

fn pending_items(episodes: &[u32]) -> Vec<EpisodeItem> {
    episodes
        .iter()
        .map(|episode| EpisodeItem {
            episode: *episode,
            status: ItemStatus::Pending,
            error: None,
        })
        .collect()
}

fn settle_items(
    conn: &Connection,
    id: i64,
    schedule: ScheduleStatus,
    error: Option<&str>,
) -> Result<(), TaskError> {
    if !schedule.is_terminal() {
        return Ok(());
    }
    let raw: String =
        conn.query_row("SELECT items_json FROM tasks WHERE id = ?1", [id], |row| {
            row.get(0)
        })?;
    let mut items: Vec<EpisodeItem> = serde_json::from_str(&raw).context("分集状态反序列化失败")?;
    for item in &mut items {
        match schedule {
            ScheduleStatus::Done if item.status != ItemStatus::Failed => {
                item.status = ItemStatus::Done;
                item.error = None;
            }
            ScheduleStatus::Failed | ScheduleStatus::Cancelled
                if item.status != ItemStatus::Done =>
            {
                item.status = ItemStatus::Failed;
                if item.error.is_none() {
                    item.error = error.map(str::to_string);
                }
            }
            _ => {}
        }
    }
    let items_json = serde_json::to_string(&items).context("分集状态序列化失败")?;
    conn.execute(
        "UPDATE tasks SET items_json = ?2 WHERE id = ?1",
        params![id, items_json],
    )?;
    Ok(())
}

/// 把本步产出的文件并入已保存的清单。
///
/// 续跑时下载/发布只处理剩下的分集，若用本步结果整列覆盖，已完成分集的产物就会丢掉，
/// 后面的 `scope_files` 会因为「没有目标集」失败。按主键去重后追加即可。
fn merge_artifacts<T, F>(
    conn: &Connection,
    id: i64,
    column: &str,
    incoming: &[T],
    key: F,
) -> Result<String, TaskError>
where
    T: Clone + serde::Serialize + serde::de::DeserializeOwned,
    F: Fn(&T) -> &str,
{
    let raw: String = conn.query_row(
        &format!("SELECT {column} FROM tasks WHERE id = ?1"),
        [id],
        |row| row.get(0),
    )?;
    let mut merged: Vec<T> = serde_json::from_str(&raw).unwrap_or_default();
    for item in incoming {
        let item_key = key(item);
        merged.retain(|existing| key(existing) != item_key);
        merged.push(item.clone());
    }
    let encoded = serde_json::to_string(&merged).context("产物序列化失败")?;
    Ok(encoded)
}

fn record_from_row(row: &rusqlite::Row<'_>) -> Result<TaskRecord> {
    let row_id: i64 = row.get(0)?;
    let req_json: String = row.get(1)?;
    let progress: i64 = row.get(3)?;
    let candidates_json: String = row.get(5)?;
    let schedule_text: String = row.get(12)?;
    let schedule = ScheduleStatus::parse(&schedule_text)
        .ok_or_else(|| anyhow::anyhow!("任务 {row_id} 的调度状态无法识别:{schedule_text}"))?;
    let profile_yaml: String = row.get(15)?;
    let profile = Profile::parse(&profile_yaml)
        .map_err(|error| anyhow::anyhow!("任务 {row_id} 的方案快照无法解析:{error}"))?;

    let req: TaskRequest = serde_json::from_str(&req_json).with_context(|| {
        format!(
            "任务 {row_id} 的请求数据无法按当前契约解析；旧版本可能使用了已删除的字段或枚举值（例如 episode 字段、kind 的 tv/anime），需先备份状态库并迁移到当前字段后再启动（数据迁移需要维护者授权）"
        )
    })?;

    Ok(TaskRecord {
        id: row_id.to_string(),
        req,
        schedule,
        progress: progress.clamp(0, 100) as u8,
        message: row.get(4)?,
        candidates: serde_json::from_str(&candidates_json).context("候选反序列化失败")?,
        chosen: row.get(6)?,
        error: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        step: row.get(10)?,
        step_label: row.get(19)?,
        items: serde_json::from_str(&row.get::<_, String>(11)?).context("分集状态反序列化失败")?,
        files: serde_json::from_str(&row.get::<_, String>(13)?).context("云端文件反序列化失败")?,
        local_files: serde_json::from_str(&row.get::<_, String>(14)?)
            .context("本机文件反序列化失败")?,
        profile,
        step_index: row.get(16)?,
        completed_step: row.get(17)?,
        published_files: serde_json::from_str(&row.get::<_, String>(18)?)
            .context("已发布文件反序列化失败")?,
        first_claimed_at: row.get(20)?,
        cancel_source: row
            .get::<_, Option<String>>(21)?
            .as_deref()
            .and_then(CancelSource::parse),
        metadata: serde_json::from_str(&row.get::<_, String>(23)?)
            .context("任务元数据反序列化失败")?,
        metadata_version: row.get(24)?,
        attempts: serde_json::from_str(&row.get::<_, String>(25)?)
            .context("候选尝试记录反序列化失败")?,
        chosen_source: row
            .get::<_, Option<String>>(26)?
            .as_deref()
            .and_then(ChoiceSource::parse),
        attempt_round: row.get::<_, i64>(27)?.clamp(0, i64::from(u32::MAX)) as u32,
        transfer: serde_json::from_str(&row.get::<_, String>(28)?)
            .context("传输进度反序列化失败")?,
    })
}

fn get_task_record(conn: &Connection, id: i64) -> Result<Option<TaskRecord>> {
    let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1 AND deleted_at IS NULL");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([id])?;
    rows.next()?.map(record_from_row).transpose()
}

impl State {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).context("无法创建状态目录")?;
        let conn = Connection::open(dir.join("guyu.db")).context("无法打开状态数据库")?;
        Self::init(conn)
    }

    /// 内存数据库，进程退出即丢弃。
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("无法打开内存状态数据库")?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS kv (
                k TEXT PRIMARY KEY,
                v TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS tasks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                req_json TEXT NOT NULL,
                stage TEXT NOT NULL DEFAULT 'queued',
                progress INTEGER NOT NULL DEFAULT 0,
                message TEXT,
                candidates_json TEXT NOT NULL DEFAULT '[]',
                chosen TEXT,
                error TEXT,
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                deleted_at INTEGER,
                step TEXT,
                items_json TEXT NOT NULL DEFAULT '[]',
                schedule TEXT NOT NULL DEFAULT 'queued',
                files_json TEXT NOT NULL DEFAULT '[]',
                local_json TEXT NOT NULL DEFAULT '[]',
                profile_yaml TEXT NOT NULL,
                step_index INTEGER,
                step_label TEXT,
                completed_step INTEGER,
                published_json TEXT NOT NULL DEFAULT '[]'
            );
            CREATE TABLE IF NOT EXISTS idempotency (
                scope TEXT NOT NULL,
                key TEXT NOT NULL,
                fingerprint TEXT NOT NULL,
                status INTEGER NOT NULL,
                location TEXT,
                body TEXT NOT NULL,
                created_at INTEGER NOT NULL,
                PRIMARY KEY (scope, key)
            );
            CREATE TABLE IF NOT EXISTS webhooks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                url TEXT NOT NULL,
                secret TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS config (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS extension_setting (
                extension TEXT NOT NULL,
                key TEXT NOT NULL,
                value TEXT NOT NULL,
                PRIMARY KEY (extension, key)
            );
            CREATE TABLE IF NOT EXISTS extension_grant (
                extension TEXT NOT NULL,
                capability TEXT NOT NULL,
                granted INTEGER NOT NULL,
                hosts TEXT NOT NULL,
                PRIMARY KEY (extension, capability)
            );
            CREATE TABLE IF NOT EXISTS profile (
                name TEXT PRIMARY KEY,
                body TEXT NOT NULL,
                is_default INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS media (
                id TEXT PRIMARY KEY,
                source TEXT NOT NULL,
                kind TEXT NOT NULL,
                external_id TEXT NOT NULL,
                title TEXT NOT NULL,
                original_title TEXT,
                year INTEGER,
                overview TEXT,
                poster_url TEXT,
                backdrop_url TEXT,
                categories TEXT NOT NULL DEFAULT '[]',
                director TEXT,
                writers TEXT,
                cast_json TEXT NOT NULL DEFAULT '[]',
                created_at INTEGER NOT NULL,
                updated_at INTEGER NOT NULL,
                UNIQUE(source, kind, external_id)
            );
            CREATE TABLE IF NOT EXISTS media_season (
                media_id TEXT NOT NULL,
                number INTEGER NOT NULL,
                episode_count INTEGER NOT NULL,
                air_date TEXT,
                aired TEXT NOT NULL DEFAULT '[]',
                episodes_json TEXT NOT NULL DEFAULT '[]',
                PRIMARY KEY (media_id, number)
            );
            ",
        )
        .context("初始化状态表失败")?;
        seed_default_profile(&conn)?;

        // 旧版本建的 tasks 表没有软删除列，CREATE TABLE IF NOT EXISTS 不会补上。
        let has_deleted_at = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'deleted_at'")?
            .exists([])?;
        if !has_deleted_at {
            conn.execute("ALTER TABLE tasks ADD COLUMN deleted_at INTEGER", [])
                .context("为 tasks 表补充 deleted_at 列失败")?;
        }
        let has_step = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'step'")?
            .exists([])?;
        if !has_step {
            conn.execute("ALTER TABLE tasks ADD COLUMN step TEXT", [])
                .context("为 tasks 表补充 step 列失败")?;
        }
        let has_items = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'items_json'")?
            .exists([])?;
        if !has_items {
            conn.execute(
                "ALTER TABLE tasks ADD COLUMN items_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .context("为 tasks 表补充 items_json 列失败")?;
        }
        let has_episodes = conn
            .prepare(
                "SELECT 1 FROM pragma_table_info('media_season') WHERE name = 'episodes_json'",
            )?
            .exists([])?;
        if !has_episodes {
            conn.execute(
                "ALTER TABLE media_season ADD COLUMN episodes_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .context("为 media_season 表补充 episodes_json 列失败")?;
        }
        let has_schedule = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'schedule'")?
            .exists([])?;
        if !has_schedule {
            conn.execute(
                "ALTER TABLE tasks ADD COLUMN schedule TEXT NOT NULL DEFAULT 'queued'",
                [],
            )
            .context("为 tasks 表补充 schedule 列失败")?;
            // 补列之前，等待选择只写在 message 里。只在这一次把旧行抄进 schedule，之后不再读消息。
            conn.execute(
                "UPDATE tasks SET schedule = CASE
                    WHEN stage = 'queued' THEN 'queued'
                    WHEN stage = 'done' THEN 'done'
                    WHEN stage = 'failed' THEN 'failed'
                    WHEN stage = 'cancelled' THEN 'cancelled'
                    WHEN stage = 'deciding' AND IFNULL(message, '') LIKE '%等%' THEN 'parked'
                    ELSE 'running'
                 END",
                [],
            )
            .context("回填任务调度状态失败")?;
        }
        let has_files = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'files_json'")?
            .exists([])?;
        if !has_files {
            conn.execute(
                "ALTER TABLE tasks ADD COLUMN files_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .context("为 tasks 表补充 files_json 列失败")?;
        }
        let has_local = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'local_json'")?
            .exists([])?;
        if !has_local {
            conn.execute(
                "ALTER TABLE tasks ADD COLUMN local_json TEXT NOT NULL DEFAULT '[]'",
                [],
            )
            .context("为 tasks 表补充 local_json 列失败")?;
        }

        for (column, definition) in [
            ("profile_yaml", "TEXT"),
            ("step_index", "INTEGER"),
            ("step_label", "TEXT"),
            ("completed_step", "INTEGER"),
            ("published_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("first_claimed_at", "INTEGER"),
            ("cancel_source", "TEXT"),
            ("metadata_status", "TEXT NOT NULL DEFAULT 'idle'"),
            ("metadata_json", "TEXT NOT NULL DEFAULT '{}'"),
            ("metadata_version", "TEXT NOT NULL DEFAULT ''"),
            ("attempts_json", "TEXT NOT NULL DEFAULT '[]'"),
            ("chosen_source", "TEXT"),
            ("attempt_round", "INTEGER NOT NULL DEFAULT 0"),
            ("transfer_json", "TEXT NOT NULL DEFAULT 'null'"),
        ] {
            let exists = conn
                .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = ?1")?
                .exists([column])?;
            if !exists {
                conn.execute(
                    &format!("ALTER TABLE tasks ADD COLUMN {column} {definition}"),
                    [],
                )
                .with_context(|| format!("为 tasks 表补充 {column} 列失败"))?;
            }
        }
        // 媒体表是在演职员之前建的，已有库需要补这三列。
        for (column, definition) in [
            ("backdrop_url", "TEXT"),
            ("director", "TEXT"),
            ("writers", "TEXT"),
            ("cast_json", "TEXT NOT NULL DEFAULT '[]'"),
        ] {
            let exists = conn
                .prepare("SELECT 1 FROM pragma_table_info('media') WHERE name = ?1")?
                .exists([column])?;
            if !exists {
                conn.execute(
                    &format!("ALTER TABLE media ADD COLUMN {column} {definition}"),
                    [],
                )
                .with_context(|| format!("为 media 表补充 {column} 列失败"))?;
            }
        }
        conn.execute(
            &format!("UPDATE tasks SET profile_yaml = ({DEFAULT_PROFILE_BODY}) WHERE profile_yaml IS NULL"),
            [],
        )
        .context("回填旧任务的方案快照失败")?;

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// 持锁期间不要 `.await`。连接在 panic 后仍然可用，因此忽略锁中毒。
    pub fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ---------- kv（宿主 + 扩展，键带扩展名前缀） ----------

    pub fn kv_get(&self, key: &str) -> Option<String> {
        self.conn()
            .query_row("SELECT v FROM kv WHERE k = ?1", [key], |r| r.get(0))
            .ok()
    }

    pub fn kv_set(&self, key: &str, value: &str) -> Result<()> {
        self.conn()
            .execute(
                "INSERT INTO kv(k, v) VALUES(?1, ?2)
                 ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                [key, value],
            )
            .context("kv 写入失败")?;
        Ok(())
    }

    pub fn kv_delete(&self, key: &str) -> Result<()> {
        self.conn()
            .execute("DELETE FROM kv WHERE k = ?1", [key])
            .context("kv 删除失败")?;
        Ok(())
    }

    // ---------- config（设置页保存的宿主配置） ----------

    /// 读全部已保存配置；空值不会落库（清空即删除），所以不会有空字符串条目。
    pub fn config_all(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn();
        let mut statement = conn
            .prepare("SELECT key, value FROM config")
            .context("准备读取配置失败")?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .context("查询配置失败")?;

        let mut values = HashMap::new();
        for row in rows {
            let (key, value) = row.context("读取配置行失败")?;
            values.insert(key, value);
        }
        Ok(values)
    }

    /// 批量保存配置：非空值 upsert，空值删除对应条目（回到未配置状态）。
    pub fn config_set(&self, values: &HashMap<String, String>) -> Result<()> {
        let conn = self.conn();
        for (key, value) in values {
            if value.is_empty() {
                conn.execute("DELETE FROM config WHERE key = ?1", [key])
                    .context("删除配置失败")?;
            } else {
                conn.execute(
                    "INSERT INTO config(key, value) VALUES(?1, ?2)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![key, value],
                )
                .context("保存配置失败")?;
            }
        }
        Ok(())
    }

    /// 读某个扩展保存在宿主里的配置。空表表示还没填。
    pub fn extension_settings(&self, extension: &str) -> Result<HashMap<String, String>> {
        let conn = self.conn();
        let mut statement = conn
            .prepare("SELECT key, value FROM extension_setting WHERE extension = ?1")
            .context("准备读取扩展配置失败")?;
        let rows = statement
            .query_map([extension], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .context("查询扩展配置失败")?;
        let mut values = HashMap::new();
        for row in rows {
            let (key, value) = row.context("读取扩展配置行失败")?;
            values.insert(key, value);
        }
        Ok(values)
    }

    /// 保存某个扩展的配置。空值删除该字段。
    pub fn extension_settings_set(
        &self,
        extension: &str,
        values: &HashMap<String, String>,
    ) -> Result<()> {
        let conn = self.conn();
        for (key, value) in values {
            if value.is_empty() {
                conn.execute(
                    "DELETE FROM extension_setting WHERE extension = ?1 AND key = ?2",
                    params![extension, key],
                )
                .context("删除扩展配置失败")?;
            } else {
                conn.execute(
                    "INSERT INTO extension_setting(extension, key, value) VALUES(?1, ?2, ?3)
                     ON CONFLICT(extension, key) DO UPDATE SET value = excluded.value",
                    params![extension, key, value],
                )
                .context("保存扩展配置失败")?;
            }
        }
        Ok(())
    }

    /// 原子替换扩展在宿主内保存的全部配置。
    pub fn extension_settings_replace(
        &self,
        extension: &str,
        values: &HashMap<String, String>,
    ) -> Result<()> {
        let mut conn = self.conn();
        let transaction = conn.transaction().context("无法开始扩展配置更新")?;
        transaction
            .execute(
                "DELETE FROM extension_setting WHERE extension = ?1",
                [extension],
            )
            .context("清空扩展配置失败")?;
        for (key, value) in values.iter().filter(|(_, value)| !value.is_empty()) {
            transaction
                .execute(
                    "INSERT INTO extension_setting(extension, key, value) VALUES(?1, ?2, ?3)",
                    params![extension, key, value],
                )
                .context("保存扩展配置失败")?;
        }
        transaction.commit().context("提交扩展配置失败")
    }

    /// 读某个扩展已经批准的能力。
    pub fn grants_for(&self, extension: &str) -> Result<BTreeMap<String, Grant>> {
        let conn = self.conn();
        let mut statement = conn
            .prepare("SELECT capability, granted, hosts FROM extension_grant WHERE extension = ?1")
            .context("准备读取能力批准失败")?;
        let rows = statement
            .query_map([extension], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .context("查询能力批准失败")?;
        let mut grants = BTreeMap::new();
        for row in rows {
            let (capability, granted, hosts) = row.context("读取能力批准行失败")?;
            let hosts: Vec<String> =
                serde_json::from_str(&hosts).context("能力批准的域名列表无法解析")?;
            grants.insert(
                capability,
                Grant {
                    granted: granted != 0,
                    hosts,
                },
            );
        }
        Ok(grants)
    }

    /// 整体替换某个扩展的能力批准。没出现在 `grants` 里的能力会被删掉。
    pub fn grants_replace(&self, extension: &str, grants: &BTreeMap<String, Grant>) -> Result<()> {
        let mut conn = self.conn();
        let transaction = conn.transaction().context("无法开始能力批准更新")?;
        transaction
            .execute(
                "DELETE FROM extension_grant WHERE extension = ?1",
                [extension],
            )
            .context("清空能力批准失败")?;
        for (capability, grant) in grants {
            let hosts = serde_json::to_string(&grant.hosts).context("序列化批准域名失败")?;
            transaction
                .execute(
                    "INSERT INTO extension_grant(extension, capability, granted, hosts)
                 VALUES(?1, ?2, ?3, ?4)",
                    params![extension, capability, i64::from(grant.granted), hosts],
                )
                .context("保存能力批准失败")?;
        }
        transaction.commit().context("提交能力批准失败")
    }

    /// 保存一项能力批准。`hosts` 只对 `http.fetch` 有意义。
    pub fn grant_set(&self, extension: &str, capability: &str, grant: &Grant) -> Result<()> {
        let hosts = serde_json::to_string(&grant.hosts).context("序列化批准域名失败")?;
        self.conn()
            .execute(
                "INSERT INTO extension_grant(extension, capability, granted, hosts)
                 VALUES(?1, ?2, ?3, ?4)
                 ON CONFLICT(extension, capability) DO UPDATE SET
                   granted = excluded.granted,
                   hosts = excluded.hosts",
                params![extension, capability, i64::from(grant.granted), hosts],
            )
            .context("保存能力批准失败")?;
        Ok(())
    }

    /// 保存方案。`make_default` 为真时，清掉其它方案的默认标记。
    pub fn save_profile(&self, profile: &Profile, make_default: bool) -> Result<()> {
        let body = serde_yaml::to_string(profile).context("序列化方案失败")?;
        let conn = self.conn();
        if make_default {
            conn.execute("UPDATE profile SET is_default = 0", [])
                .context("清除默认方案标记失败")?;
        }
        conn.execute(
            "INSERT INTO profile(name, body, is_default) VALUES(?1, ?2, ?3)
             ON CONFLICT(name) DO UPDATE SET body = excluded.body, is_default = excluded.is_default",
            params![profile.name, body, i64::from(make_default)],
        )
        .context("保存方案失败")?;
        Ok(())
    }

    /// 按名字读取方案。不存在时返回 `None`，正文损坏时返回错误。
    pub fn load_profile(&self, name: &str) -> Result<Option<Profile>> {
        let body = self
            .conn()
            .query_row("SELECT body FROM profile WHERE name = ?1", [name], |row| {
                row.get::<_, String>(0)
            })
            .optional()
            .context("读取方案失败")?;
        body.map(|body| Profile::parse(&body).map_err(|error| anyhow::anyhow!("{error}")))
            .transpose()
            .context("方案正文无法解析")
    }

    /// 当前默认方案。还没有保存过时返回 `None`。
    pub fn default_profile(&self) -> Result<Option<Profile>> {
        let body = self
            .conn()
            .query_row(DEFAULT_PROFILE_BODY, [], |row| row.get::<_, String>(0))
            .optional()
            .context("读取默认方案失败")?;
        body.map(|body| Profile::parse(&body).map_err(|error| anyhow::anyhow!("{error}")))
            .transpose()
            .context("默认方案无法解析")
    }

    // ---------- 任务 ----------

    /// 保存一条草稿。草稿只落库，不入队、不唤醒 worker。
    ///
    /// `profile_name` 为空时使用当前默认方案，并在任务上保存方案快照。
    pub fn create_task(&self, req: &TaskRequest, profile_name: Option<&str>) -> Result<String> {
        let req_json = serde_json::to_string(req).context("任务序列化失败")?;
        let items_json =
            serde_json::to_string(&pending_items(&req.episodes)).context("分集状态序列化失败")?;
        let now = now_ms();
        let conn = self.conn();
        let profile_yaml = match profile_name {
            Some(name) => conn
                .query_row("SELECT body FROM profile WHERE name = ?1", [name], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?
                .ok_or_else(|| anyhow::anyhow!("方案「{name}」不存在"))?,
            None => conn
                .query_row(DEFAULT_PROFILE_BODY, [], |row| row.get(0))
                .context("创建任务时读取默认方案失败")?,
        };
        conn.execute(
            "INSERT INTO tasks(req_json, stage, schedule, created_at, updated_at, items_json, profile_yaml)
             VALUES(?1, ?2, ?3, ?4, ?4, ?5, ?6)",
            params![
                req_json,
                ScheduleStatus::Draft.as_str(),
                ScheduleStatus::Draft.as_str(),
                now,
                items_json,
                profile_yaml,
            ],
        )
        .context("创建任务失败")?;
        Ok(conn.last_insert_rowid().to_string())
    }

    /// 整体替换草稿的执行参数。只允许草稿，入队后即锁定。
    ///
    /// 返回更新后的记录；`profile_name` 为空时保留当前方案快照。
    pub fn update_draft(
        &self,
        id: &str,
        req: &TaskRequest,
        profile_name: Option<&str>,
    ) -> Result<TaskRecord, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let req_json = serde_json::to_string(req).context("任务序列化失败")?;
        let items_json =
            serde_json::to_string(&pending_items(&req.episodes)).context("分集状态序列化失败")?;
        let mut conn = self.conn();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        if record.schedule != ScheduleStatus::Draft {
            return Err(TaskError::NotDraft);
        }
        match profile_name {
            Some(name) => {
                let body: String = transaction
                    .query_row("SELECT body FROM profile WHERE name = ?1", [name], |row| {
                        row.get(0)
                    })
                    .optional()?
                    .ok_or_else(|| TaskError::ProfileNotFound(name.to_string()))?;
                transaction.execute(
                    "UPDATE tasks SET req_json = ?2, items_json = ?3, profile_yaml = ?4,
                     updated_at = ?5 WHERE id = ?1",
                    params![id_num, req_json, items_json, body, now_ms()],
                )?;
            }
            None => {
                transaction.execute(
                    "UPDATE tasks SET req_json = ?2, items_json = ?3, updated_at = ?4 WHERE id = ?1",
                    params![id_num, req_json, items_json, now_ms()],
                )?;
            }
        }
        let updated = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        transaction.commit()?;
        Ok(updated)
    }

    /// 原子入队：草稿 → 排队中。重复调用返回当前排队记录；其他状态拒绝。
    pub fn start_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let mut conn = self.conn();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        match record.schedule {
            ScheduleStatus::Queued => {
                transaction.commit()?;
                return Ok(record);
            }
            ScheduleStatus::Draft => {}
            ScheduleStatus::Running | ScheduleStatus::Parked => {
                return Err(TaskError::Running);
            }
            ScheduleStatus::Done | ScheduleStatus::Failed | ScheduleStatus::Cancelled => {
                return Err(TaskError::Finished);
            }
        }
        transaction.execute(
            "UPDATE tasks SET stage = ?2, schedule = ?2, progress = 0, message = NULL,
             error = NULL, cancel_source = NULL, updated_at = ?3 WHERE id = ?1",
            params![id_num, ScheduleStatus::Queued.as_str(), now_ms()],
        )?;
        let queued = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        transaction.commit()?;
        Ok(queued)
    }

    /// 取消排队：只允许从未被领取的排队任务。成功取消后记录来源，允许转回草稿。
    pub fn unqueue_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let mut conn = self.conn();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        if record.schedule == ScheduleStatus::Cancelled
            && record.cancel_source == Some(CancelSource::Unqueued)
        {
            transaction.commit()?;
            return Ok(record);
        }
        if record.schedule == ScheduleStatus::Running {
            return Err(TaskError::Claimed);
        }
        if record.schedule == ScheduleStatus::Queued && record.claimed() {
            return Err(TaskError::Claimed);
        }
        if record.schedule != ScheduleStatus::Queued {
            return Err(match record.schedule {
                ScheduleStatus::Draft => TaskError::NotQueued,
                _ => TaskError::Finished,
            });
        }
        // 单条 UPDATE 在数据库层完成「检查 + 写入」：worker 的领取决赛在
        // `schedule = 'queued' AND first_claimed_at IS NULL` 上，先到先得。
        let changed = transaction.execute(
            "UPDATE tasks SET stage = 'cancelled', schedule = 'cancelled', cancel_source = 'unqueued',
             progress = 100, message = NULL, error = NULL, updated_at = ?2
             WHERE id = ?1 AND schedule = 'queued' AND first_claimed_at IS NULL",
            params![id_num, now_ms()],
        )?;
        if changed != 1 {
            // 输给了 worker：重新读一次，把真实状态交给调用方。
            let current = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
            return Err(
                if current.schedule == ScheduleStatus::Running || current.claimed() {
                    TaskError::Claimed
                } else {
                    TaskError::NotQueued
                },
            );
        }
        let cancelled = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        transaction.commit()?;
        Ok(cancelled)
    }

    /// 把「取消排队」取消的任务转回草稿。沿用任务 ID，执行参数重新可编辑。
    pub fn revert_to_draft(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let mut conn = self.conn();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        if record.schedule == ScheduleStatus::Draft {
            transaction.commit()?;
            return Ok(record);
        }
        if record.schedule != ScheduleStatus::Cancelled
            || record.claimed()
            || record.cancel_source != Some(CancelSource::Unqueued)
        {
            return Err(TaskError::NotRevertible);
        }
        let items_json = serde_json::to_string(&pending_items(&record.req.episodes))
            .context("分集状态序列化失败")?;
        transaction.execute(
            "UPDATE tasks SET stage = 'draft', schedule = 'draft', progress = 0, message = NULL,
             error = NULL, cancel_source = NULL, step = NULL, step_index = NULL, step_label = NULL,
             completed_step = NULL, items_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![id_num, items_json, now_ms()],
        )?;
        let draft = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        transaction.commit()?;
        Ok(draft)
    }

    /// 复制任意任务的可编辑输入，生成一个新草稿。新草稿使用当前默认方案；原任务的状态、日志、方案快照与产物不受影响。
    pub fn copy_to_draft(&self, id: &str) -> Result<String, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let mut conn = self.conn();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let record = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        let mut req = record.req.clone();
        if !record.items.is_empty() {
            req.episodes = record.items.iter().map(|item| item.episode).collect();
        }
        let req_json = serde_json::to_string(&req).context("任务序列化失败")?;
        let items_json =
            serde_json::to_string(&pending_items(&req.episodes)).context("分集状态序列化失败")?;
        // 复制的是可编辑输入，不是旧任务的执行方案；新草稿跟随当前默认方案，才能应用之后保存的策略。
        let profile_yaml: String = transaction
            .query_row(DEFAULT_PROFILE_BODY, [], |row| row.get(0))
            .context("复制任务时读取默认方案失败")?;
        let now = now_ms();
        transaction.execute(
            "INSERT INTO tasks(req_json, stage, schedule, created_at, updated_at, items_json, profile_yaml)
             VALUES(?1, 'draft', 'draft', ?2, ?2, ?3, ?4)",
            params![req_json, now, items_json, profile_yaml],
        )
        .context("复制任务失败")?;
        let new_id = transaction.last_insert_rowid();
        transaction.commit()?;
        Ok(new_id.to_string())
    }

    /// worker 领取排队任务并记下首次领取时间。返回 `false` 表示任务已被取消或不是排队状态。
    pub fn claim_task(&self, id: &str) -> Result<bool, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let now = now_ms();
        let changed = self.conn().execute(
            "UPDATE tasks SET stage = 'running', schedule = 'running',
             first_claimed_at = COALESCE(first_claimed_at, ?2), updated_at = ?2
             WHERE id = ?1 AND deleted_at IS NULL AND schedule = 'queued'",
            params![id_num, now],
        )?;
        Ok(changed == 1)
    }

    /// 开始一次元数据查询，并把输入版本写进记录。返回 `false` 表示任务已被删除。
    pub fn begin_metadata(&self, id: &str, version: &str) -> Result<bool, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let loading = serde_json::to_string(&TaskMetadata {
            status: MetadataStatus::Loading,
            ..TaskMetadata::default()
        })
        .context("元数据序列化失败")?;
        let changed = self.conn().execute(
            "UPDATE tasks SET metadata_version = ?2,
             metadata_status = 'loading',
             metadata_json = CASE WHEN metadata_version = ?2 THEN metadata_json ELSE ?3 END,
             updated_at = ?4
             WHERE id = ?1 AND deleted_at IS NULL",
            params![id_num, version, loading, now_ms()],
        )?;
        Ok(changed == 1)
    }

    /// 写入一次元数据查询结果。输入版本不匹配（旧请求晚到）或任务已删除时不覆盖。
    pub fn finish_metadata(
        &self,
        id: &str,
        version: &str,
        metadata: &TaskMetadata,
    ) -> Result<bool, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let encoded = serde_json::to_string(metadata).context("元数据序列化失败")?;
        let changed = self.conn().execute(
            "UPDATE tasks SET metadata_status = ?3, metadata_json = ?4, updated_at = ?5
             WHERE id = ?1 AND deleted_at IS NULL AND metadata_version = ?2",
            params![id_num, version, metadata.status.as_str(), encoded, now_ms()],
        )?;
        Ok(changed == 1)
    }

    /// 给还没有媒体归属的任务补上 `media_id`；已有归属的不改。
    ///
    /// 按片名建的任务（CLI、bot）在元数据匹配后才知道是哪部作品，匹配到的条目
    /// 已经在片库里时把任务挂上去，控制台才能按作品聚合运行。
    pub fn link_task_media(&self, id: &str, media_id: &str) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let req_json: Option<String> = conn
            .query_row(
                "SELECT req_json FROM tasks WHERE id = ?1 AND deleted_at IS NULL",
                [id_num],
                |row| row.get(0),
            )
            .optional()?;
        let Some(req_json) = req_json else {
            return Err(TaskError::NotFound);
        };
        let mut req: TaskRequest = serde_json::from_str(&req_json).context("任务反序列化失败")?;
        if req.media_id.is_some() {
            return Ok(());
        }
        req.media_id = Some(media_id.to_owned());
        let encoded = serde_json::to_string(&req).context("任务序列化失败")?;
        conn.execute(
            "UPDATE tasks SET req_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![id_num, encoded, now_ms()],
        )?;
        Ok(())
    }

    /// 重启后把中断的查询拉回可重试状态，返回需要重新查询的任务 ID。
    pub fn reset_interrupted_metadata(&self) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id FROM tasks WHERE deleted_at IS NULL AND metadata_status = 'loading'",
        )?;
        let ids: Vec<String> = statement
            .query_map([], |row| row.get::<_, i64>(0))?
            .map(|row| row.map(|id| id.to_string()))
            .collect::<rusqlite::Result<Vec<_>>>()
            .context("读取中断的元数据查询失败")?;
        if ids.is_empty() {
            return Ok(ids);
        }
        conn.execute(
            "UPDATE tasks SET metadata_status = 'idle',
             metadata_json = json_set(metadata_json, '$.status', 'idle')
             WHERE deleted_at IS NULL AND metadata_status = 'loading'",
            [],
        )
        .context("重置中断的元数据查询失败")?;
        Ok(ids)
    }

    /// 记下某一集已经完成或失败。已完成的集不会被后续整任务失败覆盖。
    pub fn set_episode_result(
        &self,
        id: &str,
        episode: u32,
        failed: bool,
        error: Option<&str>,
    ) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let raw: String = conn
            .query_row(
                "SELECT items_json FROM tasks WHERE id = ?1 AND deleted_at IS NULL",
                [id_num],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(TaskError::NotFound)?;
        let mut items: Vec<EpisodeItem> =
            serde_json::from_str(&raw).context("分集状态反序列化失败")?;
        let Some(item) = items.iter_mut().find(|item| item.episode == episode) else {
            return Err(TaskError::NotFound);
        };
        if failed {
            item.status = ItemStatus::Failed;
            item.error = error.map(str::to_string);
        } else {
            item.status = ItemStatus::Done;
            item.error = None;
        }
        let items_json = serde_json::to_string(&items).context("分集状态序列化失败")?;
        conn.execute(
            "UPDATE tasks SET items_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![id_num, items_json, now_ms()],
        )?;
        Ok(())
    }

    /// 记下转存得到的云端路径，供下载步骤续跑。取消后的任务不再写入。
    pub fn set_remote_files(&self, id: &str, files: &[CloudFile]) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let files_json = serde_json::to_string(files).context("云端文件序列化失败")?;
        let changed = self.conn().execute(
            "UPDATE tasks SET files_json = ?2, updated_at = ?3
             WHERE id = ?1 AND deleted_at IS NULL AND schedule != 'cancelled'",
            params![id_num, files_json, now_ms()],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            match Self::schedule_of(&self.conn(), id_num)? {
                Some(_) => Err(TaskError::Finished),
                None => Err(TaskError::NotFound),
            }
        }
    }

    /// 记下下载得到的暂存文件，供整理续跑。取消后的任务不再写入。
    pub fn set_local_files(&self, id: &str, files: &[DownloadedFile]) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let local_json = serde_json::to_string(files).context("本机文件序列化失败")?;
        let changed = self.conn().execute(
            "UPDATE tasks SET local_json = ?2, updated_at = ?3
             WHERE id = ?1 AND deleted_at IS NULL AND schedule != 'cancelled'",
            params![id_num, local_json, now_ms()],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            match Self::schedule_of(&self.conn(), id_num)? {
                Some(_) => Err(TaskError::Finished),
                None => Err(TaskError::NotFound),
            }
        }
    }

    /// 记下方案里当前这一步的扩展名。下一步 [`Self::update_task`] 发出的事件会带上它。
    pub fn set_task_step(&self, id: &str, step: &str) -> Result<(), TaskError> {
        self.write_task_step(id, None, step, None)
    }

    /// 记下当前步骤的位置和名字。同名步骤通过从零开始的 `index` 区分。
    pub fn set_task_step_at(&self, id: &str, index: usize, step: &str) -> Result<(), TaskError> {
        self.write_task_step(id, Some(index), step, None)
    }

    /// 保存步骤位置、扩展名与供 HTTP 和事件消费者展示的名称。
    pub fn set_task_step_with_label(
        &self,
        id: &str,
        index: usize,
        step: &str,
        label: &str,
    ) -> Result<(), TaskError> {
        self.write_task_step(id, Some(index), step, Some(label))
    }

    fn write_task_step(
        &self,
        id: &str,
        index: Option<usize>,
        step: &str,
        label: Option<&str>,
    ) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let changed = conn.execute(
            "UPDATE tasks SET step = ?2, step_index = ?3, updated_at = ?4, step_label = ?5
             WHERE id = ?1 AND deleted_at IS NULL AND schedule NOT IN ('done', 'failed', 'cancelled')",
            params![id_num, step, index, now_ms(), label],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            match Self::schedule_of(&conn, id_num)? {
                Some(_) => Err(TaskError::Finished),
                None => Err(TaskError::NotFound),
            }
        }
    }

    /// 把完成位置前移到 `index`：`index` 这一步的产物由本机已有文件补齐，
    /// 后续步骤从 `index + 1` 继续。
    ///
    /// 用于任务在整理/发布阶段被打断后的重试：分集已经下载并入库，重做下载没有意义。
    ///
    /// # Errors
    ///
    /// 任务不存在返回 [`TaskError::NotFound`]；任务已结束或已取消返回 [`TaskError::Finished`]。
    pub fn checkpoint_step(&self, id: &str, index: usize, step: &str) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let changed = conn.execute(
            "UPDATE tasks SET completed_step = ?2, step_index = ?2, step = ?3,
             step_label = NULL, updated_at = ?4
             WHERE id = ?1 AND deleted_at IS NULL
               AND schedule NOT IN ('done', 'failed', 'cancelled')",
            params![id_num, index, step, now_ms()],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            match Self::schedule_of(&conn, id_num)? {
                Some(_) => Err(TaskError::Finished),
                None => Err(TaskError::NotFound),
            }
        }
    }

    /// 原子记录当前步骤的产物和完成位置，后续步骤直接从这批产物续跑。
    ///
    /// # Errors
    ///
    /// 任务不存在返回 [`TaskError::NotFound`]。任务已结束或当前位置不再匹配时拒绝写入。
    pub fn finish_task_step(
        &self,
        id: &str,
        index: usize,
        output: TaskStepOutput,
    ) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let (column, value) = match output {
            TaskStepOutput::Candidates(candidates) => (
                "candidates_json",
                serde_json::to_string(&candidates).context("候选序列化失败")?,
            ),
            TaskStepOutput::Choice(choice) => ("chosen", choice),
            TaskStepOutput::RemoteFiles(files) => (
                "files_json",
                merge_artifacts(&conn, id_num, "files_json", &files, |file| file.id.as_str())?,
            ),
            TaskStepOutput::LocalFiles(files) => (
                "local_json",
                merge_artifacts(&conn, id_num, "local_json", &files, |file| {
                    file.path.as_str()
                })?,
            ),
            TaskStepOutput::LibraryFiles(files) | TaskStepOutput::Indexed(files) => (
                "published_json",
                merge_artifacts(&conn, id_num, "published_json", &files, |file| {
                    file.target.as_str()
                })?,
            ),
        };
        let source = format!("{column} = ?4");
        let source = if column == "chosen" {
            format!("{source}, chosen_source = 'auto'")
        } else {
            source
        };
        let sql = format!(
            "UPDATE tasks SET completed_step = ?2, updated_at = ?3, {source}
             WHERE id = ?1 AND deleted_at IS NULL AND step_index = ?2
               AND schedule NOT IN ('done', 'failed', 'cancelled')"
        );
        let changed = conn.execute(&sql, params![id_num, index, now_ms(), value])?;
        if changed == 1 {
            Ok(())
        } else {
            match Self::schedule_of(&conn, id_num)? {
                Some(_) => Err(TaskError::Finished),
                None => Err(TaskError::NotFound),
            }
        }
    }

    /// 写入引擎推进后的状态。`candidates` 与 `chosen` 传 `None` 表示保持原值，
    /// 因为后续阶段的更新不会再带候选列表，不能把它们清空。
    ///
    /// # Errors
    ///
    /// 任务已被取消或删除时返回 [`TaskError::Finished`] / [`TaskError::NotFound`]，
    /// 引擎据此停止继续执行已被用户终止的任务。
    pub fn update_task(
        &self,
        id: &str,
        schedule: ScheduleStatus,
        progress: u8,
        message: Option<&str>,
        candidates: Option<&[Candidate]>,
        chosen: Option<&str>,
        error: Option<&str>,
    ) -> Result<(), TaskError> {
        let candidates_json = candidates
            .map(serde_json::to_string)
            .transpose()
            .context("候选序列化失败")?;
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let mut conn = self.conn();
        let transaction = conn.transaction()?;

        let stored = schedule.as_str();
        let changed = transaction.execute(
            "UPDATE tasks SET stage = ?2, schedule = ?3, progress = ?4, message = ?5,
             candidates_json = COALESCE(?6, candidates_json), chosen = COALESCE(?7, chosen),
             error = ?8, updated_at = ?9
             WHERE id = ?1 AND deleted_at IS NULL AND schedule != 'cancelled'",
            params![
                id_num,
                stored,
                stored,
                progress,
                message,
                candidates_json,
                chosen,
                error,
                now_ms()
            ],
        )?;
        if changed == 1 {
            settle_items(&transaction, id_num, schedule, error)?;
            transaction.commit()?;
            return Ok(());
        }

        match Self::schedule_of(&transaction, id_num)? {
            Some(_) => Err(TaskError::Finished),
            None => Err(TaskError::NotFound),
        }
    }

    /// 把任务标成等待选择。调度事实写成 [`ScheduleStatus::Parked`]。
    pub fn mark_parked(&self, id: &str, message: &str) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let changed = conn.execute(
            "UPDATE tasks SET stage = ?2, schedule = ?3, message = ?4,
             error = NULL, updated_at = ?5
             WHERE id = ?1 AND deleted_at IS NULL AND schedule != 'cancelled'",
            params![
                id_num,
                ScheduleStatus::Parked.as_str(),
                ScheduleStatus::Parked.as_str(),
                message,
                now_ms()
            ],
        )?;
        if changed == 1 {
            return Ok(());
        }
        match Self::schedule_of(&conn, id_num)? {
            Some(_) => Err(TaskError::Finished),
            None => Err(TaskError::NotFound),
        }
    }

    /// 读取未被软删除的任务；id 格式非法时视同不存在。
    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>> {
        let Some(id_num) = parse_id(id) else {
            return Ok(None);
        };
        get_task_record(&self.conn(), id_num)
    }

    /// 按任务发布记录汇总某一季已成功发布到媒体库的集号。
    ///
    /// 发布记录是「已入库」的事实来源之一：启用发布后清理后，本机副本已删除，
    /// 仍需避免补全或再次点播时重复下载。记录按任务的标题与季匹配，包含已软删除
    /// 任务的发布历史；不核对远端文件当前是否仍然存在，需要重新上传时要显式指定
    /// 集号并带 `force` 重新点播。
    pub fn published_episodes(&self, title: &str, season: u32) -> Result<BTreeSet<u32>, TaskError> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT req_json, published_json FROM tasks
             WHERE published_json NOT IN ('[]', '')",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut episodes = BTreeSet::new();
        for row in rows {
            let (req_json, published_json) = row?;
            let request: TaskRequest =
                serde_json::from_str(&req_json).context("任务反序列化失败")?;
            if request.kind == MediaKind::Movie
                || request.title != title
                || request.effective_season() != season
            {
                continue;
            }
            let published: Vec<PublishedFile> =
                serde_json::from_str(&published_json).context("已发布文件反序列化失败")?;
            for file in published {
                let Some(parsed) = Path::new(&file.target)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(episode_ref)
                else {
                    continue;
                };
                if parsed.belongs_to(season) {
                    episodes.insert(u32::from(parsed.episode));
                }
            }
        }
        Ok(episodes)
    }

    /// 读取 worker 启动时要恢复的任务，按创建顺序返回标识和调度状态。
    pub(crate) fn unfinished_tasks(&self) -> Result<Vec<(String, ScheduleStatus)>> {
        let conn = self.conn();
        let mut statement = conn.prepare(
            "SELECT id, schedule FROM tasks WHERE deleted_at IS NULL
             AND schedule IN (?1, ?2, ?3) ORDER BY id",
        )?;
        let rows = statement.query_map(
            [
                ScheduleStatus::Queued.as_str(),
                ScheduleStatus::Running.as_str(),
                ScheduleStatus::Parked.as_str(),
            ],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )?;
        rows.map(|row| {
            let (id, status) = row?;
            Ok((id.to_string(), status.parse()?))
        })
        .collect()
    }

    /// 按过滤、排序、游标取最多 `query.limit` 条。调用方想知道有没有下一页时多取一条。
    pub fn list_tasks(&self, query: &TaskListQuery) -> Result<Vec<TaskRecord>> {
        let sort_column = match query.sort {
            SortField::CreatedAt => "created_at",
            SortField::UpdatedAt => "updated_at",
        };
        let (direction, comparison) = if query.descending {
            ("DESC", "<")
        } else {
            ("ASC", ">")
        };

        let mut conditions = vec!["deleted_at IS NULL".to_string()];
        let mut values: Vec<Value> = Vec::new();
        if let Some(status) = query.status {
            conditions.push(status_condition(status));
        }
        if let Some(needle) = &query.title_contains {
            conditions.push("json_extract(req_json, '$.title') LIKE ? ESCAPE '\\'".into());
            let escaped = needle
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_");
            values.push(Value::Text(format!("%{escaped}%")));
        }
        if let Some((after_value, after_id)) = query.after {
            conditions.push(format!("({sort_column}, id) {comparison} (?, ?)"));
            values.push(Value::Integer(after_value));
            values.push(Value::Integer(after_id));
        }
        values.push(Value::Integer(query.limit as i64));

        let sql = format!(
            "SELECT {TASK_COLUMNS} FROM tasks WHERE {} ORDER BY {sort_column} {direction}, id {direction} LIMIT ?",
            conditions.join(" AND ")
        );
        let conn = self.conn();
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(rusqlite::params_from_iter(values))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(record_from_row(row)?);
        }
        Ok(out)
    }

    /// 事件总线补发快照用：按最近更新倒序取最多 `limit` 条，再翻成正序返回。
    pub fn recent_tasks(
        &self,
        status: Option<RunStatus>,
        task_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TaskRecord>> {
        if let Some(id) = task_id {
            return Ok(self
                .get_task(id)?
                .filter(|record| status.is_none_or(|wanted| record_matches_status(record, wanted)))
                .into_iter()
                .collect());
        }
        let mut records = self.list_tasks(&TaskListQuery {
            status,
            title_contains: None,
            sort: SortField::UpdatedAt,
            descending: true,
            after: None,
            limit,
        })?;
        records.reverse();
        Ok(records)
    }

    pub fn mark_failed(&self, id: &str, error: &str) -> Result<(), TaskError> {
        self.update_task(
            id,
            ScheduleStatus::Failed,
            100,
            None,
            None,
            None,
            Some(error),
        )
    }

    /// 取消任务。返回 `true` 表示这次调用完成了取消，`false` 表示任务本来就是 cancelled。
    ///
    /// # Errors
    ///
    /// 任务不存在返回 [`TaskError::NotFound`]；done / failed 返回 [`TaskError::Finished`]。
    pub fn cancel_task(&self, id: &str) -> Result<bool, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();

        let changed = conn.execute(
            "UPDATE tasks SET stage = ?2, schedule = ?3, progress = 100, message = NULL,
             cancel_source = 'cancelled', updated_at = ?4
             WHERE id = ?1 AND deleted_at IS NULL
             AND schedule NOT IN ('draft', 'done', 'failed', 'cancelled')",
            params![
                id_num,
                ScheduleStatus::Cancelled.as_str(),
                ScheduleStatus::Cancelled.as_str(),
                now_ms()
            ],
        )?;
        if changed == 1 {
            return Ok(true);
        }

        match Self::schedule_of(&conn, id_num)?.as_deref() {
            Some("cancelled") => Ok(false),
            Some("draft") => Err(TaskError::NotQueued),
            Some(_) => Err(TaskError::Finished),
            None => Err(TaskError::NotFound),
        }
    }

    /// 将 failed 或已结束的 partial 任务放回队列，并返回重新入队时的快照。
    ///
    /// 失败任务按「续跑」处理：保留已完成步骤的产物（候选、云端文件、暂存文件、已发布文件）
    /// 和步骤断点，引擎从失败的那一步继续。只有「已完成但还有分集失败」的任务不能续跑
    /// （它没有失败步骤可回退），改为从第一步重跑，已完成的分集靠分集状态跳过。
    ///
    /// # Errors
    /// 任务不存在返回 [`TaskError::NotFound`]，状态不允许重试返回 [`TaskError::NotFailed`]。
    pub fn retry_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let mut conn = self.conn();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut record = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;

        let partial = run_status(record.schedule, &record.items) == RunStatus::Partial;
        let resume_from_failed_step = match record.schedule {
            ScheduleStatus::Failed => true,
            ScheduleStatus::Done if partial => false,
            _ => return Err(TaskError::NotFailed),
        };

        // 这次改动之前建的任务可能只在片名里写季；重试时补一次拆分，
        // 否则媒体库会把第七季的集放进 Season 01。
        if record.req.season.is_none()
            && let (title, Some(season)) = split_season_suffix(&record.req.title)
        {
            record.req.title = title;
            record.req.season = Some(season);
        }

        if record.items.is_empty() {
            record.items = pending_items(&record.req.episodes);
        } else {
            for item in &mut record.items {
                if item.status != ItemStatus::Done {
                    item.status = ItemStatus::Pending;
                    item.error = None;
                }
            }
        }
        let items_json = serde_json::to_string(&record.items).context("分集状态序列化失败")?;
        let req_json = serde_json::to_string(&record.req).context("任务请求序列化失败")?;
        let now = now_ms();
        // 续跑保留断点；重跑清空断点，让引擎从第一步开始。
        let (completed_step, step, step_index, step_label) = if resume_from_failed_step {
            (
                record.completed_step,
                record.step.clone(),
                record.step_index,
                record.step_label.clone(),
            )
        } else {
            (None, None, None, None)
        };
        if !resume_from_failed_step {
            // 从第一步重跑会重新搜索、校验并产生新的候选编号；旧的人工选择
            // 可能已经不在新候选池里，不能继续沿用。
            transaction.execute(
                "UPDATE tasks SET chosen = NULL, chosen_source = NULL WHERE id = ?1",
                [id_num],
            )?;
        }
        transaction.execute(
            "UPDATE tasks SET stage = ?2, schedule = ?2, progress = 0, message = NULL,
             error = NULL, step = ?3, step_index = ?4, step_label = ?5, completed_step = ?6,
             items_json = ?7, req_json = ?8, attempt_round = attempt_round + 1,
             updated_at = ?9 WHERE id = ?1",
            params![
                id_num,
                ScheduleStatus::Queued.as_str(),
                step,
                step_index,
                step_label,
                completed_step,
                items_json,
                req_json,
                now
            ],
        )?;
        let queued = get_task_record(&transaction, id_num)?.ok_or(TaskError::NotFound)?;
        transaction.commit()?;
        Ok(queued)
    }

    /// 追加一条候选尝试记录。只追加不覆盖，历史轮次的记录继续保留。
    pub fn record_attempt(&self, id: &str, attempt: &CandidateAttempt) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();
        let raw: String = conn
            .query_row(
                "SELECT attempts_json FROM tasks WHERE id = ?1 AND deleted_at IS NULL",
                [id_num],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(TaskError::NotFound)?;
        let mut attempts: Vec<CandidateAttempt> =
            serde_json::from_str(&raw).context("候选尝试记录反序列化失败")?;
        attempts.push(attempt.clone());
        let encoded = serde_json::to_string(&attempts).context("候选尝试记录序列化失败")?;
        conn.execute(
            "UPDATE tasks SET attempts_json = ?2, updated_at = ?3
             WHERE id = ?1 AND deleted_at IS NULL",
            params![id_num, encoded, now_ms()],
        )?;
        Ok(())
    }

    /// 写入当前文件的结构化传输进度。终态阶段（完成）之后不再接受新的进度。
    pub fn set_transfer(&self, id: &str, transfer: Option<&TransferInfo>) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let encoded = serde_json::to_string(&transfer).context("传输进度序列化失败")?;
        self.conn().execute(
            "UPDATE tasks SET transfer_json = ?2 WHERE id = ?1 AND deleted_at IS NULL",
            params![id_num, encoded],
        )?;
        Ok(())
    }

    /// 清掉已选候选，用于人工候选失败后回到选择。
    pub fn clear_chosen(&self, id: &str) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let changed = self.conn().execute(
            "UPDATE tasks SET chosen = NULL, chosen_source = NULL, updated_at = ?2
             WHERE id = ?1 AND deleted_at IS NULL",
            params![id_num, now_ms()],
        )?;
        if changed == 1 {
            Ok(())
        } else {
            Err(TaskError::NotFound)
        }
    }

    /// 选定候选，先到先得：检查与写入在同一把锁内完成。
    ///
    /// 检查顺序固定为：任务存在 → 尚无选定候选 → 处于 deciding → 候选存在。
    /// 已选定优先于阶段检查，这样后到的客户端即使撞上任务已推进到下一阶段，
    /// 也会得到 [`TaskError::AlreadyChosen`] 而不是含糊的阶段错误。
    pub fn choose_candidate(
        &self,
        id: &str,
        candidate_id: &str,
        message: &str,
    ) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();

        let row: Option<(String, Option<String>, String)> = conn
            .query_row(
                "SELECT schedule, chosen, candidates_json FROM tasks
                 WHERE id = ?1 AND deleted_at IS NULL",
                [id_num],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((schedule, chosen, candidates_json)) = row else {
            return Err(TaskError::NotFound);
        };

        if chosen.is_some() {
            return Err(TaskError::AlreadyChosen);
        }
        if schedule != ScheduleStatus::Parked.as_str() {
            return Err(TaskError::NotDeciding);
        }
        let candidates: Vec<Candidate> =
            serde_json::from_str(&candidates_json).context("候选反序列化失败")?;
        if !candidates.iter().any(|c| c.id == candidate_id) {
            return Err(TaskError::CandidateNotFound);
        }

        conn.execute(
            "UPDATE tasks SET chosen = ?2, chosen_source = 'user', message = ?3,
             schedule = ?4, updated_at = ?5
             WHERE id = ?1 AND chosen IS NULL AND schedule = ?6",
            params![
                id_num,
                candidate_id,
                message,
                ScheduleStatus::Running.as_str(),
                now_ms(),
                ScheduleStatus::Parked.as_str()
            ],
        )?;
        Ok(())
    }

    /// 把补全算出的缺集写回这个任务。多于一集时清掉单集字段，避免校验只盯着第一集。
    /// 没有指定决策策略时用 `decider-auto`，否则整批会停下来等人点选。
    pub fn set_task_episodes(&self, id: &str, episodes: &[u32]) -> Result<()> {
        let id_num = parse_id(id).ok_or_else(|| anyhow::anyhow!("任务 {id} 不存在"))?;
        let conn = self.conn();
        let req_json: String = conn
            .query_row(
                "SELECT req_json FROM tasks WHERE id = ?1 AND deleted_at IS NULL",
                [id_num],
                |row| row.get(0),
            )
            .optional()
            .context("读取任务请求失败")?
            .ok_or_else(|| anyhow::anyhow!("任务 {id} 不存在"))?;
        let mut request: TaskRequest =
            serde_json::from_str(&req_json).context("任务反序列化失败")?;
        request.episodes = episodes.to_vec();
        if request
            .decision_strategy
            .as_deref()
            .is_none_or(|strategy| strategy.trim().is_empty())
        {
            request.decision_strategy = Some("decider-auto".to_string());
        }
        let req_json = serde_json::to_string(&request).context("任务序列化失败")?;
        let items_json =
            serde_json::to_string(&pending_items(episodes)).context("分集状态序列化失败")?;
        conn.execute(
            "UPDATE tasks SET req_json = ?2, items_json = ?3, updated_at = ?4 WHERE id = ?1",
            params![id_num, req_json, items_json, now_ms()],
        )
        .context("写回补全集数失败")?;
        Ok(())
    }

    /// 软删除。返回 `false` 表示任务本来就不存在（或已删除），调用方照常返回 204。
    pub fn delete_task(&self, id: &str) -> Result<bool> {
        let Some(id_num) = parse_id(id) else {
            return Ok(false);
        };
        let mut conn = self.conn();
        let transaction = conn.transaction()?;
        let changed = transaction
            .execute(
                "UPDATE tasks SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![id_num, now_ms()],
            )
            .context("删除任务失败")?;
        // 幂等记录还可能把后续请求指回这条已删除的任务；不清理的话客户端会拿到 404。
        transaction
            .execute(
                "DELETE FROM idempotency WHERE location = ?1",
                [format!("/api/v1/tasks/{id}")],
            )
            .context("清理任务幂等记录失败")?;
        transaction.commit()?;
        Ok(changed == 1)
    }

    fn schedule_of(conn: &Connection, id_num: i64) -> rusqlite::Result<Option<String>> {
        conn.query_row(
            "SELECT schedule FROM tasks WHERE id = ?1 AND deleted_at IS NULL",
            [id_num],
            |r| r.get(0),
        )
        .optional()
    }

    // ---------- 幂等键 ----------

    /// 取 24 小时内的首次响应；过期记录视为不存在。
    pub fn idempotency_lookup(&self, scope: &str, key: &str) -> Result<Option<StoredResponse>> {
        self.conn()
            .query_row(
                "SELECT fingerprint, status, location, body FROM idempotency
                 WHERE scope = ?1 AND key = ?2 AND created_at > ?3",
                params![scope, key, now_ms() - IDEMPOTENCY_TTL_MS],
                |r| {
                    Ok(StoredResponse {
                        fingerprint: r.get(0)?,
                        status: r.get(1)?,
                        location: r.get(2)?,
                        body: r.get(3)?,
                    })
                },
            )
            .optional()
            .context("读取幂等记录失败")
    }

    /// 保存首次响应，顺手清掉已过期的记录，免得表无限增长。
    pub fn idempotency_store(
        &self,
        scope: &str,
        key: &str,
        response: &StoredResponse,
    ) -> Result<()> {
        let now = now_ms();
        let conn = self.conn();
        conn.execute(
            "DELETE FROM idempotency WHERE created_at <= ?1",
            [now - IDEMPOTENCY_TTL_MS],
        )
        .context("清理过期幂等记录失败")?;
        conn.execute(
            "INSERT OR REPLACE INTO idempotency(scope, key, fingerprint, status, location, body, created_at)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                scope,
                key,
                response.fingerprint,
                response.status,
                response.location,
                response.body,
                now
            ],
        )
        .context("保存幂等记录失败")?;
        Ok(())
    }

    // ---------- webhook 注册 ----------

    pub fn webhook_add(&self, url: &str, secret: &str) -> Result<WebhookRecord> {
        let now = now_ms();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO webhooks(url, secret, created_at) VALUES(?1, ?2, ?3)",
            params![url, secret, now],
        )
        .context("保存 webhook 失败")?;
        Ok(WebhookRecord {
            id: conn.last_insert_rowid().to_string(),
            url: url.to_string(),
            secret: secret.to_string(),
            created_at: now,
        })
    }

    pub fn webhook_get(&self, id: &str) -> Result<Option<WebhookRecord>> {
        let Some(id_num) = parse_id(id) else {
            return Ok(None);
        };
        self.conn()
            .query_row(
                "SELECT id, url, secret, created_at FROM webhooks WHERE id = ?1",
                [id_num],
                Self::webhook_from_row,
            )
            .optional()
            .context("读取 webhook 失败")
    }

    pub fn webhook_list(&self) -> Result<Vec<WebhookRecord>> {
        let conn = self.conn();
        let mut stmt = conn
            .prepare("SELECT id, url, secret, created_at FROM webhooks ORDER BY id")
            .context("读取 webhook 列表失败")?;
        let rows = stmt
            .query_map([], Self::webhook_from_row)
            .context("读取 webhook 列表失败")?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .context("读取 webhook 列表失败")
    }

    /// 返回 `false` 表示注册记录本来就不存在。
    pub fn webhook_delete(&self, id: &str) -> Result<bool> {
        let Some(id_num) = parse_id(id) else {
            return Ok(false);
        };
        let changed = self
            .conn()
            .execute("DELETE FROM webhooks WHERE id = ?1", [id_num])
            .context("删除 webhook 失败")?;
        Ok(changed == 1)
    }

    fn webhook_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WebhookRecord> {
        let id: i64 = row.get(0)?;
        Ok(WebhookRecord {
            id: id.to_string(),
            url: row.get(1)?,
            secret: row.get(2)?,
            created_at: row.get(3)?,
        })
    }
}

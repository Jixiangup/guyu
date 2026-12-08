//! SQLite 状态：任务/候选/kv/幂等记录/webhook 注册（断点恢复 + 扩展 kv 隔离）。
//!
//! 所有对外状态转换（取消、重试、确认候选、改字段）都在一次持锁内完成「检查 + 写入」，
//! 并发请求因此先到先得，后到者拿到明确的 [`TaskError`]，不会出现两个调用方都认为自己成功。

use std::{
    collections::HashMap,
    fmt,
    path::Path,
    sync::{Mutex, MutexGuard, PoisonError},
};

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, params, types::Value};

use guyu_core::{Candidate, TaskRequest, TaskStage};

/// 任务记录（含对外展示用的时间戳）。
#[derive(Debug, Clone)]
pub struct TaskRecord {
    pub id: String,
    pub req: TaskRequest,
    pub stage: TaskStage,
    pub progress: u8,
    pub message: Option<String>,
    pub candidates: Vec<Candidate>,
    pub chosen: Option<String>,
    pub error: Option<String>,
    /// 创建时间，Unix epoch 毫秒
    pub created_at: i64,
    /// 最近更新时间，Unix epoch 毫秒
    pub updated_at: i64,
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
    /// 只有 failed 任务可以重试
    NotFailed,
    /// 只有 deciding 阶段可以确认候选
    NotDeciding,
    /// 已有客户端选定了候选
    AlreadyChosen,
    /// 候选 id 不在任务的候选列表里
    CandidateNotFound,
    /// 数据库或序列化故障，细节只进日志
    Storage(anyhow::Error),
}

impl fmt::Display for TaskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TaskError::NotFound => write!(f, "任务不存在"),
            TaskError::Running => write!(f, "任务正在执行"),
            TaskError::Finished => write!(f, "任务已结束或已取消"),
            TaskError::NotFailed => write!(f, "只有 failed 阶段的任务可以重试"),
            TaskError::NotDeciding => write!(f, "任务不在决策阶段"),
            TaskError::AlreadyChosen => write!(f, "任务已选定候选"),
            TaskError::CandidateNotFound => write!(f, "候选不在任务的候选列表里"),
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
    pub stage: Option<TaskStage>,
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

/// 当前时间，Unix epoch 毫秒。
pub fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

const TASK_COLUMNS: &str = "id, req_json, stage, progress, message, candidates_json, chosen, error, created_at, updated_at";

/// 对外任务 id 必须是规范的十进制数字串，避免 `042`、`+42` 这类别名指向同一任务。
fn parse_id(id: &str) -> Option<i64> {
    let value: i64 = id.parse().ok()?;
    (value.to_string() == id).then_some(value)
}

fn record_from_row(row: &rusqlite::Row<'_>) -> Result<TaskRecord> {
    let row_id: i64 = row.get(0)?;
    let req_json: String = row.get(1)?;
    let stage_text: String = row.get(2)?;
    let progress: i64 = row.get(3)?;
    let candidates_json: String = row.get(5)?;

    Ok(TaskRecord {
        id: row_id.to_string(),
        req: serde_json::from_str(&req_json).context("任务反序列化失败")?,
        stage: TaskStage::parse(&stage_text).unwrap_or(TaskStage::Failed),
        progress: progress.clamp(0, 100) as u8,
        message: row.get(4)?,
        candidates: serde_json::from_str(&candidates_json).context("候选反序列化失败")?,
        chosen: row.get(6)?,
        error: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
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
                deleted_at INTEGER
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
            ",
        )
        .context("初始化状态表失败")?;

        // 旧版本建的 tasks 表没有软删除列，CREATE TABLE IF NOT EXISTS 不会补上。
        let has_deleted_at = conn
            .prepare("SELECT 1 FROM pragma_table_info('tasks') WHERE name = 'deleted_at'")?
            .exists([])?;
        if !has_deleted_at {
            conn.execute("ALTER TABLE tasks ADD COLUMN deleted_at INTEGER", [])
                .context("为 tasks 表补充 deleted_at 列失败")?;
        }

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

    // ---------- 任务 ----------

    pub fn create_task(&self, req: &TaskRequest) -> Result<String> {
        let req_json = serde_json::to_string(req).context("任务序列化失败")?;
        let now = now_ms();
        let conn = self.conn();
        conn.execute(
            "INSERT INTO tasks(req_json, stage, created_at, updated_at)
             VALUES(?1, 'queued', ?2, ?2)",
            params![req_json, now],
        )
        .context("创建任务失败")?;
        Ok(conn.last_insert_rowid().to_string())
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
        stage: TaskStage,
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
        let conn = self.conn();

        let changed = conn.execute(
            "UPDATE tasks SET stage = ?2, progress = ?3, message = ?4,
             candidates_json = COALESCE(?5, candidates_json), chosen = COALESCE(?6, chosen),
             error = ?7, updated_at = ?8
             WHERE id = ?1 AND deleted_at IS NULL AND stage != 'cancelled'",
            params![
                id_num,
                stage.as_str(),
                progress,
                message,
                candidates_json,
                chosen,
                error,
                now_ms()
            ],
        )?;
        if changed == 1 {
            return Ok(());
        }

        match Self::stage_of(&conn, id_num)? {
            Some(_) => Err(TaskError::Finished),
            None => Err(TaskError::NotFound),
        }
    }

    /// 读取未被软删除的任务；id 格式非法时视同不存在。
    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>> {
        let Some(id_num) = parse_id(id) else {
            return Ok(None);
        };
        let conn = self.conn();
        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1 AND deleted_at IS NULL");
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query([id_num])?;
        match rows.next()? {
            Some(row) => Ok(Some(record_from_row(row)?)),
            None => Ok(None),
        }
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
        if let Some(stage) = query.stage {
            conditions.push("stage = ?".into());
            values.push(Value::Text(stage.as_str().into()));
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
        stage: Option<TaskStage>,
        task_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<TaskRecord>> {
        if let Some(id) = task_id {
            return Ok(self
                .get_task(id)?
                .filter(|record| stage.is_none_or(|wanted| wanted == record.stage))
                .into_iter()
                .collect());
        }
        let mut records = self.list_tasks(&TaskListQuery {
            stage,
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
        self.update_task(id, TaskStage::Failed, 100, None, None, None, Some(error))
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
            "UPDATE tasks SET stage = 'cancelled', progress = 100, message = NULL, updated_at = ?2
             WHERE id = ?1 AND deleted_at IS NULL AND stage NOT IN ('done', 'failed', 'cancelled')",
            params![id_num, now_ms()],
        )?;
        if changed == 1 {
            return Ok(true);
        }

        match Self::stage_of(&conn, id_num)?.as_deref() {
            Some("cancelled") => Ok(false),
            Some(_) => Err(TaskError::Finished),
            None => Err(TaskError::NotFound),
        }
    }

    /// failed 任务回到 queued，清空上一轮的候选与选择，让整条管线重新跑。
    pub fn retry_task(&self, id: &str) -> Result<(), TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();

        let changed = conn.execute(
            "UPDATE tasks SET stage = 'queued', progress = 0, message = NULL,
             candidates_json = '[]', chosen = NULL, error = NULL, updated_at = ?2
             WHERE id = ?1 AND deleted_at IS NULL AND stage = 'failed'",
            params![id_num, now_ms()],
        )?;
        if changed == 1 {
            return Ok(());
        }

        match Self::stage_of(&conn, id_num)? {
            Some(_) => Err(TaskError::NotFailed),
            None => Err(TaskError::NotFound),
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
                "SELECT stage, chosen, candidates_json FROM tasks
                 WHERE id = ?1 AND deleted_at IS NULL",
                [id_num],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((stage, chosen, candidates_json)) = row else {
            return Err(TaskError::NotFound);
        };

        if chosen.is_some() {
            return Err(TaskError::AlreadyChosen);
        }
        if stage != TaskStage::Deciding.as_str() {
            return Err(TaskError::NotDeciding);
        }
        let candidates: Vec<Candidate> =
            serde_json::from_str(&candidates_json).context("候选反序列化失败")?;
        if !candidates.iter().any(|c| c.id == candidate_id) {
            return Err(TaskError::CandidateNotFound);
        }

        conn.execute(
            "UPDATE tasks SET chosen = ?2, message = ?3, updated_at = ?4
             WHERE id = ?1 AND chosen IS NULL AND stage = 'deciding'",
            params![id_num, candidate_id, message, now_ms()],
        )?;
        Ok(())
    }

    /// 修改请求里的 title / episode。只允许 queued 与 failed：其余阶段的任务已经把请求
    /// 交给了扩展，改了也不会生效，还会让展示与实际执行不一致。
    pub fn edit_task(
        &self,
        id: &str,
        title: Option<&str>,
        episode: Option<u32>,
    ) -> Result<TaskRecord, TaskError> {
        let id_num = parse_id(id).ok_or(TaskError::NotFound)?;
        let conn = self.conn();

        let sql = format!("SELECT {TASK_COLUMNS} FROM tasks WHERE id = ?1 AND deleted_at IS NULL");
        let mut record = {
            let mut stmt = conn.prepare(&sql)?;
            let mut rows = stmt.query([id_num])?;
            match rows.next()? {
                Some(row) => record_from_row(row)?,
                None => return Err(TaskError::NotFound),
            }
        };

        match record.stage {
            TaskStage::Queued | TaskStage::Failed => {}
            TaskStage::Done | TaskStage::Cancelled => return Err(TaskError::Finished),
            _ => return Err(TaskError::Running),
        }

        if let Some(title) = title {
            record.req.title = title.to_string();
        }
        if let Some(episode) = episode {
            record.req.episode = Some(episode);
        }
        let req_json = serde_json::to_string(&record.req).context("任务序列化失败")?;
        let now = now_ms();
        conn.execute(
            "UPDATE tasks SET req_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![id_num, req_json, now],
        )?;
        record.updated_at = now;
        Ok(record)
    }

    /// 软删除。返回 `false` 表示任务本来就不存在（或已删除），调用方照常返回 204。
    pub fn delete_task(&self, id: &str) -> Result<bool> {
        let Some(id_num) = parse_id(id) else {
            return Ok(false);
        };
        let changed = self
            .conn()
            .execute(
                "UPDATE tasks SET deleted_at = ?2 WHERE id = ?1 AND deleted_at IS NULL",
                params![id_num, now_ms()],
            )
            .context("删除任务失败")?;
        Ok(changed == 1)
    }

    fn stage_of(conn: &Connection, id_num: i64) -> rusqlite::Result<Option<String>> {
        conn.query_row(
            "SELECT stage FROM tasks WHERE id = ?1 AND deleted_at IS NULL",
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

//! SQLite 状态：任务/候选/kv（断点恢复 + 插件 kv 隔离）。

use std::{path::Path, sync::Mutex};

use anyhow::{Context, Result};
use rusqlite::Connection;

use media_bot_core::{Candidate, TaskRequest, TaskStage};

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
}

pub struct State {
    conn: Mutex<Connection>,
}

fn now_ms() -> i64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

impl State {
    pub fn open(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir).context("无法创建状态目录")?;
        let conn = Connection::open(dir.join("media-bot.db")).context("无法打开状态数据库")?;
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
                updated_at INTEGER NOT NULL
            );
            ",
        )
        .context("初始化状态表失败")?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    pub fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        self.conn.lock().expect("状态数据库锁")
    }

    // ---------- kv（宿主 + 插件，键带插件名前缀） ----------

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

    // ---------- 任务 ----------

    pub fn create_task(&self, req: &TaskRequest) -> Result<String> {
        let req_json = serde_json::to_string(req).context("任务序列化失败")?;
        let now = now_ms();
        self.conn()
            .execute(
                "INSERT INTO tasks(req_json, stage, created_at, updated_at)
                 VALUES(?1, 'queued', ?2, ?2)",
                [&req_json, &now.to_string()],
            )
            .context("创建任务失败")?;
        let id: i64 = self
            .conn()
            .query_row("SELECT last_insert_rowid()", [], |r| r.get(0))?;
        Ok(id.to_string())
    }

    fn parse_id(id: &str) -> Result<i64> {
        let raw = id.trim_start_matches('t');
        raw.parse::<i64>().context("任务 id 无效")
    }

    pub fn update_task(
        &self,
        id: &str,
        stage: TaskStage,
        progress: u8,
        message: Option<&str>,
        candidates: Option<&[Candidate]>,
        chosen: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        let candidates_json =
            serde_json::to_string(&candidates.unwrap_or(&[])).context("候选序列化失败")?;
        let now = now_ms();
        let id_num = Self::parse_id(id)?;
        self.conn()
            .execute(
                "UPDATE tasks SET stage = ?2, progress = ?3, message = ?4,
                 candidates_json = ?5, chosen = COALESCE(?6, chosen), error = ?7,
                 updated_at = ?8
                 WHERE id = ?1",
                rusqlite::params![
                    id_num,
                    stage.as_str(),
                    progress,
                    message,
                    candidates_json,
                    chosen,
                    error,
                    now
                ],
            )
            .context("更新任务失败")?;
        Ok(())
    }

    pub fn get_task(&self, id: &str) -> Result<Option<TaskRecord>> {
        let id_num = Self::parse_id(id)?;
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT id, req_json, stage, progress, message, candidates_json, chosen, error
             FROM tasks WHERE id = ?1",
        )?;
        let mut rows = stmt.query([id_num])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let row_id: i64 = row.get(0)?;
        let req_json: String = row.get(1)?;
        let stage_s: String = row.get(2)?;
        let progress: i64 = row.get(3)?;
        let message: Option<String> = row.get(4)?;
        let candidates_json: String = row.get(5)?;
        let chosen: Option<String> = row.get(6)?;
        let error: Option<String> = row.get(7)?;
        let req: TaskRequest = serde_json::from_str(&req_json).context("任务反序列化失败")?;
        let candidates: Vec<Candidate> =
            serde_json::from_str(&candidates_json).context("候选反序列化失败")?;
        let stage = TaskStage::ALL
            .iter()
            .copied()
            .find(|s| s.as_str() == stage_s)
            .unwrap_or(TaskStage::Failed);
        Ok(Some(TaskRecord {
            id: row_id.to_string(),
            req,
            stage,
            progress: progress.clamp(0, 100) as u8,
            message,
            candidates,
            chosen,
            error,
        }))
    }

    pub fn mark_failed(&self, id: &str, error: &str) -> Result<()> {
        self.update_task(id, TaskStage::Failed, 100, None, None, None, Some(error))
    }

    pub fn mark_cancelled(&self, id: &str) -> Result<()> {
        self.update_task(id, TaskStage::Cancelled, 100, None, None, None, None)
    }
}

//! 引擎：任务状态机 + 管线阶段执行（搜索→校验→决策→转存→下载→整理→发布→通知）。

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use tracing::{debug, info, warn};

use guyu_core::*;

use crate::config::Config;
use crate::events::event_of;
use crate::extension::{EngineHandle, ExtensionRegistry, LoadedExtension};
use crate::state::{State, TaskError, TaskRecord, now_ms};

type EventSink = Arc<dyn Fn(TaskEvent) + Send + Sync>;

pub struct Engine {
    pub config: Config,
    pub state: Arc<State>,
    pub registry: Arc<ExtensionRegistry>,
    pub handle: Arc<EngineHandle>,
    event_sink: Mutex<Option<EventSink>>,
}

/// 验证入库的轮询次数与间隔，合计约 90 秒。
const INDEX_POLL_ATTEMPTS: u32 = 45;
const INDEX_POLL_INTERVAL: Duration = Duration::from_secs(2);

impl Engine {
    pub fn new(config: Config, state: Arc<State>, registry: Arc<ExtensionRegistry>) -> Self {
        let handle = Arc::new(EngineHandle::new());
        Self {
            config,
            state,
            registry,
            handle,
            event_sink: Mutex::new(None),
        }
    }

    /// serve 模式把任务事件接到事件总线。sink 在 worker 的阻塞线程里同步调用，不能阻塞。
    pub fn set_event_sink(&self, sink: EventSink) {
        *self
            .event_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(sink);
    }

    /// 读出任务当前状态并广播。事件取自落库后的记录而不是调用参数，
    /// 这样 `chosen`、候选列表等字段始终与数据库一致。
    fn emit(&self, id: &str) {
        let sink = self
            .event_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(sink) = sink else {
            return;
        };
        match self.state.get_task(id) {
            Ok(Some(record)) => sink(event_of(&record, now_ms())),
            Ok(None) => {}
            Err(error) => warn!("任务 {id} 事件生成失败:{error:#}"),
        }
    }

    fn reload(&self, id: &str) -> Result<TaskRecord> {
        self.state
            .get_task(id)?
            .ok_or_else(|| anyhow!("任务 {id} 已被删除"))
    }

    /// 更新任务状态并广播事件
    fn update(
        &self,
        id: &str,
        stage: TaskStage,
        progress: u8,
        message: Option<&str>,
        candidates: Option<&[Candidate]>,
        chosen: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        self.state
            .update_task(id, stage, progress, message, candidates, chosen, error)?;
        self.emit(id);
        Ok(())
    }

    /// 同步启动并执行任务（on-demand / CLI 用）
    pub fn start_task_sync(&self, req: TaskRequest) -> Result<String> {
        let id = self.state.create_task(&req)?;
        self.run_task(&id)?;
        Ok(id)
    }

    /// 提交任务到引擎队列（serve 模式由 worker 执行）。先落库、广播 queued 事件，再唤醒 worker，
    /// 订阅者因此一定先看到 queued。
    pub fn submit_task(&self, req: TaskRequest) -> Result<TaskRecord> {
        let id = self.state.create_task(&req)?;
        self.emit(&id);
        self.handle.wake(&id);
        self.reload(&id)
    }

    /// 失败终态(更新 + 广播事件)
    pub fn mark_failed(&self, id: &str, error: &str) -> Result<()> {
        self.update(id, TaskStage::Failed, 100, None, None, None, Some(error))
    }

    /// 取消任务并广播事件；对已取消的任务是无副作用的幂等操作。
    pub fn cancel_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        if self.state.cancel_task(id)? {
            self.emit(id);
        }
        self.state.get_task(id)?.ok_or(TaskError::NotFound)
    }

    /// 重试 failed 任务：重置为 queued、广播事件并唤醒 worker。
    pub fn retry_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        self.state.retry_task(id)?;
        self.emit(id);
        self.handle.wake(id);
        self.state.get_task(id)?.ok_or(TaskError::NotFound)
    }

    /// 确认候选并唤醒 worker 续跑。并发确认先到先得，后到者得到 [`TaskError::AlreadyChosen`]。
    pub fn confirm_candidate(&self, id: &str, candidate_id: &str) -> Result<TaskRecord, TaskError> {
        self.state
            .choose_candidate(id, candidate_id, &format!("已选择候选:{candidate_id}"))?;
        self.emit(id);
        self.handle.wake(id);
        self.state.get_task(id)?.ok_or(TaskError::NotFound)
    }

    /// 软删除任务；未结束的任务先取消，免得 worker 继续往一个看不见的任务里下载文件。
    /// 返回 `false` 表示任务本来就不存在。
    pub fn delete_task(&self, id: &str) -> Result<bool> {
        match self.cancel_task(id) {
            Ok(_) | Err(TaskError::Finished) => {}
            Err(TaskError::NotFound) => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        self.state.delete_task(id)
    }

    /// 执行一个任务到当前可推进的阶段（可重入：断点恢复/重试）
    pub fn run_task(&self, id: &str) -> Result<()> {
        let rec = self
            .state
            .get_task(id)?
            .ok_or_else(|| anyhow!("任务 {id} 不存在"))?;
        match rec.stage {
            TaskStage::Done | TaskStage::Failed | TaskStage::Cancelled => return Ok(()),
            _ => {}
        }
        let req = rec.req.clone();
        let mut rec = rec;

        // 1. Searching
        if rec.stage == TaskStage::Queued {
            let candidates = self.search(&req)?;
            if candidates.is_empty() {
                let msg = "未找到候选资源";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            self.update(
                id,
                TaskStage::Validating,
                20,
                Some("候选校验"),
                Some(&candidates),
                None,
                None,
            )?;
            rec = self.reload(id)?;
        }

        // 2. Validating
        if rec.stage == TaskStage::Validating {
            let q = query_of(&rec.req);
            let validator = self.registry.require(ExtensionKind::Validator, None)?;
            let candidates = validator.call_validate(q, rec.candidates.clone())?;
            if candidates.is_empty() {
                let msg = "候选校验后无有效资源";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            self.update(
                id,
                TaskStage::Deciding,
                30,
                Some("决策"),
                Some(&candidates),
                None,
                None,
            )?;
            rec = self.reload(id)?;
        }

        // 3. Deciding
        if rec.stage == TaskStage::Deciding {
            let chosen = match rec.chosen.clone() {
                Some(cid) => cid,
                None => {
                    let strategy = req.decision_strategy.as_deref().map(normalize_decider);
                    let decider = self
                        .registry
                        .require(ExtensionKind::Decider, strategy.as_deref())?;
                    let ctx = DecisionContext {
                        task: req.clone(),
                        candidates: rec.candidates.clone(),
                        params: req.decision_params.clone().unwrap_or_else(|| "{}".into()),
                    };
                    match decider.call_decide(ctx)? {
                        Decision::Pick(cid) => cid,
                        Decision::AwaitUser => {
                            self.update(
                                id,
                                TaskStage::Deciding,
                                30,
                                Some("等待用户选择候选"),
                                None,
                                None,
                                None,
                            )?;
                            return Ok(());
                        }
                        Decision::RejectAll(reason) => {
                            self.mark_failed(id, &format!("决策拒绝:{reason}"))?;
                            bail!("决策拒绝:{reason}");
                        }
                    }
                }
            };
            let cand = rec
                .candidates
                .iter()
                .find(|c| c.id == chosen)
                .cloned()
                .ok_or_else(|| anyhow!("决策选中的候选不存在"))?;
            self.update(
                id,
                TaskStage::Transferring,
                40,
                Some("转存"),
                None,
                Some(&chosen),
                None,
            )?;

            // 4. Transferring
            let transfer = self.registry.require(ExtensionKind::Transfer, None)?;
            // dest = 夸克中转根目录 fid（空 = 扩展在网盘根下自动创建 guyu-staging）
            let dest = self
                .config
                .envs
                .get("QUARK_STAGE_FID")
                .cloned()
                .unwrap_or_default();
            // params = 任务上下文 JSON（扩展据此选文件/建目录）
            let params = serde_json::json!({
                "episode": req.episode,
                "title": req.title,
                "kind": req.kind.as_str(),
            })
            .to_string();
            let tres = transfer.call_transfer(&cand, &dest, &params)?;
            if tres.paths.is_empty() {
                let msg = "转存结果为空";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            let files: Vec<CloudFile> = tres
                .paths
                .iter()
                .map(|p| CloudFile {
                    id: p.clone(),
                    name: PathBuf::from(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    size: None,
                })
                .collect();
            self.update(
                id,
                TaskStage::Downloading,
                60,
                Some("下载"),
                None,
                None,
                None,
            )?;

            // 5. Downloading
            let downloader = self.registry.require(ExtensionKind::Downloader, None)?;
            let dparams = self.config.extension_config(&downloader.manifest);
            std::fs::create_dir_all(&self.config.staging_dir).with_context(|| {
                format!(
                    "无法创建下载暂存目录 {}（STAGING_DIR）",
                    self.config.staging_dir.display()
                )
            })?;
            let staging = self.config.staging_dir.to_string_lossy().into_owned();
            let downloaded = downloader.call_download(files, &staging, &dparams)?;
            if downloaded.is_empty() {
                let msg = "下载结果为空";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            self.update(
                id,
                TaskStage::Organizing,
                80,
                Some("整理入库"),
                None,
                None,
                None,
            )?;

            // 6. Organizing（宿主内置整理规则）
            let installed = self.organize(&req, &downloaded)?;
            if installed.is_empty() {
                let msg = "没有文件入库";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            // 6.5 Publishing:成品送到媒体库真正所在的位置。没有任何 publisher 插件时跳过，
            // 即宿主与媒体库在同一台机器、MEDIA_ROOT 本身就是媒体库目录的情形。
            let publishers = self.registry.by_kind(ExtensionKind::Publisher);
            if publishers.is_empty() {
                debug!("任务 {id} 没有安装 publisher 插件，跳过发布");
            } else {
                let published = self.published_files(&downloaded, &installed)?;
                self.update(
                    id,
                    TaskStage::Publishing,
                    85,
                    Some("发布到媒体库"),
                    None,
                    None,
                    None,
                )?;
                for publisher in publishers {
                    let pparams = self.config.extension_config(&publisher.manifest);
                    info!(
                        "任务 {id} 由 {} 发布 {} 个文件",
                        publisher.manifest.name,
                        published.len()
                    );
                    if let Err(error) = publisher.call_publish(published.clone(), &pparams) {
                        let msg = format!("发布到媒体库失败:{error:#}");
                        self.mark_failed(id, &msg)?;
                        bail!(msg);
                    }
                }
            }
            self.update(
                id,
                TaskStage::Notifying,
                90,
                Some("通知媒体库"),
                None,
                None,
                None,
            )?;

            // 7. Notifying
            let notifier = self.registry.require(ExtensionKind::Notifier, None)?;
            let nparams = self.config.extension_config(&notifier.manifest);
            let lib = self.library_dir(&req);
            notifier.call_notify_scan(&lib, &nparams)?;
            let first = installed
                .first()
                .and_then(|path| path.strip_prefix(&self.config.media_root).ok())
                .map(|relative| {
                    relative
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/")
                })
                .ok_or_else(|| {
                    anyhow!(
                        "入库路径不在 MEDIA_ROOT {} 之下",
                        self.config.media_root.display()
                    )
                })?;
            let indexed = self.wait_indexed(notifier, &first, &nparams)?;
            if !indexed {
                let msg = "媒体库未索引到目标文件";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            self.update(id, TaskStage::Done, 100, Some("完成"), None, None, None)?;
            info!("任务 {id} 完成:{first}");
        }

        Ok(())
    }

    /// 把「暂存里的源文件」与「媒体库里的目标路径」配成 publisher 的输入。
    /// `organize` 按下载顺序一一产出目标路径，所以两个列表按下标对应。
    fn published_files(
        &self,
        downloaded: &[DownloadedFile],
        installed: &[PathBuf],
    ) -> Result<Vec<PublishedFile>> {
        downloaded
            .iter()
            .zip(installed)
            .map(|(file, target)| {
                let relative = target
                    .strip_prefix(&self.config.media_root)
                    .with_context(|| {
                        format!(
                            "入库路径 {} 不在 MEDIA_ROOT {} 之下",
                            target.display(),
                            self.config.media_root.display()
                        )
                    })?;
                Ok(PublishedFile {
                    source: file.path.clone(),
                    target: relative
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/"),
                    size: file.size,
                })
            })
            .collect()
    }

    /// Jellyfin 的扫描是异步的，触发后要过一会儿才会出现条目，所以轮询到出现或超时。
    /// 单次查询失败（如网络抖动）不立刻放弃，最后一次仍失败才把错误抛出去。
    fn wait_indexed(
        &self,
        notifier: &LoadedExtension,
        relative: &str,
        params: &str,
    ) -> Result<bool> {
        for attempt in 1..=INDEX_POLL_ATTEMPTS {
            match notifier.call_verify_indexed(relative, params) {
                Ok(true) => return Ok(true),
                Ok(false) => debug!("第 {attempt} 次查询尚未索引到 {relative}"),
                Err(error) if attempt == INDEX_POLL_ATTEMPTS => return Err(error),
                Err(error) => warn!("第 {attempt} 次验证索引失败，稍后重试:{error:#}"),
            }
            std::thread::sleep(INDEX_POLL_INTERVAL);
        }
        Ok(false)
    }

    fn search(&self, req: &TaskRequest) -> Result<Vec<Candidate>> {
        if let Some(link) = &req.share_url {
            return Ok(vec![Candidate {
                id: "manual".into(),
                title: req.title.clone(),
                share_url: link.clone(),
                source: "manual".into(),
                size: None,
                files: vec![],
                meta: "{}".into(),
            }]);
        }
        let q = query_of(req);
        let search = self.registry.require(ExtensionKind::Search, None)?;
        search.call_search(q)
    }

    /// 下载文件 → 媒体库（大小核对 + 命名对齐）
    fn organize(&self, req: &TaskRequest, downloaded: &[DownloadedFile]) -> Result<Vec<PathBuf>> {
        let root = &self.config.media_root;
        let mut out = Vec::new();
        for df in downloaded {
            let src = self.config.staging_dir.join(&df.path);
            let name = PathBuf::from(&df.path)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            if name.is_empty() {
                bail!("下载文件名无效:{}", df.path);
            }
            match req.kind {
                MediaKind::Movie => {
                    let dir = root.join("movies").join(&req.title);
                    std::fs::create_dir_all(&dir).context("无法创建电影目录")?;
                    let target = dir.join(&name);
                    match std::fs::hard_link(&src, &target) {
                        Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                        Err(_) => {
                            std::fs::copy(&src, &target).context("电影归档失败")?;
                        }
                    }
                    out.push(target);
                }
                _ => {
                    let ep = req
                        .episode
                        .map(|e| e as u16)
                        .or_else(|| episode_number(&name))
                        .ok_or_else(|| anyhow!("无法识别集号:{name}"))?;
                    let ext = video_extension(&name).unwrap_or_else(|| "mkv".into());
                    let target = install(root, &req.title, ep, &src, &ext, df.size)?;
                    out.push(target);
                }
            }
        }
        Ok(out)
    }

    /// 通知媒体库的库目录（media_root 视角相对路径）
    fn library_dir(&self, req: &TaskRequest) -> String {
        match req.kind {
            MediaKind::Movie => PathBuf::from("movies")
                .join(&req.title)
                .to_string_lossy()
                .into_owned(),
            _ => PathBuf::from("tv")
                .join(&req.title)
                .to_string_lossy()
                .into_owned(),
        }
    }
}

impl Engine {
    /// 决策超时兜底:调 fallback 策略(默认 decider-auto)自动选定候选。
    /// 触发来源有两个:`decision_timeout` 到期,或决策扩展自己要求兜底。用户通过 HTTP 确认候选
    /// 走 [`Engine::confirm_candidate`],与兜底共用同一个先到先得的写入。
    /// 仅当任务仍处于 Deciding 且无 chosen 时生效;选定后由调用方重新 run_task 续跑。
    pub fn decide_fallback(&self, id: &str) -> Result<bool> {
        let Some(rec) = self.state.get_task(id)? else {
            return Ok(false);
        };
        if rec.stage != TaskStage::Deciding || rec.chosen.is_some() {
            return Ok(false);
        }
        let params: serde_json::Value =
            serde_json::from_str(rec.req.decision_params.as_deref().unwrap_or("{}"))
                .unwrap_or(serde_json::Value::Null);
        let fallback = params
            .get("fallback")
            .and_then(|f| f.as_str())
            .unwrap_or("decider-auto");
        let decider = self
            .registry
            .require(ExtensionKind::Decider, Some(fallback))?;
        let ctx = DecisionContext {
            task: rec.req.clone(),
            candidates: rec.candidates.clone(),
            params: rec
                .req
                .decision_params
                .clone()
                .unwrap_or_else(|| "{}".into()),
        };
        match decider.call_decide(ctx)? {
            Decision::Pick(cid) => {
                match self
                    .state
                    .choose_candidate(id, &cid, &format!("超时兜底选择:{cid}"))
                {
                    Ok(()) => {
                        self.emit(id);
                        Ok(true)
                    }
                    // HTTP 确认或取消抢在兜底之前生效，兜底让位。
                    Err(
                        TaskError::AlreadyChosen | TaskError::NotDeciding | TaskError::NotFound,
                    ) => Ok(false),
                    Err(TaskError::CandidateNotFound) => {
                        self.mark_failed(id, "兜底决策选中的候选不存在")?;
                        Ok(false)
                    }
                    Err(error) => Err(error.into()),
                }
            }
            Decision::RejectAll(reason) => {
                self.mark_failed(id, &format!("兜底决策拒绝:{reason}"))?;
                Ok(false)
            }
            Decision::AwaitUser => Ok(false),
        }
    }

    /// 解析决策超时秒数(默认 120)
    pub fn decision_timeout(&self, rec: &TaskRecord) -> u64 {
        serde_json::from_str::<serde_json::Value>(
            rec.req.decision_params.as_deref().unwrap_or("{}"),
        )
        .ok()
        .and_then(|v| v.get("timeout_sec").and_then(|t| t.as_u64()))
        .unwrap_or(120)
        .clamp(5, 3600)
    }
}

/// 决策策略短名规范化:auto → decider-auto(完整名原样返回)
fn normalize_decider(name: &str) -> String {
    if name.contains('-') {
        name.to_string()
    } else {
        format!("decider-{name}")
    }
}

fn query_of(req: &TaskRequest) -> SearchQuery {
    SearchQuery {
        title: req.title.clone(),
        episode: req.episode,
        season: None,
        kind: req.kind,
        params: "{}".into(),
    }
}

/// `guyu on-demand`：本地 CLI 驱动单任务
pub fn on_demand(
    title: &str,
    episode: Option<u32>,
    strategy: Option<&str>,
    link: Option<&str>,
    kind: Option<&str>,
) -> Result<()> {
    let config = Config::load()?;
    let state = Arc::new(State::open(&config.state_dir)?);
    let registry = Arc::new(ExtensionRegistry::load(&config, state.clone())?);
    let engine = Engine::new(config.clone(), state, registry);
    let kind = match kind {
        Some("movie") => MediaKind::Movie,
        Some("anime") => MediaKind::Anime,
        Some("tv") | None => {
            let is_anime = config
                .envs
                .get("ANIME_TITLES")
                .is_some_and(|v| v.split(',').any(|t| t.trim() == title));
            if is_anime {
                MediaKind::Anime
            } else {
                MediaKind::Tv
            }
        }
        Some(other) => bail!("未知媒体类型:{other}(tv/movie/anime)"),
    };
    let req = TaskRequest {
        title: title.to_string(),
        episode,
        kind,
        decision_strategy: strategy.map(String::from),
        share_url: link.map(String::from),
        decision_params: None,
    };
    let id = engine.start_task_sync(req)?;
    let rec = engine
        .state
        .get_task(&id)?
        .ok_or_else(|| anyhow!("任务记录丢失"))?;
    println!(
        "任务 {id} 阶段:{} 进度:{}% 消息:{}",
        rec.stage.as_str(),
        rec.progress,
        rec.message.unwrap_or_default()
    );
    if rec.stage == TaskStage::Failed {
        bail!(rec.error.unwrap_or_else(|| "任务失败".into()));
    }
    if rec.stage == TaskStage::Deciding {
        println!("（决策策略等待用户选择候选：请在 serve 模式下通过 HTTP 接口确认）");
    }
    Ok(())
}

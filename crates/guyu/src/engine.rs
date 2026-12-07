//! 引擎：任务状态机 + 管线阶段执行（搜索→校验→决策→转存→下载→整理→通知）。

use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use anyhow::{anyhow, bail, Context, Result};
use tracing::info;

use guyu_core::*;

use crate::config::Config;
use crate::extension::{EngineHandle, ExtensionRegistry};
use crate::state::State;

pub struct Engine {
    pub config: Config,
    pub state: Arc<State>,
    pub registry: Arc<ExtensionRegistry>,
    pub handle: Arc<EngineHandle>,
    event_sink: Mutex<Option<Arc<dyn Fn(TaskEvent) + Send + Sync>>>,
}

impl Engine {
    pub fn new(config: Config, state: Arc<State>, registry: Arc<ExtensionRegistry>) -> Self {
        let handle = Arc::new(EngineHandle::new(state.clone()));
        Self {
            config,
            state,
            registry,
            handle,
            event_sink: Mutex::new(None),
        }
    }

    /// serve 模式注册任务事件分发器
    pub fn set_event_sink(&self, f: Arc<dyn Fn(TaskEvent) + Send + Sync>) {
        *self.event_sink.lock().unwrap() = Some(f);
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
        self.state.update_task(
            id,
            stage,
            progress,
            message,
            candidates,
            chosen,
            error,
        )?;
        if let Some(sink) = self.event_sink.lock().unwrap().as_ref() {
            let ev = TaskEvent {
                task_id: id.to_string(),
                stage,
                progress,
                message: message.map(String::from),
                candidates: candidates.unwrap_or(&[]).to_vec(),
                chosen: chosen.map(String::from),
                error: error.map(String::from),
            };
            sink(ev);
        }
        Ok(())
    }

    /// 同步启动并执行任务（on-demand / CLI 用）
    pub fn start_task_sync(&self, req: TaskRequest) -> Result<String> {
        let id = self.state.create_task(&req)?;
        self.run_task(&id)?;
        Ok(id)
    }

    /// 提交任务到引擎队列（serve 模式由 worker 执行）
    pub fn enqueue_task(&self, req: TaskRequest) -> Result<String> {
        self.handle.start_task(req)
    }

    /// 失败终态(更新 + 广播事件)
    pub fn mark_failed(&self, id: &str, error: &str) -> Result<()> {
        self.update(id, TaskStage::Failed, 100, None, None, None, Some(error))
    }

    /// 取消终态(更新 + 广播事件)
    pub fn mark_cancelled(&self, id: &str) -> Result<()> {
        self.update(id, TaskStage::Cancelled, 100, None, None, None, None)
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
            rec = self.state.get_task(id)?.expect("任务记录丢失");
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
            rec = self.state.get_task(id)?.expect("任务记录丢失");
        }

        // 3. Deciding
        if rec.stage == TaskStage::Deciding {
            let chosen = match rec.chosen.clone() {
                Some(cid) => cid,
                None => {
                    let strategy = req
                        .decision_strategy
                        .as_deref()
                        .map(normalize_decider);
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
            rec = self.state.get_task(id)?.expect("任务记录丢失");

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
                .expect("已检查非空")
                .to_string_lossy()
                .into_owned();
            let indexed = notifier.call_verify_indexed(&first, &nparams)?;
            if !indexed {
                let msg = "媒体库未索引到目标文件";
                self.mark_failed(id, msg)?;
                bail!(msg);
            }
            self.update(
                id,
                TaskStage::Done,
                100,
                Some("完成"),
                None,
                None,
                None,
            )?;
            info!("任务 {id} 完成:{first}");
        }

        Ok(())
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
            MediaKind::Movie => PathBuf::from("movies").join(&req.title).to_string_lossy().into_owned(),
            _ => PathBuf::from("tv").join(&req.title).to_string_lossy().into_owned(),
        }
    }
}

impl Engine {
    /// 决策超时兜底:调 fallback 策略(默认 decider-auto)自动选定候选。
    /// 仅当任务仍处于 Deciding 且无 chosen 时生效;选定后由调用方重新 run_task 续跑。
    pub fn decide_fallback(&self, id: &str) -> Result<bool> {
        let Some(rec) = self.state.get_task(id)? else {
            return Ok(false);
        };
        if rec.stage != TaskStage::Deciding || rec.chosen.is_some() {
            return Ok(false);
        }
        let params: serde_json::Value = serde_json::from_str(
            rec.req
                .decision_params
                .as_deref()
                .unwrap_or("{}"),
        )
        .unwrap_or(serde_json::Value::Null);
        let fallback = params
            .get("fallback")
            .and_then(|f| f.as_str())
            .unwrap_or("decider-auto");
        let decider = self.registry.require(ExtensionKind::Decider, Some(fallback))?;
        let ctx = DecisionContext {
            task: rec.req.clone(),
            candidates: rec.candidates.clone(),
            params: rec.req.decision_params.clone().unwrap_or_else(|| "{}".into()),
        };
        match decider.call_decide(ctx)? {
            Decision::Pick(cid) => {
                if rec.candidates.iter().any(|c| c.id == cid) {
                    self.update(
                        id,
                        TaskStage::Deciding,
                        30,
                        Some(&format!("超时兜底选择:{cid}")),
                        None,
                        Some(&cid),
                        None,
                    )?;
                    Ok(true)
                } else {
                    self.mark_failed(id, "兜底决策选中的候选不存在")?;
                    Ok(false)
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
    pub fn decision_timeout(&self, rec: &crate::state::TaskRecord) -> u64 {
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
    let handle = Arc::new(EngineHandle::new(state.clone()));
    let registry = Arc::new(ExtensionRegistry::load(&config, state.clone(), handle.clone())?);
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
        println!("（决策策略等待用户选择候选，交互模式需聊天前端）");
    }
    Ok(())
}

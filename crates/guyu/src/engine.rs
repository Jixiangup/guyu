//! 引擎：任务状态机 + 管线阶段执行（搜索→校验→决策→转存→下载→整理→发布→通知）。

use std::{
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use tracing::{debug, info, warn};

use guyu_core::*;

use crate::config::Config;
use crate::events::event_of;
use crate::extension::{EngineHandle, ExtensionRegistry, LoadedExtension};
use crate::state::{State, TaskError, TaskRecord, now_ms};

/// 提交前就被拒绝的任务：请求本身不合法或当前环境没法安全地执行它。
#[derive(Debug)]
pub struct RequestRejected {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for RequestRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RequestRejected {}

/// 不带集号的剧集任务是「补全」任务：按元数据算出缺哪几集，逐集补上。电影没有集号，不算。
pub fn is_completion(req: &TaskRequest) -> bool {
    req.episode.is_none() && req.kind != MediaKind::Movie
}

/// 下载进度消息，例如 `下载 1.93/2.37 GiB · 18.6 MB/s`；总量未知时只显示已下字节。
fn download_progress_message(bytes: u64, total: u64, speed: f64) -> String {
    fn size(n: u64) -> String {
        const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
        const MIB: f64 = 1024.0 * 1024.0;
        if n as f64 >= GIB {
            format!("{:.2} GiB", n as f64 / GIB)
        } else {
            format!("{:.1} MiB", n as f64 / MIB)
        }
    }
    let speed_text = if speed >= 1024.0 * 1024.0 {
        format!("{:.1} MB/s", speed / (1024.0 * 1024.0))
    } else {
        format!("{:.0} KB/s", speed / 1024.0)
    };
    if total > 0 {
        format!("下载 {}/{} · {speed_text}", size(bytes), size(total))
    } else {
        format!("下载 {} · {speed_text}", size(bytes))
    }
}

type EventSink = Arc<dyn Fn(TaskEvent) + Send + Sync>;

pub struct Engine {
    /// 生效配置。设置页保存后由配置接口热更新，读取处按调用时点取当前值；
    /// 引擎方法在阻塞线程执行，用同步读写锁即可。
    pub config: RwLock<Config>,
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
            config: RwLock::new(config),
            state,
            registry,
            handle,
            event_sink: Mutex::new(None),
        }
    }

    /// 取当前生效配置的读锁。
    fn config(&self) -> RwLockReadGuard<'_, Config> {
        self.config.read().unwrap_or_else(PoisonError::into_inner)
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
        match message {
            Some(message) => tracing::info!(
                task_id = %id,
                stage = %stage.as_str(),
                progress,
                message,
                "任务阶段变更"
            ),
            None => tracing::info!(
                task_id = %id,
                stage = %stage.as_str(),
                progress,
                "任务阶段变更"
            ),
        }
        self.state
            .update_task(id, stage, progress, message, candidates, chosen, error)?;
        self.emit(id);
        Ok(())
    }

    /// 补全任务依赖元数据插件。没有它就拒绝：不知道缺哪几集时，转存会把整个分享一次存进网盘。
    pub fn check_request(&self, req: &TaskRequest) -> Result<(), RequestRejected> {
        if is_completion(req) && self.registry.by_kind(ExtensionKind::Metadata).is_empty() {
            return Err(RequestRejected {
                code: "episode_required",
                message: "tv/anime 任务需要指定 episode；不指定就是补全任务，要求安装 metadata 插件（如 metadata-tmdb）来查出缺哪几集".to_string(),
            });
        }
        Ok(())
    }

    /// 同步启动并执行任务（on-demand / CLI 用）
    pub fn start_task_sync(&self, req: TaskRequest) -> Result<String> {
        self.check_request(&req)?;
        let id = self.state.create_task(&req)?;
        self.run_task(&id)?;
        Ok(id)
    }

    /// 提交任务到引擎队列（serve 模式由 worker 执行）。先落库、广播 queued 事件，再唤醒 worker，
    /// 订阅者因此一定先看到 queued。
    pub fn submit_task(&self, req: TaskRequest) -> Result<TaskRecord> {
        self.check_request(&req)?;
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
        if is_completion(&req) {
            return self.run_completion(id, &req);
        }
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
                .config()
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
            let dparams = self.config().extension_config(&downloader.manifest);
            std::fs::create_dir_all(&self.config().staging_dir).with_context(|| {
                format!(
                    "无法创建下载暂存目录 {}（STAGING_DIR）",
                    self.config().staging_dir.display()
                )
            })?;
            let staging = self.config().staging_dir.to_string_lossy().into_owned();
            // 下载进度回调：宿主流式下载时周期上报，把字节进度写入任务记录并广播事件。
            let progress_state = self.state.clone();
            let progress_sink = self
                .event_sink
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let progress_id = id.to_string();
            let download_progress = move |bytes: u64, total: u64, speed: f64| {
                // 下载阶段占据 60–79 的进度带；总量未知时停留在 60。
                let percent = if total > 0 {
                    (60.0 + 19.0 * (bytes as f64 / total as f64))
                        .round()
                        .clamp(60.0, 79.0) as u8
                } else {
                    60
                };
                let message = download_progress_message(bytes, total, speed);
                if let Err(error) = progress_state.update_task(
                    &progress_id,
                    TaskStage::Downloading,
                    percent,
                    Some(&message),
                    None,
                    None,
                    None,
                ) {
                    warn!("任务 {progress_id} 下载进度写入失败:{error:#}");
                    return;
                }
                if let Some(sink) = &progress_sink
                    && let Ok(Some(record)) = progress_state.get_task(&progress_id)
                {
                    sink(event_of(&record, now_ms()));
                }
            };
            let downloaded = downloader.call_download(
                files,
                &staging,
                &dparams,
                Some(Box::new(download_progress)),
            )?;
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
                    let pparams = self.config().extension_config(&publisher.manifest);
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
            let nparams = self.config().extension_config(&notifier.manifest);
            let lib = self.library_dir(&req);
            notifier.call_notify_scan(&lib, &nparams)?;
            let first = installed
                .first()
                .and_then(|path| path.strip_prefix(&self.config().media_root).ok())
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
                        self.config().media_root.display()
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
                    .strip_prefix(&self.config().media_root)
                    .with_context(|| {
                        format!(
                            "入库路径 {} 不在 MEDIA_ROOT {} 之下",
                            target.display(),
                            self.config().media_root.display()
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

    /// 补全任务：查元数据算出缺哪几集，对每个缺集建一个子任务（走完整的单集流水线）。
    ///
    /// 子任务是普通任务，各有自己的状态和事件，失败可以单独重试。父任务在 `searching` 阶段，
    /// 消息里写当前进度，结束时无论补齐与否都是 `done`，缺集写在消息里。
    fn run_completion(&self, id: &str, req: &TaskRequest) -> Result<()> {
        self.update(
            id,
            TaskStage::Searching,
            5,
            Some("查询剧集元数据"),
            None,
            None,
            None,
        )?;

        let info = match self.lookup_series(req) {
            Ok(info) => info,
            Err(error) => {
                let msg = format!("查询剧集元数据失败:{error:#}");
                self.mark_failed(id, &msg)?;
                bail!(msg);
            }
        };
        let have = local_episodes(&self.config().media_root, &req.title)?;
        let missing = missing_episodes(&info.aired, &have);
        info!(
            "任务 {id} 补全《{}》:已播出 {} 集，最新第 {} 集，缺 {} 集",
            req.title,
            info.aired.len(),
            info.latest_aired,
            missing.len()
        );
        if missing.is_empty() {
            let msg = format!(
                "已是最新：已播出 {} 集，最新第 {} 集，媒体库里都有",
                info.aired.len(),
                info.latest_aired
            );
            self.update(id, TaskStage::Done, 100, Some(&msg), None, None, None)?;
            return Ok(());
        }

        let batch: Vec<u32> = missing
            .iter()
            .copied()
            .take(self.config().complete_limit)
            .collect();
        let mut succeeded = 0usize;
        let mut failed: Vec<u32> = Vec::new();
        for (index, episode) in batch.iter().enumerate() {
            if self.is_cancelled(id)? {
                info!("补全任务 {id} 已被取消，停止");
                return Ok(());
            }
            let progress = 10 + (80 * index / batch.len()) as u8;
            let msg = format!("补全 {}/{}：第 {episode} 集", index + 1, batch.len());
            self.update(
                id,
                TaskStage::Searching,
                progress,
                Some(&msg),
                None,
                None,
                None,
            )?;

            if self.run_child(req, *episode)? {
                succeeded += 1;
            } else {
                failed.push(*episode);
            }
        }

        let have = local_episodes(&self.config().media_root, &req.title)?;
        let remaining = missing_episodes(&info.aired, &have);
        let mut msg = if remaining.is_empty() {
            format!(
                "补全完成：补了 {succeeded} 集，已播出的 {} 集都齐了",
                info.aired.len()
            )
        } else {
            format!(
                "补了 {succeeded} 集，仍缺第 {} 集（已播出到第 {} 集）",
                format_episode_ranges(&remaining),
                info.latest_aired
            )
        };
        if !failed.is_empty() {
            msg.push_str(&format!("；失败的集：{}", format_episode_ranges(&failed)));
        }
        if missing.len() > batch.len() {
            msg.push_str(&format!(
                "；本次最多处理 {} 集（GUYU_COMPLETE_LIMIT），可再提交一次继续补",
                self.config().complete_limit
            ));
        }
        self.update(id, TaskStage::Done, 100, Some(&msg), None, None, None)?;
        info!("补全任务 {id} 结束:{msg}");
        Ok(())
    }

    fn lookup_series(&self, req: &TaskRequest) -> Result<SeriesInfo> {
        let metadata = self.registry.require(ExtensionKind::Metadata, None)?;
        let params = req.decision_params.as_deref().unwrap_or("{}");
        metadata.call_lookup(&req.title, req.kind, params)
    }

    fn is_cancelled(&self, id: &str) -> Result<bool> {
        Ok(self
            .state
            .get_task(id)?
            .is_some_and(|record| record.stage == TaskStage::Cancelled))
    }

    /// 为一集建子任务并同步跑完。补全是自动流程，没指定决策策略时用 `auto`，
    /// 否则每个子任务都会停下来等人点选。返回这一集是否成功入库。
    fn run_child(&self, parent: &TaskRequest, episode: u32) -> Result<bool> {
        let child = TaskRequest {
            episode: Some(episode),
            decision_strategy: parent
                .decision_strategy
                .clone()
                .or_else(|| Some("auto".to_string())),
            ..parent.clone()
        };
        let child_id = self.state.create_task(&child)?;
        self.emit(&child_id);

        if let Err(error) = self.run_task(&child_id) {
            warn!("补全子任务 {child_id}（第 {episode} 集）失败:{error:#}");
            let finished = self
                .state
                .get_task(&child_id)?
                .is_some_and(|record| record.stage.is_terminal());
            if !finished {
                self.mark_failed(&child_id, &format!("{error:#}"))?;
            }
        }
        Ok(self
            .state
            .get_task(&child_id)?
            .is_some_and(|record| record.stage == TaskStage::Done))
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
        let root = &self.config().media_root;
        let mut out = Vec::new();
        for df in downloaded {
            let src = self.config().staging_dir.join(&df.path);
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
                    // zip 压缩包：先解出视频再归档；裸视频走原路径。
                    if is_archive(&name) {
                        let unzip_dir = self.config().staging_dir.join(".unzip");
                        std::fs::create_dir_all(&unzip_dir).context("无法创建解压目录")?;
                        let video = extract_archive_video(&src, &unzip_dir)?;
                        let video_name = video
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        let ext = video_extension(&video_name).unwrap_or_else(|| "mkv".into());
                        let video_size = std::fs::metadata(&video)
                            .map(|meta| meta.len())
                            .unwrap_or(0);
                        let target =
                            install(root, &req.title, ep, &video, &ext, video_size, req.force)?;
                        if let Err(error) = std::fs::remove_file(&video) {
                            debug!("清理解压临时文件失败:{error}");
                        }
                        out.push(target);
                    } else {
                        let ext = video_extension(&name).unwrap_or_else(|| "mkv".into());
                        let target = install(root, &req.title, ep, &src, &ext, df.size, req.force)?;
                        out.push(target);
                    }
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

//! 引擎：按任务保存的方案顺序执行扩展，并持久化续跑产物。

use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex, PoisonError, RwLock, RwLockReadGuard},
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use tracing::{debug, info, warn};

use guyu_api::MetadataStatus;
use guyu_core::{
    ArtifactKind, Candidate, CloudFile, Decision, DecisionContext, DownloadedFile,
    ExtensionDeclaration, ExtensionKind, ItemStatus, LookupStatus, MediaInfo, MediaKind, Profile,
    ProfileStep, PublishedFile, ScheduleStatus, SearchQuery, TaskEvent, TaskRequest, episode_ref,
    extract_archive_video, format_episode_ranges, install, is_archive, local_episodes,
    merge_decisions, missing_episodes, split_season_suffix,
};

use crate::config::Config;
use crate::events::event_of;
use crate::extension::{
    EngineHandle, ExtensionRegistry, ExtensionSnapshot, LoadedExtension, TransferProgressFn,
    TransferSample,
};
use crate::metadata;
use crate::state::{State, TaskError, TaskRecord, TaskStepOutput, now_ms};
use guyu_api::{ErrorCode, TransferDirection, TransferInfo, TransferPhase};

/// 提交前就被拒绝的任务：请求本身不合法或当前环境没法安全地执行它。
#[derive(Debug)]
pub struct RequestRejected {
    pub code: ErrorCode,
    pub message: String,
}

impl std::fmt::Display for RequestRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RequestRejected {}

/// 开始任务失败的两种原因：请求本身要修，或任务状态不允许。
#[derive(Debug)]
pub enum StartFailure {
    /// 执行校验失败；草稿保留，调用方展示可修正原因。
    Rejected(RequestRejected),
    /// 任务不存在或状态不允许开始。
    Task(TaskError),
}

impl std::fmt::Display for StartFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StartFailure::Rejected(error) => std::fmt::Display::fmt(error, formatter),
            StartFailure::Task(error) => std::fmt::Display::fmt(error, formatter),
        }
    }
}

impl std::error::Error for StartFailure {}

/// 不带集号的剧集任务是「补全」任务：按元数据算出缺哪几集，逐集补上。电影没有集号，不算。
pub fn is_completion(req: &TaskRequest) -> bool {
    req.episodes.is_empty() && req.kind != MediaKind::Movie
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

/// 集号标签：有集号用「第 N 集」，否则用安全文件名。
fn transfer_label(sample: &TransferSample) -> String {
    match sample.episode {
        Some(episode) => format!("第 {episode} 集"),
        None => sample.file_name.clone(),
    }
}

fn size_text(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB)
    }
}

fn rate_text(rate: f64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    format!("{:.1} MiB/s", rate / MIB)
}

/// 一条进度/阶段消息。桌面与 Web 另外按结构化字段渲染，避免从文案反解析。
fn transfer_message(sample: &TransferSample) -> String {
    let label = transfer_label(sample);
    match (sample.direction, sample.phase) {
        (TransferDirection::Download, TransferPhase::Sending) => {
            if sample.total > 0 {
                format!(
                    "下载{label} · {} / {} · {}",
                    size_text(sample.bytes),
                    size_text(sample.total),
                    rate_text(sample.rate)
                )
            } else {
                format!(
                    "下载{label} · {} · {}",
                    size_text(sample.bytes),
                    rate_text(sample.rate)
                )
            }
        }
        (TransferDirection::Download, TransferPhase::Sent) => format!("下载{label}数据已收完"),
        (TransferDirection::Download, TransferPhase::Done) => format!("{label}下载完成"),
        (TransferDirection::Upload, TransferPhase::Sending) => {
            if sample.total > 0 {
                format!(
                    "上传{label} · {} / {} · {}",
                    size_text(sample.bytes),
                    size_text(sample.total),
                    rate_text(sample.rate)
                )
            } else {
                format!(
                    "上传{label} · {} · {}",
                    size_text(sample.bytes),
                    rate_text(sample.rate)
                )
            }
        }
        (TransferDirection::Upload, TransferPhase::Sent) => {
            format!("{label}上传数据已发送，正在核对远端文件")
        }
        (TransferDirection::Download, TransferPhase::Verifying)
        | (TransferDirection::Upload, TransferPhase::Verifying) => {
            if sample.total > 0 {
                format!(
                    "校验{label} · {} / {}",
                    size_text(sample.bytes),
                    size_text(sample.total)
                )
            } else {
                format!("校验{label} · {}", size_text(sample.bytes))
            }
        }
        (TransferDirection::Upload, TransferPhase::Done) => format!("{label}发布完成"),
    }
}

/// 把采样转换成对外的结构化传输信息。
fn transfer_info(sample: &TransferSample) -> TransferInfo {
    TransferInfo {
        direction: sample.direction,
        file_id: sample.file_id.clone(),
        file_name: sample.file_name.clone(),
        episode: sample.episode,
        bytes: sample.bytes,
        total: (sample.total > 0).then_some(sample.total),
        rate: (sample.rate > 0.0).then_some(sample.rate),
        phase: sample.phase,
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
        schedule: ScheduleStatus,
        progress: u8,
        message: Option<&str>,
        candidates: Option<&[Candidate]>,
        chosen: Option<&str>,
        error: Option<&str>,
    ) -> Result<()> {
        match message {
            Some(message) => tracing::info!(
                task_id = %id,
                schedule = %schedule.as_str(),
                progress,
                message,
                "任务状态变更"
            ),
            None => tracing::info!(
                task_id = %id,
                schedule = %schedule.as_str(),
                progress,
                "任务状态变更"
            ),
        }
        self.state
            .update_task(id, schedule, progress, message, candidates, chosen, error)?;
        self.emit(id);
        Ok(())
    }

    /// 补全任务依赖元数据扩展。没有它就拒绝：不知道缺哪几集时，转存会把整个分享一次存进网盘。
    pub fn check_request(&self, req: &TaskRequest) -> Result<(), RequestRejected> {
        self.check_request_with(&self.registry.snapshot(), req)
    }

    fn check_request_with(
        &self,
        snapshot: &ExtensionSnapshot,
        req: &TaskRequest,
    ) -> Result<(), RequestRejected> {
        if is_completion(req) && snapshot.by_kind(ExtensionKind::Metadata).is_empty() {
            return Err(RequestRejected {
                code: ErrorCode::EpisodeRequired,
                message: "tv/anime 任务需要指定 episodes；不指定就是补全任务，要求安装 metadata 扩展（如 metadata-tmdb）来查出缺哪几集".to_string(),
            });
        }
        Ok(())
    }

    /// 保存草稿：只落库、广播当前状态，然后异步查询展示元数据。不会入队或唤醒 worker。
    pub fn create_draft(&self, req: TaskRequest, profile: Option<&str>) -> Result<TaskRecord> {
        let id = self.state.create_task(&req, profile)?;
        self.request_metadata(&id);
        self.emit(&id);
        self.reload(&id)
    }

    /// 编辑草稿并重新查询元数据。只允许草稿，入队后执行参数锁定。
    pub fn update_draft(
        &self,
        id: &str,
        req: TaskRequest,
        profile: Option<&str>,
    ) -> Result<TaskRecord, TaskError> {
        // 只有标题、媒体类型或显式媒体 ID 变了才重新查询；只改集号等字段复用当前结果。
        let previous = self.state.get_task(id)?;
        let new_version = metadata::input_version(&req);
        let reuse = previous
            .as_ref()
            .is_some_and(|record| record.metadata_version == new_version)
            && previous.as_ref().is_some_and(|record| {
                matches!(
                    record.metadata.status,
                    MetadataStatus::Matched
                        | MetadataStatus::NoMatch
                        | MetadataStatus::NoExtension
                        | MetadataStatus::Loading
                )
            });
        let record = self.state.update_draft(id, &req, profile)?;
        if !reuse {
            self.request_metadata(id);
        }
        self.emit(id);
        Ok(record)
    }

    /// 显式开始任务：校验当前输入与方案后原子入队，再广播排队事件并唤醒 worker。
    ///
    /// 重复开始已排队的任务返回当前记录，不会入队两次。
    pub fn start_task(&self, id: &str) -> Result<TaskRecord, StartFailure> {
        let record = self
            .state
            .get_task(id)
            .map_err(|error| StartFailure::Task(TaskError::Storage(error)))?
            .ok_or(StartFailure::Task(TaskError::NotFound))?;
        if record.schedule != ScheduleStatus::Draft {
            return self.state.start_task(id).map_err(StartFailure::Task);
        }
        let snapshot = self.registry.snapshot();
        let mut req = record.req.clone();
        // 老草稿或复制出来的草稿可能只在片名里写季，入队前补一次拆分，
        // 让媒体库路径与集号匹配都用同一份季信息。
        if req.season.is_none()
            && let (title, Some(season)) = split_season_suffix(&req.title)
        {
            req.title = title;
            req.season = Some(season);
            self.state
                .update_draft(id, &req, None)
                .map_err(StartFailure::Task)?;
        }
        self.check_request_with(&snapshot, &req)
            .map_err(StartFailure::Rejected)?;
        if req
            .decision_params
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
        {
            metadata::explicit_media_id(req.decision_params.as_deref().unwrap_or("{}")).map_err(
                |error| {
                    StartFailure::Rejected(RequestRejected {
                        code: ErrorCode::InvalidField,
                        message: format!("{error:#}"),
                    })
                },
            )?;
        }
        // 已在媒体库里的集不再重复下载；全部已存在时保留草稿并提示。
        if !req.force && req.kind != MediaKind::Movie {
            let episodes = task_episodes(&req);
            if !episodes.is_empty() {
                let have = local_episodes(
                    &self.config().media_root,
                    &req.title,
                    req.effective_season(),
                )
                .map_err(|error| StartFailure::Task(TaskError::Storage(error)))?;
                let published = self
                    .state
                    .published_episodes(&req.title, req.effective_season())
                    .map_err(StartFailure::Task)?;
                let remaining: Vec<u32> = episodes
                    .iter()
                    .copied()
                    .filter(|episode| {
                        !published.contains(episode)
                            && u16::try_from(*episode)
                                .ok()
                                .is_none_or(|number| !have.contains_key(&number))
                    })
                    .collect();
                if remaining.is_empty() {
                    return Err(StartFailure::Rejected(RequestRejected {
                        code: ErrorCode::EpisodeExists,
                        message: "这些集已在媒体库，跳过下载（要替换请带 force）".to_string(),
                    }));
                }
                if remaining.len() != episodes.len() {
                    req.episodes.clone_from(&remaining);
                    self.state
                        .update_draft(id, &req, None)
                        .map_err(StartFailure::Task)?;
                }
            }
        }
        let record = self.state.start_task(id).map_err(StartFailure::Task)?;
        self.emit(id);
        self.handle.wake(id);
        Ok(record)
    }

    /// 取消从未被领取的排队任务；成功取消后允许转回草稿。
    pub fn unqueue_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let record = self.state.unqueue_task(id)?;
        self.emit(id);
        Ok(record)
    }

    /// 把取消排队的任务转回草稿，沿用任务 ID。
    pub fn revert_to_draft(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let record = self.state.revert_to_draft(id)?;
        self.emit(id);
        Ok(record)
    }

    /// 复制任务的可编辑输入成新草稿，并为新草稿查询元数据。
    pub fn copy_to_draft(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let new_id = self.state.copy_to_draft(id)?;
        self.request_metadata(&new_id);
        self.emit(&new_id);
        self.state.get_task(&new_id)?.ok_or(TaskError::NotFound)
    }

    /// 手动重新查询草稿元数据。
    pub fn refresh_metadata(&self, id: &str) -> Result<TaskRecord, TaskError> {
        if self.state.get_task(id)?.is_none() {
            return Err(TaskError::NotFound);
        }
        self.request_metadata(id);
        self.emit(id);
        self.state.get_task(id)?.ok_or(TaskError::NotFound)
    }

    /// 启动时恢复被中断的元数据查询：重启后草稿仍能拿到结果，或由用户手动重试。
    pub fn recover_interrupted_metadata(&self) -> Result<()> {
        for id in metadata::recover(&self.state)? {
            self.request_metadata(&id);
            self.emit(&id);
        }
        Ok(())
    }

    /// 触发一次异步元数据查询。没有 metadata 扩展时立即写 `no_extension`。
    fn request_metadata(&self, id: &str) {
        let Ok(Some(record)) = self.state.get_task(id) else {
            return;
        };
        let sink = self
            .event_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        metadata::request(
            self.state.clone(),
            self.registry.snapshot(),
            sink,
            record.req,
            id.to_string(),
        );
    }

    /// 同步创建、开始并执行任务（CLI 的本地执行路径）。
    ///
    /// 失败时草稿仍保留，返回的提示里带草稿 ID，用户可修正后再次开始。
    pub fn start_draft_sync(&self, req: TaskRequest) -> Result<String> {
        let record = self.create_draft(req, None)?;
        let id = record.id.clone();
        let snapshot = self.registry.snapshot();
        self.check_request_with(&snapshot, &record.req)?;
        self.state.start_task(&id)?;
        if let Err(error) = self.run_with_snapshot(&id, &snapshot) {
            if !self.reload(&id)?.schedule.is_terminal() {
                self.mark_failed(&id, &error.to_string())?;
            }
            return Err(error);
        }
        Ok(id)
    }

    /// 失败终态(更新 + 广播事件)
    pub fn mark_failed(&self, id: &str, error: &str) -> Result<()> {
        self.update(
            id,
            ScheduleStatus::Failed,
            100,
            None,
            None,
            None,
            Some(error),
        )
    }

    /// 取消任务并广播事件；对已取消的任务是无副作用的幂等操作。
    pub fn cancel_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        if self.state.cancel_task(id)? {
            self.emit(id);
        }
        self.state.get_task(id)?.ok_or(TaskError::NotFound)
    }

    /// 重试已失败的任务或失败分集，广播排队状态并唤醒 worker。
    pub fn retry_task(&self, id: &str) -> Result<TaskRecord, TaskError> {
        let record = self.state.retry_task(id)?;
        self.emit(id);
        self.handle.wake(id);
        Ok(record)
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
            // 草稿没有入队，可以直接删除；其他状态先取消，避免 worker 继续写。
            Ok(_) | Err(TaskError::Finished) | Err(TaskError::NotQueued) => {}
            Err(TaskError::NotFound) => return Ok(false),
            Err(error) => return Err(error.into()),
        }
        self.state.delete_task(id)
    }

    /// 按保存的方案继续执行，直到完成、挂起等待选择或遇到错误。
    ///
    /// 整轮执行固定在同一份扩展快照上：热重载只影响之后新开始的任务，不会让一轮任务
    /// 前半段用旧扩展、后半段用新扩展。
    ///
    /// # Errors
    /// 方案步骤缺失、持久产物不完整或扩展调用失败时，返回带步骤上下文的错误。
    pub fn run_task(&self, id: &str) -> Result<()> {
        let snapshot = self.registry.snapshot();
        self.run_with_snapshot(id, &snapshot)
    }

    fn run_with_snapshot(&self, id: &str, snapshot: &ExtensionSnapshot) -> Result<()> {
        let mut record = self.reload(id)?;
        // 草稿不会被 worker 执行；排队任务先原子领取，输给取消排队时直接退出。
        if record.schedule == ScheduleStatus::Draft {
            return Ok(());
        }
        if record.schedule == ScheduleStatus::Queued {
            if !self.state.claim_task(id)? {
                return Ok(());
            }
            record = self.reload(id)?;
        }
        if record.schedule.is_terminal() || record.schedule == ScheduleStatus::Parked {
            return Ok(());
        }
        if is_completion(&record.req) {
            if !self.run_completion(id, &record, snapshot)? {
                return Ok(());
            }
            record = self.reload(id)?;
            if record.schedule.is_terminal() || record.schedule == ScheduleStatus::Parked {
                return Ok(());
            }
        }
        // 分集都转存完了，任务却在入库/发布前被重试或重启打断：整理结果还留在本机媒体库，
        // 直接续跑发布和索引，不要因为「没有待处理分集」把整个任务判失败。
        if record.published_files.is_empty()
            && record.completed_step.is_none()
            && remaining_episodes(&record, &record.req).is_empty()
        {
            let episodes = task_episodes(&record.req);
            if !episodes.is_empty() && self.prepare_republish(id, &record, snapshot, &episodes)? {
                record = self.reload(id)?;
            }
        }
        let profile = record.profile.clone();
        let start = resume_index(&record, &profile)?;
        for (index, step) in profile.steps.iter().enumerate().skip(start) {
            let names = step_names(step);
            let representative = names.first().context("方案步骤没有扩展")?;
            let (progress, end) = step_progress(index, profile.steps.len());
            let step_label = if let Some(extension) = snapshot.get(representative) {
                let label = extension.manifest.declaration.label.clone();
                self.state
                    .set_task_step_with_label(id, index, representative, &label)?;
                label
            } else {
                self.state.set_task_step_at(id, index, representative)?;
                representative.to_string()
            };
            let group = self.resolve_step(snapshot, &profile, index, &names)?;
            let declaration = &group
                .first()
                .context("方案步骤没有扩展")?
                .manifest
                .declaration;
            // 进入新步骤时上一步的传输进度已经过期：不清掉的话，下载步骤的
            // 「100% 已完成」会一直挂在发布步骤上，看起来像任务已经完成。
            self.state.set_transfer(id, None)?;
            let message = format!("正在 {step_label}…");
            self.update(
                id,
                ScheduleStatus::Running,
                progress,
                Some(&message),
                None,
                None,
                None,
            )?;
            let request = step_request(&record, declaration.input)?;
            let output = self
                .run_step(
                    snapshot,
                    &record,
                    &request,
                    &group,
                    declaration,
                    progress,
                    end,
                )
                .with_context(|| {
                    format!(
                        "方案「{}」第 {} 步（{}）失败",
                        profile.name,
                        index + 1,
                        names.join("、")
                    )
                })?;
            let Some(output) = output else {
                return Ok(());
            };
            self.state.finish_task_step(id, index, output)?;
            record = self.reload(id)?;
        }

        if record.published_files.is_empty() && !record.local_files.is_empty() {
            // 还有没完成的集时只整理这些集；全部完成说明分集状态是转存阶段写下的，
            // 这里的本地文件仍需要按完整目标集整理入库。
            let request = if remaining_episodes(&record, &record.req).is_empty() {
                record.req.clone()
            } else {
                attempt_request(&record)?
            };
            self.library_files(id, &request, &record.local_files)?;
        }
        record = self.reload(id)?;
        let failed: Vec<u32> = record
            .items
            .iter()
            .filter(|item| item.status == ItemStatus::Failed)
            .map(|item| item.episode)
            .collect();
        let message = if failed.is_empty() {
            "完成".to_string()
        } else {
            format!(
                "完成入库，缺{}；可按分集失败原因重试",
                episode_range_label(&record.req, &failed)
            )
        };
        self.update(
            id,
            ScheduleStatus::Done,
            100,
            Some(message.as_str()),
            None,
            None,
            None,
        )?;
        if failed.is_empty() {
            self.cleanup_published_local(id, &record);
        }
        Ok(())
    }

    fn resolve_step(
        &self,
        snapshot: &ExtensionSnapshot,
        profile: &Profile,
        index: usize,
        names: &[&str],
    ) -> Result<Vec<Arc<LoadedExtension>>> {
        let group = names
            .iter()
            .map(|name| {
                snapshot.get(name).with_context(|| {
                    format!(
                        "方案「{}」第 {} 步需要扩展 {name}，请安装并加载该扩展",
                        profile.name,
                        index + 1
                    )
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let first = group.first().context("方案步骤没有扩展")?;
        let declaration = &first.manifest.declaration;
        for extension in group.iter().skip(1) {
            let member = &extension.manifest.declaration;
            if declaration.input != member.input
                || declaration.output != member.output
                || declaration.produces != member.produces
                || declaration.accepts != member.accepts
            {
                bail!(
                    "方案「{}」第 {} 步无法合并 {} 和 {} 的产物",
                    profile.name,
                    index + 1,
                    declaration.name,
                    member.name
                );
            }
        }
        if let Some(previous) = index
            .checked_sub(1)
            .and_then(|previous| profile.steps.get(previous))
            && let Some(producer) = step_names(previous)
                .into_iter()
                .find_map(|name| snapshot.get(name))
        {
            let producer = &producer.manifest.declaration;
            if !producer.output.can_feed(declaration.input) {
                bail!(
                    "扩展 {} 产出 {}，{} 需要 {}",
                    producer.name,
                    producer.output.as_str(),
                    declaration.name,
                    declaration.input.as_str()
                );
            }
            match (&producer.produces, declaration.accepts.as_slice()) {
                (None, []) => {}
                (Some(format), accepted) if accepted.contains(format) => {}
                _ => bail!(
                    "扩展 {} 的产物格式无法交给 {}",
                    producer.name,
                    declaration.name
                ),
            }
        }
        Ok(group)
    }

    fn run_step(
        &self,
        snapshot: &ExtensionSnapshot,
        record: &TaskRecord,
        request: &TaskRequest,
        group: &[Arc<LoadedExtension>],
        declaration: &ExtensionDeclaration,
        progress: u8,
        end: u8,
    ) -> Result<Option<TaskStepOutput>> {
        use ArtifactKind::*;
        let id = &record.id;
        let episodes = task_episodes(request);
        let season = request.effective_season();
        let output = match (declaration.input, declaration.output) {
            (Query, Candidates) => {
                let mut found = Vec::new();
                if let Some(candidate) = direct_candidate(request) {
                    found.push(candidate);
                } else {
                    let query = self.query_of(request);
                    let mut errors = Vec::new();
                    for extension in group {
                        match extension.call_search(query.clone(), &episodes) {
                            Ok(items) => found.extend(items),
                            Err(error) => {
                                let name = &extension.manifest.declaration.name;
                                warn!(task_id = %id, extension = %name, %error, "搜索扩展失败，继续使用其它扩展结果");
                                errors.push(format!("{name}:{error:#}"));
                            }
                        }
                    }
                    if found.is_empty() && !errors.is_empty() {
                        bail!("搜索失败：{}", errors.join("；"));
                    }
                }
                if found.is_empty() {
                    bail!("未找到候选资源");
                }
                TaskStepOutput::Candidates(dedupe_candidates(found))
            }
            (Candidates, Candidates) => {
                let candidates = step_candidates(record, request)?;
                let mut found = Vec::new();
                let query = self.query_of(request);
                let mut errors = Vec::new();
                for extension in group {
                    match extension.call_validate(query.clone(), candidates.clone(), &episodes) {
                        Ok(items) => found.extend(items),
                        Err(error) => {
                            let name = &extension.manifest.declaration.name;
                            warn!(task_id = %id, extension = %name, %error, "校验扩展失败，继续使用其它扩展结果");
                            errors.push(format!("{name}:{error:#}"));
                        }
                    }
                }
                found = dedupe_candidates(found);
                if task_episodes(request).len() > 0
                    && !task_episodes(request).iter().all(|episode| {
                        found.iter().any(|candidate| {
                            candidate_file_episodes(candidate, season).contains(episode)
                        })
                    })
                {
                    let scope = task_episodes(request);
                    self.supplement_missing_candidates(snapshot, request, &mut found, &scope);
                }
                if found.is_empty() {
                    if !errors.is_empty() {
                        bail!("候选校验后无有效资源：{}", errors.join("；"));
                    }
                    bail!("候选校验后无有效资源");
                }
                TaskStepOutput::Candidates(dedupe_candidates(found))
            }
            (Candidates, Choice) => {
                let candidates = step_candidates(record, request)?;
                let chosen = match record.chosen.clone() {
                    Some(chosen) => chosen,
                    None => match self.decide(snapshot, group, request, &candidates)? {
                        Decision::Pick(chosen) => chosen,
                        Decision::AwaitUser => {
                            // 直链起步也要先把候选落库，确认接口才能核对选项。
                            self.update(
                                id,
                                ScheduleStatus::Running,
                                progress,
                                None,
                                Some(&candidates),
                                None,
                                None,
                            )?;
                            self.state.mark_parked(id, "等待用户选择候选")?;
                            self.emit(id);
                            return Ok(None);
                        }
                        Decision::RejectAll(reason) => bail!("决策拒绝:{reason}"),
                    },
                };
                if !candidates.iter().any(|candidate| candidate.id == chosen) {
                    bail!("决策选中的候选 {chosen} 不存在");
                }
                // 转存续跑只读已经落库的候选和选择。
                if record.candidates.is_empty() {
                    self.update(
                        id,
                        ScheduleStatus::Running,
                        progress,
                        None,
                        Some(&candidates),
                        None,
                        None,
                    )?;
                }
                TaskStepOutput::Choice(chosen)
            }
            (Choice, RemoteFiles) => {
                let narrow = attempt_request(record)?;
                match self.transfer_with_fallback(id, &narrow, group, progress)? {
                    TransferOutcome::Done(files) => TaskStepOutput::RemoteFiles(files),
                    TransferOutcome::AwaitUser => return Ok(None),
                }
            }
            (RemoteFiles, LocalFiles) => {
                if record.files.is_empty() {
                    bail!("缺少云端文件，不能下载；请重试任务");
                }
                let files =
                    self.download_files(id, group, &record.files, &episodes, progress, end)?;
                let files = self.normalize_downloaded_names(request, &record, files)?;
                let files =
                    self.scope_files(id, request, files, "没有下载到目标集", |file| {
                        file_episode(&file.path, season)
                    })?;
                TaskStepOutput::LocalFiles(files)
            }
            (LocalFiles, LibraryFiles) => {
                let files = self.library_files(id, request, &record.local_files)?;
                let expected_step = record.step_index;
                let sent: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
                let upload_progress = {
                    let state = self.state.clone();
                    let sink = self
                        .event_sink
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    let task_id = id.to_string();
                    let sent = Arc::clone(&sent);
                    Arc::new(Box::new(move |sample: TransferSample| {
                        let Ok(Some(record)) = state.get_task(&task_id) else {
                            return;
                        };
                        if record.schedule != ScheduleStatus::Running
                            || record.step_index != expected_step
                        {
                            return;
                        }
                        if matches!(sample.phase, TransferPhase::Sent | TransferPhase::Done) {
                            sent.lock()
                                .unwrap_or_else(PoisonError::into_inner)
                                .insert(sample.file_id.clone());
                        }
                        let message = transfer_message(&sample);
                        if let Err(error) =
                            state.set_transfer(&task_id, Some(&transfer_info(&sample)))
                        {
                            warn!(task_id = %task_id, %error, "无法写入上传进度");
                        }
                        if let Err(error) = state.update_task(
                            &task_id,
                            ScheduleStatus::Running,
                            record.progress,
                            Some(&message),
                            None,
                            None,
                            None,
                        ) {
                            warn!(task_id = %task_id, %error, "无法写入上传消息");
                            return;
                        }
                        if let Some(sink) = &sink
                            && let Ok(Some(record)) = state.get_task(&task_id)
                        {
                            sink(event_of(&record, now_ms()));
                        }
                    }) as TransferProgressFn)
                };
                let mut published = Vec::new();
                let mut targets = HashSet::new();
                for extension in group {
                    for file in extension.call_publish(
                        files.clone(),
                        &episodes,
                        Some(upload_progress.clone()),
                    )? {
                        if targets.insert(file.target.clone()) {
                            published.push(file);
                        }
                    }
                }
                // 发布完成在扩展返回之后记录：此时远端大小核对已经通过。
                for file in &published {
                    let uploaded = sent
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .contains(&file.source);
                    let label = match file_episode(&file.target, season) {
                        Some(episode) => format!("第 {episode} 集"),
                        None => file.target.clone(),
                    };
                    let message = if uploaded {
                        format!("{label}发布完成")
                    } else {
                        format!("{label}无需上传（本机发布或远端已存在）")
                    };
                    self.update(
                        id,
                        ScheduleStatus::Running,
                        record.progress,
                        Some(&message),
                        None,
                        None,
                        None,
                    )?;
                }
                let files =
                    self.scope_files(id, request, published, "没有发布目标集", |file| {
                        file_episode(&file.target, season)
                    })?;
                TaskStepOutput::LibraryFiles(files)
            }
            (LibraryFiles, Indexed) => {
                let files = if record.published_files.is_empty() {
                    self.library_files(id, request, &record.local_files)?
                } else {
                    record.published_files.clone()
                };
                let library = self.library_dir(request);
                for extension in group {
                    extension.call_notify_scan(&library, &episodes)?;
                }
                let mut indexed = Vec::new();
                let mut index_errors: Vec<(u32, String)> = Vec::new();
                for file in files {
                    let mut found = false;
                    let mut last_error: Option<String> = None;
                    for extension in group {
                        match self.wait_indexed(extension, &file.target, &episodes) {
                            Ok(true) => {
                                found = true;
                                break;
                            }
                            Ok(false) => {}
                            Err(error) => {
                                warn!(task_id = %id, path = %file.target, %error, "验证索引失败");
                                last_error = Some(format!("{error:#}"));
                            }
                        }
                    }
                    if found {
                        indexed.push(file);
                    } else if let Some(episode) = file_episode(&file.target, season) {
                        let reason = match last_error {
                            Some(error) => format!("媒体库未索引到目标文件：{error}"),
                            None => "媒体库未索引到目标文件".to_string(),
                        };
                        index_errors.push((episode, reason));
                    }
                }
                let files = self.scope_files(
                    id,
                    request,
                    indexed,
                    "媒体库未索引到目标文件",
                    |file| file_episode(&file.target, season),
                )?;
                for (episode, error) in index_errors {
                    if !files
                        .iter()
                        .any(|file| file_episode(&file.target, season) == Some(episode))
                    {
                        self.state
                            .set_episode_result(id, episode, true, Some(&error))?;
                    }
                }
                TaskStepOutput::Indexed(files)
            }
            (input, output) => bail!(
                "扩展 {} 声明了宿主无法执行的端口 {} → {}",
                declaration.name,
                input.as_str(),
                output.as_str()
            ),
        };
        Ok(Some(output))
    }

    fn decide(
        &self,
        snapshot: &ExtensionSnapshot,
        group: &[Arc<LoadedExtension>],
        request: &TaskRequest,
        candidates: &[Candidate],
    ) -> Result<Decision> {
        let context = DecisionContext {
            task: request.clone(),
            candidates: candidates.to_vec(),
            params: request
                .decision_params
                .clone()
                .unwrap_or_else(|| "{}".into()),
        };
        if let Some(strategy) = request
            .decision_strategy
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            let name = normalize_decider(strategy);
            let extension = self.require_decider(snapshot, &name)?;
            return extension.call_decide(context);
        }
        let decisions = group
            .iter()
            .map(|extension| extension.call_decide(context.clone()))
            .collect::<Result<Vec<_>>>()?;
        Ok(merge_decisions(&decisions))
    }

    fn require_decider(
        &self,
        snapshot: &ExtensionSnapshot,
        name: &str,
    ) -> Result<Arc<LoadedExtension>> {
        let extension = snapshot
            .get(name)
            .with_context(|| format!("决策扩展 {name} 未安装或未构建"))?;
        let declaration = &extension.manifest.declaration;
        if (declaration.input, declaration.output)
            != (ArtifactKind::Candidates, ArtifactKind::Choice)
        {
            bail!("扩展 {name} 不能将 candidates 产物转换成 choice");
        }
        Ok(extension)
    }

    /// 搜索/校验查询。媒体有分集标题与首播日期时一起带上，让校验扩展能按
    /// 「第10期下」这样的原始标题匹配，而不是猜期号与集号的换算关系。
    fn query_of(&self, req: &TaskRequest) -> SearchQuery {
        let mut query = base_query(req);
        let Some(media_id) = req.media_id.as_deref() else {
            return query;
        };
        let Ok(Some(media)) = self.state.get_media(media_id) else {
            return query;
        };
        query.year = media.year;
        let target_season = req.effective_season();
        // 作品的 year 是首播年份；长番的后续季是另一年上线。拿首播年份筛文件名会把
        // 标注了目标季年份的真片源全部剔掉，只剩没有年份标注的候选。多季请用季首播年。
        if media.kind != MediaKind::Movie {
            match self.state.season_air_year(media_id, target_season) {
                Ok(Some(year)) => query.year = Some(year),
                Ok(None) => {}
                Err(error) => warn!(
                    media_id,
                    season = target_season,
                    %error,
                    "读取目标季首播年份失败，沿用作品年份搜索"
                ),
            }
        }
        let Some(season) = media
            .seasons
            .iter()
            .find(|season| season.number == target_season)
        else {
            return query;
        };
        if season.episodes.is_empty() {
            return query;
        }
        let episodes: Vec<serde_json::Value> = season
            .episodes
            .iter()
            .map(|episode| {
                serde_json::json!({
                    "number": episode.number,
                    "name": episode.name,
                    "air_date": episode.air_date,
                })
            })
            .collect();
        let mut params = serde_json::Map::new();
        params.insert("episodes".to_string(), serde_json::Value::Array(episodes));
        if let Some(original) = media.original_title.as_deref()
            && !original.trim().is_empty()
        {
            params.insert(
                "original_title".to_string(),
                serde_json::Value::String(original.to_string()),
            );
        }
        if media.title != query.title && !media.title.trim().is_empty() {
            params.insert(
                "media_title".to_string(),
                serde_json::Value::String(media.title.clone()),
            );
        }
        let aliases: Vec<String> = serde_json::from_str::<serde_json::Value>(
            req.decision_params.as_deref().unwrap_or("{}"),
        )
        .ok()
        .and_then(|value| {
            value
                .get("aliases")
                .and_then(serde_json::Value::as_array)
                .map(|aliases| {
                    aliases
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .filter(|alias| !alias.trim().is_empty())
                        .map(str::to_string)
                        .collect()
                })
        })
        .unwrap_or_default();
        if !aliases.is_empty() {
            params.insert(
                "aliases".to_string(),
                serde_json::Value::Array(
                    aliases.into_iter().map(serde_json::Value::String).collect(),
                ),
            );
        }
        query.params = serde_json::Value::Object(params).to_string();
        query
    }

    /// 校验后仍有缺集时，在剩余预算内针对缺集再搜索、盘点并合并候选。
    ///
    /// 单次搜索/校验扩展失败只记录日志，不影响已有候选；补充候选使用新的
    /// 唯一 id，避免与已有候选尝试记录混淆。
    fn supplement_missing_candidates(
        &self,
        snapshot: &ExtensionSnapshot,
        request: &TaskRequest,
        found: &mut Vec<Candidate>,
        scope: &[u32],
    ) {
        let search_extensions = snapshot.by_kind(ExtensionKind::Search);
        let validator_extensions = snapshot.by_kind(ExtensionKind::Validator);
        if search_extensions.is_empty() || validator_extensions.is_empty() || scope.is_empty() {
            return;
        }
        let season = request.effective_season();
        for round in 0..2 {
            let covered: HashSet<u32> = found
                .iter()
                .flat_map(|candidate| candidate_file_episodes(candidate, season))
                .collect();
            let missing: Vec<u32> = scope
                .iter()
                .copied()
                .filter(|episode| !covered.contains(episode))
                .collect();
            if missing.is_empty() {
                break;
            }
            let mut query = self.query_of(request);
            let mut params = match serde_json::from_str::<serde_json::Value>(&query.params) {
                Ok(serde_json::Value::Object(map)) => map,
                _ => serde_json::Map::new(),
            };
            params.insert("missing_episodes".to_string(), serde_json::json!(missing));
            query.params = serde_json::Value::Object(params).to_string();
            query.episode = (missing.len() == 1).then_some(missing[0]);

            let mut fresh = Vec::new();
            for extension in &search_extensions {
                match extension.call_search(query.clone(), &missing) {
                    Ok(items) => fresh.extend(items),
                    Err(error) => warn!(
                        title = %request.title,
                        extension = %extension.manifest.declaration.name,
                        %error,
                        "缺集补搜失败，继续使用已有候选"
                    ),
                }
            }
            if fresh.is_empty() {
                break;
            }
            let existing_urls: HashSet<String> = found
                .iter()
                .map(|candidate| candidate.share_url.clone())
                .collect();
            fresh.retain(|candidate| !existing_urls.contains(&candidate.share_url));
            fresh = dedupe_candidates(fresh);
            if fresh.is_empty() {
                break;
            }
            let mut used_ids: HashSet<String> =
                found.iter().map(|candidate| candidate.id.clone()).collect();
            for (index, candidate) in fresh.iter_mut().enumerate() {
                let mut id = format!("supp{}-{round}-{index}", found.len());
                while !used_ids.insert(id.clone()) {
                    id.push('x');
                }
                candidate.id = id;
            }
            let mut validated = Vec::new();
            let validate_query = self.query_of(request);
            for extension in &validator_extensions {
                match extension.call_validate(validate_query.clone(), fresh.clone(), &missing) {
                    Ok(items) => validated.extend(items),
                    Err(error) => warn!(
                        title = %request.title,
                        extension = %extension.manifest.declaration.name,
                        %error,
                        "缺集补搜的候选校验失败，保留已有候选"
                    ),
                }
            }
            if validated.is_empty() {
                break;
            }
            info!(
                title = %request.title,
                round,
                added = validated.len(),
                "缺集补搜得到新的通过校验候选"
            );
            found.extend(dedupe_candidates(validated));
        }
    }

    fn transfer_files(
        &self,
        group: &[Arc<LoadedExtension>],
        request: &TaskRequest,
        candidate: &Candidate,
        episodes: &[u32],
    ) -> Result<Vec<CloudFile>> {
        let mut query = self.query_of(request);
        let mut params = match serde_json::from_str::<serde_json::Value>(&query.params) {
            Ok(serde_json::Value::Object(map)) => map,
            _ => serde_json::Map::new(),
        };
        params.insert("target_episodes".to_string(), serde_json::json!(episodes));
        params.insert(
            "title".to_string(),
            serde_json::Value::String(request.title.clone()),
        );
        params.insert(
            "kind".to_string(),
            serde_json::Value::String(request.kind.as_str().to_string()),
        );
        query.params = serde_json::Value::Object(params).to_string();
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for extension in group {
            for file in extension.call_transfer(query.clone(), candidate, episodes)? {
                if seen.insert(file.id.clone()) {
                    files.push(file);
                }
            }
        }
        Ok(files)
    }

    /// 按候选池转存：自动选中失败时换下一个已验证候选，人工选中失败时回到选择。
    ///
    /// 只处理仍未完成的分集；每次尝试的原因、目标集号和轮次都落库，
    /// 重试任务时仍能在活动里看到上一轮为什么切换。
    fn transfer_with_fallback(
        &self,
        id: &str,
        request: &TaskRequest,
        group: &[Arc<LoadedExtension>],
        progress: u8,
    ) -> Result<TransferOutcome> {
        let mut files: Vec<CloudFile> = Vec::new();
        let mut last_reason: Option<String> = None;
        let mut tried = 0usize;
        let season = request.effective_season();
        let user_chosen = self.reload(id)?.chosen_source == Some(crate::state::ChoiceSource::User);
        let mut attempt_limit = self
            .reload(id)?
            .candidates
            .len()
            .clamp(1, MAX_TRANSFER_CANDIDATES);
        let mut iteration = 0usize;
        let mut supplemented = false;

        loop {
            if iteration >= attempt_limit {
                if !supplemented {
                    supplemented = true;
                    let record = self.reload(id)?;
                    let remaining = remaining_episodes(&record, request);
                    if !remaining.is_empty() && request.kind != MediaKind::Movie {
                        let mut candidates = record.candidates.clone();
                        let snapshot = self.registry.snapshot();
                        self.supplement_missing_candidates(
                            &snapshot,
                            request,
                            &mut candidates,
                            &remaining,
                        );
                        let added = candidates.len().saturating_sub(record.candidates.len());
                        if added > 0 {
                            self.update(
                                id,
                                ScheduleStatus::Running,
                                progress,
                                Some(&format!(
                                    "候选池无可用源，已针对缺集补搜到 {added} 个新候选"
                                )),
                                Some(&candidates),
                                None,
                                None,
                            )?;
                            attempt_limit =
                                (iteration + added).min(iteration + MAX_TRANSFER_CANDIDATES);
                        }
                    }
                }
                if iteration >= attempt_limit {
                    break;
                }
            }
            iteration += 1;
            let record = self.reload(id)?;
            let remaining = remaining_episodes(&record, request);
            if remaining.is_empty() && request.kind != MediaKind::Movie {
                // 所有目标集都已转存过：不要再用空目标集调一次扩展，否则会覆盖已落库的文件。
                return Ok(TransferOutcome::Done(if files.is_empty() {
                    record.files.clone()
                } else {
                    files
                }));
            }
            let Some(candidate) = pick_candidate(&record, &remaining, season) else {
                break;
            };
            let attempt_episodes = attempt_episodes_for(&candidate, &remaining, season);
            if !remaining.is_empty() && attempt_episodes.is_empty() {
                last_reason = Some("候选里没有目标集的文件".to_string());
                self.note_switch(
                    id,
                    &record,
                    &candidate,
                    &remaining,
                    "候选里没有目标集的文件",
                )?;
                continue;
            }
            tried += 1;
            match self.transfer_files(group, request, &candidate, &attempt_episodes) {
                Ok(transferred) => {
                    if request.kind == MediaKind::Movie {
                        for file in transferred {
                            if !files.iter().any(|existing| existing.id == file.id) {
                                files.push(file);
                            }
                        }
                        if !files.is_empty() {
                            return Ok(TransferOutcome::Done(files));
                        }
                        last_reason = Some("转存没有返回正片文件".to_string());
                        self.note_switch(
                            id,
                            &record,
                            &candidate,
                            &attempt_episodes,
                            "转存没有返回正片文件",
                        )?;
                        continue;
                    }
                    let got = transferred_episodes_for(
                        &candidate,
                        &transferred,
                        &attempt_episodes,
                        season,
                    );
                    if got.is_empty() {
                        let reason = "转存返回的文件无法对应到目标集".to_string();
                        last_reason = Some(reason.clone());
                        warn!(task_id = %id, candidate = %candidate.id, %reason, "转存结果无法对应到目标集");
                        self.note_switch(id, &record, &candidate, &attempt_episodes, &reason)?;
                        continue;
                    }
                    for file in transferred {
                        if !files.iter().any(|existing| existing.id == file.id) {
                            files.push(file);
                        }
                    }
                    // 按实际返回的文件逐集记录：扩展可能只转存了部分目标集。
                    for episode in &got {
                        self.state.set_episode_result(id, *episode, false, None)?;
                    }
                    let missing_attempted: Vec<u32> = attempt_episodes
                        .iter()
                        .copied()
                        .filter(|episode| !got.contains(episode))
                        .collect();
                    if !missing_attempted.is_empty() {
                        let reason = format!(
                            "候选只转存了部分目标集，缺{}",
                            format_episode_ranges(&missing_attempted)
                        );
                        warn!(task_id = %id, candidate = %candidate.id, %reason, "候选部分成功，剩余集继续换源");
                        last_reason = Some(reason.clone());
                        self.note_switch(id, &record, &candidate, &missing_attempted, &reason)?;
                    }
                }
                Err(error) => {
                    let reason = summarize_transfer_error(&error);
                    warn!(task_id = %id, candidate = %candidate.id, %reason, "候选转存失败，尝试下一个");
                    last_reason = Some(reason.clone());
                    self.note_switch(id, &record, &candidate, &attempt_episodes, &reason)?;
                }
            }
        }

        let record = self.reload(id)?;
        let remaining = remaining_episodes(&record, request);
        if remaining.is_empty() && (request.kind != MediaKind::Movie || !files.is_empty()) {
            return Ok(TransferOutcome::Done(files));
        }
        let reason =
            last_reason.unwrap_or_else(|| "候选池已遍历完，没有候选能覆盖剩余集".to_string());
        for episode in &remaining {
            self.state
                .set_episode_result(id, *episode, true, Some(&reason))?;
        }
        // 已经转存到一部分集时，不能因为剩下的集找不到就把整条任务判失败：
        // 先把找到的集送进下载、发布和入库，缺集在分集结果里如实标失败。
        let transferred = if files.is_empty() {
            record.files.clone()
        } else {
            files
        };
        if !transferred.is_empty() {
            let done = task_episodes(request).len().saturating_sub(remaining.len());
            self.update(
                id,
                ScheduleStatus::Running,
                progress,
                Some(&format!(
                    "已转存 {done} 集，缺{}；继续整理已找到的集",
                    episode_range_label(request, &remaining)
                )),
                None,
                None,
                None,
            )?;
            return Ok(TransferOutcome::Done(transferred));
        }
        if user_chosen {
            // 人工选中的候选失败：清掉选择，带着失败原因回到候选选择。
            self.state.clear_chosen(id)?;
            self.update(
                id,
                ScheduleStatus::Running,
                progress,
                Some(&format!("所选候选失败：{reason}；请重新选择候选")),
                None,
                None,
                None,
            )?;
            self.state.mark_parked(id, "所选候选失败，请重新选择候选")?;
            self.emit(id);
            return Ok(TransferOutcome::AwaitUser);
        }
        bail!(
            "转存失败：{reason}（已尝试 {tried} 个候选，剩余{}）",
            episode_range_label(request, &remaining)
        )
    }

    /// 记一次换源：落库尝试记录、更新任务消息并广播，界面据此展示切换原因。
    fn note_switch(
        &self,
        id: &str,
        record: &TaskRecord,
        candidate: &Candidate,
        episodes: &[u32],
        reason: &str,
    ) -> Result<()> {
        let attempt = guyu_api::CandidateAttempt {
            candidate_id: candidate.id.clone(),
            episodes: episodes.to_vec(),
            reason: reason.to_string(),
            at: now_ms(),
            round: record.attempt_round,
        };
        self.state.record_attempt(id, &attempt)?;
        self.state.clear_chosen(id)?;
        let targets = if episodes.is_empty() {
            "整条分享".to_string()
        } else {
            episode_range_label(&record.req, episodes)
        };
        self.update(
            id,
            ScheduleStatus::Running,
            record.progress,
            Some(&format!(
                "候选 {} 在{targets}失败：{reason}；换用其他候选",
                candidate.id
            )),
            None,
            None,
            None,
        )?;
        Ok(())
    }

    fn download_files(
        &self,
        id: &str,
        group: &[Arc<LoadedExtension>],
        remote: &[CloudFile],
        episodes: &[u32],
        start: u8,
        end: u8,
    ) -> Result<Vec<DownloadedFile>> {
        let staging = self.config().staging_dir.clone();
        std::fs::create_dir_all(&staging).with_context(|| {
            format!("无法创建下载暂存目录 {}（STAGING_DIR）", staging.display())
        })?;
        let expected_step = self.reload(id)?.step_index;
        let progress =
            Arc::new(self.transfer_progress(id, start, end, remote.len().max(1), expected_step));
        let mut files = Vec::new();
        let mut seen = HashSet::new();
        for extension in group {
            for file in
                extension.call_download(remote.to_vec(), episodes, Some(progress.clone()))?
            {
                if seen.insert(file.path.clone()) {
                    files.push(file);
                }
            }
        }
        Ok(files)
    }

    /// 把下载得到的文件按校验阶段确认的「文件名 → 集号」改名成规范命名。
    ///
    /// 综艺的「第10期下」这类名字不能只靠文件名猜绝对集号；校验时已经用
    /// 元数据标题确认过它属于第 20 集，这里把结果固化成 `S04E20`，后续整理、
    /// 入库和界面都按同一个集号走。
    fn normalize_downloaded_names(
        &self,
        request: &TaskRequest,
        record: &TaskRecord,
        files: Vec<DownloadedFile>,
    ) -> Result<Vec<DownloadedFile>> {
        if request.kind != MediaKind::Series {
            return Ok(files);
        }
        let mut episodes_by_file: HashMap<String, Option<u32>> = HashMap::new();
        for candidate in &record.candidates {
            for entry in candidate_episode_files(candidate) {
                for key in [entry.name.as_str(), entry.path.as_str()] {
                    episodes_by_file
                        .entry(key.to_string())
                        .and_modify(|existing| {
                            if *existing != Some(entry.episode) {
                                *existing = None;
                            }
                        })
                        .or_insert(Some(entry.episode));
                }
            }
        }

        let staging = self.config().staging_dir.clone();
        let season = request.effective_season();
        let mut normalized = Vec::with_capacity(files.len());
        for mut file in files {
            let relative = PathBuf::from(&file.path);
            let path = if relative.is_absolute() {
                relative.clone()
            } else {
                staging.join(&relative)
            };
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                normalized.push(file);
                continue;
            };
            let episode = path_episode(&file.path, season)
                .or_else(|| episodes_by_file.get(name).copied().flatten())
                .or_else(|| episodes_by_file.get(&file.path).copied().flatten());
            let Some(episode) = episode else {
                normalized.push(file);
                continue;
            };
            let extension = path
                .extension()
                .and_then(|extension| extension.to_str())
                .map(|extension| format!(".{extension}"))
                .unwrap_or_default();
            let target = path.with_file_name(format!(
                "{} S{season:02}E{episode:02}{extension}",
                request.title
            ));
            if target != path {
                match std::fs::rename(&path, &target) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                        let same_size = std::fs::metadata(&path)
                            .ok()
                            .zip(std::fs::metadata(&target).ok())
                            .is_some_and(|(left, right)| left.len() == right.len());
                        if same_size {
                            std::fs::remove_file(&path).with_context(|| {
                                format!("无法删除重复的下载文件 {}", path.display())
                            })?;
                        } else {
                            std::fs::remove_file(&target).with_context(|| {
                                format!("无法替换已有的下载文件 {}", target.display())
                            })?;
                            std::fs::rename(&path, &target).with_context(|| {
                                format!(
                                    "无法把下载文件 {} 改名为 {}",
                                    path.display(),
                                    target.display()
                                )
                            })?;
                        }
                    }
                    Err(error) => {
                        return Err(error).with_context(|| {
                            format!(
                                "无法把下载文件 {} 改名为 {}",
                                path.display(),
                                target.display()
                            )
                        });
                    }
                }
            }
            file.path = target
                .strip_prefix(&staging)
                .map(Path::to_path_buf)
                .unwrap_or(target)
                .to_string_lossy()
                .into_owned();
            normalized.push(file);
        }
        Ok(normalized)
    }

    /// 构造下载/上传共用的进度回调：当前文件进度独立，任务总进度按文件数推进。
    fn transfer_progress(
        &self,
        id: &str,
        start: u8,
        end: u8,
        total_files: usize,
        expected_step: Option<usize>,
    ) -> TransferProgressFn {
        let state = self.state.clone();
        let sink = self
            .event_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let id = id.to_string();
        let completed: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));
        Box::new(move |sample: TransferSample| {
            let Ok(Some(record)) = state.get_task(&id) else {
                return;
            };
            // 迟到的进度不能覆盖后续阶段或任务终态。
            if record.schedule != ScheduleStatus::Running || record.step_index != expected_step {
                return;
            }
            let done_count = {
                let mut completed = completed.lock().unwrap_or_else(PoisonError::into_inner);
                if sample.phase == TransferPhase::Done {
                    completed.insert(sample.file_id.clone());
                }
                completed.len()
            };
            let file_fraction = if sample.total > 0 {
                (sample.bytes as f64 / sample.total as f64).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let fraction =
                ((done_count as f64 + file_fraction) / total_files as f64).clamp(0.0, 1.0);
            let percent = (f64::from(start) + f64::from(end.saturating_sub(start)) * fraction)
                .round()
                .clamp(f64::from(start), f64::from(end)) as u8;
            let message = transfer_message(&sample);
            if let Err(error) = state.set_transfer(&id, Some(&transfer_info(&sample))) {
                warn!(task_id = %id, %error, "无法写入传输进度");
            }
            if let Err(error) = state.update_task(
                &id,
                ScheduleStatus::Running,
                percent,
                Some(&message),
                None,
                None,
                None,
            ) {
                warn!(task_id = %id, %error, "无法写入传输消息");
                return;
            }
            if let Some(sink) = &sink
                && let Ok(Some(record)) = state.get_task(&id)
            {
                sink(event_of(&record, now_ms()));
            }
        })
    }

    fn scope_files<T>(
        &self,
        id: &str,
        request: &TaskRequest,
        mut files: Vec<T>,
        missing: &str,
        episode_of: impl Fn(&T) -> Option<u32>,
    ) -> Result<Vec<T>> {
        let episodes = task_episodes(request);
        if !episodes.is_empty() {
            files
                .retain(|file| episode_of(file).is_some_and(|episode| episodes.contains(&episode)));
            for episode in episodes {
                if !files.iter().any(|file| episode_of(file) == Some(episode)) {
                    self.state.set_episode_result(
                        id,
                        episode,
                        true,
                        Some(&format!("{missing}（{}）", episode_label(request, episode))),
                    )?;
                }
            }
        }
        if files.is_empty() {
            bail!("{missing}");
        }
        Ok(files)
    }

    fn library_files(
        &self,
        id: &str,
        request: &TaskRequest,
        downloaded: &[DownloadedFile],
    ) -> Result<Vec<PublishedFile>> {
        if downloaded.is_empty() {
            bail!("缺少本机文件，不能整理入库；请重试任务");
        }
        let episodes = task_episodes(request);
        let season = request.effective_season();
        let root = self.config().media_root.clone();
        let mut output = Vec::new();
        let mut failures = Vec::new();
        for file in downloaded {
            let episode = file_episode(&file.path, season);
            if !episodes.is_empty() && episode.is_none_or(|episode| !episodes.contains(&episode)) {
                continue;
            }
            match self.organize(request, file, &root) {
                Ok(file) => output.push(file),
                Err(error) => {
                    if request.kind == MediaKind::Movie {
                        return Err(error);
                    }
                    if let Some(episode) = episode {
                        failures.push((
                            episode,
                            format!("整理{}失败:{error:#}", episode_label(request, episode)),
                        ));
                    }
                }
            }
        }
        for (episode, error) in failures {
            if !output
                .iter()
                .any(|file| file_episode(&file.target, season) == Some(episode))
            {
                self.state
                    .set_episode_result(id, episode, true, Some(&error))?;
            }
        }
        if output.is_empty() {
            bail!("没有文件入库");
        }
        Ok(output)
    }

    /// 从本机媒体库重建待发布文件，供「本机已有、只差发布」的任务续跑。
    ///
    /// 分集在被打断前已经下载并整理进 `MEDIA_ROOT`；发布步骤本身幂等（远端大小一致就跳过），
    /// 所以把完成位置前移到下载步骤，只重跑整理、发布和索引，不必重新下载几个 GB。
    /// 上传能力只能读暂存目录，这里把媒体库文件硬链接回暂存目录（同一文件系统零拷贝）。
    ///
    /// 返回 `false` 表示方案里没有可续跑的发布步骤，或本机文件不足以重建全部目标集。
    fn prepare_republish(
        &self,
        id: &str,
        record: &TaskRecord,
        snapshot: &ExtensionSnapshot,
        episodes: &[u32],
    ) -> Result<bool> {
        if episodes.is_empty() {
            return Ok(false);
        }
        let Some((download_index, download_step)) = republish_anchor(&record.profile, snapshot)
        else {
            return Ok(false);
        };
        let season = record.req.effective_season();
        let have = local_episodes(&self.config().media_root, &record.req.title, season)?;
        let staging = self.config().staging_dir.clone();
        let mut files = Vec::with_capacity(episodes.len());
        for episode in episodes {
            let Ok(number) = u16::try_from(*episode) else {
                return Ok(false);
            };
            let Some(source) = have.get(&number) else {
                return Ok(false);
            };
            let size = std::fs::metadata(source)
                .with_context(|| format!("无法读取媒体库文件 {}", source.display()))?
                .len();
            let name = source
                .file_name()
                .and_then(|name| name.to_str())
                .with_context(|| format!("媒体库文件名无效:{}", source.display()))?;
            let relative = Path::new(".republish").join(&record.req.title).join(name);
            stage_republish_source(&staging, source, &relative, size)?;
            files.push(DownloadedFile {
                path: relative_artifact_path(&staging.join(&relative), &staging)?,
                size,
            });
        }
        self.state.set_local_files(id, &files)?;
        self.state
            .checkpoint_step(id, download_index, &download_step)?;
        info!(
            "任务 {id} 续跑发布：本机已有 {} 集，跳过下载与转存",
            files.len()
        );
        Ok(true)
    }

    /// 补全任务：查元数据算出缺哪些集，写进这一个任务，然后走同一条方案。
    ///
    /// 不再为每一集建子任务。一次最多处理 [`Config::complete_limit`] 集，剩下的留在完成消息里。
    /// 返回 `true` 表示缺集已写好，调用方应继续执行同一份快照里的方案步骤。
    ///
    /// 没有缺集时，若方案可以从本机续跑发布且文件还在，仍走发布与索引核对远端；
    /// 本机副本已按发布记录清理，或方案没有可续跑发布步骤时，直接认为已是最新。
    fn run_completion(
        &self,
        id: &str,
        record: &TaskRecord,
        snapshot: &ExtensionSnapshot,
    ) -> Result<bool> {
        let req = &record.req;
        self.update(
            id,
            ScheduleStatus::Running,
            5,
            Some("查询剧集元数据"),
            None,
            None,
            None,
        )?;

        let info = match self.lookup_series(snapshot, req) {
            Ok(info) => info,
            Err(error) => {
                let msg = format!("查询剧集元数据失败:{error:#}");
                self.mark_failed(id, &msg)?;
                bail!(msg);
            }
        };
        if info.status == LookupStatus::NoMatch {
            let msg = format!(
                "元数据源没有匹配到「{}」的剧集；可在 decision_params 里用指定媒体 ID，或改为指定集号",
                req.title
            );
            self.mark_failed(id, &msg)?;
            bail!(msg);
        }
        let latest = info
            .latest_aired
            .or_else(|| info.aired.last().copied())
            .unwrap_or_default();
        let have = local_episodes(
            &self.config().media_root,
            &req.title,
            req.effective_season(),
        )?;
        let published = self
            .state
            .published_episodes(&req.title, req.effective_season())?;
        let mut missing = missing_episodes(&info.aired, &have);
        missing.retain(|episode| !published.contains(episode));
        info!(
            "任务 {id} 补全《{}》:已播出 {} 集，最新第 {} 集，缺 {} 集",
            req.title,
            info.aired.len(),
            latest,
            missing.len()
        );
        if missing.is_empty() {
            // 本机文件齐全只说明整理完的副本还在；发布步骤的远端核对能发现媒体库里
            // 缺失或没传完的集，所以有发布步骤时仍要再走一遍发布与索引。
            if !info.aired.is_empty()
                && self.prepare_republish(id, record, snapshot, &info.aired)?
            {
                let msg = format!("本机已有全部 {} 集，核对媒体库并补齐缺集", info.aired.len());
                self.update(
                    id,
                    ScheduleStatus::Running,
                    10,
                    Some(&msg),
                    None,
                    None,
                    None,
                )?;
                info!("任务 {id} 补全《{}》:本机已齐全，核对发布与索引", req.title);
                return Ok(true);
            }
            let msg = if info.aired.is_empty() {
                "元数据里还没有已播出的集".to_string()
            } else {
                format!(
                    "已是最新：已播出 {} 集，最新第 {latest} 集，媒体库里都有",
                    info.aired.len()
                )
            };
            self.update(id, ScheduleStatus::Done, 100, Some(&msg), None, None, None)?;
            return Ok(false);
        }

        let batch: Vec<u32> = missing
            .iter()
            .copied()
            .take(self.config().complete_limit)
            .collect();
        self.state.set_task_episodes(id, &batch)?;
        let mut msg = format!("补全 {} 集：{}", batch.len(), format_episode_ranges(&batch));
        if missing.len() > batch.len() {
            msg.push_str(&format!(
                "；本次最多处理 {} 集（GUYU_COMPLETE_LIMIT），可再提交一次继续补",
                self.config().complete_limit
            ));
        }
        self.update(id, ScheduleStatus::Queued, 10, Some(&msg), None, None, None)?;
        info!("任务 {id} 改为一次补全:{msg}");
        Ok(true)
    }

    fn lookup_series(&self, snapshot: &ExtensionSnapshot, req: &TaskRequest) -> Result<MediaInfo> {
        let metadata = snapshot.require(ExtensionKind::Metadata, None)?;
        let params = req.decision_params.as_deref().unwrap_or("{}");
        metadata.call_lookup(&req.title, req.kind, req.season, params)
    }

    // Jellyfin 扫描异步，单次网络失败不代表目标文件没有索引。
    fn wait_indexed(
        &self,
        notifier: &LoadedExtension,
        relative: &str,
        episodes: &[u32],
    ) -> Result<bool> {
        for attempt in 1..=INDEX_POLL_ATTEMPTS {
            match notifier.call_verify_indexed(relative, episodes) {
                Ok(true) => return Ok(true),
                Ok(false) => debug!(attempt, path = relative, "目标文件尚未索引"),
                Err(error) if attempt == INDEX_POLL_ATTEMPTS => return Err(error),
                Err(error) => warn!(attempt, %error, "验证索引失败，稍后重试"),
            }
            if attempt < INDEX_POLL_ATTEMPTS {
                std::thread::sleep(INDEX_POLL_INTERVAL);
            }
        }
        Ok(false)
    }

    fn organize(
        &self,
        request: &TaskRequest,
        file: &DownloadedFile,
        root: &Path,
    ) -> Result<PublishedFile> {
        let staging = self.config().staging_dir.clone();
        let file_path = Path::new(&file.path);
        if !file_path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
        {
            bail!("下载扩展必须返回暂存目录内的相对文件路径");
        }
        let source = staging.join(file_path);
        let staging_root = staging.canonicalize().context("无法定位暂存目录")?;
        let resolved = source.canonicalize().context("下载扩展返回的文件不可用")?;
        if !resolved.starts_with(&staging_root) || !resolved.is_file() {
            bail!("下载扩展返回的产物不是暂存目录内的文件");
        }
        let source = staging.join(resolved.strip_prefix(staging_root)?);
        let name = Path::new(&file.path)
            .file_name()
            .and_then(|name| name.to_str())
            .with_context(|| format!("下载文件名无效:{}", file.path))?;
        let (source, target, size) = if request.kind == MediaKind::Movie {
            let dir = root.join("movies").join(&request.title);
            std::fs::create_dir_all(&dir).context("无法创建电影目录")?;
            let target = dir.join(name);
            match std::fs::hard_link(&source, &target) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => {
                    std::fs::copy(&source, &target).context("电影归档失败")?;
                }
            }
            (source, target, file.size)
        } else {
            let season = request.effective_season();
            let parsed = episode_ref(name).ok_or_else(|| anyhow!("无法识别集号:{name}"))?;
            if !parsed.belongs_to(season) {
                bail!(
                    "文件属于第 {} 季，不是目标第 {season} 季",
                    parsed.season.unwrap_or(0)
                );
            }
            let episode = parsed.episode;
            let (source, size) = if is_archive(name) {
                let unzip = staging
                    .join(".unzip")
                    .join(&request.title)
                    .join(episode.to_string());
                std::fs::create_dir_all(&unzip).context("无法创建解压目录")?;
                let video = extract_archive_video(&source, &unzip)?;
                let size = std::fs::metadata(&video)
                    .context("无法读取解压后的视频大小")?
                    .len();
                (video, size)
            } else {
                (source, file.size)
            };
            let target = install(
                root,
                &request.title,
                season,
                episode,
                &source,
                size,
                request.force,
            )?;
            (source, target, size)
        };
        Ok(PublishedFile {
            source: relative_artifact_path(&source, &staging)?,
            target: relative_artifact_path(&target, root)?,
            size,
        })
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

    /// 删除成功任务在本机留下的发布副本：暂存源文件和 `MEDIA_ROOT` 目标文件。
    ///
    /// 只在 [`Config::cleanup_published_local`] 打开时执行；只处理 `published_files`
    /// 记录中的路径。单文件清理失败不影响任务终态，便于用户先处理权限或占用问题。
    fn cleanup_published_local(&self, id: &str, record: &TaskRecord) {
        let config = self.config();
        if !config.cleanup_published_local {
            return;
        }
        let mut removed = 0usize;
        for file in &record.published_files {
            for (root, relative) in [
                (&config.staging_dir, file.source.as_str()),
                (&config.media_root, file.target.as_str()),
            ] {
                match remove_published_copy(root, relative) {
                    Ok(true) => removed += 1,
                    Ok(false) => {}
                    Err(error) => warn!(
                        task_id = %id,
                        root = %root.display(),
                        path = %relative,
                        %error,
                        "清理发布后的本机副本失败"
                    ),
                }
            }
        }
        if removed > 0 {
            info!(task_id = %id, removed, "已清理发布后的本机副本");
        }
    }
}

impl Engine {
    /// 决策超时兜底:调 fallback 策略(默认 decider-auto)自动选定候选。
    /// 触发来源有两个:`decision_timeout` 到期,或决策扩展自己要求兜底。用户通过 HTTP 确认候选
    /// 走 [`Engine::confirm_candidate`],与兜底共用同一个先到先得的写入。
    /// 仅当任务仍处于等待选择且没有选定候选时生效，选定后由调用方重新执行任务。
    pub fn decide_fallback(&self, id: &str) -> Result<bool> {
        let Some(rec) = self.state.get_task(id)? else {
            return Ok(false);
        };
        if rec.schedule != ScheduleStatus::Parked || rec.chosen.is_some() {
            return Ok(false);
        }
        let params: serde_json::Value =
            serde_json::from_str(rec.req.decision_params.as_deref().unwrap_or("{}"))
                .unwrap_or(serde_json::Value::Null);
        let fallback = params
            .get("fallback")
            .and_then(|f| f.as_str())
            .unwrap_or("decider-auto");
        let snapshot = self.registry.snapshot();
        let decider = self.require_decider(&snapshot, fallback)?;
        warn!(task_id = %id, extension = fallback, "等待选择超时，调用兜底决策");
        let ctx = DecisionContext {
            task: attempt_request(&rec)?,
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

fn step_names(step: &ProfileStep) -> Vec<&str> {
    match step {
        ProfileStep::Extension(name) => vec![name.as_str()],
        ProfileStep::Merge { merge } => merge.iter().map(String::as_str).collect(),
    }
}

fn resume_index(record: &TaskRecord, profile: &Profile) -> Result<usize> {
    let index = record
        .completed_step
        .map_or(0, |index| index.saturating_add(1));
    if index > profile.steps.len() {
        bail!(
            "任务 {} 的已完成步号超出保存的方案范围；请重试任务",
            record.id
        );
    }
    if let Some(current) = record.step_index {
        let expected = profile
            .steps
            .get(current)
            .and_then(|step| step_names(step).first().map(|name| (*name).to_string()));
        if expected.is_none()
            || expected != record.step
            || (current != index && Some(current) != record.completed_step)
        {
            bail!(
                "任务 {} 的当前步骤与保存的方案不一致；请重试任务",
                record.id
            );
        }
    } else if record.step.is_some() || record.completed_step.is_some() {
        bail!("任务 {} 的步骤记录没有有效的位置；请重试任务", record.id);
    }
    Ok(index)
}

fn step_progress(index: usize, total: usize) -> (u8, u8) {
    let start = (index * 100 / total) as u8;
    let end = (((index + 1) * 100 / total) as u8).saturating_sub(1);
    (start, end.max(start))
}

/// 可以续跑发布的位置：把本机文件发到媒体库的发布步骤，以及紧挨在它前面的下载步骤。
///
/// 标准方案的 `publisher-*`（`local-files` → `library-files`）紧跟在下载步骤后面；
/// 只有这种相邻关系才能用本机媒体库文件补回下载步骤的产物，方案自定义成别的顺序时不猜。
fn republish_anchor(profile: &Profile, snapshot: &ExtensionSnapshot) -> Option<(usize, String)> {
    let publish_index = profile.steps.iter().position(|step| {
        step_names(step).iter().any(|name| {
            snapshot.get(name).is_some_and(|extension| {
                let declaration = &extension.manifest.declaration;
                (declaration.input, declaration.output)
                    == (ArtifactKind::LocalFiles, ArtifactKind::LibraryFiles)
            })
        })
    })?;
    let download_index = publish_index.checked_sub(1)?;
    let download_step = profile.steps.get(download_index)?;
    let name = step_names(download_step).first().copied()?;
    let extension = snapshot.get(name)?;
    if extension.manifest.declaration.output != ArtifactKind::LocalFiles {
        return None;
    }
    Some((download_index, name.to_string()))
}

/// 把媒体库里的成品链接回暂存目录：发布扩展只能读暂存目录。
///
/// 优先硬链接，跨文件系统或文件系统不支持时退化为复制；同名暂存文件大小一致时直接复用。
fn stage_republish_source(staging: &Path, source: &Path, relative: &Path, size: u64) -> Result<()> {
    let target = staging.join(relative);
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("无法创建发布暂存目录 {}", parent.display()))?;
    }
    if let Ok(metadata) = std::fs::metadata(&target) {
        if metadata.len() == size {
            return Ok(());
        }
        std::fs::remove_file(&target).context("无法替换发布暂存文件")?;
    }
    match std::fs::hard_link(source, &target) {
        Ok(()) => Ok(()),
        Err(_) => std::fs::copy(source, &target)
            .with_context(|| format!("无法把 {} 复制回暂存目录", source.display()))
            .map(|_| ()),
    }
}

/// 删除发布记录中的本机文件。相对路径必须完全由普通片段组成，越界路径报错而不是猜测。
fn remove_published_copy(root: &Path, relative: &str) -> std::io::Result<bool> {
    let relative_path = Path::new(relative);
    if relative.is_empty()
        || relative_path.is_absolute()
        || !relative_path
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "发布记录里的路径不在根目录内",
        ));
    }
    match std::fs::remove_file(root.join(relative_path)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn direct_candidate(request: &TaskRequest) -> Option<Candidate> {
    Some(Candidate {
        id: "manual".into(),
        title: request.title.clone(),
        share_url: request.share_url.clone()?,
        source: "manual".into(),
        size: None,
        files: Vec::new(),
        meta: "{}".into(),
    })
}

fn step_candidates(record: &TaskRecord, request: &TaskRequest) -> Result<Vec<Candidate>> {
    if !record.candidates.is_empty() {
        return Ok(record.candidates.clone());
    }
    if record.completed_step.is_none()
        && let Some(candidate) = direct_candidate(request)
    {
        return Ok(vec![candidate]);
    }
    bail!("缺少候选资源；请重试任务或提供分享链接")
}

/// 一次转存允许尝试的候选数量上限。多集任务可能要靠多条分享拼出覆盖，
/// 4 条不够；上限仍然保留，避免候选池异常大时把整个阶段拖死。
const MAX_TRANSFER_CANDIDATES: usize = 24;

/// 转存阶段的结果。
enum TransferOutcome {
    /// 已拿到覆盖剩余目标的云端文件。
    Done(Vec<CloudFile>),
    /// 人工候选失败，任务已回到候选选择。
    AwaitUser,
}

/// 仍需执行的分集：还没完成的那些，按集号升序。电影与没有分集的任务返回空。
pub fn remaining_episodes(record: &TaskRecord, request: &TaskRequest) -> Vec<u32> {
    if record.items.is_empty() {
        return task_episodes(request);
    }
    let mut episodes: Vec<u32> = record
        .items
        .iter()
        .filter(|item| item.status != ItemStatus::Done)
        .map(|item| item.episode)
        .collect();
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

/// 候选能从 `files` 里确认覆盖的分集；识别不出集号时返回空。
fn candidate_file_episodes(candidate: &Candidate, season: u32) -> Vec<u32> {
    let meta: serde_json::Value = serde_json::from_str(&candidate.meta).unwrap_or_default();
    let mut episodes: Vec<u32> = meta
        .get("episode_entries")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            entry
                .get("episode")
                .and_then(serde_json::Value::as_u64)
                .and_then(|episode| u32::try_from(episode).ok())
        })
        .collect();
    if episodes.is_empty() {
        episodes = meta
            .get("episode_files")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flat_map(|files| files.values())
            .filter_map(|episode| {
                episode
                    .as_u64()
                    .and_then(|episode| u32::try_from(episode).ok())
            })
            .collect();
    }
    if episodes.is_empty() {
        episodes = candidate
            .files
            .iter()
            .filter_map(|file| file_episode(file, season))
            .collect();
    }
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

#[derive(Debug, Clone)]
struct CandidateEpisodeFile {
    episode: u32,
    name: String,
    path: String,
}

fn candidate_episode_files(candidate: &Candidate) -> Vec<CandidateEpisodeFile> {
    let meta: serde_json::Value = serde_json::from_str(&candidate.meta).unwrap_or_default();
    let mut files: Vec<CandidateEpisodeFile> = meta
        .get("episode_entries")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let episode = entry
                .get("episode")
                .and_then(serde_json::Value::as_u64)
                .and_then(|episode| u32::try_from(episode).ok())?;
            let name = entry.get("name").and_then(serde_json::Value::as_str)?;
            let path = entry
                .get("path")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(name);
            Some(CandidateEpisodeFile {
                episode,
                name: name.to_string(),
                path: path.to_string(),
            })
        })
        .collect();
    if files.is_empty()
        && let Some(map) = meta
            .get("episode_files")
            .and_then(serde_json::Value::as_object)
    {
        files = map
            .iter()
            .filter_map(|(path, episode)| {
                let episode = episode
                    .as_u64()
                    .and_then(|episode| u32::try_from(episode).ok())?;
                let name = Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(path)
                    .to_string();
                Some(CandidateEpisodeFile {
                    episode,
                    name,
                    path: path.clone(),
                })
            })
            .collect();
    }
    files
}

/// 根据校验阶段写入的映射判断一次转存实际返回了哪些集。
///
/// 优先看下载/转存路径里由转存扩展生成的 `SxxExx` 目录（同名文件或综艺不标准
/// 命名会落在这里），其次用稳定文件映射，再次才靠文件名解析。确认不了的
/// 文件不计入成功，交给下一步继续换源。
pub fn transferred_episodes_for(
    candidate: &Candidate,
    files: &[CloudFile],
    requested: &[u32],
    season: u32,
) -> Vec<u32> {
    if requested.is_empty() {
        return Vec::new();
    }
    let entries = candidate_episode_files(candidate);
    let mut episodes = Vec::new();
    for file in files {
        let path = if file.id.trim().is_empty() {
            file.name.as_str()
        } else {
            file.id.as_str()
        };
        let normalized = path.replace('\\', "/");
        let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
        let mut episode = path_episode(&normalized, season);
        if episode.is_none() && !entries.is_empty() {
            let mut by_name: Vec<u32> = entries
                .iter()
                .filter(|entry| {
                    entry.name == basename
                        || normalized == entry.path
                        || normalized.ends_with(&format!("/{}", entry.path))
                        || basename
                            == Path::new(&entry.path)
                                .file_name()
                                .and_then(|name| name.to_str())
                                .unwrap_or("")
                })
                .map(|entry| entry.episode)
                .collect();
            by_name.sort_unstable();
            by_name.dedup();
            if by_name.len() == 1 {
                episode = Some(by_name[0]);
            }
        }
        if episode.is_none() && requested.len() == 1 {
            episode = Some(requested[0]);
        }
        if let Some(episode) = episode
            && requested.contains(&episode)
        {
            episodes.push(episode);
        }
    }
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

/// 这次尝试要覆盖的集号：候选能确认的目标集；候选没有可识别集号时按剩余目标整体尝试。
pub fn attempt_episodes_for(candidate: &Candidate, remaining: &[u32], season: u32) -> Vec<u32> {
    if remaining.is_empty() {
        return Vec::new();
    }
    let covered = candidate_file_episodes(candidate, season);
    if covered.is_empty() {
        return remaining.to_vec();
    }
    remaining
        .iter()
        .copied()
        .filter(|episode| covered.contains(episode))
        .collect()
}

/// 候选的覆盖档位：校验阶段写入 `meta.coverage`，没有时按待验证处理。
fn coverage_rank(candidate: &Candidate) -> u8 {
    let meta = serde_json::from_str::<serde_json::Value>(&candidate.meta).unwrap_or_default();
    match meta.get("coverage").and_then(serde_json::Value::as_str) {
        Some("complete") => 0,
        Some("partial") => 1,
        Some("missing") => 4,
        Some("invalid") => 5,
        _ => 2,
    }
}

fn covered_count(candidate: &Candidate, season: u32) -> usize {
    let meta = serde_json::from_str::<serde_json::Value>(&candidate.meta).unwrap_or_default();
    meta.get("covered_episodes")
        .and_then(serde_json::Value::as_array)
        .map(Vec::len)
        .unwrap_or_else(|| candidate_file_episodes(candidate, season).len())
}

/// 挑下一个候选：优先已选且本轮没试过的，其次优先从未失败的、覆盖档位更好的。
pub fn pick_candidate(record: &TaskRecord, remaining: &[u32], season: u32) -> Option<Candidate> {
    let attempted_round: HashSet<&str> = record
        .attempts
        .iter()
        .filter(|attempt| attempt.is_round(record.attempt_round))
        .map(|attempt| attempt.candidate_id.as_str())
        .collect();
    let attempted_ever: HashSet<&str> = record
        .attempts
        .iter()
        .map(|attempt| attempt.candidate_id.as_str())
        .collect();
    let covers = |candidate: &Candidate| {
        if remaining.is_empty() {
            return true;
        }
        let covered = candidate_file_episodes(candidate, season);
        covered.is_empty() || covered.iter().any(|episode| remaining.contains(episode))
    };
    let mut pool: Vec<&Candidate> = record
        .candidates
        .iter()
        .filter(|candidate| !attempted_round.contains(candidate.id.as_str()))
        .filter(|candidate| covers(candidate))
        .collect();

    if let Some(chosen) = record.chosen.as_deref()
        && !attempted_round.contains(chosen)
        && let Some(candidate) = pool.iter().find(|candidate| candidate.id == chosen)
    {
        return Some((*candidate).clone());
    }

    pool.sort_by_key(|candidate| {
        (
            attempted_ever.contains(candidate.id.as_str()),
            coverage_rank(candidate),
            std::cmp::Reverse(covered_count(candidate, season)),
            std::cmp::Reverse(candidate.size.unwrap_or(0)),
        )
    });
    pool.first().map(|candidate| (*candidate).clone())
}

/// 换源原因：只保留阶段与简短原因，去掉换行，避免把长响应或链接写进任务活动。
fn summarize_transfer_error(error: &anyhow::Error) -> String {
    let text = format!("{error:#}").replace(['\n', '\r'], " ");
    let text = text.trim();
    if text.chars().count() <= 160 {
        text.to_string()
    } else {
        text.chars().take(160).collect::<String>() + "…"
    }
}

fn attempt_request(record: &TaskRecord) -> Result<TaskRequest> {
    let mut request = record.req.clone();
    if record.items.is_empty() {
        return Ok(request);
    }
    request.episodes = record
        .items
        .iter()
        .filter(|item| matches!(item.status, ItemStatus::Pending | ItemStatus::Running))
        .map(|item| item.episode)
        .collect();
    if request.episodes.is_empty() {
        bail!("任务没有可继续处理的分集");
    }
    Ok(request)
}

/// 某个执行步骤应该用的目标集。
///
/// 转存成功后分集会被立刻标记为完成，所以下载、发布、入库这些后续步骤必须拿到任务
/// 完整的目标集；只有搜索、校验、转存这类「还没处理完的集」按剩余集收窄。
pub fn step_request(record: &TaskRecord, input: ArtifactKind) -> Result<TaskRequest> {
    match input {
        ArtifactKind::RemoteFiles
        | ArtifactKind::LocalFiles
        | ArtifactKind::LibraryFiles
        | ArtifactKind::Indexed => Ok(record.req.clone()),
        ArtifactKind::Query | ArtifactKind::Candidates | ArtifactKind::Choice => {
            attempt_request(record)
        }
    }
}

/// 文件属于目标季时返回它的集号；写了别的季就当作不是这一集。
///
/// 先看文件名；文件名识别不了（综艺「第10期下」、同名目录文件）时，再看
/// 转存扩展生成的目录标记 `SxxExx`。
fn path_episode(path: &str, season: u32) -> Option<u32> {
    let path = Path::new(path);
    if let Some(parent) = path.parent() {
        for component in parent.components().rev() {
            let std::path::Component::Normal(part) = component else {
                continue;
            };
            let Some(text) = part.to_str() else {
                continue;
            };
            if let Some(parsed) = episode_ref(text)
                && parsed.season.is_some()
                && parsed.belongs_to(season)
            {
                return Some(u32::from(parsed.episode));
            }
        }
    }
    if let Some(name) = path.file_name().and_then(|name| name.to_str())
        && let Some(parsed) = episode_ref(name)
        && parsed.belongs_to(season)
    {
        return Some(u32::from(parsed.episode));
    }
    None
}

fn file_episode(path: &str, season: u32) -> Option<u32> {
    path_episode(path, season)
}

fn relative_artifact_path(path: &Path, root: &Path) -> Result<String> {
    let relative = path
        .strip_prefix(root)
        .with_context(|| format!("产物 {} 不在 {} 之下", path.display(), root.display()))?;
    Ok(relative
        .components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/"))
}

fn dedupe_candidates(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = std::collections::HashSet::new();
    let mut unique = Vec::new();
    for candidate in candidates {
        if seen.insert(candidate.share_url.clone()) {
            unique.push(candidate);
        }
    }
    unique
}

fn task_episodes(req: &TaskRequest) -> Vec<u32> {
    req.episodes.clone()
}

/// 面向用户的集号说明。多季作品必须带季号，否则「第 20 集」无法区分是哪一季。
fn episode_label(request: &TaskRequest, episode: u32) -> String {
    if request.kind == MediaKind::Movie {
        format!("第 {episode} 集")
    } else {
        format!("第 {} 季第 {episode} 集", request.effective_season())
    }
}

fn episode_range_label(request: &TaskRequest, episodes: &[u32]) -> String {
    let ranges = format_episode_ranges(episodes);
    if request.kind == MediaKind::Movie {
        format!("第 {ranges} 集")
    } else {
        format!("第 {} 季第 {ranges} 集", request.effective_season())
    }
}

fn base_query(req: &TaskRequest) -> SearchQuery {
    let episodes = task_episodes(req);
    SearchQuery {
        title: req.title.clone(),
        // 多集一起下时不把查询钉死在第一集，否则校验会丢掉包含其它集的分享。
        episode: if episodes.len() > 1 {
            None
        } else {
            episodes.first().copied()
        },
        season: req.season,
        year: None,
        kind: req.kind,
        categories: req.categories.clone(),
        params: "{}".into(),
    }
}

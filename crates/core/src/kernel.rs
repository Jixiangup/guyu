//! 调度契约。未发布，直接替换现有的八阶段流水线和一集一个任务，不另起 ABI 版本。
//!
//! 宿主按 [`Profile`] 调用扩展。本模块定义方案、能力和任务状态契约。

use crate::organizer::format_episode_ranges;
use crate::types::{RunStatus, ScheduleStatus};

pub use guyu_api::{
    ABI, ArtifactKind, AuthorizeError, CAP_FS_LIBRARY_READ, CAP_FS_LIBRARY_WRITE,
    CAP_FS_STAGE_DOWNLOAD, CAP_FS_STAGE_READ, CAP_FS_STAGE_UPLOAD, CAP_FS_STAGE_WRITE,
    CAP_HTTP_FETCH, CAP_KV_SELF, CapabilityRequest, ConfigError, ConfigField, ConfigOption,
    ConfigValueType, ConsoleDecl, EpisodeItem, ExtensionAction, ExtensionDeclaration, Grant,
    HostFact, ItemStatus, ManifestError, Profile, ProfileError, ProfileStep, TaskDocument,
    TaskStepView, authorize, resolve_config, validate_grant,
};

/// 扩展一步的结果。`done` 只表示产出了声明的那种产物，不带额外业务对象。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StepResult {
    Done,
    Skip,
    Park,
    Failed { message: String },
}

/// 合并多个决策。有人要等用户就停下；否则用第一个选中的候选；全都拒绝才算拒绝。
pub fn merge_decisions(decisions: &[crate::Decision]) -> crate::Decision {
    if decisions
        .iter()
        .any(|decision| matches!(decision, crate::Decision::AwaitUser))
    {
        return crate::Decision::AwaitUser;
    }
    if let Some(crate::Decision::Pick(id)) = decisions
        .iter()
        .find(|decision| matches!(decision, crate::Decision::Pick(_)))
    {
        return crate::Decision::Pick(id.clone());
    }
    let reasons: Vec<&str> = decisions
        .iter()
        .filter_map(|decision| match decision {
            crate::Decision::RejectAll(reason) => Some(reason.as_str()),
            crate::Decision::Pick(_) | crate::Decision::AwaitUser => None,
        })
        .collect();
    if reasons.is_empty() {
        return crate::Decision::RejectAll("没有决策结果".into());
    }
    crate::Decision::RejectAll(reasons.join("；"))
}

/// 已结束的任务若同时有完成集和失败集，显示为 [`RunStatus::Partial`]。
/// 活跃和已取消任务直接显示调度状态。
pub fn run_status(schedule: ScheduleStatus, items: &[EpisodeItem]) -> RunStatus {
    if matches!(schedule, ScheduleStatus::Done | ScheduleStatus::Failed)
        && items.iter().any(|item| item.status == ItemStatus::Done)
        && items.iter().any(|item| item.status == ItemStatus::Failed)
    {
        return RunStatus::Partial;
    }
    RunStatus::from(schedule)
}

/// 按每一集的状态归纳整个任务。没有分集条目时返回 [`RunStatus::Queued`]，电影不要用它判断结束。
pub fn summarize_items(items: &[EpisodeItem]) -> RunStatus {
    if items.is_empty() {
        return RunStatus::Queued;
    }
    let mut pending = false;
    let mut running = false;
    let mut done = false;
    let mut failed = false;
    for item in items {
        match item.status {
            ItemStatus::Pending => pending = true,
            ItemStatus::Running => running = true,
            ItemStatus::Done => done = true,
            ItemStatus::Failed => failed = true,
        }
    }
    if running || (pending && (done || failed)) {
        return RunStatus::Running;
    }
    if pending {
        return RunStatus::Queued;
    }
    match (done, failed) {
        (true, true) => RunStatus::Partial,
        (true, false) => RunStatus::Done,
        (false, true) => RunStatus::Failed,
        (false, false) => RunStatus::Queued,
    }
}

pub fn failed_episodes(items: &[EpisodeItem]) -> Vec<u32> {
    let mut episodes: Vec<u32> = items
        .iter()
        .filter(|item| item.status == ItemStatus::Failed)
        .map(|item| item.episode)
        .collect();
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

/// 给任务 `message` 用的一句摘要，例如「4 集完成，第 3 集失败」。具体原因仍在每一集的 `error`。
pub fn partial_message(items: &[EpisodeItem]) -> String {
    let done = items
        .iter()
        .filter(|item| item.status == ItemStatus::Done)
        .count();
    let failed = failed_episodes(items);
    match (done, failed.is_empty()) {
        (0, true) => String::new(),
        (done, true) => format!("{done} 集完成"),
        (0, false) => format!("第 {} 集失败", format_episode_ranges(&failed)),
        (done, false) => format!(
            "{done} 集完成，第 {} 集失败",
            format_episode_ranges(&failed)
        ),
    }
}

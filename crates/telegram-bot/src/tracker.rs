//! 任务跟踪器：定期读宿主任务列表，把状态变化推成 Telegram 消息并原地更新；
//! 同时维护按钮与 `(task_id, candidate_id)` 的短 token 映射。
//!
//! Telegram 的 `callback_data` 只有 1–64 字节，而候选 id 可能更长，所以按钮
//! 只带一次性短 token，点按后在内存里查表还原目标。token 只是路由信息，不是授权，
//! 回调处理器仍会校验点击者身份。

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::Result;
use guyu_core::RunStatus;
use jingzhe::{
    ApiClient, CallbackData, EditMessageText, Error as TelegramError, InlineButton, InlineKeyboard,
    SendMessage,
};

use crate::host::{Candidate, HostClient, TaskView};

/// 轮询宿主任务列表的间隔：每次一轮 GET，bot 重启后也能重新发现任务。
pub const POLL_INTERVAL: Duration = Duration::from_secs(3);

/// 同阶段内纯进度更新的最小消息编辑间隔，避免刷屏。
const MIN_PROGRESS_EDIT_INTERVAL: Duration = Duration::from_secs(5);

/// 候选按钮文字的最大长度，超长截断。
const BUTTON_LABEL_CHARS: usize = 48;

/// 回调协议：短命名空间 + 一次性 token，动作由变体区分。
#[derive(Debug, Clone, CallbackData)]
#[callback_data(namespace = "gu")]
pub enum Action {
    Pick(String),
    Cancel(String),
    Retry(String),
}

/// 回调按钮指向的目标。
#[derive(Debug, Clone)]
pub struct CallbackTarget {
    pub chat_id: i64,
    pub task_id: String,
    pub candidate_id: Option<String>,
}

/// 任务最近一次展示给用户的状态，任何一项变化都会触发一次消息更新。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    status: RunStatus,
    progress: u8,
    message: Option<String>,
    error: Option<String>,
    has_candidates: bool,
    buttons: Buttons,
}

/// 消息下方展示哪种按钮。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Buttons {
    None,
    Candidates,
    Cancel,
    Retry,
}

/// 内存态跟踪器。轮询任务与命令处理器并发访问，全部经互斥锁保护；
/// [`Tracker::refresh`] 之间用异步互斥锁串行，避免并发轮询重复发消息。
#[derive(Debug, Default)]
pub struct Tracker {
    chat_id: Mutex<Option<i64>>,
    last: Mutex<HashMap<String, Seen>>,
    message_ids: Mutex<HashMap<String, i64>>,
    last_edit: Mutex<HashMap<String, Instant>>,
    tokens: Mutex<HashMap<String, CallbackTarget>>,
    next_token: AtomicU64,
    /// 启动后的第一轮轮询：只记录终态任务的状态，不把它们重新播报一遍
    /// （bot 重启时最近 100 条历史任务不该刷屏）。
    warmed: AtomicBool,
    refresh_gate: tokio::sync::Mutex<()>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录管理员聊天：任务消息都发到这里，`/xz` 创建任务时调用。
    pub fn set_chat(&self, chat_id: i64) {
        *self.chat_id.lock().unwrap_or_else(PoisonError::into_inner) = Some(chat_id);
    }

    /// 注册一个回调目标，返回一次性 token。
    pub fn register(&self, target: CallbackTarget) -> String {
        let token = self.next_token.fetch_add(1, Ordering::Relaxed).to_string();
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(token.clone(), target);
        token
    }

    /// 取出并删除 token 对应的目标；token 一次性，用过即失效。
    pub fn take(&self, token: &str) -> Option<CallbackTarget> {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(token)
    }

    /// 一轮轮询：读宿主任务列表，对比上次展示的状态，向有变化的任务发消息或编辑消息。
    ///
    /// 首次见到的任务发新消息；已发过的编辑同一条消息。任务离开最近 100 条列表后
    /// 对应的状态、消息映射与 token 一并清理，内存有界。
    pub async fn refresh(&self, host: &HostClient, telegram: &ApiClient) -> Result<()> {
        let _gate = self.refresh_gate.lock().await;

        let chat_id = match self.current_chat() {
            Some(chat_id) => chat_id,
            None => return Ok(()),
        };

        let tasks = host.list_tasks().await?;
        let page_ids: HashSet<String> = tasks.iter().map(|task| task.id.clone()).collect();
        self.prune(&page_ids);

        // 重启后的第一轮：终态任务只记录状态、不播报（避免历史任务刷屏），
        // 未结束的任务照常发消息，恢复跟踪。
        let first_poll = !self.warmed.swap(true, Ordering::Relaxed);

        for task in tasks.iter().rev() {
            let seen = seen_of(task);
            let previous = self.last_snapshot(&task.id);
            if previous.as_ref() == Some(&seen) {
                continue;
            }
            if first_poll && task.status.is_terminal() {
                self.record_snapshot(&task.id, seen);
                continue;
            }

            let important = previous.as_ref().is_none_or(|previous| {
                previous.status != seen.status
                    || previous.buttons != seen.buttons
                    || previous.has_candidates != seen.has_candidates
            });
            if !important && !self.progress_edit_due(&task.id) {
                continue;
            }

            let text = task_text(task);
            // 按钮只在阶段/候选/按钮形态变化时重建：既避免纯进度编辑重复注册 token，
            // 也保证形态变化时（例如 done 摘掉「取消」）把旧键盘一起换掉。
            let keyboard = important
                .then(|| self.keyboard_for(chat_id, task))
                .flatten();

            match self.message_id(&task.id) {
                Some(message_id) => {
                    let mut edit = EditMessageText::new(chat_id, message_id, text.clone());
                    if let Some(keyboard) = keyboard.clone() {
                        edit = edit.reply_markup(keyboard);
                    }
                    match telegram.request(edit).await {
                        Ok(_) => {}
                        Err(error) if is_edit_gone(&error) => {
                            self.send_new(telegram, chat_id, task, &text, keyboard)
                                .await?;
                        }
                        Err(error) if is_not_modified(&error) => {}
                        Err(error) => {
                            tracing::warn!(task_id = %task.id, "编辑任务消息失败：{error}");
                            return Ok(());
                        }
                    }
                }
                None => {
                    self.send_new(telegram, chat_id, task, &text, keyboard)
                        .await?;
                }
            }

            self.record_snapshot(&task.id, seen);
            self.touch_edit(&task.id);
        }
        Ok(())
    }

    /// 发送一条新任务消息并记住它的消息 id，后续状态变化编辑这条消息。
    async fn send_new(
        &self,
        telegram: &ApiClient,
        chat_id: i64,
        task: &TaskView,
        text: &str,
        keyboard: Option<InlineKeyboard>,
    ) -> Result<()> {
        let request = SendMessage::new(chat_id, text);
        let message = match keyboard {
            Some(keyboard) => telegram.request(request.reply_markup(keyboard)).await?,
            None => telegram.request(request).await?,
        };
        tracing::info!(task_id = %task.id, message_id = message.id, "已发送任务消息");
        self.message_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(task.id.clone(), message.id);
        Ok(())
    }

    /// 按任务当前阶段组装按钮键盘；候选按钮逐条注册 token。
    fn keyboard_for(&self, chat_id: i64, task: &TaskView) -> Option<InlineKeyboard> {
        match seen_of(task).buttons {
            Buttons::Candidates => {
                let mut keyboard = InlineKeyboard::new();
                for (index, candidate) in task.candidates.iter().enumerate() {
                    let token = self.register(CallbackTarget {
                        chat_id,
                        task_id: task.id.clone(),
                        candidate_id: Some(candidate.id.clone()),
                    });
                    let button = InlineButton::callback(
                        candidate_button_text(index, candidate),
                        Action::Pick(token),
                    );
                    keyboard = keyboard.row([button]);
                }
                Some(keyboard)
            }
            Buttons::Cancel => Some(single_button(self, chat_id, task, "取消", Action::Cancel)),
            Buttons::Retry => Some(single_button(self, chat_id, task, "重试", Action::Retry)),
            Buttons::None => None,
        }
    }

    /// 清理离开最近一页列表的任务：状态、消息映射与 token 全部有界。
    fn prune(&self, page_ids: &HashSet<String>) {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|id, _| page_ids.contains(id));
        self.message_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|id, _| page_ids.contains(id));
        self.last_edit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|id, _| page_ids.contains(id));
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, target| page_ids.contains(&target.task_id));
    }

    fn current_chat(&self) -> Option<i64> {
        *self.chat_id.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn last_snapshot(&self, id: &str) -> Option<Seen> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .cloned()
    }

    fn record_snapshot(&self, id: &str, seen: Seen) {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_string(), seen);
    }

    fn message_id(&self, id: &str) -> Option<i64> {
        self.message_ids
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .copied()
    }

    fn touch_edit(&self, id: &str) {
        self.last_edit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_string(), Instant::now());
    }

    fn progress_edit_due(&self, id: &str) -> bool {
        self.last_edit
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(id)
            .is_none_or(|at| at.elapsed() >= MIN_PROGRESS_EDIT_INTERVAL)
    }
}

/// 生成一个带单个按钮的键盘。
fn single_button(
    tracker: &Tracker,
    chat_id: i64,
    task: &TaskView,
    label: &str,
    action: impl FnOnce(String) -> Action,
) -> InlineKeyboard {
    let token = tracker.register(CallbackTarget {
        chat_id,
        task_id: task.id.clone(),
        candidate_id: None,
    });
    InlineKeyboard::new().row([InlineButton::callback(label, action(token))])
}

/// 任务当前状态对应的按钮集合。
fn seen_of(task: &TaskView) -> Seen {
    let buttons = match task.status {
        RunStatus::Parked if !task.candidates.is_empty() => Buttons::Candidates,
        RunStatus::Failed | RunStatus::Partial => Buttons::Retry,
        status if status.is_terminal() => Buttons::None,
        _ => Buttons::Cancel,
    };
    Seen {
        status: task.status,
        progress: task.progress,
        message: task.message.clone(),
        error: task.error.clone(),
        has_candidates: !task.candidates.is_empty(),
        buttons,
    }
}

/// 任务状态消息正文；带任务 id 前缀，避免新旧任务同名同集时混淆。
pub fn task_text(task: &TaskView) -> String {
    let head = match task.episode {
        Some(episode) => format!("任务 {}《{}》E{episode}", task.id, task.title),
        None if !task.episodes.is_empty() => format!(
            "任务 {}《{}》E{}",
            task.id,
            task.title,
            guyu_core::format_episode_ranges(&task.episodes)
        ),
        None => format!("任务 {}《{}》", task.id, task.title),
    };
    match task.status {
        RunStatus::Draft => format!("{head} 草稿"),
        RunStatus::Done => format!("{head} 完成 ✅"),
        RunStatus::Partial => {
            let failures = task
                .items
                .iter()
                .filter(|item| item.status == guyu_core::ItemStatus::Failed)
                .map(|item| {
                    format!(
                        "E{} {}",
                        item.episode,
                        item.error.as_deref().unwrap_or("未知原因")
                    )
                })
                .collect::<Vec<_>>()
                .join("；");
            if failures.is_empty() {
                format!("{head} 部分完成")
            } else {
                format!(
                    "{head} 部分完成，失败分集 {}",
                    truncate_chars(&failures, 900)
                )
            }
        }
        RunStatus::Failed => format!(
            "{head} 失败：{}",
            task.error.clone().unwrap_or_else(|| "未知原因".into())
        ),
        RunStatus::Cancelled => format!("{head} 已取消"),
        RunStatus::Parked => format!("{head} 等待选择候选（超时未点选将自动选择）"),
        RunStatus::Queued | RunStatus::Running => {
            let label = task
                .step_label
                .as_deref()
                .or(task.step.as_deref())
                .filter(|step| !step.is_empty())
                .unwrap_or_else(|| status_label(task.status));
            let mut line = format!("{head} {label} {}%", task.progress);
            if let Some(message) = task
                .message
                .as_deref()
                .filter(|message| !message.is_empty() && *message != label)
            {
                line.push_str(&format!("（{message}）"));
            }
            line
        }
    }
}

/// 调度状态的中文展示名。具体步骤用扩展名，不在这里列。
pub fn status_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Draft => "草稿",
        RunStatus::Queued => "排队中",
        RunStatus::Running => "运行中",
        RunStatus::Parked => "等待选择",
        RunStatus::Partial => "部分完成",
        RunStatus::Done => "完成",
        RunStatus::Failed => "失败",
        RunStatus::Cancelled => "已取消",
    }
}

/// 候选按钮文字：序号、标题、来源与大小，超长截断。
pub fn candidate_button_text(index: usize, candidate: &Candidate) -> String {
    let label = match candidate.size {
        Some(size) => format!(
            "{} {} · {} · {}",
            index + 1,
            candidate.title,
            candidate.source,
            format_size(size)
        ),
        None => format!("{} {} · {}", index + 1, candidate.title, candidate.source),
    };
    truncate_chars(&label, BUTTON_LABEL_CHARS)
}

/// 截断到最多 `limit` 个字符，超长加省略号。
pub fn truncate_chars(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…")
}

fn format_size(bytes: u64) -> String {
    const GIB: u64 = 1 << 30;
    const MIB: u64 = 1 << 20;
    if bytes >= GIB {
        format!("{:.1} GiB", bytes as f64 / GIB as f64)
    } else {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    }
}

/// 编辑失败因为目标消息已不存在（例如被手动删除）。
fn is_edit_gone(error: &TelegramError) -> bool {
    matches!(error, TelegramError::Telegram(api)
        if api.error_code == 400
            && api
                .description
                .to_lowercase()
                .contains("message to edit not found"))
}

/// 编辑失败因为内容没有变化：无害，按成功处理。
fn is_not_modified(error: &TelegramError) -> bool {
    matches!(error, TelegramError::Telegram(api)
        if api
            .description
            .to_lowercase()
            .contains("message is not modified"))
}

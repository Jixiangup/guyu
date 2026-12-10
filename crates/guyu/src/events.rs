//! 事件总线：引擎产生的 [`TaskEvent`] 经这里扇出给 WebSocket / SSE 连接和 webhook 分发器。
//!
//! 总线内部是一条 tokio broadcast 通道。每个订阅者另有一个独立的泵任务，把广播里的事件按过滤条件、
//! 节流和背压策略放进该连接自己的有界队列，慢客户端只会丢自己的进度事件，不会拖慢别人，也不会被断开。

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::{Context, Result};
use tokio::{
    sync::{Notify, broadcast, watch},
    task::JoinHandle,
    time::Instant,
};
use tracing::{debug, warn};

use guyu_core::{RunStatus, TaskEvent, run_status};

use crate::state::{State, TaskRecord};

/// 补发快照最多包含的任务数，按最近更新排序截取，避免历史任务很多时一连接就灌满队列。
pub const SNAPSHOT_LIMIT: usize = 500;

/// 每连接队列默认容量。
pub const DEFAULT_QUEUE_CAPACITY: usize = 256;

/// 同一任务进度事件的最小推送间隔。
pub const DEFAULT_PROGRESS_INTERVAL: Duration = Duration::from_millis(250);

const BROADCAST_CAPACITY: usize = 1024;

/// 总线参数。默认值就是对外承诺的行为，测试里调小以便快速覆盖边界。
#[derive(Debug, Clone)]
pub struct BusOptions {
    /// 每连接队列容量；满了丢弃最旧的进度事件
    pub queue_capacity: usize,
    /// 同一任务的进度事件最小间隔；`Duration::ZERO` 关闭节流
    pub progress_interval: Duration,
}

impl Default for BusOptions {
    fn default() -> Self {
        Self {
            queue_capacity: DEFAULT_QUEUE_CAPACITY,
            progress_interval: DEFAULT_PROGRESS_INTERVAL,
        }
    }
}

/// 广播里的一条事件，附带「阶段是否变化」，webhook 据此跳过进度事件。
#[derive(Debug, Clone)]
pub struct PublishedEvent {
    pub event: TaskEvent,
    /// 与该任务上一条事件相比，状态或步骤不同，或已是终态。总线重启后的首条事件按「变化」处理。
    pub notable: bool,
}

/// 用来判断一条事件是不是纯进度。状态和步骤都没变才算进度。
#[derive(Debug, Clone, PartialEq, Eq)]
struct EventCursor {
    status: RunStatus,
    step: Option<String>,
}

/// 订阅过滤条件。两个字段都为空表示全部事件。
#[derive(Debug, Clone, Default)]
pub struct EventFilter {
    pub task_id: Option<String>,
    /// 按对外状态匹配。`partial` 表示分集有成功也有失败。
    pub status: Option<RunStatus>,
}

impl EventFilter {
    pub fn matches(&self, event: &TaskEvent) -> bool {
        self.task_id.as_deref().is_none_or(|id| id == event.task_id)
            && self.status.is_none_or(|status| status == event.status)
    }
}

/// 把任务记录转成事件。候选列表只在 deciding 阶段携带：那是接入方需要它做选择的时刻，
/// 其余阶段每条事件都带一份候选只会放大流量。
pub fn event_of(record: &TaskRecord, at: i64) -> TaskEvent {
    let status = run_status(record.schedule, &record.items);
    TaskEvent {
        task_id: record.id.clone(),
        status,
        progress: record.progress,
        message: record.message.clone(),
        candidates: if status == RunStatus::Parked {
            record.candidates.clone()
        } else {
            Vec::new()
        },
        chosen: record.chosen.clone(),
        error: record.error.clone(),
        step: record.step.clone(),
        step_label: record.step_label.clone(),
        items: record.items.clone(),
        transfer: record.transfer.clone(),
        attempts: record.attempts.clone(),
        metadata: (record.metadata.status != guyu_api::MetadataStatus::Idle)
            .then(|| record.metadata.clone()),
        actions: record.actions(),
        at,
    }
}

pub struct EventBus {
    sender: broadcast::Sender<Arc<PublishedEvent>>,
    state: Arc<State>,
    last_cursor: Mutex<HashMap<String, EventCursor>>,
    closed: watch::Sender<bool>,
    options: BusOptions,
}

impl EventBus {
    pub fn new(state: Arc<State>, options: BusOptions) -> Self {
        let (sender, _) = broadcast::channel(BROADCAST_CAPACITY);
        let (closed, _) = watch::channel(false);
        Self {
            sender,
            state,
            last_cursor: Mutex::new(HashMap::new()),
            closed,
            options,
        }
    }

    /// 发布一条事件。没有订阅者时静默丢弃，这是正常情况。
    pub fn publish(&self, event: TaskEvent) {
        let notable = {
            let mut last_cursor = self
                .last_cursor
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let cursor = EventCursor {
                status: event.status,
                step: event.step.clone(),
            };
            if event.status.is_terminal() {
                last_cursor.remove(&event.task_id);
                true
            } else {
                last_cursor.insert(event.task_id.clone(), cursor.clone()) != Some(cursor)
            }
        };

        if self
            .sender
            .send(Arc::new(PublishedEvent { event, notable }))
            .is_err()
        {
            debug!("事件无订阅者，已丢弃");
        }
    }

    /// 关闭总线：所有订阅的 [`Subscription::recv`] 在排空队列后返回 `None`。
    /// 优雅关停时先调用它，长连接才会结束，`axum::serve` 的 graceful shutdown 才不会一直等。
    pub fn close(&self) {
        self.closed.send_replace(true);
    }

    /// 订阅原始广播（含阶段变化标记），给不需要队列语义的消费者，如 webhook 分发器。
    pub fn subscribe_published(&self) -> broadcast::Receiver<Arc<PublishedEvent>> {
        self.sender.subscribe()
    }

    /// 订阅事件：队列里先放入匹配任务的当前快照，之后是增量。
    ///
    /// 先挂上广播再读快照，两者之间的事件不会丢；代价是快照与增量可能有一条内容相同的重复，
    /// 客户端本来就必须容忍重连后的重复事件。
    ///
    /// # Errors
    ///
    /// 读取任务快照失败时返回错误，此时不会留下任何后台任务。
    pub async fn subscribe(&self, filter: EventFilter) -> Result<Subscription> {
        let receiver = self.sender.subscribe();
        let snapshot = load_snapshot(self.state.clone(), filter.clone()).await?;

        let shared = Arc::new(Shared::new(self.options.queue_capacity));
        for event in snapshot {
            shared.push(event, false);
        }

        let pump = tokio::spawn(pump(
            receiver,
            shared.clone(),
            filter,
            self.state.clone(),
            self.options.progress_interval,
            self.closed.subscribe(),
        ));
        Ok(Subscription { shared, pump })
    }
}

/// 一条连接的事件出口。丢弃它会停止对应的泵任务。
pub struct Subscription {
    shared: Arc<Shared>,
    pump: JoinHandle<()>,
}

impl Subscription {
    /// 取下一条事件；总线关闭且队列排空后返回 `None`。取消安全：被 `select!` 丢弃不会丢事件。
    pub async fn recv(&self) -> Option<TaskEvent> {
        loop {
            if let Some(event) = self.shared.try_pop() {
                return event;
            }
            self.shared.notify.notified().await;
        }
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.pump.abort();
    }
}

struct Entry {
    event: TaskEvent,
    /// 同阶段内的进度更新，队列满时可以丢
    droppable: bool,
}

struct Queue {
    items: VecDeque<Entry>,
    closed: bool,
}

struct Shared {
    queue: Mutex<Queue>,
    notify: Notify,
    capacity: usize,
}

impl Shared {
    fn new(capacity: usize) -> Self {
        Self {
            queue: Mutex::new(Queue {
                items: VecDeque::new(),
                closed: false,
            }),
            notify: Notify::new(),
            capacity: capacity.max(1),
        }
    }

    /// 入队。满了就丢最旧的进度事件；队列里只剩阶段变更与终态时允许超出容量，
    /// 这类事件数量受任务数限制，丢掉它们会让客户端错过状态跳变。
    fn push(&self, event: TaskEvent, droppable: bool) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        if queue.items.len() >= self.capacity
            && let Some(position) = queue.items.iter().position(|entry| entry.droppable)
            && let Some(dropped) = queue.items.remove(position)
        {
            debug!(task_id = %dropped.event.task_id, "连接队列已满，丢弃最旧的进度事件");
        }
        queue.items.push_back(Entry { event, droppable });
        drop(queue);
        self.notify.notify_one();
    }

    /// `Some(Some(event))` 有事件；`Some(None)` 已关闭且排空；`None` 暂时为空。
    fn try_pop(&self) -> Option<Option<TaskEvent>> {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        match queue.items.pop_front() {
            Some(entry) => Some(Some(entry.event)),
            None if queue.closed => Some(None),
            None => None,
        }
    }

    fn close(&self) {
        self.queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .closed = true;
        self.notify.notify_one();
    }
}

async fn load_snapshot(state: Arc<State>, filter: EventFilter) -> Result<Vec<TaskEvent>> {
    tokio::task::spawn_blocking(move || {
        let records =
            state.recent_tasks(filter.status, filter.task_id.as_deref(), SNAPSHOT_LIMIT)?;
        Ok::<_, anyhow::Error>(
            records
                .iter()
                .map(|record| event_of(record, record.updated_at))
                .collect(),
        )
    })
    .await
    .context("读取事件快照的线程异常退出")?
}

/// 单连接泵：过滤 → 节流 → 入队。它永不阻塞在慢客户端上，所以广播通道不会因它而积压。
async fn pump(
    mut receiver: broadcast::Receiver<Arc<PublishedEvent>>,
    shared: Arc<Shared>,
    filter: EventFilter,
    state: Arc<State>,
    interval: Duration,
    mut closed: watch::Receiver<bool>,
) {
    let mut last_push: HashMap<String, Instant> = HashMap::new();
    let mut deferred: HashMap<String, TaskEvent> = HashMap::new();

    loop {
        let next_due = deferred
            .keys()
            .filter_map(|task_id| last_push.get(task_id))
            .map(|pushed_at| *pushed_at + interval)
            .min();

        tokio::select! {
            _ = closed.changed() => break,
            received = receiver.recv() => match received {
                Ok(published) => {
                    if !filter.matches(&published.event) {
                        continue;
                    }
                    let droppable = !published.notable && published.event.candidates.is_empty();
                    let task_id = published.event.task_id.clone();
                    let throttled = droppable
                        && last_push
                            .get(&task_id)
                            .is_some_and(|pushed_at| pushed_at.elapsed() < interval);

                    if throttled {
                        deferred.insert(task_id, published.event.clone());
                    } else {
                        deferred.remove(&task_id);
                        if published.event.status.is_terminal() {
                            last_push.remove(&task_id);
                        } else {
                            last_push.insert(task_id, Instant::now());
                        }
                        shared.push(published.event.clone(), droppable);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    // 广播环形缓冲被覆盖，丢失的事件里可能有终态；用快照补回每个任务的最新状态。
                    warn!(skipped, "事件订阅落后，重新补发快照");
                    deferred.clear();
                    match load_snapshot(state.clone(), filter.clone()).await {
                        Ok(snapshot) => snapshot.into_iter().for_each(|event| shared.push(event, false)),
                        Err(error) => warn!("补发快照失败：{error:#}"),
                    }
                }
                Err(broadcast::error::RecvError::Closed) => break,
            },
            _ = async {
                match next_due {
                    Some(due) => tokio::time::sleep_until(due).await,
                    None => std::future::pending().await,
                }
            } => {
                let now = Instant::now();
                let due: Vec<String> = deferred
                    .keys()
                    .filter(|task_id| {
                        last_push
                            .get(*task_id)
                            .is_none_or(|pushed_at| *pushed_at + interval <= now)
                    })
                    .cloned()
                    .collect();
                for task_id in due {
                    if let Some(event) = deferred.remove(&task_id) {
                        last_push.insert(task_id, now);
                        shared.push(event, true);
                    }
                }
            }
        }
    }

    shared.close();
}

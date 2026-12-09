//! 事件总线：过滤、快照、节流与背压。

mod support;

use std::time::Duration;

use guyu_core::{RunStatus, ScheduleStatus, TaskEvent};
use guyu_host::events::{BusOptions, EventFilter, Subscription};
use support::{harness_with, seed_deciding, seed_task};

fn options(queue_capacity: usize, progress_interval: Duration) -> BusOptions {
    BusOptions {
        queue_capacity,
        progress_interval,
    }
}

fn event(task_id: &str, status: RunStatus, step: Option<&str>, progress: u8) -> TaskEvent {
    let mut event = TaskEvent::new(task_id, status, progress, 0);
    event.step = step.map(str::to_string);
    event
}

#[test]
fn status_filter_matches_schedule_status() {
    let running = event("1", RunStatus::Running, Some("downloader-openlist"), 10);
    let filter = EventFilter {
        task_id: None,
        status: Some(RunStatus::Running),
    };
    assert!(filter.matches(&running));
    let parked = event("1", RunStatus::Parked, Some("decider-user-choice"), 30);
    assert!(!filter.matches(&parked));
}

async fn drain(subscription: &Subscription, wait: Duration) -> Vec<TaskEvent> {
    let mut out = Vec::new();
    while let Ok(Some(event)) = tokio::time::timeout(wait, subscription.recv()).await {
        out.push(event);
    }
    out
}

#[tokio::test]
async fn snapshot_precedes_increments_and_respects_filter() {
    let h = harness_with(options(256, Duration::ZERO), None);
    let queued = seed_task(&h, "排队", ScheduleStatus::Queued);
    let deciding = seed_deciding(&h, "决策", &["a", "b"]);

    let all = h.bus.subscribe(EventFilter::default()).await.expect("订阅");
    let snapshot = drain(&all, Duration::from_millis(100)).await;
    assert_eq!(snapshot.len(), 2);
    let by_id = |id: &str| snapshot.iter().find(|e| e.task_id == id).cloned();
    assert_eq!(by_id(&queued).map(|e| e.status), Some(RunStatus::Queued));
    let deciding_event = by_id(&deciding).expect("快照应包含等待选择的任务");
    assert_eq!(deciding_event.status, RunStatus::Parked);
    assert_eq!(deciding_event.candidates.len(), 2, "等待选择的快照携带候选");
    assert!(
        snapshot.iter().all(|e| e.at > 0),
        "快照事件的 at 取任务更新时间"
    );

    let only_one = h
        .bus
        .subscribe(EventFilter {
            task_id: Some(queued.clone()),
            status: None,
        })
        .await
        .expect("订阅");
    h.bus.publish(event(&deciding, RunStatus::Parked, None, 31));
    h.bus.publish(event(
        &queued,
        RunStatus::Running,
        Some("search-pansou"),
        10,
    ));
    let seen = drain(&only_one, Duration::from_millis(100)).await;
    let ids: Vec<_> = seen.iter().map(|e| e.task_id.as_str()).collect();
    assert_eq!(
        ids,
        [queued.as_str(), queued.as_str()],
        "快照 + 一条增量，别的任务不推"
    );

    let by_status = h
        .bus
        .subscribe(EventFilter {
            task_id: None,
            status: Some(RunStatus::Parked),
        })
        .await
        .expect("订阅");
    let seen = drain(&by_status, Duration::from_millis(100)).await;
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].status, RunStatus::Parked);
}

#[tokio::test]
async fn full_queue_drops_oldest_progress_but_keeps_stage_changes() {
    let h = harness_with(options(4, Duration::ZERO), None);
    let subscription = h.bus.subscribe(EventFilter::default()).await.expect("订阅");

    h.bus
        .publish(event("1", RunStatus::Running, Some("search-pansou"), 0));
    for progress in 1..=30 {
        h.bus.publish(event(
            "1",
            RunStatus::Running,
            Some("search-pansou"),
            progress,
        ));
    }
    h.bus
        .publish(event("1", RunStatus::Running, Some("validator-pansou"), 20));
    for progress in 21..=40 {
        h.bus.publish(event(
            "1",
            RunStatus::Running,
            Some("validator-pansou"),
            progress,
        ));
    }
    h.bus.publish(event("1", RunStatus::Done, None, 100));
    tokio::time::sleep(Duration::from_millis(100)).await;

    let received = drain(&subscription, Duration::from_millis(100)).await;
    assert!(received.len() <= 5, "队列有界，实际收到 {}", received.len());
    let steps: Vec<_> = received.iter().map(|event| event.step.clone()).collect();
    assert!(
        steps.contains(&Some("search-pansou".into())),
        "步骤变更不丢"
    );
    assert!(
        steps.contains(&Some("validator-pansou".into())),
        "步骤变更不丢"
    );
    assert_eq!(
        received.last().map(|event| event.status),
        Some(RunStatus::Done),
        "终态事件不丢且保持顺序"
    );
    let progress: Vec<_> = received.iter().map(|e| e.progress).collect();
    assert!(
        progress.windows(2).all(|pair| pair[0] <= pair[1]),
        "保持先后顺序:{progress:?}"
    );
}

#[tokio::test]
async fn terminal_events_survive_even_when_queue_is_all_stage_changes() {
    let h = harness_with(options(2, Duration::ZERO), None);
    let subscription = h.bus.subscribe(EventFilter::default()).await.expect("订阅");

    for task in 0..10 {
        h.bus.publish(event(
            &task.to_string(),
            RunStatus::Running,
            Some("search-pansou"),
            0,
        ));
        h.bus
            .publish(event(&task.to_string(), RunStatus::Failed, None, 100));
    }
    tokio::time::sleep(Duration::from_millis(100)).await;

    let received = drain(&subscription, Duration::from_millis(100)).await;
    let failed = received
        .iter()
        .filter(|e| e.status == RunStatus::Failed)
        .count();
    assert_eq!(failed, 10, "宁可超出容量也不丢终态事件");
}

#[tokio::test]
async fn progress_is_throttled_but_stage_changes_are_immediate() {
    let h = harness_with(options(256, Duration::from_millis(250)), None);
    let subscription = h.bus.subscribe(EventFilter::default()).await.expect("订阅");

    h.bus.publish(event(
        "1",
        RunStatus::Running,
        Some("downloader-openlist"),
        0,
    ));
    for progress in 1..=50 {
        h.bus.publish(event(
            "1",
            RunStatus::Running,
            Some("downloader-openlist"),
            progress,
        ));
    }
    let first = drain(&subscription, Duration::from_millis(80)).await;
    assert_eq!(first.len(), 1, "节流窗口内只推步骤变更本身:{first:?}");

    h.bus.publish(event("1", RunStatus::Running, None, 80));
    let immediate = drain(&subscription, Duration::from_millis(80)).await;
    assert_eq!(immediate.len(), 1);
    assert_eq!(immediate[0].progress, 80, "步骤变更立即推");

    let trailing = drain(&subscription, Duration::from_millis(600)).await;
    assert!(
        trailing.is_empty(),
        "离开阶段后，被节流的旧阶段进度不应再补推:{trailing:?}"
    );
}

#[tokio::test]
async fn throttled_progress_delivers_latest_value_after_interval() {
    let h = harness_with(options(256, Duration::from_millis(200)), None);
    let subscription = h.bus.subscribe(EventFilter::default()).await.expect("订阅");

    h.bus.publish(event(
        "1",
        RunStatus::Running,
        Some("downloader-openlist"),
        0,
    ));
    for progress in 1..=10 {
        h.bus.publish(event(
            "1",
            RunStatus::Running,
            Some("downloader-openlist"),
            progress,
        ));
    }
    let received = drain(&subscription, Duration::from_millis(500)).await;

    let progress: Vec<_> = received.iter().map(|e| e.progress).collect();
    assert_eq!(progress, [0, 10], "窗口结束后补推最新值");
}

#[tokio::test]
async fn close_ends_subscriptions_after_draining() {
    let h = harness_with(options(256, Duration::ZERO), None);
    let subscription = h.bus.subscribe(EventFilter::default()).await.expect("订阅");
    h.bus.publish(event("1", RunStatus::Done, None, 100));
    tokio::time::sleep(Duration::from_millis(50)).await;

    h.bus.close();

    assert!(
        subscription.recv().await.is_some(),
        "关闭前已入队的事件先排空"
    );
    let end = tokio::time::timeout(Duration::from_secs(1), subscription.recv())
        .await
        .expect("关闭后 recv 应返回而不是挂起");
    assert!(end.is_none());
}

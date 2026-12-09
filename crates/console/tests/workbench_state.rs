//! 工作台纯状态逻辑：标签历史、批量作用范围、筛选与格式化。

use guyu_api::{CatalogVersion, MediaKind, RunStatus, TaskRow};
use guyu_console::workbench::state::{
    TabId, TabSet, TaskFilter, accept_catalog_snapshot, can_cancel, can_delete, can_retry,
    context_targets, filter_tasks, format_bytes, format_host_time,
};

fn task(id: &str, status: RunStatus) -> TaskRow {
    TaskRow {
        id: id.to_owned(),
        title: format!("任务 {id}"),
        episode: None,
        episodes: Vec::new(),
        items: Vec::new(),
        kind: MediaKind::Movie,
        status,
        progress: 0,
        message: None,
        candidates: Vec::new(),
        chosen: None,
        error: None,
        step: None,
        step_label: None,
        created_at: 0,
        updated_at: 0,
    }
}

#[test]
fn filters_and_search_compose() {
    let rows = vec![
        task("a", RunStatus::Running),
        task("b", RunStatus::Parked),
        task("c", RunStatus::Failed),
        task("d", RunStatus::Done),
    ];
    assert_eq!(filter_tasks(&rows, TaskFilter::All, "").len(), 4);
    assert_eq!(filter_tasks(&rows, TaskFilter::Active, "").len(), 1);
    assert_eq!(filter_tasks(&rows, TaskFilter::Failed, "").len(), 1);
    assert_eq!(filter_tasks(&rows, TaskFilter::All, "任务 c").len(), 1);
    assert!(filter_tasks(&rows, TaskFilter::Done, "任务 c").is_empty());
}

#[test]
fn context_scope_uses_selection_only_for_checked_rows() {
    let selected = ["a".to_owned(), "b".to_owned()].into_iter().collect();
    assert_eq!(context_targets(&selected, "a"), vec!["a", "b"]);
    assert_eq!(context_targets(&selected, "c"), vec!["c"]);
}

#[test]
fn batch_capabilities_follow_statuses() {
    let rows = vec![
        task("a", RunStatus::Failed),
        task("b", RunStatus::Running),
        task("c", RunStatus::Done),
    ];
    let failed = vec!["a".to_owned()];
    let running = vec!["b".to_owned()];
    let done = vec!["c".to_owned()];
    assert!(can_retry(&rows, &failed));
    assert!(!can_retry(&rows, &running));
    assert!(can_cancel(&rows, &running));
    assert!(!can_cancel(&rows, &done));
    assert!(can_delete(&rows, &done));
}

#[test]
fn tabs_track_history_and_skip_closed_documents() {
    let mut tabs = TabSet::new();
    assert!(tabs.open(TabId::Task("a".to_owned())));
    assert!(tabs.open(TabId::Task("b".to_owned())));
    assert!(tabs.open(TabId::Store));
    assert_eq!(tabs.active(), Some(&TabId::Store));
    assert!(tabs.can_back());
    assert!(tabs.back());
    assert_eq!(tabs.active(), Some(&TabId::Task("b".to_owned())));

    tabs.close(0);
    assert!(!tabs.can_back(), "后退目标已关闭时应跳过它");
    assert!(tabs.forward());
    assert_eq!(tabs.active(), Some(&TabId::Store));
}

#[test]
fn repeated_documents_reuse_tabs_and_settings_is_singleton() {
    let mut tabs = TabSet::new();
    tabs.open(TabId::Store);
    tabs.open(TabId::StoreDetail("one".to_owned()));
    assert!(!tabs.open(TabId::StoreDetail("one".to_owned())));
    tabs.open(TabId::StoreDetail("two".to_owned()));
    assert_eq!(tabs.len(), 3, "不同商店详情各自有标签");
    tabs.open(TabId::Settings);
    assert!(!tabs.open(TabId::Settings));
    assert_eq!(tabs.len(), 4);
}

#[test]
fn formats_bytes_and_host_time() {
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(1536), "1.5 KiB");
    assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MiB");
    assert_eq!(format_host_time(0).len() >= 19, true);
    assert_eq!(format_host_time(i64::MAX), "—");
}

#[test]
fn close_right_and_close_other_keep_active_consistent() {
    let mut tabs = TabSet::new();
    tabs.open(TabId::Settings);
    tabs.open(TabId::Task("a".to_owned()));
    tabs.open(TabId::Task("b".to_owned()));
    tabs.activate(0);
    tabs.close_right(1);
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs.active(), Some(&TabId::Settings));
    tabs.close_other(0);
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs.active(), Some(&TabId::Settings));
}

#[test]
fn catalog_snapshots_dedupe_within_an_instance_and_accept_a_new_one() {
    let first = CatalogVersion {
        instance_id: "aaaa".to_owned(),
        revision: 5,
    };
    assert!(accept_catalog_snapshot(None, &first));
    assert!(accept_catalog_snapshot(
        Some(&first),
        &CatalogVersion {
            instance_id: "aaaa".to_owned(),
            revision: 6,
        }
    ));
    assert!(!accept_catalog_snapshot(
        Some(&first),
        &CatalogVersion {
            instance_id: "aaaa".to_owned(),
            revision: 5,
        }
    ));
    assert!(!accept_catalog_snapshot(
        Some(&first),
        &CatalogVersion {
            instance_id: "aaaa".to_owned(),
            revision: 4,
        }
    ));
    // 宿主重启：新实例号即使修订号更小也必须接受。
    assert!(accept_catalog_snapshot(
        Some(&first),
        &CatalogVersion {
            instance_id: "bbbb".to_owned(),
            revision: 1,
        }
    ));
}

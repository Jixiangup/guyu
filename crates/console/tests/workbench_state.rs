//! 工作台纯状态逻辑：标签历史、批量作用范围、筛选与格式化。

use console::workbench::state::{
    TabId, TabSet, TaskFilter, accept_catalog_snapshot, can_cancel, can_delete, can_retry,
    context_targets, filter_tasks, format_bytes, format_host_time, parse_episodes_input,
    should_log_event, transfer_percent,
};
use guyu_api::{
    CatalogVersion, MediaKind, RunStatus, TaskEvent, TaskRow, TransferDirection, TransferInfo,
    TransferPhase,
};
use serde_json::json;

fn transfer(phase: TransferPhase, bytes: u64, total: Option<u64>) -> TransferInfo {
    TransferInfo {
        direction: TransferDirection::Download,
        file_id: "guyu-staging/武动乾坤/武动乾坤 S07E01.mkv".into(),
        file_name: "武动乾坤 S07E01.mkv".into(),
        episode: Some(1),
        bytes,
        total,
        rate: Some(17.0 * 1024.0 * 1024.0),
        phase,
    }
}

fn event(transfer: Option<TransferInfo>) -> TaskEvent {
    let mut value = json!({"task_id": "1", "status": "running", "progress": 42, "at": 1});
    if let Some(info) = transfer {
        value["transfer"] = serde_json::to_value(info).expect("序列化传输信息");
    }
    serde_json::from_value(value).expect("事件反序列化")
}

#[test]
fn transfer_samples_feed_the_progress_bar_instead_of_the_log() {
    let sending = transfer(TransferPhase::Sending, 512, Some(1024));
    assert_eq!(transfer_percent(&sending), 50);
    assert!(
        !should_log_event(&event(Some(sending))),
        "逐秒采样只更新进度条"
    );

    let done = transfer(TransferPhase::Done, 1024, Some(1024));
    assert_eq!(transfer_percent(&done), 100);
    assert!(should_log_event(&event(Some(done))), "完成要留一条日志");
    assert!(
        should_log_event(&event(None)),
        "没有传输信息的普通事件照常进日志"
    );

    let unknown = transfer(TransferPhase::Sending, 300, None);
    assert_eq!(transfer_percent(&unknown), 0, "总量未知时不瞎猜百分比");
}

fn task(id: &str, status: RunStatus) -> TaskRow {
    TaskRow {
        id: id.to_owned(),
        title: format!("任务 {id}"),
        episodes: Vec::new(),
        season: None,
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
        attempts: Vec::new(),
        profile: String::new(),
        share_url: None,
        decision_strategy: None,
        decision_params: None,
        force: false,
        metadata: None,
        actions: guyu_api::TaskActions::default(),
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
fn repeated_documents_reuse_tabs() {
    let mut tabs = TabSet::new();
    tabs.open(TabId::Store);
    tabs.open(TabId::StoreDetail("one".to_owned()));
    assert!(!tabs.open(TabId::StoreDetail("one".to_owned())));
    tabs.open(TabId::StoreDetail("two".to_owned()));
    assert_eq!(tabs.len(), 3, "不同商店详情各自有标签");
    assert!(!tabs.open(TabId::Store), "商店列表只有一个标签");
}

#[test]
fn verifying_transfer_reports_checked_bytes() {
    use console::workbench::state::{format_transfer, should_log_event, transfer_percent};

    let verifying = TransferInfo {
        direction: TransferDirection::Upload,
        file_id: "163 4K.mp4".into(),
        file_name: "163 4K.mp4".into(),
        episode: Some(163),
        bytes: 640 * 1024 * 1024,
        total: Some(1024 * 1024 * 1024),
        rate: Some(22.4 * 1024.0 * 1024.0),
        phase: TransferPhase::Verifying,
    };
    assert_eq!(
        format_transfer(&verifying),
        "校验第 163 集 · 已校验 640.0 MiB / 1.00 GiB"
    );
    assert_eq!(transfer_percent(&verifying), 62, "校验进度按已校验字节计算");
    assert!(
        !should_log_event(&event(Some(verifying.clone()))),
        "逐秒校验采样只更新进度条"
    );

    let unknown_total = TransferInfo {
        total: None,
        ..verifying
    };
    assert_eq!(
        format_transfer(&unknown_total),
        "校验第 163 集 · 已校验 640.0 MiB"
    );
    assert_eq!(
        transfer_percent(&unknown_total),
        0,
        "总量未知时不瞎猜百分比"
    );
}

#[test]
fn formats_bytes_and_host_time() {
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(1536), "1.5 KiB");
    assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MiB");
    assert!(format_host_time(0).len() >= 19);
    assert_eq!(format_host_time(i64::MAX), "—");
}

#[test]
fn close_right_and_close_other_keep_active_consistent() {
    let mut tabs = TabSet::new();
    tabs.open(TabId::Store);
    tabs.open(TabId::Task("a".to_owned()));
    tabs.open(TabId::Task("b".to_owned()));
    tabs.activate(0);
    tabs.close_right(1);
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs.active(), Some(&TabId::Store));
    tabs.close_other(0);
    assert_eq!(tabs.len(), 1);
    assert_eq!(tabs.active(), Some(&TabId::Store));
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

/// 控制台用到、但不在组件默认图标集里的图标必须在桌面资源源里可加载。
#[test]
fn desktop_assets_cover_console_icons() {
    let icon_paths = [
        "icons/activity.svg",
        "icons/arrow-right-to-line.svg",
        "icons/columns-2.svg",
        "icons/film.svg",
        "icons/plug.svg",
        "icons/server.svg",
        "icons/store.svg",
        "icons/trash.svg",
        "icons/x.svg",
    ];
    for path in icon_paths {
        assert!(
            console::workbench::assets::DesktopAssets::has(path),
            "桌面资源源缺少 {path}"
        );
    }
    // 默认图标集仍然可用。
    assert!(console::workbench::assets::DesktopAssets::has(
        "icons/search.svg"
    ));
}

#[test]
fn connection_origin_requires_http_without_extras() {
    use console::workbench::state::{OriginError, parse_connection_origin};

    assert_eq!(
        parse_connection_origin("http://127.0.0.1:5266").unwrap(),
        "http://127.0.0.1:5266"
    );
    assert_eq!(
        parse_connection_origin("  https://example.com/  ").unwrap(),
        "https://example.com"
    );
    assert_eq!(
        parse_connection_origin("ftp://example.com"),
        Err(OriginError::Scheme)
    );
    assert_eq!(
        parse_connection_origin("not a url"),
        Err(OriginError::Malformed)
    );
    assert_eq!(
        parse_connection_origin("http://user:pass@example.com"),
        Err(OriginError::Credentials)
    );
    assert_eq!(
        parse_connection_origin("http://example.com/api"),
        Err(OriginError::Path)
    );
    assert_eq!(
        parse_connection_origin("http://example.com/?a=1"),
        Err(OriginError::Query)
    );
    assert_eq!(
        parse_connection_origin("http://example.com/#x"),
        Err(OriginError::Fragment)
    );
}

#[test]
fn connection_names_normalize_and_reject_duplicates() {
    use console::workbench::state::{
        MAX_CONNECTION_NAME_CHARS, NameProblem, connection_name_len, normalize_connection_name,
        validate_connection_name,
    };

    assert_eq!(normalize_connection_name("  本机  "), "本机");
    // NFKC：全角字母折叠成半角。
    assert_eq!(normalize_connection_name("ＡＢＣ"), "ABC");
    assert_eq!(connection_name_len("本机"), 2);
    assert_eq!(connection_name_len("👨‍👩‍👧"), 1, "字素簇按 1 个可见字符计");

    let existing = ["本机", "Media Server"];
    assert!(validate_connection_name("", existing.iter().copied()).is_ok());
    assert_eq!(
        validate_connection_name("本机", existing.iter().copied()),
        Err(NameProblem::Duplicate)
    );
    assert_eq!(
        validate_connection_name("  media server ", existing.iter().copied()),
        Err(NameProblem::Duplicate),
        "去空白与大小写无关判重"
    );
    assert_eq!(
        validate_connection_name("ＭＥＤＩＡ ＳＥＲＶＥＲ", existing.iter().copied()),
        Err(NameProblem::Duplicate),
        "NFKC 后判重"
    );
    let too_long: String = "机".repeat(MAX_CONNECTION_NAME_CHARS + 1);
    assert_eq!(
        validate_connection_name(&too_long, existing.iter().copied()),
        Err(NameProblem::TooLong)
    );
}

#[test]
fn auto_and_unique_connection_names_stay_within_limit() {
    use console::workbench::state::{
        MAX_CONNECTION_NAME_CHARS, auto_connection_name, connection_name_len,
        unique_connection_name,
    };

    assert_eq!(
        auto_connection_name("http://127.0.0.1:5266", std::iter::empty()),
        "本机"
    );
    assert_eq!(
        auto_connection_name("http://localhost:5266", std::iter::empty()),
        "本机"
    );
    assert_eq!(
        auto_connection_name("https://media.example.com", std::iter::empty()),
        "media.example.com"
    );

    let existing = ["本机"];
    assert_eq!(
        auto_connection_name("http://127.0.0.1:5266", existing.iter().copied()),
        "本机 2"
    );
    let existing = ["本机", "本机 2"];
    assert_eq!(
        auto_connection_name("http://127.0.0.1:5266", existing.iter().copied()),
        "本机 3"
    );

    let long_host = format!("https://{}.example.com", "a".repeat(40));
    let generated = auto_connection_name(&long_host, std::iter::empty());
    assert_eq!(
        connection_name_len(&generated),
        8,
        "超长主机名回落到 8 位随机名"
    );
    assert!(
        generated
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    );

    let base = "长".repeat(MAX_CONNECTION_NAME_CHARS);
    let unique = unique_connection_name(
        &base,
        ["长".repeat(MAX_CONNECTION_NAME_CHARS)]
            .iter()
            .map(String::as_str),
    );
    assert!(connection_name_len(&unique) <= MAX_CONNECTION_NAME_CHARS);
    assert!(unique.ends_with(" 2"));
}

#[test]
fn bounded_log_keeps_stable_ids_and_evicts_oldest() {
    use console::workbench::state::BoundedLog;

    let mut log: BoundedLog<u64> = BoundedLog::with_capacity(3);
    let ids: Vec<u64> = (0..5).map(|_| log.push(|id| id)).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5], "ID 单调递增");
    assert_eq!(log.len(), 3);
    assert_eq!(log.get(0).map(|entry| **entry), Some(3), "淘汰最旧的记录");
    assert_eq!(log.get(2).map(|entry| **entry), Some(5));
    let revision = log.revision();
    log.clear();
    assert!(log.is_empty());
    assert!(log.revision() > revision, "清空后修订号变化");
    let next = log.push(|id| id);
    assert_eq!(next, 6, "清空后 ID 不重用");
}

#[test]
fn log_anchor_resolves_by_id_not_index() {
    use console::workbench::state::{AnchorOutcome, resolve_anchor};

    let ids = [10, 11, 12, 13];
    assert_eq!(resolve_anchor(&ids, Some(12)), AnchorOutcome::Found(2));
    assert_eq!(resolve_anchor(&ids, Some(99)), AnchorOutcome::Evicted);
    assert_eq!(resolve_anchor(&ids, None), AnchorOutcome::Missing);
    assert_eq!(resolve_anchor(&[], Some(10)), AnchorOutcome::Missing);
    // 淘汰之后锚点缺失，解析为 Evicted，由视图回到最旧位置。
    let remaining = [12, 13];
    assert_eq!(resolve_anchor(&remaining, Some(10)), AnchorOutcome::Evicted);
}

#[test]
fn level_filter_and_labels() {
    use console::workbench::state::{EventLevel, LevelFilter};

    assert!(LevelFilter::All.matches(EventLevel::Debug));
    assert!(!LevelFilter::Warn.matches(EventLevel::Info));
    assert!(LevelFilter::Warn.matches(EventLevel::Error));
    assert!(!LevelFilter::Error.matches(EventLevel::Warn));
    assert_eq!(LevelFilter::All.label(), "全部");
    assert_eq!(EventLevel::Error.label(), "错误");
}

#[test]
fn log_view_filters_by_level_and_task_after_eviction() {
    use console::workbench::state::{
        BoundedLog, EventLevel, LevelFilter, TaskLogEntry, filter_task_log,
    };

    let mut log: BoundedLog<TaskLogEntry> = BoundedLog::with_capacity(4);
    for index in 0..6u64 {
        let level = if index % 2 == 0 {
            EventLevel::Error
        } else {
            EventLevel::Info
        };
        log.push(move |id| TaskLogEntry {
            id,
            at: index as i64,
            task_id: Some(if index < 4 { "a" } else { "b" }.to_owned()),
            level,
            transfer: None,
            text: format!("event {index}"),
        });
    }
    // 上限 4：最旧两条已被淘汰，保留 id=3..6。
    let errors = filter_task_log(&log, LevelFilter::Error, None);
    assert_eq!(
        errors.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![3, 5]
    );
    let task_b = filter_task_log(&log, LevelFilter::All, Some("b"));
    assert_eq!(
        task_b.iter().map(|entry| entry.id).collect::<Vec<_>>(),
        vec![5, 6]
    );
    let task_a_errors = filter_task_log(&log, LevelFilter::Error, Some("a"));
    assert_eq!(
        task_a_errors
            .iter()
            .map(|entry| entry.id)
            .collect::<Vec<_>>(),
        vec![3]
    );
    assert!(filter_task_log(&log, LevelFilter::All, Some("gone")).is_empty());
}

#[test]
fn page_responses_are_dropped_for_old_connections_or_epochs() {
    use console::workbench::state::{cursor_advanced, page_response_applies};

    assert!(page_response_applies(3, 2, 3, 2));
    assert!(
        !page_response_applies(3, 2, 4, 2),
        "切换宿主后旧分页响应必须丢弃"
    );
    assert!(
        !page_response_applies(3, 2, 3, 3),
        "刷新列表后旧分页响应必须丢弃"
    );

    assert!(cursor_advanced("a", Some("b")));
    assert!(!cursor_advanced("a", Some("a")), "游标未推进时停止加载");
    assert!(
        cursor_advanced("a", None),
        "没有下一页是一次正常推进（到末尾）"
    );
}

#[test]
fn setting_page_icons_resolve_in_desktop_assets() {
    // 设置页用到的图标必须落在资源源里，否则窗口里会显示空白。
    for path in ["icons/bell.svg", "icons/moon.svg", "icons/server.svg"] {
        assert!(
            console::workbench::assets::DesktopAssets::has(path),
            "桌面资源源缺少 {path}"
        );
    }
}

#[test]
fn system_notifications_only_follow_real_state_changes() {
    use console::workbench::state::{notify_status, should_notify_status};
    use guyu_api::RunStatus;

    // 只有结束与等待选择才值得通知。
    assert_eq!(notify_status(RunStatus::Done), Some("任务完成"));
    assert_eq!(notify_status(RunStatus::Failed), Some("任务失败"));
    assert_eq!(notify_status(RunStatus::Partial), Some("任务失败"));
    assert_eq!(notify_status(RunStatus::Parked), Some("任务等待选择"));
    assert_eq!(notify_status(RunStatus::Running), None);
    assert_eq!(notify_status(RunStatus::Queued), None);
    assert_eq!(notify_status(RunStatus::Cancelled), None);

    let started = 1_000;
    assert!(should_notify_status(
        Some(RunStatus::Running),
        RunStatus::Failed,
        started + 5,
        started
    ));
    // 状态没变（重连回放同一快照）不重复通知。
    assert!(!should_notify_status(
        Some(RunStatus::Failed),
        RunStatus::Failed,
        started + 5,
        started
    ));
    // 连接建立之前的历史事件不通知。
    assert!(!should_notify_status(
        Some(RunStatus::Running),
        RunStatus::Done,
        started - 1,
        started
    ));
    // 逐秒进度不通知。
    assert!(!should_notify_status(
        Some(RunStatus::Running),
        RunStatus::Running,
        started + 5,
        started
    ));
}

#[test]
fn episode_input_accepts_ranges_and_separators() {
    assert_eq!(parse_episodes_input("203").unwrap(), vec![203]);
    assert_eq!(parse_episodes_input("1-3,7").unwrap(), vec![1, 2, 3, 7]);
    assert_eq!(parse_episodes_input("3，2、1").unwrap(), vec![1, 2, 3]);
    assert_eq!(parse_episodes_input("  ").unwrap(), Vec::<u32>::new());
    assert!(parse_episodes_input("5-3").is_err());
    assert!(parse_episodes_input("abc").is_err());
    assert!(parse_episodes_input("10000").is_err());
}

#[test]
fn draft_filter_keeps_drafts_out_of_active_and_queued_counts() {
    let rows = vec![
        task("draft", RunStatus::Draft),
        task("queued", RunStatus::Queued),
        task("running", RunStatus::Running),
    ];
    assert_eq!(filter_tasks(&rows, TaskFilter::Draft, "").len(), 1);
    assert_eq!(filter_tasks(&rows, TaskFilter::Active, "").len(), 2);
    assert_eq!(TaskFilter::ALL.len(), 6);
}

#[test]
fn transfer_lines_use_structured_fields() {
    use console::workbench::state::format_transfer;
    use guyu_api::{TransferDirection, TransferInfo, TransferPhase};

    let download = TransferInfo {
        direction: TransferDirection::Download,
        file_id: "/staging/电视剧/仙逆/163 4K.mp4".into(),
        file_name: "163 4K.mp4".into(),
        episode: Some(163),
        bytes: 1024 * 1024 * 1024,
        total: Some(1024 * 1024 * 1024 + 317 * 1024 * 1024),
        rate: Some(28.9 * 1024.0 * 1024.0),
        phase: TransferPhase::Sending,
    };
    let line = format_transfer(&download);
    assert!(line.starts_with("下载第 163 集"), "{line}");
    assert!(line.contains("1.00 GiB / 1.31 GiB"), "{line}");
    assert!(line.contains("28.9 MiB/s"), "{line}");

    let upload = TransferInfo {
        direction: TransferDirection::Upload,
        file_id: "163 4K.mp4".into(),
        file_name: "163 4K.mp4".into(),
        episode: Some(163),
        bytes: 640 * 1024 * 1024,
        total: Some(1024 * 1024 * 1024 + 317 * 1024 * 1024),
        rate: Some(22.4 * 1024.0 * 1024.0),
        phase: TransferPhase::Sending,
    };
    assert!(
        format_transfer(&upload).starts_with("上传第 163 集 · 640.0 MiB"),
        "{}",
        format_transfer(&upload)
    );

    let sent = TransferInfo {
        phase: TransferPhase::Sent,
        ..upload.clone()
    };
    assert_eq!(
        format_transfer(&sent),
        "第 163 集上传数据已发送，正在核对远端文件"
    );

    let done = TransferInfo {
        phase: TransferPhase::Done,
        direction: TransferDirection::Upload,
        ..upload
    };
    assert_eq!(format_transfer(&done), "第 163 集发布完成");

    // 电影/识别不出集号时显示安全文件名；总量与速率缺失时只显示已处理字节。
    let movie = TransferInfo {
        direction: TransferDirection::Download,
        file_id: "流浪地球2.2023.2160p.mkv".into(),
        file_name: "流浪地球2.2023.2160p.mkv".into(),
        episode: None,
        bytes: 128 * 1024 * 1024,
        total: None,
        rate: None,
        phase: TransferPhase::Sending,
    };
    assert_eq!(
        format_transfer(&movie),
        "下载流浪地球2.2023.2160p.mkv · 128.0 MiB"
    );
}

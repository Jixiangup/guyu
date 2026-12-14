use std::str::FromStr;

use guyu_core::{Candidate, ExtensionKind, RunStatus, ScheduleStatus, TaskEvent};

#[test]
fn extension_kinds_have_no_frontend() {
    assert_eq!(ExtensionKind::ALL.len(), 8);
    assert_eq!(
        ExtensionKind::parse("metadata"),
        Some(ExtensionKind::Metadata)
    );
    assert_eq!(
        ExtensionKind::parse("publisher"),
        Some(ExtensionKind::Publisher)
    );
    assert_eq!(ExtensionKind::parse("frontend"), None);
    for kind in ExtensionKind::ALL {
        assert_eq!(ExtensionKind::parse(kind.as_str()), Some(kind));
    }
}

#[test]
fn old_pipeline_stage_names_are_not_schedule_status() {
    for name in [
        "searching",
        "validating",
        "deciding",
        "transferring",
        "downloading",
        "organizing",
        "publishing",
        "notifying",
    ] {
        assert_eq!(ScheduleStatus::parse(name), None, "{name}");
    }
}

#[test]
fn event_omits_empty_optional_fields() {
    let event = TaskEvent::new("42", guyu_core::RunStatus::Queued, 0, 1_796_630_700_000);
    let value = serde_json::to_value(&event).expect("事件应能序列化");

    let object = value.as_object().expect("事件应是 JSON 对象");
    let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["at", "progress", "status", "task_id"]);
    assert_eq!(object["status"], "queued");
    assert_eq!(object["at"], 1_796_630_700_000_i64);
}

#[test]
fn event_round_trips_with_candidates() {
    let mut event = TaskEvent::new("7", guyu_core::RunStatus::Parked, 30, 5);
    event.candidates.push(Candidate {
        id: "c1".into(),
        title: "凡人修仙传".into(),
        share_url: "https://pan.example/s/abc".into(),
        source: "pansou".into(),
        size: None,
        files: vec![],
        meta: "{}".into(),
    });
    event.message = Some("等待用户选择候选".into());

    let json = serde_json::to_string(&event).expect("事件应能序列化");
    assert!(!json.contains("\"size\""), "未知大小应省略:{json}");

    let parsed: TaskEvent = serde_json::from_str(&json).expect("事件应能反序列化");
    assert_eq!(parsed, event);
}

#[test]
fn schedule_and_run_status_match_their_wire_names() {
    for status in ScheduleStatus::ALL {
        let wire = serde_json::to_value(status).expect("调度状态应能序列化");
        assert_eq!(wire, status.as_str());
        assert_eq!(ScheduleStatus::parse(status.as_str()), Some(status));
        assert_eq!(
            status.as_str().parse::<ScheduleStatus>().expect("应能解析"),
            status
        );
        let parsed: ScheduleStatus = serde_json::from_value(wire).expect("调度状态应能反序列化");
        assert_eq!(parsed, status);
    }
    assert_eq!(RunStatus::from(ScheduleStatus::Running), RunStatus::Running);
    for status in RunStatus::ALL {
        let wire = serde_json::to_value(status).expect("任务状态应能序列化");
        assert_eq!(wire, status.as_str());
        assert_eq!(RunStatus::parse(status.as_str()), Some(status));
        let parsed: RunStatus = serde_json::from_value(wire).expect("任务状态应能反序列化");
        assert_eq!(parsed, status);
    }
    let error = ScheduleStatus::from_str("partial").expect_err("partial 不是调度事实");
    assert!(error.to_string().contains("partial"), "{error}");
    assert!(RunStatus::from_str("sleeping").is_err());
}

#[test]
fn task_request_uses_episodes_and_rejects_the_legacy_episode_field() {
    let request: guyu_core::TaskRequest = serde_json::from_value(serde_json::json!({
        "title": "仙逆",
        "episodes": [163, 164],
        "kind": "series",
        "decision_strategy": null,
        "share_url": null,
        "decision_params": null,
        "force": false
    }))
    .expect("新契约应能解析");
    assert_eq!(request.episodes, [163, 164]);

    let legacy = serde_json::json!({
        "title": "仙逆",
        "episode": 163,
        "kind": "series",
        "decision_strategy": null,
        "share_url": null,
        "decision_params": null,
        "force": false
    });
    let error = serde_json::from_value::<guyu_core::TaskRequest>(legacy)
        .expect_err("旧记录不能静默丢掉 episode 集号");
    assert!(error.to_string().contains("episode"), "{error}");
}

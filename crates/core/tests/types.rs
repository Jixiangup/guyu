use guyu_core::{Candidate, ExtensionKind, TaskEvent, TaskStage};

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
fn stage_round_trips_and_marks_terminal() {
    for stage in TaskStage::ALL {
        assert_eq!(TaskStage::parse(stage.as_str()), Some(stage));
    }
    assert_eq!(TaskStage::parse("frontend"), None);

    let terminal: Vec<_> = TaskStage::ALL.iter().filter(|s| s.is_terminal()).collect();
    assert_eq!(terminal.len(), 3);
}

#[test]
fn event_omits_empty_optional_fields() {
    let event = TaskEvent::new("42", TaskStage::Queued, 0, 1_796_630_700_000);
    let value = serde_json::to_value(&event).expect("事件应能序列化");

    let object = value.as_object().expect("事件应是 JSON 对象");
    let mut keys: Vec<_> = object.keys().map(String::as_str).collect();
    keys.sort_unstable();
    assert_eq!(keys, ["at", "progress", "stage", "task_id"]);
    assert_eq!(object["at"], 1_796_630_700_000_i64);
}

#[test]
fn event_round_trips_with_candidates() {
    let mut event = TaskEvent::new("7", TaskStage::Deciding, 30, 5);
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

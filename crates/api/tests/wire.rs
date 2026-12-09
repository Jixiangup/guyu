use guyu_api::{ErrorEnvelope, ExtensionConfigStatus, Page, RunStatus, TaskEvent, TaskRow};
use serde_json::{Value, json};

#[test]
fn task_rows_preserve_http_omission_rules_and_update_from_events() -> serde_json::Result<()> {
    let body = json!({
        "id": "42",
        "title": "雨季",
        "kind": "anime",
        "status": "running",
        "progress": 40,
        "created_at": 1000,
        "updated_at": 2000
    });
    let mut row: TaskRow = serde_json::from_value(body.clone())?;
    assert!(row.items.is_empty());
    assert_eq!(serde_json::to_value(&row)?, body);

    let stale = TaskEvent::new("42", RunStatus::Queued, 0, 1999);
    assert!(!row.apply_event(&stale));
    let mut event = TaskEvent::new("42", RunStatus::Partial, 100, 3000);
    event.items = serde_json::from_value(json!([
        { "episode": 1, "status": "done" },
        { "episode": 2, "status": "failed", "error": "分享缺集" }
    ]))?;
    assert!(row.apply_event(&event));
    assert_eq!(row.items, event.items);
    assert_eq!(row.updated_at, event.at);
    assert_eq!(row.status, RunStatus::Partial);
    Ok(())
}

#[test]
fn response_types_preserve_cursor_and_error_fields() -> serde_json::Result<()> {
    let page_json = r#"{"items":[],"limit":20,"cursor":null,"next_cursor":null}"#;
    let page: Page<Value> = serde_json::from_str(page_json)?;
    assert_eq!(serde_json::to_string(&page)?, page_json);

    let failure_json = json!({ "error": { "code": "not_found", "message": "未找到" } });
    let failure: ErrorEnvelope = serde_json::from_value(failure_json.clone())?;
    assert_eq!(serde_json::to_value(failure)?, failure_json);

    let status_json = json!({ "values": { "LIMIT": 20 }, "configured_secrets": { "TOKEN": true } });
    let status: ExtensionConfigStatus = serde_json::from_value(status_json.clone())?;
    assert_eq!(serde_json::to_value(status)?, status_json);
    Ok(())
}

use guyu_api::{
    BatchItemResult, BatchResult, BatchSummary, BatchUpdateFields, BatchUpdateItem, Category,
    ConfigService, ConfigTestRequest, ConfigTestResponse, ErrorCode, ErrorEnvelope,
    ExtensionConfigStatus, MediaKind, Page, RunStatus, TaskEvent, TaskRow, Webhook, WebhookCreate,
};
use serde_json::{Value, json};

#[test]
fn media_kind_roundtrips_every_variant() {
    for (kind, wire) in [(MediaKind::Series, "series"), (MediaKind::Movie, "movie")] {
        assert_eq!(kind.as_str(), wire);
        assert_eq!(MediaKind::parse(wire), Some(kind), "{wire}");
        assert_eq!(serde_json::to_value(kind).expect("序列化"), json!(wire));
    }
    assert_eq!(MediaKind::parse("anime"), None, "题材不是结构类型");

    for (category, wire) in [
        (Category::Animation, "animation"),
        (Category::Variety, "variety"),
    ] {
        assert_eq!(category.as_str(), wire);
        assert_eq!(Category::parse(wire), Some(category), "{wire}");
        assert_eq!(serde_json::to_value(category).expect("序列化"), json!(wire));
    }
    assert_eq!(Category::parse("tv"), None);
}

#[test]
fn task_rows_preserve_http_omission_rules_and_update_from_events() -> serde_json::Result<()> {
    let body = json!({
        "id": "42",
        "title": "雨季",
        "kind": "series",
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

    let failure_json = json!({ "error": { "code": "route_not_found", "message": "未找到" } });
    let failure: ErrorEnvelope = serde_json::from_value(failure_json.clone())?;
    assert_eq!(serde_json::to_value(failure)?, failure_json);

    let status_json = json!({ "values": { "LIMIT": 20 }, "configured_secrets": { "TOKEN": true } });
    let status: ExtensionConfigStatus = serde_json::from_value(status_json.clone())?;
    assert_eq!(serde_json::to_value(status)?, status_json);
    Ok(())
}

#[test]
fn extension_catalog_types_round_trip_and_omit_optional_fields() -> serde_json::Result<()> {
    use guyu_api::{
        CatalogVersion, ExtensionCatalogPage, ExtensionCatalogSnapshot, ExtensionSummary,
        InstallResult, PublishExtensionResult, ReloadExtensionsResult,
    };

    let summary_json = json!({ "name": "search-pansou", "label": "PanSou 搜索", "page": true });
    let summary: ExtensionSummary = serde_json::from_value(summary_json.clone())?;
    assert_eq!(summary.version, None);
    assert_eq!(serde_json::to_value(&summary)?, summary_json);

    let snapshot_json = json!({
        "instance_id": "0f1e2d3c4b5a6978",
        "revision": 3,
        "extensions": [{ "name": "search-pansou", "label": "PanSou 搜索", "page": true, "version": "0.1.0" }]
    });
    let snapshot: ExtensionCatalogSnapshot = serde_json::from_value(snapshot_json.clone())?;
    assert_eq!(snapshot.version().revision, 3);
    assert_eq!(serde_json::to_value(&snapshot)?, snapshot_json);

    let page_json = json!({
        "items": [],
        "limit": 20,
        "cursor": null,
        "next_cursor": null,
        "instance_id": "0f1e2d3c4b5a6978",
        "revision": 4
    });
    let page: ExtensionCatalogPage<ExtensionSummary> = serde_json::from_value(page_json.clone())?;
    assert_eq!(
        page.version(),
        CatalogVersion {
            instance_id: "0f1e2d3c4b5a6978".to_owned(),
            revision: 4,
        }
    );
    assert_eq!(serde_json::to_value(&page)?, page_json);

    let publish_json = json!({
        "name": "search-pansou",
        "content_hash": "ab".repeat(32),
        "instance_id": "0f1e2d3c4b5a6978",
        "revision": 4,
        "changed": true
    });
    let publish: PublishExtensionResult = serde_json::from_value(publish_json.clone())?;
    assert_eq!(publish.version, None);
    assert_eq!(serde_json::to_value(&publish)?, publish_json);

    let reload_json = json!({
        "instance_id": "0f1e2d3c4b5a6978",
        "revision": 4,
        "extensions": []
    });
    let reload: ReloadExtensionsResult = serde_json::from_value(reload_json.clone())?;
    assert_eq!(serde_json::to_value(&reload)?, reload_json);

    let install_json = json!({
        "name": "search-pansou",
        "version": "0.1.0",
        "instance_id": "0f1e2d3c4b5a6978",
        "revision": 4
    });
    let install: InstallResult = serde_json::from_value(install_json.clone())?;
    assert_eq!(serde_json::to_value(&install)?, install_json);
    Ok(())
}

#[test]
fn transfer_info_and_attempts_round_trip_with_omission_rules() -> serde_json::Result<()> {
    use guyu_api::{CandidateAttempt, TransferDirection, TransferInfo, TransferPhase};

    let sending = TransferInfo {
        direction: TransferDirection::Upload,
        file_id: "163 4K.mp4".into(),
        file_name: "163 4K.mp4".into(),
        episode: Some(163),
        bytes: 640,
        total: Some(1024),
        rate: Some(22.5),
        phase: TransferPhase::Sending,
    };
    let value = serde_json::to_value(&sending)?;
    assert_eq!(value["direction"], "upload");
    assert_eq!(value["phase"], "sending");
    assert_eq!(value["episode"], 163);
    let back: TransferInfo = serde_json::from_value(value)?;
    assert_eq!(back, sending);

    // 电影：没有集号、总量与速率未知时三个字段都省略。
    let unknown = TransferInfo {
        direction: TransferDirection::Download,
        file_id: "movie.mkv".into(),
        file_name: "movie.mkv".into(),
        episode: None,
        bytes: 1,
        total: None,
        rate: None,
        phase: TransferPhase::Done,
    };
    let value = serde_json::to_value(&unknown)?;
    assert!(value.get("episode").is_none());
    assert!(value.get("total").is_none());
    assert!(value.get("rate").is_none());

    let attempt = CandidateAttempt {
        candidate_id: "c1".into(),
        episodes: vec![163, 164],
        reason: "分享已失效或被取消（code=41012）".into(),
        at: 10,
        round: 0,
    };
    let mut event = TaskEvent::new("42", RunStatus::Running, 40, 20);
    event.transfer = Some(sending);
    event.attempts = vec![attempt.clone()];
    let value = serde_json::to_value(&event)?;
    assert_eq!(value["transfer"]["episode"], 163);
    assert_eq!(value["attempts"][0]["candidate_id"], "c1");

    let task = json!({
        "id": "42",
        "title": "仙逆",
        "kind": "series",
        "status": "running",
        "progress": 40,
        "created_at": 1,
        "updated_at": 2
    });
    let row: guyu_api::TaskRow = serde_json::from_value(task.clone())?;
    assert!(row.attempts.is_empty(), "没有尝试记录时省略");
    assert_eq!(serde_json::to_value(&row)?, task);
    Ok(())
}

#[test]
fn task_inputs_send_only_the_episodes_target_set() -> serde_json::Result<()> {
    let create = guyu_api::CreateTaskRequest {
        title: "凡人修仙传".into(),
        episodes: vec![100],
        ..guyu_api::CreateTaskRequest::default()
    };
    let value = serde_json::to_value(&create)?;
    assert_eq!(value, json!({"title": "凡人修仙传", "episodes": [100]}));
    assert!(value.get("episode").is_none());

    let unspecified = guyu_api::CreateTaskRequest {
        title: "补全".into(),
        ..guyu_api::CreateTaskRequest::default()
    };
    let value = serde_json::to_value(&unspecified)?;
    assert_eq!(value, json!({"title": "补全"}));

    let omitted = guyu_api::UpdateTaskRequest {
        title: Some("改名".into()),
        ..guyu_api::UpdateTaskRequest::default()
    };
    let value = serde_json::to_value(&omitted)?;
    assert_eq!(value, json!({"title": "改名"}));
    assert!(value.get("episodes").is_none(), "省略表示保持原值");

    let cleared = guyu_api::UpdateTaskRequest {
        episodes: Some(Vec::new()),
        ..guyu_api::UpdateTaskRequest::default()
    };
    let value = serde_json::to_value(&cleared)?;
    assert_eq!(value, json!({"episodes": []}), "空数组表示清空");
    Ok(())
}

#[test]
fn task_rows_and_requests_have_no_single_episode_field() -> serde_json::Result<()> {
    let row = json!({
        "id": "42",
        "title": "仙逆",
        "episodes": [163, 164],
        "kind": "series",
        "status": "queued",
        "progress": 0,
        "created_at": 1,
        "updated_at": 2
    });
    let parsed: TaskRow = serde_json::from_value(row.clone())?;
    assert_eq!(parsed.episodes, [163, 164]);
    assert_eq!(serde_json::to_value(&parsed)?, row);
    Ok(())
}

#[test]
fn error_codes_round_trip_and_match_their_wire_names() -> serde_json::Result<()> {
    for code in ErrorCode::ALL {
        let wire = serde_json::to_value(code)?;
        assert_eq!(wire, Value::String(code.as_str().to_string()));
        assert_eq!(ErrorCode::parse(code.as_str()), Some(code));
        let parsed: ErrorCode = serde_json::from_value(wire)?;
        assert_eq!(parsed, code);
    }
    Ok(())
}

#[test]
fn config_services_round_trip_and_match_their_wire_names() -> serde_json::Result<()> {
    for service in ConfigService::ALL {
        let wire = serde_json::to_value(service)?;
        assert_eq!(wire, Value::String(service.as_str().to_string()));
        assert_eq!(ConfigService::parse(service.as_str()), Some(service));
        let parsed: ConfigService = serde_json::from_value(wire)?;
        assert_eq!(parsed, service);
    }
    Ok(())
}

#[test]
fn batch_types_round_trip_and_omit_optional_fields() -> serde_json::Result<()> {
    let item_json = json!({ "id": "42", "fields": { "title": "新名" } });
    let item: BatchUpdateItem = serde_json::from_value(item_json.clone())?;
    assert_eq!(item.fields.title.as_deref(), Some("新名"));
    assert_eq!(item.fields.episodes, None);
    assert_eq!(serde_json::to_value(&item)?, item_json);

    let cleared = BatchUpdateItem {
        id: "42".to_string(),
        fields: BatchUpdateFields {
            title: None,
            episodes: Some(Vec::new()),
        },
    };
    assert_eq!(
        serde_json::to_value(&cleared)?,
        json!({ "id": "42", "fields": { "episodes": [] } })
    );

    let result_json = json!({
        "results": [
            { "index": 0, "id": "42", "status": 200 },
            { "index": 1, "status": 429, "error": { "code": "too_many_requests", "message": "请求过于频繁" } }
        ],
        "summary": { "succeeded": 1, "failed": 1, "skipped": 0 }
    });
    let result: BatchResult = serde_json::from_value(result_json.clone())?;
    assert_eq!(serde_json::to_value(&result)?, result_json);
    assert_eq!(
        result.summary,
        BatchSummary {
            succeeded: 1,
            failed: 1,
            skipped: 0
        }
    );
    let failed: &BatchItemResult = result.results.get(1).expect("第二条结果");
    assert_eq!(
        failed.error.as_ref().map(|error| error.code),
        Some(ErrorCode::TooManyRequests)
    );
    Ok(())
}

#[test]
fn webhook_types_round_trip_and_never_echo_the_secret() -> serde_json::Result<()> {
    let create_json = json!({ "url": "https://example.com/hook", "secret": "0123456789abcdef" });
    let create: WebhookCreate = serde_json::from_value(create_json.clone())?;
    assert_eq!(serde_json::to_value(&create)?, create_json);

    let webhook_json =
        json!({ "id": "w1", "url": "https://example.com/hook", "created_at": 1796630700000_i64 });
    let webhook: Webhook = serde_json::from_value(webhook_json.clone())?;
    assert_eq!(serde_json::to_value(&webhook)?, webhook_json);
    Ok(())
}

#[test]
fn config_test_types_round_trip_and_omit_empty_suggestions() -> serde_json::Result<()> {
    let request_json =
        json!({ "service": "jellyfin", "values": { "JELLYFIN_URL": "http://media.local" } });
    let request: ConfigTestRequest = serde_json::from_value(request_json.clone())?;
    assert_eq!(request.service, ConfigService::Jellyfin);
    assert_eq!(serde_json::to_value(&request)?, request_json);

    let response_json = json!({ "ok": true, "message": "连接成功（12ms）" });
    let response: ConfigTestResponse = serde_json::from_value(response_json.clone())?;
    assert!(response.suggestions.is_empty());
    assert_eq!(serde_json::to_value(&response)?, response_json);

    let suggested = ConfigTestResponse {
        ok: true,
        message: "连接成功（12ms）".to_string(),
        suggestions: [("JELLYFIN_MEDIA_ROOT".to_string(), "/media".to_string())]
            .into_iter()
            .collect(),
    };
    assert_eq!(
        serde_json::to_value(&suggested)?,
        json!({
            "ok": true,
            "message": "连接成功（12ms）",
            "suggestions": { "JELLYFIN_MEDIA_ROOT": "/media" }
        })
    );
    Ok(())
}

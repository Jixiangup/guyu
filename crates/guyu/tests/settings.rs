//! 宿主配置 API、连通性测试与 SQLite 配置表的集成测试。

mod support;

use std::collections::HashMap;

use axum::{
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use serde_json::{Value, json};
use support::{TOKEN, harness};

use guyu_host::State;

fn patch_request(uri: &str, body: &Value, auth: Option<(&str, String)>) -> Request<Body> {
    let mut builder = Request::builder()
        .method(Method::PATCH)
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json");
    if let Some((name, value)) = auth {
        builder = builder.header(name, value);
    }
    builder
        .body(Body::from(body.to_string()))
        .expect("请求应能构造")
}

fn bearer(key: &str) -> (&'static str, String) {
    (header::AUTHORIZATION.as_str(), format!("Bearer {key}"))
}

#[tokio::test]
async fn config_api_requires_auth() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        Request::builder()
            .uri("/api/v1/config")
            .body(Body::empty())
            .expect("请求应能构造"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn get_config_returns_stored_overrides_and_defaults() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"QUARK_COOKIE": "cookie-1"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let reply = support::send(
        &harness.app,
        Request::builder()
            .uri("/api/v1/config")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .expect("请求应能构造"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["stored"]["QUARK_COOKIE"], "cookie-1");
    assert_eq!(body["defaults"]["GUYU_API_KEY"], "guyu");
    assert_eq!(body["defaults"]["GUYU_COMPLETE_LIMIT"], "10");
    assert_eq!(body["defaults"]["GUYU_CLEANUP_PUBLISHED_LOCAL"], "false");
}

#[tokio::test]
async fn patch_config_validates_unknown_keys() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"NOT_A_REAL_KEY": "x"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply.error_code(), "unknown_config_key");
}

#[tokio::test]
async fn patch_config_rejects_invalid_values_before_saving() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"GUYU_COMPLETE_LIMIT": "0"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply.error_code(), "invalid_config");

    // 校验失败不能落库
    let stored = harness.engine.state.config_all().expect("读配置");
    assert!(!stored.contains_key("GUYU_COMPLETE_LIMIT"));
}

#[tokio::test]
async fn patch_config_empty_value_clears_entry() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"PANSOU_USER": "guyu-user"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"PANSOU_USER": ""}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let reply = support::send(
        &harness.app,
        Request::builder()
            .uri("/api/v1/config")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .expect("请求应能构造"),
    )
    .await;
    assert_eq!(reply.json()["stored"]["PANSOU_USER"], Value::Null);
}

#[tokio::test]
async fn patch_config_missing_values_is_bad_request() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn session_cookie_no_longer_authenticates_config_requests() {
    let harness = harness();
    let body = json!({"values": {"AI_MODEL": "fixture-model"}});
    let cookie = (header::COOKIE.as_str(), format!("guyu_session={TOKEN}"));

    let read = Request::builder()
        .uri("/api/v1/config")
        .header(cookie.0, &cookie.1)
        .body(Body::empty())
        .expect("请求应能构造");
    let write = patch_request("/api/v1/config", &body, Some(cookie));
    for request in [read, write] {
        let reply = support::send(&harness.app, request).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
        assert_eq!(reply.error_code(), "unauthorized");
        assert_eq!(reply.header("www-authenticate"), "Bearer");
    }

    let stored = harness.engine.state.config_all().expect("应能读取配置");
    assert!(!stored.contains_key("AI_MODEL"));
    let reply = support::send(
        &harness.app,
        patch_request("/api/v1/config", &body, Some(bearer(TOKEN))),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json()["stored"]["AI_MODEL"], "fixture-model");
}

#[tokio::test]
async fn removed_settings_routes_return_json_not_found() {
    let harness = harness();
    for (method, uri) in [
        (Method::GET, "/settings"),
        (Method::POST, "/settings/login"),
        (Method::POST, "/settings/logout"),
    ] {
        let request = support::request(method, uri, Some(TOKEN), None);
        let reply = support::send(&harness.app, request).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND);
        assert_eq!(reply.error_code(), "route_not_found");
        assert!(!reply.headers.contains_key(header::SET_COOKIE));
    }
}

#[test]
fn config_table_round_trips() {
    let state = State::open_in_memory().expect("内存状态库");

    let values = HashMap::from([
        ("QUARK_COOKIE".to_string(), "cookie-value".to_string()),
        ("PANSOU_USER".to_string(), "guyu-user".to_string()),
    ]);
    state.config_set(&values).expect("保存配置");
    assert_eq!(state.config_all().expect("读配置"), values);

    // 空值删除条目。
    state
        .config_set(&HashMap::from([(
            "QUARK_COOKIE".to_string(),
            String::new(),
        )]))
        .expect("清空配置");
    let stored = state.config_all().expect("读配置");
    assert!(!stored.contains_key("QUARK_COOKIE"));
    assert_eq!(
        stored.get("PANSOU_USER").map(String::as_str),
        Some("guyu-user")
    );
}

#[test]
fn task_step_round_trips_onto_the_event() {
    let state = State::open_in_memory().expect("内存状态库");
    let id = state
        .create_task(&support::task_request("凡人修仙传"), None)
        .expect("创建任务");
    state
        .set_task_step(&id, "transfer-quark")
        .expect("记录步骤");
    let record = state.get_task(&id).expect("读任务").expect("任务存在");
    assert_eq!(record.step.as_deref(), Some("transfer-quark"));
    let event = guyu_host::events::event_of(&record, 1);
    assert_eq!(event.step.as_deref(), Some("transfer-quark"));
}

#[test]
fn list_tasks_filters_by_schedule_status() {
    use guyu_host::state::{SortField, TaskListQuery};

    let state = State::open_in_memory().expect("内存状态库");
    let queued = state
        .create_task(&support::task_request("排队"), None)
        .expect("创建排队任务");
    let failed = state
        .create_task(&support::task_request("失败"), None)
        .expect("创建失败任务");
    state
        .update_task(
            &failed,
            guyu_core::ScheduleStatus::Failed,
            100,
            None,
            None,
            None,
            Some("链接失效"),
        )
        .expect("标成失败");
    let found = state
        .list_tasks(&TaskListQuery {
            status: Some(guyu_core::RunStatus::Failed),
            title_contains: None,
            sort: SortField::CreatedAt,
            descending: false,
            after: None,
            limit: 10,
        })
        .expect("按状态列出任务");
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, failed);
    assert_ne!(found[0].id, queued);

    let waiting = state
        .create_task(&support::task_request("等待"), None)
        .expect("创建等待任务");
    state
        .update_task(
            &waiting,
            guyu_core::ScheduleStatus::Running,
            30,
            Some("等待用户选择候选"),
            None,
            None,
            None,
        )
        .expect("推进到 deciding");
    let still_running = state.get_task(&waiting).expect("读任务").expect("任务存在");
    assert_eq!(still_running.schedule, guyu_core::ScheduleStatus::Running);
    state
        .mark_parked(&waiting, "等待用户选择候选")
        .expect("记下等待选择");
    let parked = state
        .list_tasks(&TaskListQuery {
            status: Some(guyu_core::RunStatus::Parked),
            title_contains: None,
            sort: SortField::CreatedAt,
            descending: false,
            after: None,
            limit: 10,
        })
        .expect("按 parked 列出任务");
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].id, waiting);
}

#[test]
fn finished_task_marks_every_episode_done() {
    let state = State::open_in_memory().expect("内存状态库");
    let mut request = support::task_request("凡人修仙传");
    request.episodes = vec![1, 2];
    let id = support::create_queued(&state, &request);
    state
        .update_task(
            &id,
            guyu_core::ScheduleStatus::Done,
            100,
            Some("完成"),
            None,
            None,
            None,
        )
        .expect("标成完成");
    let record = state.get_task(&id).expect("读任务").expect("任务存在");
    let view = serde_json::to_value(guyu_host::http::tasks::TaskView::from(&record))
        .expect("任务视图应能序列化");
    assert_eq!(view["items"][0]["status"], "done");
    assert_eq!(view["items"][1]["status"], "done");
    assert_eq!(view["status"], "done");
}

#[test]
fn one_finished_episode_survives_when_the_task_fails() {
    let state = State::open_in_memory().expect("内存状态库");
    let mut request = support::task_request("凡人修仙传");
    request.episodes = vec![1, 2];
    let id = support::create_queued(&state, &request);
    state
        .set_episode_result(&id, 1, false, None)
        .expect("第 1 集完成");
    state
        .update_task(
            &id,
            guyu_core::ScheduleStatus::Failed,
            100,
            Some("第 2 集失败"),
            None,
            None,
            Some("分享内没有第 2 集"),
        )
        .expect("标成失败");
    let record = state.get_task(&id).expect("读任务").expect("任务存在");
    let view = serde_json::to_value(guyu_host::http::tasks::TaskView::from(&record))
        .expect("任务视图应能序列化");
    assert_eq!(view["items"][0]["status"], "done");
    assert_eq!(view["items"][1]["status"], "failed");
    assert_eq!(view["items"][1]["error"], "分享内没有第 2 集");
    assert_eq!(view["status"], "partial");
}

#[test]
fn done_task_keeps_episodes_that_already_failed() {
    let state = State::open_in_memory().expect("内存状态库");
    let mut request = support::task_request("凡人修仙传");
    request.episodes = vec![1, 2];
    let id = support::create_queued(&state, &request);
    state
        .set_episode_result(&id, 2, true, Some("分享内没有第 2 集"))
        .expect("第 2 集失败");
    state
        .update_task(
            &id,
            guyu_core::ScheduleStatus::Done,
            100,
            Some("完成"),
            None,
            None,
            None,
        )
        .expect("标成完成");
    let record = state.get_task(&id).expect("读任务").expect("任务存在");
    let view = serde_json::to_value(guyu_host::http::tasks::TaskView::from(&record))
        .expect("任务视图应能序列化");
    assert_eq!(view["items"][0]["status"], "done");
    assert_eq!(view["items"][1]["status"], "failed");
    assert_eq!(view["status"], "partial");
}

#[test]
fn extension_settings_grants_and_default_profile_round_trip() {
    use guyu_core::{Grant, Profile};

    let state = State::open_in_memory().expect("内存状态库");
    let profile = state
        .default_profile()
        .expect("读默认方案")
        .expect("应有默认方案");
    assert_eq!(profile.name, "默认");
    assert!(profile.steps.len() >= 2);
    assert!(profile.steps.contains(&guyu_core::ProfileStep::Extension(
        "notifier-jellyfin".into()
    )));
    assert!(!profile.steps.contains(&guyu_core::ProfileStep::Extension(
        "publisher-openlist".into()
    )));

    let custom = Profile::parse("name: 同机\nsteps:\n  - search-pansou\n  - downloader-openlist\n")
        .expect("方案应合法");
    state.save_profile(&custom, true).expect("保存方案");
    assert_eq!(
        state
            .default_profile()
            .expect("读默认方案")
            .expect("默认方案存在")
            .name,
        "同机"
    );

    let mut settings = HashMap::from([("host".to_string(), "203.0.113.10".to_string())]);
    state
        .extension_settings_set("publisher-sftp", &settings)
        .expect("保存扩展配置");
    assert_eq!(
        state
            .extension_settings("publisher-sftp")
            .expect("读扩展配置"),
        settings
    );
    settings.insert("host".to_string(), String::new());
    state
        .extension_settings_set("publisher-sftp", &settings)
        .expect("清空字段");
    assert!(
        state
            .extension_settings("publisher-sftp")
            .expect("读扩展配置")
            .is_empty()
    );

    state
        .grant_set(
            "transfer-quark",
            "http.fetch",
            &Grant {
                granted: true,
                hosts: vec!["pan.quark.cn".to_string()],
            },
        )
        .expect("保存批准");
    let grants = state.grants_for("transfer-quark").expect("读批准");
    assert!(grants["http.fetch"].granted);
    assert_eq!(grants["http.fetch"].hosts, vec!["pan.quark.cn".to_string()]);
}

#[test]
fn removing_all_extension_grants_is_persistent() {
    use guyu_core::{Grant, kernel::CAP_HTTP_FETCH};
    use std::collections::BTreeMap;

    let directory = tempfile::tempdir().expect("暂存状态目录");
    {
        let state = State::open(directory.path()).expect("打开状态库");
        let approved = BTreeMap::from([(
            CAP_HTTP_FETCH.to_string(),
            Grant {
                granted: true,
                hosts: vec!["example.test".to_string()],
            },
        )]);
        state
            .grants_replace("search-pansou", &approved)
            .expect("保存批准");
        state
            .grants_replace("search-pansou", &BTreeMap::new())
            .expect("移除批准");
    }
    let state = State::open(directory.path()).expect("重新打开状态库");
    assert!(
        state
            .grants_for("search-pansou")
            .expect("读取批准")
            .is_empty()
    );
}

// ---------- 连通性测试 ----------

/// 启动一个假的外部服务：按路径前缀返回预设的 (状态码, JSON 体)，服务 `requests` 次后退出。
fn fake_service(routes: &'static [(&'static str, u16, &'static str)], requests: usize) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("绑定假服务端口");
    let address = format!("http://{}", listener.local_addr().expect("取地址"));
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for _ in 0..requests {
            let Ok((mut stream, _)) = listener.accept() else {
                return;
            };
            let mut buffer = [0u8; 8192];
            let _ = stream.read(&mut buffer);
            let request = String::from_utf8_lossy(&buffer);
            let path = request.lines().next().unwrap_or_default();
            let (status, body) = routes
                .iter()
                .find(|(prefix, _, _)| path.contains(prefix))
                .map(|(_, status, body)| (*status, *body))
                .unwrap_or((200, "{}"));
            let reason = if status == 401 { "Unauthorized" } else { "OK" };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    address
}

fn test_request(service: &str, values: serde_json::Value) -> Request<Body> {
    let body = serde_json::json!({ "service": service, "values": values });
    Request::builder()
        .method(Method::POST)
        .uri("/api/v1/config/test")
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
        .body(Body::from(body.to_string()))
        .expect("请求应能构造")
}

#[tokio::test]
async fn config_test_rejects_unknown_service() {
    let harness = harness();

    let reply = support::send(&harness.app, test_request("unknown", serde_json::json!({}))).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.error_code(), "invalid_field");
}

#[tokio::test]
async fn config_test_requires_missing_fields() {
    let harness = harness();

    let reply = support::send(&harness.app, test_request("pansou", serde_json::json!({}))).await;
    assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(reply.error_code(), "invalid_field");
    assert!(
        reply.json()["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("PANSOU_BASE_URL"))
    );
}

#[tokio::test]
async fn config_test_pansou_reports_success() {
    let harness = harness();
    let base = fake_service(&[("/api/auth/login", 200, r#"{"token":"test-jwt"}"#)], 1);

    let reply = support::send(
        &harness.app,
        test_request(
            "pansou",
            serde_json::json!({
                "PANSOU_BASE_URL": base,
                "PANSOU_USER": "user",
                "PANSOU_PASSWORD": "pass",
            }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["ok"], true);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("登录成功"))
    );
}

#[tokio::test]
async fn config_test_pansou_reports_missing_token() {
    let harness = harness();
    let base = fake_service(&[("/api/auth/login", 200, "{}")], 1);

    let reply = support::send(
        &harness.app,
        test_request(
            "pansou",
            serde_json::json!({
                "PANSOU_BASE_URL": base,
                "PANSOU_USER": "user",
                "PANSOU_PASSWORD": "pass",
            }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["ok"], false);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("缺少 token"))
    );
}

#[tokio::test]
async fn config_test_openlist_without_token() {
    // OpenList 未开启认证时令牌留空也应该能测试。
    let harness = harness();
    let base = fake_service(
        &[(
            "/api/fs/list",
            200,
            r#"{"code":200,"data":{"content":[{"name":"quark-tv"}],"total":1}}"#,
        )],
        1,
    );

    let reply = support::send(
        &harness.app,
        test_request(
            "openlist",
            serde_json::json!({ "OPENLIST_URL": base, "OPENLIST_TOKEN": "" }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["ok"], true);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("连接成功"))
    );
}

#[tokio::test]
async fn config_test_jellyfin_suggests_media_root() {
    let harness = harness();
    let base = fake_service(
        &[
            ("/System/Info", 200, r#"{"Version":"10.10.0"}"#),
            (
                "/Library/VirtualFolders",
                200,
                r#"[{"Name":"tv","Locations":["/media/tv"]},{"Name":"movies","Locations":["/media/movies"]}]"#,
            ),
        ],
        2,
    );

    let reply = support::send(
        &harness.app,
        test_request(
            "jellyfin",
            serde_json::json!({ "JELLYFIN_URL": base, "JELLYFIN_API_KEY": "key" }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["ok"], true);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("10.10.0"))
    );
    assert_eq!(body["suggestions"]["JELLYFIN_MEDIA_ROOT"], "/media");
}

#[tokio::test]
async fn config_test_jellyfin_single_library_steps_up_to_parent() {
    // 只有一个媒体库时（例如只有 tv），回填的根也必须上移一级：
    // /media/tv → /media，否则 notifier 会拼出 /media/tv/tv/… 永远校验失败。
    let harness = harness();
    let base = fake_service(
        &[
            ("/System/Info", 200, r#"{"Version":"10.10.0"}"#),
            (
                "/Library/VirtualFolders",
                200,
                r#"[{"Name":"tv","Locations":["/media/tv"]}]"#,
            ),
        ],
        2,
    );

    let reply = support::send(
        &harness.app,
        test_request(
            "jellyfin",
            serde_json::json!({ "JELLYFIN_URL": base, "JELLYFIN_API_KEY": "key" }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["ok"], true);
    assert_eq!(body["suggestions"]["JELLYFIN_MEDIA_ROOT"], "/media");
}

#[tokio::test]
async fn config_test_jellyfin_bad_key_reports_failure() {
    let harness = harness();
    let base = fake_service(&[("/System/Info", 401, "{}")], 1);

    let reply = support::send(
        &harness.app,
        test_request(
            "jellyfin",
            serde_json::json!({ "JELLYFIN_URL": base, "JELLYFIN_API_KEY": "bad-key" }),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["ok"], false);
    assert!(
        body["message"]
            .as_str()
            .is_some_and(|m| m.contains("拒绝了凭据"))
    );
}

#[tokio::test]
async fn patch_config_applies_api_key_immediately() {
    let harness = harness();

    // 用旧 Key 把 Key 换成新值。
    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"GUYU_API_KEY": "brand-new-key-123456"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    // 旧 Key 立即失效，新 Key 立即生效——不需要重启。
    let reply = support::send(
        &harness.app,
        Request::builder()
            .uri("/api/v1/config")
            .header(header::AUTHORIZATION, format!("Bearer {TOKEN}"))
            .body(Body::empty())
            .expect("请求应能构造"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);

    let reply = support::send(
        &harness.app,
        Request::builder()
            .uri("/api/v1/config")
            .header(
                header::AUTHORIZATION,
                "Bearer brand-new-key-123456".to_string(),
            )
            .body(Body::empty())
            .expect("请求应能构造"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);
}

#[tokio::test]
async fn patch_config_applies_complete_limit_immediately() {
    let harness = harness();

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"GUYU_COMPLETE_LIMIT": "42"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let current = harness.engine.config.read().expect("配置锁应可用");
    assert_eq!(current.complete_limit, 42, "保存后立即生效，无需重启");
}

#[tokio::test]
async fn patch_config_applies_cleanup_switch_immediately() {
    let harness = harness();
    assert!(
        !harness
            .engine
            .config
            .read()
            .expect("配置锁应可用")
            .cleanup_published_local
    );

    let reply = support::send(
        &harness.app,
        patch_request(
            "/api/v1/config",
            &json!({"values": {"GUYU_CLEANUP_PUBLISHED_LOCAL": "true"}}),
            Some(bearer(TOKEN)),
        ),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK);

    let current = harness.engine.config.read().expect("配置锁应可用");
    assert!(current.cleanup_published_local, "保存后立即生效，无需重启");
}

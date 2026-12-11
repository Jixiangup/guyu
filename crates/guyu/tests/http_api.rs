//! HTTP 层集成测试：用 `oneshot` 直接调用装配好的路由，不监听端口。

mod support;

use axum::http::{Method, StatusCode};
use guyu_core::ScheduleStatus;
use guyu_host::{Config, events::BusOptions};
use serde_json::{Value, json};
use std::time::Duration;
use support::{
    TOKEN, delete, get, harness, harness_from_config, harness_with, post, request, seed_deciding,
    seed_task, send,
};

fn new_task(title: &str) -> Value {
    json!({"title": title, "kind": "anime", "episodes": [1]})
}

/// 显式开始一条草稿。
async fn start(app: &axum::Router, id: &str) -> support::Reply {
    send(
        app,
        request(
            Method::POST,
            &format!("/api/v1/tasks/{id}/start"),
            Some(TOKEN),
            None,
        ),
    )
    .await
}

// ---------- 健康检查与鉴权 ----------

#[tokio::test]
async fn healthz_is_public_and_unversioned() {
    let h = harness();
    let reply = send(&h.app, request(Method::GET, "/healthz", None, None)).await;

    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.json(), json!({"status": "ok"}));
}

#[tokio::test]
async fn api_requires_bearer_token() {
    let h = harness();

    let missing = send(&h.app, request(Method::GET, "/api/v1/tasks", None, None)).await;
    assert_eq!(missing.status, StatusCode::UNAUTHORIZED);
    assert_eq!(missing.error_code(), "unauthorized");
    assert_eq!(missing.header("www-authenticate"), "Bearer");

    let wrong = send(
        &h.app,
        request(Method::GET, "/api/v1/tasks", Some("wrong-token"), None),
    )
    .await;
    assert_eq!(wrong.status, StatusCode::UNAUTHORIZED);

    let in_query = send(
        &h.app,
        request(
            Method::GET,
            &format!("/api/v1/tasks?token={TOKEN}"),
            None,
            None,
        ),
    )
    .await;
    assert_eq!(
        in_query.status,
        StatusCode::UNAUTHORIZED,
        "不接受 query 传 token"
    );

    let ok = get(&h.app, "/api/v1/tasks").await;
    assert_eq!(ok.status, StatusCode::OK);
}

#[tokio::test]
async fn every_response_carries_a_trace_id_and_errors_echo_it() {
    let h = harness();

    let ok = get(&h.app, "/api/v1/tasks").await;
    assert_eq!(ok.status, StatusCode::OK);
    let trace_id = ok.header("x-request-id").to_string();
    assert_eq!(trace_id.len(), 16, "自生成的追踪 ID 是 16 位十六进制");
    assert!(trace_id.chars().all(|c| c.is_ascii_hexdigit()));

    let unknown = get(&h.app, "/api/v1/nope").await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    let header = unknown.header("x-request-id").to_string();
    assert_eq!(unknown.json()["error"]["trace_id"], header);
}

#[tokio::test]
async fn client_supplied_trace_id_is_reused_when_valid() {
    let h = harness();

    let mut supplied = request(Method::GET, "/api/v1/tasks", Some(TOKEN), None);
    supplied
        .headers_mut()
        .insert("x-request-id", "client-42.ab_c".parse().expect("合法头值"));
    let reply = send(&h.app, supplied).await;
    assert_eq!(reply.header("x-request-id"), "client-42.ab_c");

    let mut invalid = request(Method::GET, "/api/v1/tasks", Some(TOKEN), None);
    invalid.headers_mut().insert(
        "x-request-id",
        "bad id with spaces".parse().expect("合法头值"),
    );
    let reply = send(&h.app, invalid).await;
    assert_ne!(reply.header("x-request-id"), "bad id with spaces");
}

#[tokio::test]
async fn write_endpoints_require_auth_too() {
    let h = harness();
    let reply = send(
        &h.app,
        request(Method::POST, "/api/v1/tasks", None, Some(&new_task("x"))),
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

// ---------- 创建 ----------

#[tokio::test]
async fn create_task_returns_201_with_location() {
    let h = harness();
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "kind": "anime", "episodes": [10]})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::CREATED);
    let body = reply.json();
    let id = body["id"].as_str().expect("id 是字符串");
    assert_eq!(reply.header("location"), format!("/api/v1/tasks/{id}"));
    assert_eq!(body["status"], "draft");
    assert_eq!(body["actions"]["edit"], true);
    assert_eq!(body["actions"]["start"], true);
    assert_eq!(body["episodes"], json!([10]));
    assert_eq!(body["episodes"], json!([10]));
    assert_eq!(body["items"][0]["episode"], 10);
    assert_eq!(body["items"][0]["status"], "pending");
    assert_eq!(body["kind"], "anime");
    assert!(body["created_at"].is_i64());
    assert!(
        body.get("message").is_none(),
        "可选字段缺失时应省略而不是 null"
    );

    let fetched = get(&h.app, reply.header("location")).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.json()["id"], id);
}

#[tokio::test]
async fn create_task_splits_season_suffix_and_honors_explicit_season() {
    let h = harness();

    let created = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "武动乾坤第七季", "kind": "anime", "episodes": [3]})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let body = created.json();
    assert_eq!(body["title"], "武动乾坤", "季后缀从标题里拆掉");
    assert_eq!(body["season"], 7);
    let id = body["id"].as_str().expect("id 是字符串");

    // 显式 season 优先于标题后缀，标题仍然只剩剧名。
    let explicit = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({
            "title": "武动乾坤 第七季",
            "kind": "anime",
            "episodes": [3],
            "season": 6
        })),
    )
    .await;
    assert_eq!(explicit.status, StatusCode::CREATED, "{:?}", explicit.body);
    assert_eq!(explicit.json()["title"], "武动乾坤");
    assert_eq!(explicit.json()["season"], 6);

    // 草稿可以把季改掉，也可以传 null 清回默认。
    let patched = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"season": 8})),
        ),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK);
    assert_eq!(patched.json()["season"], 8);

    let cleared = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"season": null})),
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert!(cleared.json().get("season").is_none(), "清空后省略字段");

    let out_of_range = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "越界季", "kind": "tv", "season": 100})),
    )
    .await;
    assert_eq!(out_of_range.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn create_uses_episodes_as_the_only_target_set_field() {
    let h = harness();

    // 重复、乱序的集号由宿主排序去重；响应里没有旧的单集字段。
    let created = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "kind": "anime", "episodes": [102, 100, 101, 100]})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
    let body = created.json();
    assert_eq!(body["episodes"], json!([100, 101, 102]));
    assert!(body.get("episode").is_none(), "响应不再带单集字段");
    assert_eq!(body["items"].as_array().map(Vec::len), Some(3));

    // 省略 episodes 与传空数组等价：都表示未指定集号，剧集任务走补全。
    for body in [
        json!({"title": "补全一", "kind": "tv"}),
        json!({"title": "补全二", "kind": "tv", "episodes": []}),
    ] {
        let created = post(&h.app, "/api/v1/tasks", Some(&body)).await;
        assert_eq!(created.status, StatusCode::CREATED, "{:?}", created.body);
        let created = created.json();
        assert!(created.get("episodes").is_none(), "未指定集号时省略字段");
        assert!(created.get("items").is_none(), "未指定集号时不生成分集条目");
        let started = start(&h.app, created["id"].as_str().unwrap_or_default()).await;
        assert_eq!(started.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(started.error_code(), "episode_required");
    }

    let out_of_range = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "越界", "kind": "tv", "episodes": [10000]})),
    )
    .await;
    assert_eq!(out_of_range.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(out_of_range.error_code(), "episode_out_of_range");
    assert_eq!(
        out_of_range.json()["error"]["details"],
        json!({"episodes": "超出有效范围"})
    );
}

#[tokio::test]
async fn draft_patch_keeps_omitted_episodes_clears_empty_and_validates_episodes() {
    let h = harness();
    let created = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "可编辑", "kind": "tv", "episodes": [100]})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = created.json()["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // 省略 episodes 保持原值。
    let renamed = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"title": "改过名"})),
        ),
    )
    .await;
    assert_eq!(renamed.status, StatusCode::OK, "{:?}", renamed.body);
    assert_eq!(renamed.json()["episodes"], json!([100]));

    // 显式给出集号时统一排序去重。
    let replaced = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"episodes": [102, 100, 100]})),
        ),
    )
    .await;
    assert_eq!(replaced.status, StatusCode::OK);
    assert_eq!(replaced.json()["episodes"], json!([100, 102]));

    // 旧字段不会被静默忽略：PATCH 带 episode 直接按未知字段拒绝。
    let legacy = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"episode": 100})),
        ),
    )
    .await;
    assert_eq!(legacy.status, StatusCode::BAD_REQUEST);
    assert_eq!(legacy.error_code(), "invalid_field");

    // 越界错误关联到 episodes，草稿保持上一次的有效值。
    let out_of_range = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"episodes": [10000]})),
        ),
    )
    .await;
    assert_eq!(out_of_range.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(out_of_range.error_code(), "episode_out_of_range");
    assert_eq!(
        out_of_range.json()["error"]["details"],
        json!({"episodes": "超出有效范围"})
    );
    assert_eq!(
        get(&h.app, &format!("/api/v1/tasks/{id}")).await.json()["episodes"],
        json!([100, 102])
    );

    // 显式空数组清空集号，任务仍是草稿；补全能力仍由开始时按媒体类型校验。
    let cleared = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"episodes": []})),
        ),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    let cleared = cleared.json();
    assert!(cleared.get("episodes").is_none());
    assert!(cleared.get("items").is_none(), "清空后不保留旧分集条目");
    assert_eq!(cleared["status"], "draft");
    let started = start(&h.app, &id).await;
    assert_eq!(started.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(started.error_code(), "episode_required");
}

#[tokio::test]
async fn create_task_infers_kind_when_omitted() {
    let h = harness();
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "episodes": [1]})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::CREATED);
    assert_eq!(reply.json()["kind"], "tv", "没有 ANIME_TITLES 时按剧集处理");
}

#[tokio::test]
async fn create_task_infers_anime_from_anime_titles() {
    let mut envs = std::collections::HashMap::new();
    envs.insert(
        "ANIME_TITLES".to_string(),
        "凡人修仙传,斗破苍穹".to_string(),
    );
    let config = Config::from_envs(envs).expect("配置应有效");
    let h = harness_from_config(config, BusOptions::default(), None);

    let anime = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "episodes": [1]})),
    )
    .await;
    assert_eq!(anime.status, StatusCode::CREATED);
    assert_eq!(anime.json()["kind"], "anime");

    let other = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "三体", "episodes": [1]})),
    )
    .await;
    assert_eq!(
        other.json()["kind"],
        "tv",
        "不在 ANIME_TITLES 里的片名不算动画"
    );
}

#[tokio::test]
async fn create_task_validates_input() {
    let h = harness();

    let broken = send(
        &h.app,
        axum::http::Request::builder()
            .method(Method::POST)
            .uri("/api/v1/tasks")
            .header("authorization", format!("Bearer {TOKEN}"))
            .body(axum::body::Body::from("{not json"))
            .expect("请求应能构造"),
    )
    .await;
    assert_eq!(broken.status, StatusCode::BAD_REQUEST);
    assert_eq!(broken.error_code(), "invalid_json");

    let missing = post(&h.app, "/api/v1/tasks", Some(&json!({"kind": "tv"}))).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(missing.error_code(), "missing_field");

    let wrong_type = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "x", "kind": "podcast"})),
    )
    .await;
    assert_eq!(wrong_type.status, StatusCode::BAD_REQUEST);
    assert_eq!(wrong_type.error_code(), "invalid_field");

    let unknown = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "x", "kind": "tv", "nope": 1})),
    )
    .await;
    assert_eq!(unknown.status, StatusCode::BAD_REQUEST);

    // 旧的单集字段不再接受，避免和 episodes 出现两个集号来源。
    let legacy = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "x", "kind": "tv", "episode": 1})),
    )
    .await;
    assert_eq!(legacy.status, StatusCode::BAD_REQUEST);
    assert_eq!(legacy.error_code(), "invalid_field");

    let blank = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "   ", "kind": "tv"})),
    )
    .await;
    assert_eq!(blank.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(blank.json()["error"]["details"]["title"], "不能为空");

    let episode = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "x", "kind": "tv", "episodes": [10000]})),
    )
    .await;
    assert_eq!(episode.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(episode.error_code(), "episode_out_of_range");

    let link = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "x", "kind": "tv", "share_url": "ftp://x"})),
    )
    .await;
    assert_eq!(link.status, StatusCode::UNPROCESSABLE_ENTITY);
}

#[tokio::test]
async fn oversized_body_is_rejected_with_json_error() {
    let h = harness();
    let big = "x".repeat(1024 * 1024 + 1);
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": big, "kind": "tv"})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::PAYLOAD_TOO_LARGE);
    assert_eq!(reply.error_code(), "payload_too_large");
    assert!(
        reply.json()["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("1 MiB")),
        "413 文案应反映接口实际上限：{}",
        reply.json()["error"]["message"]
    );
}

#[tokio::test]
async fn idempotency_key_replays_first_result_within_window() {
    let h = harness();
    let body = new_task("三体");
    let call = |key: &'static str, body: Value| {
        let mut req = request(Method::POST, "/api/v1/tasks", Some(TOKEN), Some(&body));
        req.headers_mut()
            .insert("Idempotency-Key", key.parse().expect("合法头值"));
        send(&h.app, req)
    };

    let first = call("key-1", body.clone()).await;
    assert_eq!(first.status, StatusCode::CREATED);
    assert!(first.headers.get("idempotent-replayed").is_none());

    let second = call("key-1", body.clone()).await;
    assert_eq!(second.status, StatusCode::CREATED);
    assert_eq!(second.header("idempotent-replayed"), "true");
    assert_eq!(second.json()["id"], first.json()["id"]);
    assert_eq!(second.header("location"), first.header("location"));

    let reused = call("key-1", new_task("别的剧")).await;
    assert_eq!(reused.status, StatusCode::CONFLICT);
    assert_eq!(reused.error_code(), "idempotency_key_reused");

    let listed = get(&h.app, "/api/v1/tasks").await.json();
    assert_eq!(
        listed["items"].as_array().map(Vec::len),
        Some(1),
        "重放不应重复建任务"
    );
}

#[tokio::test]
async fn failed_requests_are_not_cached_by_idempotency_key() {
    let h = harness();
    let call = |body: Value| {
        let mut req = request(Method::POST, "/api/v1/tasks", Some(TOKEN), Some(&body));
        req.headers_mut()
            .insert("Idempotency-Key", "retry-me".parse().expect("合法头值"));
        send(&h.app, req)
    };

    let bad = call(json!({"title": "", "kind": "tv"})).await;
    assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);

    let fixed = call(json!({"title": "修正后", "kind": "tv", "episodes": [1]})).await;
    assert_eq!(
        fixed.status,
        StatusCode::CREATED,
        "失败不缓存，同键可以用修正后的请求重试"
    );
}

// ---------- 读取、删除 ----------

#[tokio::test]
async fn get_unknown_task_is_404() {
    let h = harness();
    for id in ["999", "abc", "042"] {
        let reply = get(&h.app, &format!("/api/v1/tasks/{id}")).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "id={id}");
        assert_eq!(reply.error_code(), "task_not_found");
    }
}

#[tokio::test]
async fn delete_is_idempotent_and_soft() {
    let h = harness();
    let id = seed_task(&h, "待删除", ScheduleStatus::Queued);
    let uri = format!("/api/v1/tasks/{id}");

    let first = delete(&h.app, &uri).await;
    assert_eq!(first.status, StatusCode::NO_CONTENT);
    assert!(first.body.is_empty());

    assert_eq!(delete(&h.app, &uri).await.status, StatusCode::NO_CONTENT);
    assert_eq!(
        delete(&h.app, "/api/v1/tasks/424242").await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(get(&h.app, &uri).await.status, StatusCode::NOT_FOUND);

    let row_count: i64 = h
        .engine
        .state
        .conn()
        .query_row("SELECT COUNT(*) FROM tasks", [], |r| r.get(0))
        .expect("查询应成功");
    assert_eq!(row_count, 1, "软删除保留记录");
}

#[tokio::test]
async fn deleting_a_running_task_cancels_it_first() {
    let h = harness();
    let id = seed_task(&h, "进行中", ScheduleStatus::Running);
    let subscription = h
        .bus
        .subscribe(guyu_host::events::EventFilter::default())
        .await
        .expect("订阅应成功");
    // 丢掉快照，只看删除引发的增量。
    let _snapshot = subscription.recv().await;

    assert_eq!(
        delete(&h.app, &format!("/api/v1/tasks/{id}")).await.status,
        StatusCode::NO_CONTENT
    );

    let event = tokio::time::timeout(Duration::from_secs(2), subscription.recv())
        .await
        .expect("应收到取消事件")
        .expect("总线未关闭");
    assert_eq!(event.status, guyu_core::RunStatus::Cancelled);
}

// ---------- 列表 ----------

#[tokio::test]
async fn list_paginates_with_cursor_echo() {
    let h = harness();
    for index in 0..5 {
        seed_task(&h, &format!("任务{index}"), ScheduleStatus::Queued);
    }

    let page1 = get(&h.app, "/api/v1/tasks?limit=2&sort=created_at")
        .await
        .json();
    assert_eq!(page1["limit"], 2);
    assert_eq!(page1["cursor"], Value::Null);
    let titles: Vec<_> = page1["items"]
        .as_array()
        .expect("items")
        .iter()
        .map(|t| t["title"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(titles, ["任务0", "任务1"]);
    let cursor1 = page1["next_cursor"]
        .as_str()
        .expect("还有下一页")
        .to_string();

    let page2 = get(
        &h.app,
        &format!("/api/v1/tasks?limit=2&sort=created_at&cursor={cursor1}"),
    )
    .await
    .json();
    assert_eq!(page2["cursor"], cursor1.as_str(), "cursor 原样回显");
    assert_eq!(page2["items"][0]["title"], "任务2");
    let cursor2 = page2["next_cursor"]
        .as_str()
        .expect("还有下一页")
        .to_string();

    let page3 = get(
        &h.app,
        &format!("/api/v1/tasks?limit=2&sort=created_at&cursor={cursor2}"),
    )
    .await
    .json();
    assert_eq!(page3["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(page3["next_cursor"], Value::Null);
}

#[tokio::test]
async fn list_defaults_sort_limit_and_filters() {
    let h = harness();
    seed_task(&h, "凡人修仙传", ScheduleStatus::Queued);
    seed_task(&h, "三体", ScheduleStatus::Done);
    seed_task(&h, "100% 纯_真", ScheduleStatus::Done);

    let all = get(&h.app, "/api/v1/tasks").await.json();
    assert_eq!(all["limit"], 20);
    assert_eq!(all["items"][0]["title"], "100% 纯_真", "默认 -created_at");

    let capped = get(&h.app, "/api/v1/tasks?limit=1000").await.json();
    assert_eq!(capped["limit"], 100, "超限压到上限并回显");

    let rejected = get(&h.app, "/api/v1/tasks?stage=done").await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(rejected.error_code(), "invalid_field");

    let by_status = get(&h.app, "/api/v1/tasks?status=done").await.json();
    assert_eq!(by_status["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(by_status["items"][0]["status"], "done");

    let empty_filter = get(&h.app, "/api/v1/tasks?status=&title=").await.json();
    assert_eq!(
        empty_filter["items"].as_array().map(Vec::len),
        Some(3),
        "空字符串等于不过滤"
    );

    let by_title = get(&h.app, "/api/v1/tasks?title=%E4%BD%93").await.json();
    assert_eq!(by_title["items"][0]["title"], "三体");

    let wildcard = get(&h.app, "/api/v1/tasks?title=%25").await.json();
    assert_eq!(
        wildcard["items"].as_array().map(Vec::len),
        Some(1),
        "% 按字面匹配而不是通配"
    );

    let ignored_sort = get(&h.app, "/api/v1/tasks?sort=bogus").await;
    assert_eq!(
        ignored_sort.status,
        StatusCode::OK,
        "未列出的排序字段忽略而不是报错"
    );
}

#[tokio::test]
async fn extension_settings_require_a_loaded_declaration() {
    let h = harness();

    for (path, value) in [
        ("config", json!({"host": "203.0.113.10"})),
        (
            "grants",
            json!({"http.fetch": {"granted": true, "hosts": ["example.test"]}}),
        ),
    ] {
        let uri = format!("/api/v1/extensions/publisher-sftp/{path}");
        let unauthenticated = send(&h.app, request(Method::PUT, &uri, None, Some(&value))).await;
        assert_eq!(unauthenticated.status, StatusCode::UNAUTHORIZED);

        let response = send(
            &h.app,
            request(Method::PUT, &uri, Some(TOKEN), Some(&value)),
        )
        .await;
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert_eq!(response.error_code(), "extension_not_found");
    }

    assert!(
        h.engine
            .state
            .extension_settings("publisher-sftp")
            .unwrap()
            .is_empty()
    );
    assert!(
        h.engine
            .state
            .grants_for("publisher-sftp")
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn saving_a_profile_requires_installed_compatible_extensions() {
    let h = harness();
    let unauth = send(&h.app, request(Method::GET, "/api/v1/profile", None, None)).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);

    let current = get(&h.app, "/api/v1/profile").await;
    assert_eq!(current.status, StatusCode::OK);
    assert_eq!(current.json()["name"], "默认");

    let replaced = send(
        &h.app,
        request(
            Method::PUT,
            "/api/v1/profile",
            Some(TOKEN),
            Some(&json!({
                "name": "同机",
                "steps": ["search-pansou", "downloader-openlist"]
            })),
        ),
    )
    .await;
    assert_eq!(replaced.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(replaced.error_code(), "invalid_profile");

    let again = get(&h.app, "/api/v1/profile").await.json();
    assert_eq!(again, current.json());

    let invalid = send(
        &h.app,
        request(
            Method::PUT,
            "/api/v1/profile",
            Some(TOKEN),
            Some(&json!({"name": "空", "steps": []})),
        ),
    )
    .await;
    assert_eq!(invalid.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(invalid.error_code(), "invalid_field");
}

#[tokio::test]
async fn list_rejects_bad_stage_limit_and_cursor() {
    let h = harness();

    let stage = get(&h.app, "/api/v1/tasks?stage=sleeping").await;
    assert_eq!(stage.status, StatusCode::BAD_REQUEST);
    assert_eq!(stage.error_code(), "invalid_field");

    let status = get(&h.app, "/api/v1/tasks?status=sleeping").await;
    assert_eq!(status.status, StatusCode::BAD_REQUEST);
    assert_eq!(status.error_code(), "invalid_field");

    assert_eq!(
        get(&h.app, "/api/v1/tasks?limit=abc").await.status,
        StatusCode::BAD_REQUEST
    );

    let cursor = get(&h.app, "/api/v1/tasks?cursor=not-a-cursor").await;
    assert_eq!(cursor.status, StatusCode::BAD_REQUEST);
    assert_eq!(cursor.error_code(), "invalid_cursor");
}

// ---------- 重试与取消 ----------

#[tokio::test]
async fn retry_only_allowed_for_failed() {
    let h = harness();
    let queued = seed_task(&h, "排队中", ScheduleStatus::Queued);
    let reply = post(&h.app, &format!("/api/v1/tasks/{queued}/retry"), None).await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(reply.error_code(), "task_not_failed");

    let failed = seed_task(&h, "失败了", ScheduleStatus::Queued);
    h.engine
        .state
        .mark_failed(&failed, "网络错误")
        .expect("标记失败");
    let retried = post(&h.app, &format!("/api/v1/tasks/{failed}/retry"), None).await;
    assert_eq!(retried.status, StatusCode::ACCEPTED);
    assert_eq!(
        retried.header("location"),
        format!("/api/v1/tasks/{failed}")
    );
    let body = retried.json();
    assert_eq!(body["status"], "queued");
    assert!(body.get("error").is_none());

    assert_eq!(
        post(&h.app, "/api/v1/tasks/9999/retry", None).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn retry_partial_requeues_only_failed_episodes() {
    let h = harness();
    let mut request = support::task_request("示例剧集");
    request.episodes = vec![1, 2];
    let state = &h.engine.state;
    let id = support::create_queued(state, &request);
    state
        .set_episode_result(&id, 2, true, Some("分享缺集"))
        .expect("记录失败集");
    state
        .update_task(&id, ScheduleStatus::Done, 100, None, None, None, None)
        .expect("结束任务");
    let uri = format!("/api/v1/tasks/{id}");
    let before = get(&h.app, &uri).await.json();
    assert_eq!(before["status"], "partial");
    assert_eq!(before["items"][1]["error"], "分享缺集");

    let reply = post(&h.app, &format!("{uri}/retry"), None).await;
    assert_eq!(reply.status, StatusCode::ACCEPTED);
    assert_eq!(
        reply.json()["items"],
        json!([
            {"episode": 1, "status": "done"},
            {"episode": 2, "status": "pending"}
        ])
    );
    assert_eq!(reply.json()["episodes"], json!([1, 2]));
}

#[tokio::test]
async fn cancel_is_idempotent_and_rejects_finished() {
    let h = harness();
    let id = seed_task(&h, "取消我", ScheduleStatus::Running);
    let uri = format!("/api/v1/tasks/{id}/cancel");

    let first = post(&h.app, &uri, None).await;
    assert_eq!(first.status, StatusCode::OK);
    assert_eq!(first.json()["status"], "cancelled");

    let again = post(&h.app, &uri, None).await;
    assert_eq!(again.status, StatusCode::OK, "重复取消不报错");

    let done = seed_task(&h, "已完成", ScheduleStatus::Done);
    let reply = post(&h.app, &format!("/api/v1/tasks/{done}/cancel"), None).await;
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(reply.error_code(), "task_finished");

    assert_eq!(
        post(&h.app, "/api/v1/tasks/9999/cancel", None).await.status,
        StatusCode::NOT_FOUND
    );
}

// ---------- 候选 ----------

#[tokio::test]
async fn candidates_listing_is_paginated() {
    let h = harness();
    let id = seed_deciding(&h, "选一个", &["a", "b", "c"]);

    let page = get(&h.app, &format!("/api/v1/tasks/{id}/candidates?limit=2"))
        .await
        .json();
    assert_eq!(page["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(page["limit"], 2);
    let next = page["next_cursor"].as_str().expect("还有一页");

    let rest = get(
        &h.app,
        &format!("/api/v1/tasks/{id}/candidates?limit=2&cursor={next}"),
    )
    .await
    .json();
    assert_eq!(rest["items"][0]["id"], "c");
    assert_eq!(rest["next_cursor"], Value::Null);

    assert_eq!(
        get(&h.app, "/api/v1/tasks/9999/candidates").await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn confirm_candidate_follows_state_rules() {
    let h = harness();
    let id = seed_deciding(&h, "选一个", &["a", "b"]);
    let confirm = |candidate: &str| format!("/api/v1/tasks/{id}/candidates/{candidate}/confirm");

    let unknown = post(&h.app, &confirm("zzz"), None).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.error_code(), "candidate_not_found");

    let ok = post(&h.app, &confirm("a"), None).await;
    assert_eq!(ok.status, StatusCode::ACCEPTED);
    assert_eq!(ok.header("location"), format!("/api/v1/tasks/{id}"));
    assert_eq!(ok.json()["chosen"], "a");

    let late = post(&h.app, &confirm("b"), None).await;
    assert_eq!(late.status, StatusCode::CONFLICT);
    assert_eq!(late.error_code(), "candidate_already_chosen");

    let missing = post(&h.app, "/api/v1/tasks/9999/candidates/a/confirm", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.error_code(), "task_not_found");
}

#[tokio::test]
async fn confirm_outside_deciding_is_conflict() {
    let h = harness();
    let id = seed_task(&h, "还没到决策", ScheduleStatus::Running);
    let reply = post(
        &h.app,
        &format!("/api/v1/tasks/{id}/candidates/a/confirm"),
        None,
    )
    .await;

    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(reply.error_code(), "task_not_deciding");
}

#[tokio::test]
async fn concurrent_confirms_have_exactly_one_winner() {
    let h = harness();
    let id = seed_deciding(&h, "抢确认", &["a", "b", "c", "d"]);

    let mut handles = Vec::new();
    for candidate in ["a", "b", "c", "d"] {
        let app = h.app.clone();
        let uri = format!("/api/v1/tasks/{id}/candidates/{candidate}/confirm");
        handles.push(tokio::spawn(async move { post(&app, &uri, None).await }));
    }

    let mut winners = 0;
    let mut losers = 0;
    for handle in handles {
        let reply = handle.await.expect("请求任务不应 panic");
        match reply.status {
            StatusCode::ACCEPTED => winners += 1,
            StatusCode::CONFLICT => {
                assert_eq!(reply.error_code(), "candidate_already_chosen");
                losers += 1;
            }
            other => panic!("意外的状态码 {other}"),
        }
    }
    assert_eq!((winners, losers), (1, 3));
}

// ---------- 批量 ----------

#[tokio::test]
async fn batch_create_reports_each_item() {
    let h = harness();
    let reply = post(
        &h.app,
        "/api/v1/tasks/batch-create",
        Some(&json!({"items": [
            {"title": "凡人修仙传", "kind": "anime", "episodes": [1]},
            {"title": "", "kind": "tv"},
            {"title": "三体", "kind": "tv", "episodes": [3]},
        ]})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK, "部分失败仍是 200");
    let body = reply.json();
    let results = body["results"].as_array().expect("results");
    assert_eq!(results.len(), 3);
    assert_eq!(results[0]["status"], 201);
    assert!(results[0]["id"].is_string());
    assert_eq!(results[1]["status"], 422);
    assert_eq!(results[1]["index"], 1);
    assert_eq!(results[1]["error"]["code"], "invalid_field");
    assert_eq!(
        body["summary"],
        json!({"succeeded": 2, "failed": 1, "skipped": 0})
    );

    let created = get(
        &h.app,
        &format!(
            "/api/v1/tasks/{}",
            results[0]["id"].as_str().unwrap_or_default()
        ),
    )
    .await
    .json();
    assert_eq!(created["episodes"], json!([1]));
    assert!(created.get("episode").is_none());
}

#[tokio::test]
async fn batch_rejects_whole_request_when_unprocessable() {
    let h = harness();
    let url = "/api/v1/tasks/batch-create";

    let empty = post(&h.app, url, Some(&json!({"items": []}))).await;
    assert_eq!(empty.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(
        empty.json().get("results").is_none(),
        "整体失败时不返回 results"
    );

    let too_many: Vec<Value> = (0..101).map(|i| new_task(&format!("t{i}"))).collect();
    let big = post(&h.app, url, Some(&json!({"items": too_many}))).await;
    assert_eq!(big.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(big.error_code(), "batch_too_large");

    let with_id = post(
        &h.app,
        url,
        Some(&json!({"items": [{"id": "1", "title": "x", "kind": "tv"}]})),
    )
    .await;
    assert_eq!(with_id.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(with_id.error_code(), "id_not_allowed");

    let list = get(&h.app, "/api/v1/tasks").await.json();
    assert_eq!(
        list["items"].as_array().map(Vec::len),
        Some(0),
        "被拒绝的批量不应创建任何任务"
    );
}

#[tokio::test]
async fn batch_update_edits_only_drafts() {
    let h = harness();
    let draft = seed_task(&h, "旧名", ScheduleStatus::Draft);
    let queued = seed_task(&h, "排队", ScheduleStatus::Queued);
    let running = seed_task(&h, "跑着", ScheduleStatus::Running);
    let done = seed_task(&h, "完事", ScheduleStatus::Done);

    let reply = post(
        &h.app,
        "/api/v1/tasks/batch-update",
        Some(&json!({"items": [
            {"id": draft, "fields": {"title": "新名", "episodes": [5]}},
            {"id": queued, "fields": {"title": "改不了"}},
            {"id": running, "fields": {"title": "改不了"}},
            {"id": done, "fields": {"episodes": [1]}},
            {"id": "9999", "fields": {"title": "不存在"}},
        ]})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    let statuses: Vec<_> = body["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|r| r["status"].as_u64().unwrap_or(0))
        .collect();
    assert_eq!(statuses, [200, 409, 409, 409, 404]);
    assert_eq!(body["results"][1]["error"]["code"], "task_not_draft");
    assert_eq!(body["results"][3]["error"]["code"], "task_not_draft");
    assert_eq!(
        body["summary"],
        json!({"succeeded": 1, "failed": 3, "skipped": 1})
    );

    let edited = get(&h.app, &format!("/api/v1/tasks/{draft}")).await.json();
    assert_eq!(edited["title"], "新名");
    assert_eq!(edited["episodes"], json!([5]));
}

#[tokio::test]
async fn batch_update_validates_request_shape() {
    let h = harness();
    let id = seed_task(&h, "x", ScheduleStatus::Queued);
    let url = "/api/v1/tasks/batch-update";

    let stage = post(
        &h.app,
        url,
        Some(&json!({"items": [{"id": id, "fields": {"stage": "done"}}]})),
    )
    .await;
    assert_eq!(stage.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(stage.error_code(), "field_not_batchable");

    let duplicate = post(
        &h.app,
        url,
        Some(&json!({"items": [
            {"id": id, "fields": {"title": "a"}},
            {"id": id, "fields": {"title": "b"}},
        ]})),
    )
    .await;
    assert_eq!(duplicate.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(duplicate.error_code(), "duplicate_id");

    let no_id = post(
        &h.app,
        url,
        Some(&json!({"items": [{"fields": {"title": "a"}}]})),
    )
    .await;
    assert_eq!(no_id.status, StatusCode::BAD_REQUEST);
    assert_eq!(no_id.error_code(), "missing_field");
}

#[tokio::test]
async fn batch_delete_skips_missing_ids() {
    let h = harness();
    let a = seed_task(&h, "a", ScheduleStatus::Queued);

    let reply = post(
        &h.app,
        "/api/v1/tasks/batch-delete",
        Some(&json!({"items": [{"id": a}, {"id": "9999"}]})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["results"][0]["status"], 204);
    assert_eq!(body["results"][1]["status"], 404);
    assert_eq!(
        body["summary"],
        json!({"succeeded": 1, "failed": 0, "skipped": 1})
    );
    assert_eq!(
        get(&h.app, &format!("/api/v1/tasks/{a}")).await.status,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn batch_items_are_charged_individually_against_rate_limit() {
    let h = harness_with(Default::default(), Some((3, Duration::from_secs(60))));
    // 请求本身占 1 次，剩下 2 次只够前两个元素。
    let reply = post(
        &h.app,
        "/api/v1/tasks/batch-create",
        Some(&json!({"items": [new_task("a"), new_task("b"), new_task("c")]})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["results"][2]["status"], 429);
    assert!(body["results"][2]["error"]["details"]["retry_after"].is_u64());
    assert_eq!(body["summary"]["succeeded"], 2);
}

// ---------- 限流 ----------

#[tokio::test]
async fn rate_limit_returns_429_with_retry_after() {
    let h = harness_with(Default::default(), Some((2, Duration::from_secs(60))));
    assert_eq!(get(&h.app, "/api/v1/tasks").await.status, StatusCode::OK);
    assert_eq!(get(&h.app, "/api/v1/tasks").await.status, StatusCode::OK);

    let limited = get(&h.app, "/api/v1/tasks").await;
    assert_eq!(limited.status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(limited.error_code(), "too_many_requests");
    assert!(limited.header("retry-after").parse::<u64>().is_ok());

    let health = send(&h.app, request(Method::GET, "/healthz", None, None)).await;
    assert_eq!(health.status, StatusCode::OK, "探针不受限流影响");
}

// ---------- 路由兜底 ----------

#[tokio::test]
async fn unknown_paths_return_json_404() {
    let h = harness();
    for uri in ["/nope", "/api/v1/nope", "/api/v2/tasks", "/healthz/extra"] {
        let reply = get(&h.app, uri).await;
        assert_eq!(reply.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(reply.error_code(), "route_not_found");
        let message = reply.json()["error"]["message"]
            .as_str()
            .expect("message 是字符串")
            .to_string();
        assert_eq!(message, format!("资源不存在：GET {uri}"));
    }
}

#[tokio::test]
async fn route_not_found_uses_conventional_wording() {
    let h = harness();

    for uri in ["/", "/api/tasks"] {
        let reply = get(&h.app, uri).await;
        let message = reply.json()["error"]["message"]
            .as_str()
            .expect("message 是字符串")
            .to_string();
        assert_eq!(message, format!("资源不存在：GET {uri}"));
        assert!(
            !message.contains("网页"),
            "不要在错误里解释产品形态：{message}"
        );
    }
}

#[tokio::test]
async fn unsupported_methods_return_405_with_allow() {
    let h = harness();

    let reply = delete(&h.app, "/api/v1/tasks").await;
    assert_eq!(reply.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(reply.error_code(), "method_not_allowed");
    let message = reply.json()["error"]["message"]
        .as_str()
        .expect("message 是字符串")
        .to_string();
    assert_eq!(message, "方法不允许：DELETE /api/v1/tasks");
    let allow = reply.header("allow");
    assert!(
        allow.contains("GET") && allow.contains("POST"),
        "Allow={allow}"
    );

    let health = send(&h.app, request(Method::POST, "/healthz", None, None)).await;
    assert_eq!(health.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(health.header("allow").contains("GET"));

    let put = send(
        &h.app,
        request(
            Method::PUT,
            "/api/v1/tasks/1",
            Some(TOKEN),
            Some(&json!({})),
        ),
    )
    .await;
    assert_eq!(put.status, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(put.error_code(), "method_not_allowed");
}

// ---------- webhook 注册 ----------

#[tokio::test]
async fn webhook_registration_never_echoes_secret() {
    let h = harness();
    let created = post(
        &h.app,
        "/api/v1/webhooks",
        Some(&json!({"url": "https://hooks.example/guyu", "secret": "a-very-long-secret-1234"})),
    )
    .await;

    assert_eq!(created.status, StatusCode::CREATED);
    let body = created.json();
    let id = body["id"].as_str().expect("id");
    assert_eq!(created.header("location"), format!("/api/v1/webhooks/{id}"));
    assert!(body.get("secret").is_none());

    let fetched = get(&h.app, created.header("location")).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert!(fetched.json().get("secret").is_none());

    assert_eq!(
        delete(&h.app, created.header("location")).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        delete(&h.app, created.header("location")).await.status,
        StatusCode::NO_CONTENT
    );
    let gone = get(&h.app, created.header("location")).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(gone.error_code(), "webhook_not_found");
}

#[tokio::test]
async fn webhook_registration_validates_input() {
    let h = harness();
    let url = "/api/v1/webhooks";

    let scheme = post(
        &h.app,
        url,
        Some(&json!({"url": "ftp://x", "secret": "a-very-long-secret-1234"})),
    )
    .await;
    assert_eq!(scheme.status, StatusCode::UNPROCESSABLE_ENTITY);

    let short = post(
        &h.app,
        url,
        Some(&json!({"url": "https://x.example", "secret": "short"})),
    )
    .await;
    assert_eq!(short.status, StatusCode::UNPROCESSABLE_ENTITY);

    let creds = post(
        &h.app,
        url,
        Some(&json!({"url": "https://u:p@x.example", "secret": "a-very-long-secret-1234"})),
    )
    .await;
    assert_eq!(creds.status, StatusCode::UNPROCESSABLE_ENTITY);

    let missing = post(&h.app, url, Some(&json!({"url": "https://x.example"}))).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
}

// ---------- 事件接口的握手 ----------

#[tokio::test]
async fn events_endpoint_rejects_plain_http_with_json_error() {
    let h = harness();
    let reply = get(&h.app, "/api/v1/events").await;

    assert!(
        reply.status == StatusCode::BAD_REQUEST || reply.status == StatusCode::UPGRADE_REQUIRED,
        "非升级请求应是 400 或 426，实际 {}",
        reply.status
    );
    assert_eq!(reply.error_code(), "invalid_websocket_handshake");

    let unauth = send(&h.app, request(Method::GET, "/api/v1/events", None, None)).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn events_endpoints_validate_stage_filter() {
    let h = harness();
    for uri in [
        "/api/v1/events?stage=nope",
        "/api/v1/events/stream?stage=nope",
        "/api/v1/events?status=nope",
        "/api/v1/events/stream?status=nope",
    ] {
        let reply = get(&h.app, uri).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{uri}");
        assert_eq!(reply.error_code(), "invalid_field");
    }
}

#[tokio::test]
async fn series_task_without_episodes_is_rejected_at_start_when_no_metadata_plugin() {
    let h = harness();

    // 保存草稿不校验执行环境：草稿先落库，用户还能补集号。
    let created = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "kind": "anime"})),
    )
    .await;
    assert_eq!(created.status, StatusCode::CREATED);
    let id = created.json()["id"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let started = send(
        &h.app,
        request(
            Method::POST,
            &format!("/api/v1/tasks/{id}/start"),
            Some(TOKEN),
            None,
        ),
    )
    .await;
    assert_eq!(started.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(started.json()["error"]["code"], "episode_required");

    let draft = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(draft["status"], "draft");
}

#[tokio::test]
async fn movie_task_without_episodes_is_accepted() {
    let h = harness();

    let response = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "三体", "kind": "movie"})),
    )
    .await;

    assert_eq!(response.status, StatusCode::CREATED);
}

#[tokio::test]
async fn create_task_skips_existing_episode_unless_force() {
    let tree = tempfile::tempdir().expect("临时目录");
    let root = tree.path();
    let season = root.join("tv").join("凡人修仙传").join("Season 01");
    std::fs::create_dir_all(&season).expect("建媒体目录");
    std::fs::write(season.join("凡人修仙传 S01E203.mkv"), b"placeholder").expect("写入已有集");

    let mut envs = std::collections::HashMap::new();
    envs.insert(
        "MEDIA_ROOT".to_string(),
        root.to_string_lossy().into_owned(),
    );
    let config = Config::from_envs(envs).expect("配置应有效");
    let h = harness_from_config(config, BusOptions::default(), None);

    // 已有第 203 集 → 开始任务时返回 409 episode_exists，草稿保留
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "episodes": [203]})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let id = reply.json()["id"].as_str().unwrap_or_default().to_string();
    let started = start(&h.app, &id).await;
    assert_eq!(started.status, StatusCode::CONFLICT);
    assert_eq!(started.error_code(), "episode_exists");
    let draft = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(draft["status"], "draft");

    // 没有的集照常开始
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "episodes": [204]})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let id = reply.json()["id"].as_str().unwrap_or_default().to_string();
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);

    // force 跳过检查
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "凡人修仙传", "episodes": [203], "force": true})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
    let id = reply.json()["id"].as_str().unwrap_or_default().to_string();
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);

    // 电影不受已有集检查影响
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "1917", "kind": "movie"})),
    )
    .await;
    assert_eq!(reply.status, StatusCode::CREATED);
}

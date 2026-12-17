//! 草稿生命周期：保存不入队、编辑锁定、显式开始、取消排队后转回草稿、复制与领取事实。

mod support;

use axum::http::{Method, StatusCode};
use guyu_api::{MetadataStatus, Profile, ProfileStep};
use guyu_host::{Config, State, state::CancelSource, state::TaskError};
use serde_json::json;
use support::{TOKEN, get, harness, post, request, send};

fn draft_body(title: &str) -> serde_json::Value {
    json!({"title": title, "kind": "series", "episodes": [1]})
}

async fn create(app: &axum::Router, title: &str) -> String {
    let reply = post(app, "/api/v1/tasks", Some(&draft_body(title))).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{:?}", reply.body);
    reply.json()["id"].as_str().unwrap_or_default().to_string()
}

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

async fn action(app: &axum::Router, id: &str, action: &str) -> support::Reply {
    send(
        app,
        request(
            Method::POST,
            &format!("/api/v1/tasks/{id}/{action}"),
            Some(TOKEN),
            None,
        ),
    )
    .await
}

#[tokio::test]
async fn creating_single_and_batch_save_drafts_without_starting_them() {
    let h = harness();
    let single = create(&h.app, "单条草稿").await;
    let batch = post(
        &h.app,
        "/api/v1/tasks/batch-create",
        Some(&json!({"items": [draft_body("批量一"), draft_body("批量二")]})),
    )
    .await;
    assert_eq!(batch.status, StatusCode::OK);
    let results = batch.json();
    let ids: Vec<String> = results["results"]
        .as_array()
        .expect("results")
        .iter()
        .map(|result| result["id"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(ids.len(), 2);

    for id in std::iter::once(single).chain(ids) {
        let task = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
        assert_eq!(task["status"], "draft");
        assert_eq!(task["actions"]["edit"], true);
        assert_eq!(task["actions"]["start"], true);
        assert_eq!(task["actions"]["unqueue"], false);
    }

    let listed = get(&h.app, "/api/v1/tasks?status=draft").await.json();
    assert_eq!(listed["items"].as_array().map(Vec::len), Some(3));
}

#[tokio::test]
async fn drafts_survive_restart_and_stay_unexecuted() {
    let directory = tempfile::tempdir().expect("临时目录");
    let id = {
        let state = State::open(directory.path()).expect("打开状态库");
        let config = Config::from_envs(Default::default()).expect("配置有效");
        let id = state
            .create_task(
                &guyu_core::TaskRequest {
                    title: "重启草稿".into(),
                    episodes: vec![3],
                    kind: guyu_core::MediaKind::Series,
                    categories: Vec::new(),
                    media_id: None,
                    decision_strategy: None,
                    share_url: None,
                    decision_params: None,
                    force: false,
                    season: None,
                },
                None,
            )
            .expect("创建草稿");
        drop(config);
        id
    };

    let state = State::open(directory.path()).expect("重新打开状态库");
    let record = state.get_task(&id).expect("读任务").expect("草稿仍在");
    assert_eq!(record.schedule, guyu_core::ScheduleStatus::Draft);
    assert_eq!(record.req.episodes, vec![3], "重启后仍保留目标集号");
    assert!(!record.claimed(), "草稿没有被 worker 领取过");
    // 重启恢复列表只含有排队/运行/等待选择，草稿不会被执行。
    assert!(
        state
            .list_tasks(&guyu_host::state::TaskListQuery {
                status: None,
                title_contains: None,
                sort: guyu_host::state::SortField::CreatedAt,
                descending: true,
                after: None,
                limit: 10,
            })
            .expect("列表")
            .iter()
            .all(|task| task.schedule == guyu_core::ScheduleStatus::Draft)
    );
}

#[test]
fn legacy_episode_only_records_fail_loudly_instead_of_becoming_completion_tasks() {
    let directory = tempfile::tempdir().expect("临时目录");
    let state = State::open(directory.path()).expect("打开状态库");
    let id = state
        .create_task(
            &guyu_core::TaskRequest {
                title: "旧记录".into(),
                episodes: vec![3],
                kind: guyu_core::MediaKind::Series,
                categories: Vec::new(),
                media_id: None,
                decision_strategy: None,
                share_url: None,
                decision_params: None,
                force: false,
                season: None,
            },
            None,
        )
        .expect("创建任务");
    drop(state);

    // 模拟旧版本只把集号写在 episode 字段的 req_json。
    let connection =
        rusqlite::Connection::open(directory.path().join("guyu.db")).expect("打开状态库");
    connection
        .execute(
            "UPDATE tasks SET req_json = ?2 WHERE id = ?1",
            rusqlite::params![
                id.parse::<i64>().expect("任务 ID 是整数"),
                r#"{"title":"旧记录","episode":3,"kind":"tv","decision_strategy":null,"share_url":null,"decision_params":null,"force":false}"#,
            ],
        )
        .expect("写入旧格式");
    drop(connection);

    let state = State::open(directory.path()).expect("重新打开状态库");
    let error = state.get_task(&id).expect_err("旧格式不能静默当成补全任务");
    let message = format!("{error:#}");
    assert!(message.contains("episode"), "{message}");
    assert!(message.contains("迁移"), "{message}");

    // 获得授权并按新格式迁移后，原有单集集号必须保留，不能被当成补全任务。
    let connection =
        rusqlite::Connection::open(directory.path().join("guyu.db")).expect("打开状态库");
    connection
        .execute(
            "UPDATE tasks SET req_json = ?2 WHERE id = ?1",
            rusqlite::params![
                id.parse::<i64>().expect("任务 ID 是整数"),
                r#"{"title":"旧记录","episodes":[3],"kind":"series","decision_strategy":null,"share_url":null,"decision_params":null,"force":false}"#,
            ],
        )
        .expect("写入迁移后的格式");
    drop(connection);

    let state = State::open(directory.path()).expect("重新打开状态库");
    let record = state.get_task(&id).expect("读任务").expect("任务仍在");
    assert_eq!(record.req.episodes, vec![3]);
    assert_eq!(record.items.len(), 1);
    assert_eq!(record.items[0].episode, 3);
}

#[tokio::test]
async fn draft_can_be_edited_then_started_once() {
    let h = harness();
    let id = create(&h.app, "可编辑").await;

    let updated = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"title": "改过的片名", "episodes": [5, 6], "kind": "series"})),
        ),
    )
    .await;
    assert_eq!(updated.status, StatusCode::OK, "{:?}", updated.body);
    let updated = updated.json();
    assert_eq!(updated["title"], "改过的片名");
    assert_eq!(updated["episodes"], json!([5, 6]));
    assert_eq!(updated["kind"], "series");

    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);
    let queued = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(queued["status"], "queued");
    assert_eq!(queued["actions"]["edit"], false);
    assert_eq!(queued["actions"]["start"], false);

    // 已经入队：重复开始保持排队，不会入队两次；编辑被拒绝。
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);
    let again = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"title": "又改"})),
        ),
    )
    .await;
    assert_eq!(again.status, StatusCode::CONFLICT);
    assert_eq!(again.error_code(), "task_not_draft");
}

#[tokio::test]
async fn start_validation_failure_keeps_the_draft() {
    let h = harness();
    // 没有 metadata 扩展时，不指定集号的剧集任务不能开始。
    let reply = post(
        &h.app,
        "/api/v1/tasks",
        Some(&json!({"title": "补全任务", "kind": "series"})),
    )
    .await;
    let id = reply.json()["id"].as_str().unwrap_or_default().to_string();
    let started = start(&h.app, &id).await;
    assert_eq!(started.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(started.error_code(), "episode_required");
    let task = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(task["status"], "draft");
}

#[tokio::test]
async fn unqueue_then_revert_then_edit_then_start_again() {
    let h = harness();
    let id = create(&h.app, "来回改").await;
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);

    let unqueued = action(&h.app, &id, "unqueue").await;
    assert_eq!(unqueued.status, StatusCode::OK, "{:?}", unqueued.body);
    let unqueued = unqueued.json();
    assert_eq!(unqueued["status"], "cancelled");
    assert_eq!(unqueued["actions"]["revert_to_draft"], true);
    assert_eq!(unqueued["actions"]["edit"], false);

    let reverted = action(&h.app, &id, "revert-to-draft").await;
    assert_eq!(reverted.status, StatusCode::OK, "{:?}", reverted.body);
    assert_eq!(reverted.json()["status"], "draft");

    let edited = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"episodes": [9]})),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK);
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);
    let task = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(task["status"], "queued");
}

#[tokio::test]
async fn claimed_task_cannot_be_unqueued_or_reverted() {
    let h = harness();
    let id = create(&h.app, "被领取").await;
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);

    // worker 抢先领取：写入首次领取事实并把调度状态推到运行中。
    assert!(h.engine.state.claim_task(&id).expect("领取任务"));
    let record = h.engine.state.get_task(&id).expect("读").expect("存在");
    assert!(record.claimed());

    let refused = action(&h.app, &id, "unqueue").await;
    assert_eq!(refused.status, StatusCode::CONFLICT);
    assert_eq!(refused.error_code(), "task_claimed");

    let reverted = action(&h.app, &id, "revert-to-draft").await;
    assert_eq!(reverted.status, StatusCode::CONFLICT);
    assert_eq!(reverted.error_code(), "task_not_revertible");
}

#[tokio::test]
async fn executed_task_stays_locked_and_can_be_copied() {
    let h = harness();
    let id = create(&h.app, "执行过").await;
    assert_eq!(start(&h.app, &id).await.status, StatusCode::ACCEPTED);
    h.engine.state.claim_task(&id).expect("领取");
    h.engine
        .state
        .update_task(
            &id,
            guyu_core::ScheduleStatus::Failed,
            100,
            None,
            None,
            None,
            Some("扩展失败"),
        )
        .expect("结束任务");

    let edited = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"title": "改不了"})),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::CONFLICT);
    assert_eq!(edited.error_code(), "task_not_draft");

    // 失败后重试进入队列：仍然不能转回草稿。
    assert_eq!(
        h.engine.retry_task(&id).expect("重试").schedule,
        guyu_core::ScheduleStatus::Queued
    );
    let reverted = action(&h.app, &id, "revert-to-draft").await;
    assert_eq!(reverted.status, StatusCode::CONFLICT);

    let copied = action(&h.app, &id, "copy").await;
    assert_eq!(copied.status, StatusCode::CREATED, "{:?}", copied.body);
    let copied = copied.json();
    assert_ne!(copied["id"], json!(id));
    assert_eq!(copied["status"], "draft");
    assert_eq!(copied["title"], "执行过");
    let original = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(original["status"], "queued");
}

#[tokio::test]
async fn metadata_results_are_versioned_and_late_results_are_dropped() {
    let h = harness();
    let id = create(&h.app, "元数据").await;
    let state = &h.engine.state;

    assert!(state.begin_metadata(&id, "v1").expect("开始查询"));
    let mut metadata = guyu_api::TaskMetadata {
        status: MetadataStatus::Matched,
        source: "tmdb".into(),
        external_id: "42".into(),
        kind: Some(guyu_core::MediaKind::Series),
        matched_title: "元数据".into(),
        ..guyu_api::TaskMetadata::default()
    };
    assert!(
        state
            .finish_metadata(&id, "v1", &metadata)
            .expect("写入结果")
    );

    // 输入版本变了之后，旧请求晚到的结果不能覆盖。
    assert!(state.begin_metadata(&id, "v2").expect("重新查询"));
    assert!(
        !state
            .finish_metadata(&id, "v1", &metadata)
            .expect("旧结果被丢弃")
    );
    metadata.matched_title = "新结果".into();
    assert!(
        state
            .finish_metadata(&id, "v2", &metadata)
            .expect("新结果写入")
    );

    let row = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
    assert_eq!(row["metadata"]["status"], "matched");
    assert_eq!(row["metadata"]["matched_title"], "新结果");
}

#[tokio::test]
async fn no_metadata_extension_is_reported_as_a_distinct_status() {
    let h = harness();
    let id = create(&h.app, "没有扩展").await;
    // 创建草稿会触发一次异步查询；没有 metadata 扩展时应落到 no_extension。
    let mut status = String::new();
    for _ in 0..50 {
        let row = get(&h.app, &format!("/api/v1/tasks/{id}")).await.json();
        status = row["metadata"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if status != "loading" {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(status, "no_extension");
}

#[test]
fn cancel_source_round_trips_through_state() {
    let state = State::open_in_memory().expect("状态库");
    let request = guyu_core::TaskRequest {
        title: "来源".into(),
        episodes: vec![1],
        kind: guyu_core::MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    };
    let id = state.create_task(&request, None).expect("草稿");
    state.start_task(&id).expect("排队");
    state.unqueue_task(&id).expect("取消排队");
    let record = state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.cancel_source, Some(CancelSource::Unqueued));
    assert_eq!(
        state.revert_to_draft(&id).expect("转回草稿").schedule,
        guyu_core::ScheduleStatus::Draft
    );
    // 二次转回是幂等的。
    assert_eq!(
        state.revert_to_draft(&id).expect("幂等").schedule,
        guyu_core::ScheduleStatus::Draft
    );
    assert!(matches!(
        state.unqueue_task("999999").expect_err("不存在"),
        TaskError::NotFound
    ));
}

#[tokio::test]
async fn concurrent_start_requests_queue_only_once() {
    let h = harness();
    let id = create(&h.app, "并发开始").await;
    let (first, second) = tokio::join!(start(&h.app, &id), start(&h.app, &id));
    assert_eq!(first.status, StatusCode::ACCEPTED);
    assert_eq!(second.status, StatusCode::ACCEPTED);
    let first = first.json();
    let second = second.json();
    assert_eq!(first["status"], "queued");
    assert_eq!(second["status"], "queued");
    let record = h.engine.state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.schedule, guyu_core::ScheduleStatus::Queued);
    assert!(!record.claimed(), "还没有 worker 领取");
}

#[tokio::test]
async fn deleting_a_draft_removes_it_from_lists() {
    let h = harness();
    let id = create(&h.app, "待删除").await;
    let deleted = support::delete(&h.app, &format!("/api/v1/tasks/{id}")).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let missing = get(&h.app, &format!("/api/v1/tasks/{id}")).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    let listed = get(&h.app, "/api/v1/tasks?status=draft").await.json();
    assert!(listed["items"].as_array().is_some_and(Vec::is_empty));
}

#[tokio::test]
async fn worker_never_executes_a_draft() {
    let h = harness();
    let id = create(&h.app, "别执行").await;
    h.engine.run_task(&id).expect("草稿不应被执行");
    let record = h.engine.state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.schedule, guyu_core::ScheduleStatus::Draft);
    assert!(!record.claimed());
}

#[tokio::test]
async fn editing_unrelated_fields_reuses_metadata_and_title_change_requeries() {
    let h = harness();
    let id = create(&h.app, "元数据复用").await;
    // 没有 metadata 扩展：第一次查询落到 no_extension。
    for _ in 0..50 {
        let record = h.engine.state.get_task(&id).expect("读").expect("存在");
        if record.metadata.status != MetadataStatus::Loading
            && record.metadata.status != MetadataStatus::Idle
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let before = h.engine.state.get_task(&id).expect("读").expect("存在");
    assert_eq!(before.metadata.status, MetadataStatus::NoExtension);

    // 只改集号：输入版本不变，复用当前展示结果。
    let edited = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"episodes": [2, 3]})),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK);
    let after = h.engine.state.get_task(&id).expect("读").expect("存在");
    assert_eq!(after.metadata_version, before.metadata_version);
    assert_eq!(after.metadata.status, MetadataStatus::NoExtension);

    // 改标题：输入版本变化，触发新查询。
    let edited = send(
        &h.app,
        request(
            Method::PATCH,
            &format!("/api/v1/tasks/{id}"),
            Some(TOKEN),
            Some(&json!({"title": "换了个片名"})),
        ),
    )
    .await;
    assert_eq!(edited.status, StatusCode::OK);
    let after_title = h.engine.state.get_task(&id).expect("读").expect("存在");
    assert_ne!(after_title.metadata_version, before.metadata_version);
}

#[test]
fn metadata_input_version_depends_on_title_kind_and_explicit_id() {
    use guyu_host::metadata::input_version;

    let base = guyu_core::TaskRequest {
        title: "示例".into(),
        episodes: vec![1],
        kind: guyu_core::MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    };
    let version = input_version(&base);

    let mut same_input = base.clone();
    same_input.episodes = vec![9, 10];
    same_input.force = true;
    same_input.share_url = Some("https://pan.quark.cn/s/x".into());
    assert_eq!(input_version(&same_input), version);

    let mut other_title = base.clone();
    other_title.title = "另一个".into();
    assert_ne!(input_version(&other_title), version);

    let mut other_kind = base.clone();
    other_kind.kind = guyu_core::MediaKind::Movie;
    assert_ne!(input_version(&other_kind), version);

    let mut explicit = base.clone();
    explicit.decision_params = Some(r#"{"tmdb_id":42}"#.into());
    assert_ne!(input_version(&explicit), version);
}

#[test]
fn first_claim_fact_survives_a_restart() {
    let directory = tempfile::tempdir().expect("临时目录");
    let id = {
        let state = State::open(directory.path()).expect("打开状态库");
        let request = guyu_core::TaskRequest {
            title: "跨重启领取".into(),
            episodes: vec![1],
            kind: guyu_core::MediaKind::Series,
            categories: Vec::new(),
            media_id: None,
            decision_strategy: None,
            share_url: None,
            decision_params: None,
            force: false,
            season: None,
        };
        let id = state.create_task(&request, None).expect("草稿");
        state.start_task(&id).expect("排队");
        assert!(state.claim_task(&id).expect("领取"));
        id
    };

    let state = State::open(directory.path()).expect("重新打开状态库");
    let record = state.get_task(&id).expect("读").expect("存在");
    assert!(record.claimed(), "首次领取事实必须跨重启保留");
    assert!(matches!(
        state.unqueue_task(&id).expect_err("已领取不能取消排队"),
        TaskError::Claimed
    ));
    assert!(matches!(
        state.revert_to_draft(&id).expect_err("已领取不能转回草稿"),
        TaskError::NotRevertible
    ));
}

#[test]
fn interrupted_metadata_queries_are_recovered_on_restart() {
    let directory = tempfile::tempdir().expect("临时目录");
    let id = {
        let state = State::open(directory.path()).expect("打开状态库");
        let request = guyu_core::TaskRequest {
            title: "查询中断".into(),
            episodes: vec![1],
            kind: guyu_core::MediaKind::Series,
            categories: Vec::new(),
            media_id: None,
            decision_strategy: None,
            share_url: None,
            decision_params: None,
            force: false,
            season: None,
        };
        let id = state.create_task(&request, None).expect("草稿");
        assert!(state.begin_metadata(&id, "v1").expect("开始查询"));
        id
    };

    let state = State::open(directory.path()).expect("重新打开状态库");
    let recovered = guyu_host::metadata::recover(&state).expect("恢复中断查询");
    assert_eq!(recovered, vec![id.clone()]);
    let record = state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.metadata.status, MetadataStatus::Idle);
    // 恢复后的查询可以重新写入结果。
    assert!(state.begin_metadata(&id, "v2").expect("重新查询"));
    let metadata = guyu_api::TaskMetadata {
        status: MetadataStatus::Matched,
        matched_title: "查询中断".into(),
        ..guyu_api::TaskMetadata::default()
    };
    assert!(state.finish_metadata(&id, "v2", &metadata).expect("写入"));
}

#[test]
fn retry_splits_season_suffix_from_legacy_titles() {
    let state = State::open_in_memory().expect("状态库");
    let request = guyu_core::TaskRequest {
        title: "武动乾坤第七季".into(),
        episodes: vec![1, 2],
        kind: guyu_core::MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    };
    let id = state.create_task(&request, None).expect("草稿");
    state.start_task(&id).expect("入队");
    state.claim_task(&id).expect("领取");
    state.mark_failed(&id, "旧版本失败").expect("标记失败");

    let retried = state.retry_task(&id).expect("重试");
    assert_eq!(retried.req.title, "武动乾坤", "重试时把季后缀从片名里拆掉");
    assert_eq!(retried.req.season, Some(7));
}

#[test]
fn attempts_persist_across_retry_and_round_increments() {
    use guyu_api::CandidateAttempt;

    let state = State::open_in_memory().expect("状态库");
    let request = guyu_core::TaskRequest {
        title: "换源".into(),
        episodes: vec![163, 164],
        kind: guyu_core::MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    };
    let id = state.create_task(&request, None).expect("草稿");
    state.start_task(&id).expect("入队");
    state.claim_task(&id).expect("领取");

    let first = CandidateAttempt {
        candidate_id: "c1".into(),
        episodes: vec![163, 164],
        reason: "分享已失效或被取消（code=41012）".into(),
        at: 10,
        round: 0,
    };
    state.record_attempt(&id, &first).expect("记录尝试");
    state
        .mark_failed(&id, "转存失败：候选池已遍历完")
        .expect("标记失败");

    let record = state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.attempts.len(), 1);
    assert_eq!(record.attempted_this_round(), vec!["c1".to_string()]);

    // 重试后进入新一轮：历史记录保留，本轮尝试集合清空。
    let retried = state.retry_task(&id).expect("重试");
    assert_eq!(retried.attempt_round, 1);
    assert_eq!(retried.attempts.len(), 1, "上一轮失败记录要保留");
    assert!(retried.attempted_this_round().is_empty());
    assert_eq!(retried.chosen, None);

    // 只把失败分集放回待处理，重试只处理剩余集。
    assert_eq!(
        crate_device_remaining(&retried),
        vec![163, 164],
        "失败分集重新待处理"
    );
}

/// 测试里复用引擎的「仍需执行分集」口径：把 request 换成任务保存的集号。
fn crate_device_remaining(record: &guyu_host::state::TaskRecord) -> Vec<u32> {
    let request = record.req.clone();
    guyu_host::engine::remaining_episodes(record, &request)
}

#[test]
fn user_choice_source_is_recorded_and_cleared_when_reverting_to_candidates() {
    use guyu_host::state::ChoiceSource;

    let state = State::open_in_memory().expect("状态库");
    let request = guyu_core::TaskRequest {
        title: "人工选择".into(),
        episodes: vec![1],
        kind: guyu_core::MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    };
    let id = state.create_task(&request, None).expect("草稿");
    state.start_task(&id).expect("入队");
    let candidates = vec![guyu_core::Candidate {
        id: "c1".into(),
        title: "候选".into(),
        share_url: "https://pan.quark.cn/s/abc".into(),
        source: "pansou".into(),
        size: None,
        files: vec![],
        meta: "{}".into(),
    }];
    state
        .update_task(
            &id,
            guyu_core::ScheduleStatus::Running,
            10,
            Some("等待用户选择候选"),
            Some(&candidates),
            None,
            None,
        )
        .expect("写入候选");
    state.mark_parked(&id, "等待用户选择候选").expect("挂起");
    state
        .choose_candidate(&id, "c1", "已选择候选:c1")
        .expect("人工选择");

    let record = state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.chosen_source, Some(ChoiceSource::User));

    // 人工候选失败后清掉选择，回到候选选择。
    state.clear_chosen(&id).expect("清选择");
    let record = state.get_task(&id).expect("读").expect("存在");
    assert_eq!(record.chosen, None);
    assert_eq!(record.chosen_source, None);
}

#[test]
fn copying_a_task_takes_the_current_default_profile() {
    let state = State::open_in_memory().expect("状态库");
    let original_profile = Profile {
        name: "旧版方案".into(),
        steps: vec![ProfileStep::Extension("old-decider".into())],
    };
    state
        .save_profile(&original_profile, true)
        .expect("保存旧默认方案");
    let request = guyu_core::TaskRequest {
        title: "复制方案测试".into(),
        episodes: vec![5],
        kind: guyu_core::MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    };
    let id = state.create_task(&request, None).expect("创建旧草稿");

    let current_profile = Profile {
        name: "新版方案".into(),
        steps: vec![ProfileStep::Extension("new-decider".into())],
    };
    state
        .save_profile(&current_profile, true)
        .expect("保存新默认方案");
    let copied_id = state.copy_to_draft(&id).expect("复制草稿");

    let copied = state.get_task(&copied_id).expect("读新草稿").expect("存在");
    assert_eq!(copied.schedule, guyu_core::ScheduleStatus::Draft);
    assert_eq!(copied.req.episodes, vec![5], "只复制可编辑输入");
    assert_eq!(copied.profile, current_profile, "新草稿跟随当前默认方案");

    let original = state.get_task(&id).expect("读旧草稿").expect("存在");
    assert_eq!(
        original.profile, original_profile,
        "旧任务保留当时的方案快照"
    );
}

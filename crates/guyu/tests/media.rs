//! 媒体库与数据源接口的契约测试。
//!
//! # 覆盖范围
//!
//! 片库的持久化（幂等加入、季列表替换、游标分页）不需要扩展，直接对 `State`
//! 断言；HTTP 层能断言的是参数校验与「没有元数据扩展」时的失败形状——宿主测试
//! 没有可用的 metadata 扩展，真实搜索路径由扩展自身的测试覆盖。

mod support;

use axum::http::StatusCode;
use guyu_api::{CastMember, Category};
use guyu_core::{LookupStatus, MediaInfo, MediaKind, SeasonInfo};
use guyu_host::state::State;
use serde_json::json;

use support::{get, harness, post};

/// 一部两季的剧，用来断言季列表与标题。
fn drama(external_id: &str, title: &str) -> MediaInfo {
    MediaInfo {
        status: LookupStatus::Matched,
        source: "tmdb".to_owned(),
        external_id: external_id.to_owned(),
        kind: MediaKind::Series,
        title: title.to_owned(),
        original_title: Some("Original".to_owned()),
        year: Some(2019),
        overview: Some("简介".to_owned()),
        poster_url: Some("https://image.example/p.jpg".to_owned()),
        backdrop_url: Some("https://image.example/b.jpg".to_owned()),
        seasons: vec![
            SeasonInfo {
                number: 1,
                episode_count: 12,
                air_date: Some("2019-01-27".to_owned()),
                aired: (1..=12).collect(),
                episodes: Vec::new(),
            },
            SeasonInfo {
                number: 2,
                episode_count: 8,
                air_date: Some("2021-06-01".to_owned()),
                aired: vec![1, 2, 3],
                episodes: Vec::new(),
            },
        ],
        season: 2,
        latest_aired: Some(3),
        aired: vec![1, 2, 3],
        categories: vec![Category::Animation],
        director: Some("张黎".to_owned()),
        writers: Some("白一骢".to_owned()),
        cast: vec![
            CastMember {
                name: "杨洋".to_owned(),
                role: "林动".to_owned(),
                avatar_url: Some("https://image.example/yang.jpg".to_owned()),
            },
            CastMember {
                name: "张天爱".to_owned(),
                role: "应欢欢".to_owned(),
                avatar_url: None,
            },
        ],
    }
}

fn state() -> State {
    State::open_in_memory().expect("内存状态库应能打开")
}

#[test]
fn adding_the_same_source_entry_twice_returns_one_media() {
    let state = state();
    let info = drama("87007", "武动乾坤");
    let first = state.add_media(&info).expect("首次加入应成功");
    let second = state.add_media(&info).expect("重复加入应成功");

    assert_eq!(first, second, "同一数据源条目只应有一条媒体");
    let media = state
        .get_media(&first)
        .expect("读取应成功")
        .expect("应存在");
    assert_eq!(media.title, "武动乾坤");
    assert_eq!(media.kind, MediaKind::Series);
    assert_eq!(media.seasons.len(), 2, "两季都应落库");
    assert_eq!(media.seasons[1].total_episodes, 8);
    assert_eq!(media.seasons[1].aired, vec![1, 2, 3]);
    assert_eq!(media.categories, vec![Category::Animation]);
    assert_eq!(
        media.backdrop_url.as_deref(),
        Some("https://image.example/b.jpg"),
        "背景图要跟着作品一起存回片库"
    );
    assert_eq!(media.director.as_deref(), Some("张黎"));
    assert_eq!(media.writers.as_deref(), Some("白一骢"));
    assert_eq!(media.cast.len(), 2, "演职员要能从片库里读回来");
    assert_eq!(media.cast[1].name, "张天爱");
    assert_eq!(
        media.cast[0].avatar_url.as_deref(),
        Some("https://image.example/yang.jpg"),
        "头像要跟着演职员一起存回片库"
    );
}

#[test]
fn media_id_is_host_owned_and_stable_across_sources() {
    let state = state();
    let id = state.add_media(&drama("1", "同名")).expect("加入应成功");

    assert!(id.starts_with("med_"), "媒体 ID 由宿主生成：{id}");
    let reference = state
        .media_ref(&id)
        .expect("读取来源应成功")
        .expect("应能反查来源");
    assert_eq!(reference.source, "tmdb");
    assert_eq!(reference.kind, MediaKind::Series);
    assert_eq!(reference.external_id, "1");
    assert_eq!(
        state.find_media(&reference).expect("查询应成功"),
        Some(id),
        "数据源条目应能反查到同一媒体"
    );
}

#[test]
fn refreshing_seasons_replaces_instead_of_accumulating() {
    let state = state();
    let mut info = drama("1", "武动乾坤");
    let id = state.add_media(&info).expect("加入应成功");

    // 数据源下架了第 2 季：片库跟着数据源走，不留旧季。
    info.seasons.truncate(1);
    state.refresh_media(&id, &info).expect("刷新应成功");

    let media = state.get_media(&id).expect("读取应成功").expect("应存在");
    assert_eq!(media.seasons.len(), 1);
    assert_eq!(media.seasons[0].number, 1);
}

#[test]
fn library_pages_by_title_then_id() {
    let state = state();
    for (index, title) in ["丙", "甲", "乙", "甲 2"].iter().enumerate() {
        let mut info = drama(&index.to_string(), title);
        info.seasons.clear();
        state.add_media(&info).expect("加入应成功");
    }

    let first = state.list_media(None, 2).expect("读取应成功");
    assert_eq!(
        first
            .iter()
            .map(|media| media.title.as_str())
            .collect::<Vec<_>>(),
        vec!["丙", "乙"],
        "按标题升序"
    );
    let last = first.last().expect("应有下一页游标");
    let next = state
        .list_media(Some((&last.title, &last.id)), 2)
        .expect("翻页应成功");
    assert_eq!(
        next.iter()
            .map(|media| media.title.as_str())
            .collect::<Vec<_>>(),
        vec!["甲", "甲 2"]
    );
}

#[tokio::test]
async fn empty_library_returns_an_empty_page() {
    let harness = harness();
    let reply = get(&harness.app, "/api/v1/media").await;

    assert_eq!(reply.status, StatusCode::OK);
    let body = reply.json();
    assert_eq!(body["items"], json!([]));
    assert_eq!(body["next_cursor"], json!(null));
    assert!(
        body["limit"].as_u64().is_some(),
        "分页结构要回显生效的 limit"
    );
}

#[tokio::test]
async fn search_requires_a_query() {
    let harness = harness();
    let reply = get(&harness.app, "/api/v1/media/search?query=%20").await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.error_code(), "invalid_field");
}

#[tokio::test]
async fn search_rejects_a_subject_as_a_structure_kind() {
    let harness = harness();
    let reply = get(
        &harness.app,
        "/api/v1/media/search?query=武动乾坤&kind=anime",
    )
    .await;

    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
    assert_eq!(reply.error_code(), "invalid_field");
}

#[tokio::test]
async fn search_without_a_metadata_extension_is_unavailable() {
    let harness = harness();
    let reply = get(&harness.app, "/api/v1/media/search?query=武动乾坤").await;

    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reply.error_code(), "upstream_unavailable");
}

#[tokio::test]
async fn adding_a_work_without_a_metadata_extension_is_unavailable() {
    let harness = harness();
    let reply = post(
        &harness.app,
        "/api/v1/media",
        Some(&json!({"source": "tmdb", "kind": "series", "external_id": "87007"})),
    )
    .await;

    // 缺的是「能力」，不是「资源」：数据源没装扩展时和搜索一样返回 503。
    assert_eq!(reply.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(reply.error_code(), "upstream_unavailable");
}

#[tokio::test]
async fn tasks_pointing_at_a_missing_media_are_rejected() {
    let harness = harness();
    let reply = post(
        &harness.app,
        "/api/v1/tasks",
        Some(&json!({"media_id": "med_missing", "title": "", "season": 1})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.error_code(), "media_not_found");
}

#[tokio::test]
async fn a_task_attached_to_media_takes_its_title_and_kind() {
    let harness = harness();
    let id = harness
        .engine
        .state
        .add_media(&drama("1", "武动乾坤"))
        .expect("加入应成功");

    let reply = post(
        &harness.app,
        "/api/v1/tasks",
        Some(&json!({"media_id": id, "title": "随便写的标题", "season": 2})),
    )
    .await;

    assert_eq!(reply.status, StatusCode::CREATED);
    let body = reply.json();
    assert_eq!(body["title"], "武动乾坤", "标题以媒体为准");
    assert_eq!(body["kind"], "series");
    assert_eq!(body["media_id"], id);
}

#[test]
fn a_title_matched_task_links_to_the_media_already_in_the_library() {
    let state = state();
    let info = drama("87007", "武动乾坤");
    let media_id = state.add_media(&info).expect("加入应成功");
    let task_id = state
        .create_task(&support::task_request("武动乾坤"), None)
        .expect("建任务应成功");
    assert_eq!(
        state
            .get_task(&task_id)
            .expect("读取应成功")
            .expect("应存在")
            .req
            .media_id,
        None,
        "按片名建的任务一开始没有媒体归属"
    );

    state
        .link_task_media(&task_id, &media_id)
        .expect("补归属应成功");

    let record = state
        .get_task(&task_id)
        .expect("读取应成功")
        .expect("应存在");
    assert_eq!(record.req.media_id.as_deref(), Some(media_id.as_str()));
    assert_eq!(record.req.title, "武动乾坤", "片名不受影响");
}

#[test]
fn linking_never_overrides_an_explicit_media() {
    let state = state();
    let chosen = state
        .add_media(&drama("1", "武动乾坤"))
        .expect("加入应成功");
    let other = state
        .add_media(&drama("2", "武动乾坤 动画"))
        .expect("加入应成功");
    let mut request = support::task_request("武动乾坤");
    request.media_id = Some(chosen.clone());
    let task_id = state.create_task(&request, None).expect("建任务应成功");

    state.link_task_media(&task_id, &other).expect("调用应成功");

    let record = state
        .get_task(&task_id)
        .expect("读取应成功")
        .expect("应存在");
    assert_eq!(
        record.req.media_id.as_deref(),
        Some(chosen.as_str()),
        "创建时指定的媒体优先"
    );
}

#[test]
fn season_search_year_uses_the_season_air_date_instead_of_series_premiere_year() {
    let state = state();
    let id = state
        .add_media(&drama("87007", "武动乾坤"))
        .expect("加入应成功");

    assert_eq!(
        state.season_air_year(&id, 1).expect("读取第 1 季应成功"),
        Some(2019),
        "第 1 季沿用作品首播年份"
    );
    assert_eq!(
        state.season_air_year(&id, 2).expect("读取第 2 季应成功"),
        Some(2021),
        "后续季有自己的首播年份，不能拿 2019 去筛 2021 年的片源"
    );
    assert_eq!(
        state
            .season_air_year(&id, 99)
            .expect("查询不存在的季应成功"),
        None
    );
}

//! PanSou 搜索关键词的纯逻辑：季号写法要覆盖数字与中文两种。

use guyu_extension_api::abi::types::{MediaKind, SearchQuery};
use guyu_search_pansou::{chinese_season, query_plan, search_with, season_queries, year_queries};
use serde_json::{Value, json};

#[test]
fn chinese_season_covers_common_numbers() {
    assert_eq!(chinese_season(1).as_deref(), Some("一"));
    assert_eq!(chinese_season(4).as_deref(), Some("四"));
    assert_eq!(chinese_season(10).as_deref(), Some("十"));
    assert_eq!(chinese_season(12).as_deref(), Some("十二"));
    assert_eq!(chinese_season(20).as_deref(), Some("二十"));
    assert_eq!(chinese_season(21).as_deref(), Some("二十一"));
    assert_eq!(chinese_season(0), None);
    assert_eq!(chinese_season(100), None);
}

#[test]
fn season_queries_include_digit_and_chinese_forms() {
    assert_eq!(
        season_queries("现在就出发", Some(4)),
        vec!["现在就出发 第4季", "现在就出发 第四季"]
    );
    assert_eq!(
        season_queries("武动乾坤", Some(1)),
        vec!["武动乾坤 第1季", "武动乾坤 第一季"]
    );
    assert!(season_queries("现在就出发", None).is_empty());
    assert!(season_queries("现在就出发", Some(0)).is_empty());
}

#[test]
fn year_queries_disambiguate_remakes() {
    assert_eq!(year_queries("悲惨世界", Some(2026)), vec!["悲惨世界 2026"]);
    assert!(year_queries("悲惨世界", None).is_empty());
}

fn query(title: &str, season: Option<u32>, episode: Option<u32>, params: &str) -> SearchQuery {
    SearchQuery {
        title: title.to_string(),
        episode,
        season,
        year: None,
        kind: MediaKind::Series,
        categories: Vec::new(),
        params: params.to_string(),
    }
}

fn quark_response(entries: Vec<Value>) -> Value {
    json!({ "data": { "merged_by_type": { "quark": entries } } })
}

fn entry(url: &str, note: &str) -> Value {
    json!({ "url": url, "note": note, "password": "" })
}

#[test]
fn one_keyword_failure_keeps_candidates_from_earlier_keywords() {
    let query = query("仙逆", Some(1), Some(3), "{}");
    let mut calls = 0usize;
    let report = search_with(&query, &mut |keyword| {
        calls += 1;
        if calls == 1 {
            assert!(keyword.contains("S01E03"), "第一条应为精准查询：{keyword}");
            Ok(quark_response(vec![entry(
                "https://pan.quark.cn/s/good",
                "仙逆",
            )]))
        } else {
            Err("请求超时".to_string())
        }
    });
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(
        report.candidates[0].share_url,
        "https://pan.quark.cn/s/good"
    );
    assert!(report.succeeded >= 1);
    assert!(!report.failed.is_empty(), "后续查询失败应保留原因");
    assert!(
        report
            .failed
            .iter()
            .all(|(_, reason)| reason.contains("超时"))
    );
}

#[test]
fn generic_flood_does_not_prevent_precise_queries_from_running() {
    let query = query("武动乾坤", Some(7), Some(5), "{}");
    let plan = query_plan(&query);
    assert!(
        plan.first().is_some_and(|spec| spec.precise),
        "计划必须先执行精准查询"
    );
    assert!(
        plan.last()
            .is_some_and(|spec| !spec.precise && spec.keyword == "武动乾坤"),
        "泛片名查询排在最后"
    );
    let generic: Vec<Value> = (0..200)
        .map(|index| {
            entry(
                &format!("https://pan.quark.cn/s/generic{index}"),
                "武动乾坤",
            )
        })
        .collect();
    let mut executed: Vec<String> = Vec::new();
    let report = search_with(&query, &mut |keyword| {
        executed.push(keyword.to_string());
        if keyword == "武动乾坤" {
            Ok(quark_response(generic.clone()))
        } else {
            Ok(quark_response(Vec::new()))
        }
    });
    assert!(executed.iter().any(|keyword| keyword == "武动乾坤 S07E05"));
    assert!(executed.iter().any(|keyword| keyword == "武动乾坤 第5集"));
    assert!(report.candidates.len() <= 120);
    assert_eq!(
        report.candidates.len(),
        60,
        "单条泛搜有产出上限，不能吃光候选池"
    );
}

#[test]
fn original_title_and_aliases_are_queried_and_accepted() {
    let query = query(
        "武动乾坤",
        Some(7),
        None,
        r#"{"original_title":"Martial Universe","aliases":["Wu Dong Qian Kun"]}"#,
    );
    let plan = query_plan(&query);
    assert!(plan.iter().any(|spec| spec.keyword == "Wu Dong Qian Kun"));
    assert!(
        plan.iter()
            .any(|spec| spec.keyword == "Martial Universe 第7季")
    );
    let report = search_with(&query, &mut |keyword| {
        if keyword == "Wu Dong Qian Kun" {
            Ok(quark_response(vec![entry(
                "https://pan.quark.cn/s/alias",
                "Wu Dong Qian Kun",
            )]))
        } else {
            Ok(quark_response(Vec::new()))
        }
    });
    assert_eq!(report.candidates.len(), 1);
    assert_eq!(
        report.candidates[0].share_url,
        "https://pan.quark.cn/s/alias"
    );
}

#[test]
fn zero_hits_and_service_failure_are_reported_differently() {
    let query = query("不存在的片", Some(1), Some(1), "{}");
    let empty = search_with(&query, &mut |_| Ok(quark_response(Vec::new())));
    assert!(empty.candidates.is_empty());
    let zero_message = empty.failure_reason();
    assert!(zero_message.contains("无命中"));
    assert!(!zero_message.contains("服务不可用"));
    assert_eq!(empty.failed.len(), 0);

    let failed = search_with(&query, &mut |_| Err("HTTP 503".to_string()));
    assert!(failed.candidates.is_empty());
    let failed_message = failed.failure_reason();
    assert!(failed_message.contains("服务不可用"));
    assert!(failed_message.contains("503"));
    assert_eq!(failed.failed.len(), failed.queries);
}

#[test]
fn missing_episode_supplement_queries_target_only_the_missing_episode() {
    let query = query(
        "武动乾坤",
        Some(7),
        None,
        r#"{"episodes":[{"number":5,"name":"第5集"},{"number":6,"name":"第6集"}],"missing_episodes":[6]}"#,
    );
    let plan = query_plan(&query);
    let keywords: Vec<&str> = plan.iter().map(|spec| spec.keyword.as_str()).collect();
    assert!(keywords.contains(&"武动乾坤 S07E06"));
    assert!(keywords.contains(&"武动乾坤 第6集"));
    assert!(!keywords.contains(&"武动乾坤 S07E05"));
}

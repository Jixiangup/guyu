//! 多集覆盖盘点：完整/部分/缺集/待验证、分页与子目录、预算耗尽与错误分类。
//!
//! 这些用例用受控响应驱动 [`inspect_share`]，不访问真实夸克接口。

use guyu_extension_api::abi::types::{Candidate, MediaKind, SearchQuery};
use guyu_validator_pansou::{
    Budget, Coverage, InspectError, Inspection, JsonSource, ShareFailure, Targets,
    classify_business_error, episode_hints, inspect_share, inspect_share_with_hints,
    validate_with_source,
};
use serde_json::{Value, json};

type Handler = Box<dyn FnMut(&str, Option<&Value>) -> Result<Value, InspectError>>;

/// 受控的夸克响应源；记录每个请求路径，便于断言分页/子目录确实被访问。
struct Mock {
    handler: Handler,
    requests: Vec<String>,
}

impl Mock {
    fn new(
        handler: impl FnMut(&str, Option<&Value>) -> Result<Value, InspectError> + 'static,
    ) -> Self {
        Self {
            handler: Box::new(handler),
            requests: Vec::new(),
        }
    }

    fn calls(&self, needle: &str) -> usize {
        self.requests
            .iter()
            .filter(|url| url.contains(needle))
            .count()
    }
}

impl JsonSource for Mock {
    fn fetch_json(
        &mut self,
        _method: &str,
        url: String,
        body: Option<Value>,
    ) -> Result<Value, InspectError> {
        self.requests.push(url.clone());
        let body = body.clone();
        (self.handler)(&url, body.as_ref())
    }
}

fn file(name: &str) -> Value {
    json!({ "fid": format!("fid-{name}"), "file_name": name, "dir": false })
}

fn dir(name: &str) -> Value {
    json!({ "fid": format!("fid-{name}"), "file_name": name, "dir": true })
}

fn detail(files: Vec<Value>) -> Value {
    json!({
        "status": 200,
        "code": 0,
        "data": {
            "token_info": { "stoken": "stoken-1" },
            "detail_info": { "list": files }
        }
    })
}

fn page(files: Vec<Value>) -> Value {
    json!({ "status": 200, "code": 0, "data": { "list": files } })
}

/// 解析请求里的 `pdir_fid`，让 mock 能按目录返回不同内容。
fn query_value(url: &str, key: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn episodes_of(inspection: &Inspection) -> Vec<u32> {
    inspection.episodes.keys().copied().collect()
}

#[test]
fn inspects_all_target_episodes_in_one_pass() {
    let targets: Vec<u32> = (163..=170).collect();
    let mut root = vec![dir("Season 01")];
    root.extend(
        targets
            .iter()
            .map(|episode| file(&format!("仙逆.S01E{episode}.2160p.mkv"))),
    );
    let mut source = Mock::new(move |url, _| {
        if url.contains("v2/detail") {
            Ok(detail(root.clone()))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();

    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: targets.clone(),
        },
        &mut budget,
    );

    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), targets);
    // 全部命中后提前结束，不再进入子目录。
    assert_eq!(source.calls("sharepage/detail"), 0);
}

#[test]
fn partial_coverage_keeps_confirmed_episodes_and_reports_missing() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![
                file("仙逆.S01E163.2160p.mkv"),
                file("仙逆.S01E164.2160p.mkv"),
                file("仙逆.S01E165.2160p.mkv"),
            ]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();

    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: (163..=170).collect(),
        },
        &mut budget,
    );

    assert_eq!(inspection.coverage, Coverage::Partial);
    assert_eq!(episodes_of(&inspection), vec![163, 164, 165]);
    assert!(inspection.detail.contains("缺第"));
    assert!(inspection.detail.contains("170"));
}

#[test]
fn finds_targets_in_later_pages_and_subdirectories() {
    let filler: Vec<Value> = (0..50)
        .map(|index| file(&format!("花絮-{index}.txt")))
        .collect();
    let mut first_page = filler;
    first_page.push(file("仙逆.S01E163.mkv"));
    let second_page = vec![
        file("仙逆.S01E164.mkv"),
        file("仙逆.S01E165.mkv"),
        file("仙逆.S01E166.mkv"),
        file("仙逆.S01E167.mkv"),
        file("仙逆.S01E168.mkv"),
        file("仙逆.S01E169.mkv"),
        file("仙逆.S01E170.mkv"),
    ];
    let mut source = Mock::new(move |url, _| {
        if url.contains("v2/detail") {
            return Ok(detail(vec![dir("Season 01")]));
        }
        let page_no = query_value(url, "_page").unwrap_or_default();
        let fid = query_value(url, "pdir_fid").unwrap_or_default();
        if fid != "fid-Season 01" {
            return Ok(page(Vec::new()));
        }
        Ok(page(if page_no == "1" {
            first_page.clone()
        } else {
            second_page.clone()
        }))
    });
    let mut budget = Budget::default();

    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: (163..=170).collect(),
        },
        &mut budget,
    );

    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), (163..=170).collect::<Vec<u32>>());
    assert_eq!(source.calls("_page=2"), 1, "应读到第二页");
    assert_eq!(source.calls("pdir_fid=fid-Season+01"), 2);
}

#[test]
fn pagination_exhaustion_marks_scope_incomplete() {
    // 5 页都是整页数据：分页没读完，不能据此确认缺集。
    let filler: Vec<Value> = (0..50)
        .map(|index| file(&format!("未知文件-{index}.mkv")))
        .collect();
    let mut source = Mock::new(move |url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![dir("Season 01")]))
        } else {
            Ok(page(filler.clone()))
        }
    });
    let mut budget = Budget::default();

    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163],
        },
        &mut budget,
    );

    assert_eq!(inspection.coverage, Coverage::Unverified);
    assert!(inspection.detail.contains("不完整"));
}

#[test]
fn budget_exhaustion_keeps_confirmed_episodes_as_unverified() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![dir("Season 01"), file("仙逆.S01E163.mkv")]))
        } else {
            Ok(page(vec![file("仙逆.S01E164.mkv")]))
        }
    });
    // 只够读一次：根目录用掉额度后，子目录无法再读。
    let mut budget = Budget::with_limit(1);

    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: (163..=170).collect(),
        },
        &mut budget,
    );

    assert_eq!(inspection.coverage, Coverage::Unverified);
    assert_eq!(episodes_of(&inspection), vec![163]);
    assert_eq!(source.calls("sharepage/detail"), 0);
}

#[test]
fn permanent_failures_need_reliable_share_side_evidence() {
    let cases = [
        (41011, "分享地址已失效", ShareFailure::Gone),
        (41012, "好友已取消了分享", ShareFailure::Gone),
        (
            41031,
            "分享者用户封禁链接查看受限",
            ShareFailure::Restricted,
        ),
        (41010, "文件涉及违规内容", ShareFailure::Restricted),
        (41000, "提取码错误", ShareFailure::Passcode),
    ];
    for (code, message, expected) in cases {
        assert_eq!(
            ShareFailure::from_code(code, message),
            Some(expected),
            "code={code}"
        );
    }
    // 语义未确认的 410xx 不判死链。
    assert_eq!(ShareFailure::from_code(41050, "未知错误"), None);
    assert_eq!(ShareFailure::from_code(10001, "签名验证失败"), None);
}

#[test]
fn passcode_error_is_reported_separately_from_gone() {
    let mut source = Mock::new(|_, _| Err(classify_business_error(41000, "提取码错误")));
    let mut budget = Budget::default();

    let inspection = inspect_share(
        &mut source,
        "share1",
        "abcd",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163],
        },
        &mut budget,
    );

    assert_eq!(inspection.coverage, Coverage::Invalid);
    assert!(inspection.detail.contains("提取码有误"));
    assert!(!inspection.detail.contains("失效"));
}

#[test]
fn rate_limit_and_unknown_codes_stay_unverified() {
    let mut throttled = Mock::new(|_, _| {
        Err(InspectError::Temporary(
            "HTTP 429（可能被限速）".to_string(),
        ))
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut throttled,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Unverified);
    assert!(inspection.detail.contains("429"));

    let mut unknown = Mock::new(|_, _| Err(classify_business_error(41050, "未知状态")));
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut unknown,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Unverified);
    assert!(!inspection.detail.contains("失效"));
}

#[test]
fn season_marks_must_match_the_target_season() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![
                file("仙逆.S07E03.2160p.mkv"),
                file("仙逆.S07E04.2160p.mkv"),
                file("仙逆 第7季 第5集.mkv"),
            ]))
        } else {
            Ok(page(Vec::new()))
        }
    });

    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 7,
            episodes: vec![3, 5],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), vec![3, 5]);

    // 同一批文件按第一季校验：带第七季标记的文件全部不算命中。
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![3],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Missing);
    assert!(
        inspection.detail.contains("第 1 季第 3 集"),
        "缺集说明必须带季号：{}",
        inspection.detail
    );
}

#[test]
fn episode_titles_map_split_variety_parts_to_sequential_numbers() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![
                file("20261212 第10期上：我和春城有个约会.mp4"),
                file("20261213 第10期下：我和春城有个约会.mp4"),
            ]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let hints = episode_hints(
        r#"{"episodes":[
            {"number":19,"name":"第10期上：我和春城有个约会","air_date":"2026-12-12"},
            {"number":20,"name":"第10期下：我和春城有个约会","air_date":"2026-12-13"}
        ]}"#,
    );
    let mut budget = Budget::default();
    let inspection = inspect_share_with_hints(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 4,
            episodes: vec![19, 20],
        },
        &mut budget,
        &hints,
    );

    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), vec![19, 20]);
    assert!(inspection.episodes[&20][0].contains("第10期下"));
}

#[test]
fn movie_targets_check_for_a_readable_video_file() {
    let mut source = Mock::new(|_, _| {
        Ok(detail(vec![
            file("流浪地球2.2023.2160p.mkv"),
            file("说明.txt"),
        ]))
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(&mut source, "share1", "", &Targets::Movie, &mut budget);
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(
        inspection.files,
        vec!["流浪地球2.2023.2160p.mkv".to_string()]
    );

    let mut empty = Mock::new(|_, _| Ok(detail(vec![file("说明.txt")])));
    let mut budget = Budget::default();
    let inspection = inspect_share(&mut empty, "share2", "", &Targets::Movie, &mut budget);
    assert_eq!(inspection.coverage, Coverage::Missing);
}

#[test]
fn unspecified_targets_skip_content_inspection() {
    let mut source = Mock::new(|_, _| panic!("没有目标集号时不应发请求"));
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Unspecified,
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert!(source.requests.is_empty());
}

#[test]
fn root_directory_later_pages_are_read() {
    let filler: Vec<Value> = (0..200)
        .map(|index| file(&format!("说明-{index}.txt")))
        .collect();
    let mut source = Mock::new(move |url, body| {
        if !url.contains("v2/detail") {
            return Ok(page(Vec::new()));
        }
        let page_number = body
            .and_then(|body| body.get("page"))
            .and_then(Value::as_u64)
            .unwrap_or(1);
        Ok(detail(if page_number == 1 {
            filler.clone()
        } else {
            vec![file("仙逆.S01E163.mkv")]
        }))
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), vec![163]);
    assert_eq!(source.calls("v2/detail"), 2, "应继续读取根目录第二页");
}

#[test]
fn malformed_subdirectory_response_keeps_confirmed_entries_unverified() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![file("仙逆.S01E163.mkv"), dir("Season 01")]))
        } else {
            // HTTP 成功但缺少 data.list：不能当成空目录，也不能据此判定缺集。
            Ok(json!({ "status": 200, "code": 0, "data": {} }))
        }
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163, 164],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Unverified);
    assert_eq!(episodes_of(&inspection), vec![163]);
    assert_eq!(
        inspection.episode_entries[&163][0].fid,
        "fid-仙逆.S01E163.mkv"
    );

    let candidate = Candidate {
        id: "c1".into(),
        title: "仙逆".into(),
        share_url: "https://pan.quark.cn/s/share1".into(),
        source: "pansou".into(),
        size: None,
        files: Vec::new(),
        meta: "{}".into(),
    };
    let query = SearchQuery {
        title: "仙逆".into(),
        episode: None,
        season: Some(1),
        year: None,
        kind: MediaKind::Series,
        categories: Vec::new(),
        params: "{}".into(),
    };
    let mut budget_source = source;
    let kept = validate_with_source(query, &[163, 164], vec![candidate], &mut budget_source)
        .expect("部分确认的候选应保留");
    assert_eq!(kept.len(), 1);
    let meta: Value = serde_json::from_str(&kept[0].meta).expect("meta");
    assert_eq!(meta["coverage"], "unverified");
    assert_eq!(meta["covered_episodes"], json!([163]));
    assert_eq!(meta["episode_files"]["仙逆.S01E163.mkv"], 163);
    assert_eq!(meta["episode_entries"][0]["fid"], "fid-仙逆.S01E163.mkv");
    assert_eq!(kept[0].files, vec!["仙逆.S01E163.mkv".to_string()]);
}

#[test]
fn variety_parts_and_same_day_episodes_use_metadata_evidence() {
    let hints = episode_hints(
        r#"{"episodes":[
            {"number":19,"name":"第10期上：出发","air_date":"2026-12-12"},
            {"number":20,"name":"第10期中：途中","air_date":"2026-12-13"},
            {"number":21,"name":"第10期下：到达","air_date":"2026-12-13"}
        ]}"#,
    );
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![
                file("20261212 第10期上.mp4"),
                file("20261213 第10期中.mp4"),
                file("20261213 第10期下.mp4"),
            ]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();
    let inspection = inspect_share_with_hints(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 4,
            episodes: vec![19, 20, 21],
        },
        &mut budget,
        &hints,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), vec![19, 20, 21]);
    assert!(inspection.episodes[&20][0].contains("第10期中"));

    // 同一天两集，仅靠日期不能把文件分配给任一集。
    let ambiguous_hints = episode_hints(
        r#"{"episodes":[
            {"number":30,"name":"第15期：甲","air_date":"2026-12-20"},
            {"number":31,"name":"第16期：乙","air_date":"2026-12-20"}
        ]}"#,
    );
    let mut ambiguous = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![file("20261220.mp4")]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();
    let inspection = inspect_share_with_hints(
        &mut ambiguous,
        "share2",
        "",
        &Targets::Episodes {
            season: 4,
            episodes: vec![30, 31],
        },
        &mut budget,
        &ambiguous_hints,
    );
    assert_eq!(inspection.coverage, Coverage::Missing);
    assert!(inspection.episodes.is_empty(), "同日多集不能凭日期瞎分");

    let mut explicit = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![
                file("20261220 第15期.mp4"),
                file("20261220 第16期.mp4"),
            ]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();
    let inspection = inspect_share_with_hints(
        &mut explicit,
        "share3",
        "",
        &Targets::Episodes {
            season: 4,
            episodes: vec![30, 31],
        },
        &mut budget,
        &ambiguous_hints,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), vec![30, 31]);
}

#[test]
fn same_name_files_in_different_directories_map_by_path() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            return Ok(detail(vec![dir("S01E05"), dir("S01E06")]));
        }
        let fid = query_value(url, "pdir_fid").unwrap_or_default();
        Ok(page(vec![file("video.mp4")])).map(|value| {
            // 不同目录的文件 fid 不同，便于确认映射用了稳定标识。
            if fid == "fid-S01E05" || fid == "fid-S01E06" {
                let list = value
                    .pointer("/data/list")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let mut list = list;
                if let Some(entry) = list.first_mut().and_then(Value::as_object_mut) {
                    entry.insert("fid".into(), json!(format!("fid-{fid}")));
                }
                json!({ "status": 200, "code": 0, "data": { "list": list } })
            } else {
                value
            }
        })
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![5, 6],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(episodes_of(&inspection), vec![5, 6]);
    assert_eq!(
        inspection.episodes[&5],
        vec!["S01E05/video.mp4".to_string()]
    );
    assert_eq!(
        inspection.episodes[&6],
        vec!["S01E06/video.mp4".to_string()]
    );
    assert_eq!(inspection.episode_entries[&5][0].fid, "fid-fid-S01E05");
    assert_eq!(inspection.episode_entries[&6][0].fid, "fid-fid-S01E06");
}

#[test]
fn trailers_and_samples_are_not_target_episodes_or_movies() {
    let mut source = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![
                file("仙逆.S01E163.mkv"),
                file("预告.S01E163.mkv"),
                file("花絮 S01E163.mp4"),
                file("sample.S01E163.mp4"),
            ]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut source,
        "share1",
        "",
        &Targets::Episodes {
            season: 1,
            episodes: vec![163],
        },
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Complete);
    assert_eq!(
        inspection.episodes[&163],
        vec!["仙逆.S01E163.mkv".to_string()]
    );

    let mut trailer_only = Mock::new(|url, _| {
        if url.contains("v2/detail") {
            Ok(detail(vec![file("电影.2026.预告.mp4")]))
        } else {
            Ok(page(Vec::new()))
        }
    });
    let mut budget = Budget::default();
    let inspection = inspect_share(
        &mut trailer_only,
        "share2",
        "",
        &Targets::Movie,
        &mut budget,
    );
    assert_eq!(inspection.coverage, Coverage::Missing);
    assert!(inspection.files.is_empty());
}

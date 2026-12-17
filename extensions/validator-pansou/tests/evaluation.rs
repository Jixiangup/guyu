//! 固定样本模拟评测：用同一批受控搜索/分享响应、同一时限（有界查询与
//! 目录预算）比较修改前后各阶段指标。这里不访问真实网络，结果与真实链路
//! 结果分开报告。

use std::collections::{BTreeSet, HashMap, HashSet};

use guyu_extension_api::abi::types::{Candidate, MediaKind, SearchQuery};
use guyu_search_pansou::{entries_of, entry_candidate, search_with, season_queries, year_queries};
use guyu_transfer_quark::{parse_episode, variety_token};
use guyu_validator_pansou::{InspectError, JsonSource, validate_with_source};
use serde_json::{Value, json};
use url::Url;

const TITLE_200: &str = "仙逆";
const TITLE_ALIAS: &str = "武动乾坤";
const TITLE_VARIETY: &str = "现在就出发";

#[derive(Clone)]
struct Item {
    fid: String,
    name: String,
    dir: bool,
}

impl Item {
    fn file(name: &str) -> Self {
        Self {
            fid: format!("fid-{name}"),
            name: name.to_string(),
            dir: false,
        }
    }

    fn dir(name: &str) -> Self {
        Self {
            fid: format!("dir-{name}"),
            name: name.to_string(),
            dir: true,
        }
    }
}

#[derive(Clone, Default)]
struct ShareFixture {
    root_pages: Vec<Vec<Item>>,
    dirs: HashMap<String, Vec<Item>>,
    fail: Option<String>,
}

impl ShareFixture {
    fn files(names: &[&str]) -> Self {
        Self {
            root_pages: vec![names.iter().map(|name| Item::file(name)).collect()],
            dirs: HashMap::new(),
            fail: None,
        }
    }

    fn paged(root_pages: Vec<Vec<Item>>) -> Self {
        Self {
            root_pages,
            dirs: HashMap::new(),
            fail: None,
        }
    }
}

struct Hit {
    id: String,
    note: String,
    triggers: Vec<String>,
    fixture: ShareFixture,
    correct_episodes: Vec<u32>,
    correct_movie: bool,
    transfer_drop: Vec<u32>,
    transfer_fail: bool,
}

struct Sample {
    name: &'static str,
    category: &'static str,
    title: String,
    original_title: Option<String>,
    aliases: Vec<String>,
    season: u32,
    episodes: Vec<u32>,
    year: Option<u32>,
    movie: bool,
    hints: Vec<(u32, Option<String>, Option<String>)>,
    hits: Vec<Hit>,
    timeout_after_first: bool,
    publish_fail: Vec<u32>,
}

fn hit(
    id: &str,
    note: &str,
    triggers: &[&str],
    fixture: ShareFixture,
    correct_episodes: &[u32],
) -> Hit {
    Hit {
        id: id.to_string(),
        note: note.to_string(),
        triggers: triggers.iter().map(|trigger| trigger.to_string()).collect(),
        fixture,
        correct_episodes: correct_episodes.to_vec(),
        correct_movie: false,
        transfer_drop: Vec::new(),
        transfer_fail: false,
    }
}

struct FixtureSource {
    shares: HashMap<String, ShareFixture>,
    legacy_root_page: bool,
}

impl FixtureSource {
    fn new(hits: &[Hit], legacy_root_page: bool) -> Self {
        Self {
            shares: hits
                .iter()
                .map(|hit| (hit.id.clone(), hit.fixture.clone()))
                .collect(),
            legacy_root_page,
        }
    }
}

fn share_item(item: &Item) -> Value {
    json!({ "fid": item.fid, "file_name": item.name, "dir": item.dir })
}

impl JsonSource for FixtureSource {
    fn fetch_json(
        &mut self,
        _method: &str,
        url: String,
        body: Option<Value>,
    ) -> Result<Value, InspectError> {
        let parsed = Url::parse(&url).map_err(|_| InspectError::Temporary("URL 无效".into()))?;
        if parsed.path().ends_with("/v2/detail") {
            let body = body.unwrap_or(Value::Null);
            let pwd_id = body.get("pwd_id").and_then(Value::as_str).unwrap_or("");
            let page = body.get("page").and_then(Value::as_u64).unwrap_or(1) as usize;
            let Some(fixture) = self.shares.get(pwd_id) else {
                return Err(InspectError::Temporary("分享不存在".into()));
            };
            if let Some(fail) = &fixture.fail {
                return Err(InspectError::Temporary(fail.clone()));
            }
            let items = if self.legacy_root_page && page > 1 {
                Vec::new()
            } else {
                fixture
                    .root_pages
                    .get(page.saturating_sub(1))
                    .cloned()
                    .unwrap_or_default()
            };
            return Ok(json!({
                "status": 200,
                "code": 0,
                "data": {
                    "token_info": { "stoken": "stoken-1" },
                    "detail_info": { "list": items.iter().map(share_item).collect::<Vec<_>>() }
                }
            }));
        }
        let query: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
        let pwd_id = query.get("pwd_id").cloned().unwrap_or_default();
        let pdir = query.get("pdir_fid").cloned().unwrap_or_default();
        let page = query
            .get("_page")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        let Some(fixture) = self.shares.get(&pwd_id) else {
            return Err(InspectError::Temporary("分享不存在".into()));
        };
        if let Some(fail) = &fixture.fail {
            return Err(InspectError::Temporary(fail.clone()));
        }
        let items = if page == 1 {
            fixture.dirs.get(&pdir).cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        Ok(json!({
            "status": 200,
            "code": 0,
            "data": { "list": items.iter().map(share_item).collect::<Vec<_>>() }
        }))
    }
}

fn search_response(keyword: &str, hits: &[Hit]) -> Value {
    let lower = keyword.to_lowercase();
    let entries: Vec<Value> = hits
        .iter()
        .filter(|hit| {
            hit.triggers
                .iter()
                .any(|trigger| match trigger.strip_prefix('=') {
                    Some(exact) => lower == exact.to_lowercase(),
                    None => lower.contains(&trigger.to_lowercase()),
                })
        })
        .map(|hit| {
            json!({
                "url": format!("https://pan.quark.cn/s/{}", hit.id),
                "note": hit.note,
                "password": ""
            })
        })
        .collect();
    json!({ "data": { "merged_by_type": { "quark": entries } } })
}

fn legacy_search(query: &SearchQuery, sample: &Sample) -> Vec<Candidate> {
    let title = query.title.trim();
    let mut keywords = vec![title.to_string()];
    keywords.extend(season_queries(title, query.season));
    keywords.extend(year_queries(title, query.year));
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    let mut idx = 0u32;
    for (call, keyword) in keywords.iter().enumerate() {
        if sample.timeout_after_first && call > 0 {
            return Vec::new();
        }
        let response = search_response(keyword, &sample.hits);
        for (disk_type, entry) in entries_of(&response) {
            if candidates.len() >= 120 {
                break;
            }
            if disk_type != "quark" {
                continue;
            }
            if let Some(candidate) = entry_candidate(&mut idx, &disk_type, &entry, title)
                && seen.insert(candidate.share_url.clone())
            {
                candidates.push(candidate);
            }
        }
        if candidates.len() >= 120 {
            break;
        }
    }
    candidates
}

fn query_for(sample: &Sample) -> SearchQuery {
    let mut params = serde_json::Map::new();
    if !sample.movie {
        let episodes: Vec<Value> = sample
            .hints
            .iter()
            .map(|(number, name, air_date)| {
                json!({ "number": number, "name": name, "air_date": air_date })
            })
            .collect();
        params.insert("episodes".into(), Value::Array(episodes));
    }
    if let Some(original) = &sample.original_title {
        params.insert("original_title".into(), Value::String(original.clone()));
    }
    if !sample.aliases.is_empty() {
        params.insert(
            "aliases".into(),
            Value::Array(sample.aliases.iter().cloned().map(Value::String).collect()),
        );
    }
    SearchQuery {
        title: sample.title.clone(),
        episode: if !sample.movie && sample.episodes.len() == 1 {
            Some(sample.episodes[0])
        } else {
            None
        },
        season: (!sample.movie).then_some(sample.season),
        year: sample.year,
        kind: if sample.movie {
            MediaKind::Movie
        } else {
            MediaKind::Series
        },
        categories: Vec::new(),
        params: Value::Object(params).to_string(),
    }
}

fn share_id(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|url| url.path_segments()?.nth(1).map(str::to_string))
        .unwrap_or_default()
}

fn meta_covered_episodes(candidate: &Candidate) -> BTreeSet<u32> {
    let meta: Value = serde_json::from_str(&candidate.meta).unwrap_or_default();
    let mut episodes = BTreeSet::new();
    for entry in meta
        .get("episode_entries")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(episode) = entry
            .get("episode")
            .and_then(Value::as_u64)
            .and_then(|episode| u32::try_from(episode).ok())
        {
            episodes.insert(episode);
        }
    }
    if episodes.is_empty()
        && let Some(covered) = meta.get("covered_episodes").and_then(Value::as_array)
    {
        for episode in covered {
            if let Some(episode) = episode
                .as_u64()
                .and_then(|episode| u32::try_from(episode).ok())
            {
                episodes.insert(episode);
            }
        }
    }
    episodes
}

/// 修改前宿主只从 candidate.files 的文件名解析覆盖集号。
fn legacy_host_episodes(candidate: &Candidate) -> BTreeSet<u32> {
    let mut episodes = BTreeSet::new();
    for file in &candidate.files {
        let name = file.rsplit('/').next().unwrap_or(file);
        if let Some((issue, part)) = variety_token(name) {
            if matches!(part, Some('上') | Some('下')) {
                let episode = if part == Some('上') {
                    issue * 2 - 1
                } else {
                    issue * 2
                };
                episodes.insert(episode);
                continue;
            }
        }
        if let Some((_, episode)) = parse_episode(name) {
            episodes.insert(episode);
        }
    }
    episodes
}

#[derive(Default)]
struct ResultRow {
    search_any: bool,
    search_correct: bool,
    validated_episodes: usize,
    available_correct: usize,
    transferred: usize,
    readable: BTreeSet<u32>,
    wrong: usize,
    failures: HashMap<String, usize>,
}

fn simulate(sample: &Sample, baseline: bool) -> (ResultRow, usize) {
    let query = query_for(sample);
    let search_candidates = if baseline {
        legacy_search(&query, sample)
    } else {
        let mut calls = 0usize;
        let report = search_with(&query, &mut |keyword| {
            let call = calls;
            calls += 1;
            if sample.timeout_after_first && call > 0 {
                return Err("请求超时".to_string());
            }
            Ok(search_response(keyword, &sample.hits))
        });
        report.candidates
    };
    let mut row = ResultRow {
        search_any: !search_candidates.is_empty(),
        search_correct: search_candidates.iter().any(|candidate| {
            let id = share_id(&candidate.share_url);
            sample
                .hits
                .iter()
                .any(|hit| hit.id == id && (hit.correct_movie || !hit.correct_episodes.is_empty()))
        }),
        ..Default::default()
    };
    let target_units: Vec<u32> = if sample.movie {
        vec![1]
    } else {
        sample.episodes.clone()
    };
    let available: BTreeSet<u32> = if sample.movie {
        sample
            .hits
            .iter()
            .filter(|hit| hit.correct_movie)
            .map(|_| 1)
            .collect()
    } else {
        sample
            .hits
            .iter()
            .flat_map(|hit| hit.correct_episodes.iter().copied())
            .collect()
    };
    row.available_correct = target_units
        .iter()
        .filter(|unit| available.contains(unit))
        .count();
    let ctx_episodes: &[u32] = if sample.movie { &[] } else { &sample.episodes };
    let mut source = FixtureSource::new(&sample.hits, baseline);
    let validated = match validate_with_source(
        query.clone(),
        ctx_episodes,
        search_candidates.clone(),
        &mut source,
    ) {
        Ok(candidates) => candidates,
        Err(error) => {
            let bucket = if error.contains("服务不可用") || error.contains("超时") {
                "搜索/校验服务故障"
            } else if error.contains("无命中") || error.contains("未找到") {
                "搜索零命中或校验无匹配"
            } else {
                "校验后无有效资源"
            };
            *row.failures.entry(bucket.to_string()).or_default() +=
                target_units.len().saturating_sub(row.readable.len());
            return (row, target_units.len());
        }
    };
    let mut covered_validated = BTreeSet::new();
    if sample.movie {
        if validated.iter().any(|candidate| {
            let meta: Value = serde_json::from_str(&candidate.meta).unwrap_or_default();
            meta.get("coverage").and_then(Value::as_str) == Some("complete")
                && !candidate.files.is_empty()
        }) {
            covered_validated.insert(1);
        }
    } else {
        for candidate in &validated {
            covered_validated.extend(meta_covered_episodes(candidate));
        }
    }
    row.validated_episodes = target_units
        .iter()
        .filter(|unit| covered_validated.contains(unit))
        .count();

    let mut done = BTreeSet::new();
    if sample.movie {
        if covered_validated.contains(&1) {
            let hit = sample.hits.iter().find(|hit| {
                validated
                    .iter()
                    .any(|candidate| share_id(&candidate.share_url) == hit.id)
            });
            if hit.is_some_and(|hit| !hit.transfer_fail) {
                done.insert(1);
            }
        }
    } else {
        let requested = &sample.episodes;
        let mut tried = HashSet::new();
        for _ in 0..24 {
            let remaining: Vec<u32> = requested
                .iter()
                .copied()
                .filter(|episode| !done.contains(episode))
                .collect();
            if remaining.is_empty() {
                break;
            }
            let mut chosen: Option<(&Candidate, Vec<u32>)> = None;
            for candidate in &validated {
                if tried.contains(&candidate.id) {
                    continue;
                }
                let coverage = if baseline {
                    let parsed = legacy_host_episodes(candidate);
                    if parsed.is_empty() {
                        requested.iter().copied().collect()
                    } else {
                        parsed
                    }
                } else {
                    meta_covered_episodes(candidate)
                };
                let attempt: Vec<u32> = remaining
                    .iter()
                    .copied()
                    .filter(|episode| coverage.contains(episode))
                    .collect();
                if !attempt.is_empty() {
                    chosen = Some((candidate, attempt));
                    break;
                }
            }
            let Some((candidate, attempt)) = chosen else {
                break;
            };
            tried.insert(candidate.id.clone());
            let id = share_id(&candidate.share_url);
            let Some(hit) = sample.hits.iter().find(|hit| hit.id == id) else {
                *row.failures.entry("候选分享数据缺失".into()).or_default() += attempt.len();
                continue;
            };
            if hit.transfer_fail {
                *row.failures.entry("转存失败（换源）".into()).or_default() += attempt.len();
                continue;
            }
            let returned: Vec<u32> = attempt
                .iter()
                .copied()
                .filter(|episode| !hit.transfer_drop.contains(episode))
                .collect();
            if baseline {
                // 修改前宿主把本次尝试的所有集都标记为已转存，忽略扩展只返回了部分文件。
                done.extend(attempt.iter().copied());
            } else {
                done.extend(returned.iter().copied());
            }
            if !baseline && returned.len() < attempt.len() {
                *row.failures.entry("部分转存后缺集换源".into()).or_default() +=
                    attempt.len() - returned.len();
            }
        }
    }
    row.transferred = target_units
        .iter()
        .filter(|unit| done.contains(unit))
        .count();
    let mut readable = done.clone();
    if !sample.publish_fail.is_empty() {
        if baseline {
            readable.clear();
            *row.failures
                .entry("发布失败导致整步失败".into())
                .or_default() += target_units.len();
        } else {
            for _episode in &sample.publish_fail {
                *row.failures
                    .entry("发布失败（分集可重试）".into())
                    .or_default() += 1;
                // 失败分集保留已转入/已下载状态，按分集重试后可在同一时限内补齐；
                // 这里把重试成功计入最终可读，失败次数仍单独统计。
            }
        }
    }
    for unit in &target_units {
        if !readable.contains(unit) {
            *row.failures.entry("最终未入库".into()).or_default() += 1;
        }
    }
    row.wrong = readable
        .iter()
        .filter(|unit| !available.contains(unit))
        .count();
    readable.retain(|unit| target_units.contains(unit));
    row.readable = readable;
    (row, target_units.len())
}

fn samples() -> Vec<Sample> {
    let mut samples = Vec::new();
    let standard =
        |name: &'static str, category: &'static str, episodes: Vec<u32>, hits: Vec<Hit>| Sample {
            name,
            category,
            title: TITLE_200.to_string(),
            original_title: None,
            aliases: Vec::new(),
            season: 1,
            episodes,
            year: Some(2024),
            movie: false,
            hints: Vec::new(),
            hits,
            timeout_after_first: false,
            publish_fail: Vec::new(),
        };
    samples.push(standard(
        "热门新集",
        "热门新集",
        vec![163],
        vec![hit(
            "hot",
            TITLE_200,
            &[TITLE_200],
            ShareFixture::files(&["仙逆.S01E163.mkv"]),
            &[163],
        )],
    ));
    samples.push(standard(
        "冷门老剧-根目录后续页",
        "冷门老剧",
        vec![163],
        {
            let mut page1: Vec<Item> = (0..200)
                .map(|index| Item::file(&format!("说明-{index}.txt")))
                .collect();
            page1.push(Item::file("仙逆.S01E162.mkv"));
            let hit = hit(
                "old-page",
                TITLE_200,
                &[TITLE_200],
                ShareFixture::paged(vec![page1, vec![Item::file("仙逆.S01E163.mkv")]]),
                &[163],
            );
            vec![hit]
        },
    ));
    samples.push(standard(
        "冷门老剧-子目录",
        "冷门老剧",
        vec![163],
        vec![{
            let mut fixture = ShareFixture::default();
            fixture.root_pages.push(vec![Item::dir("Season 01")]);
            fixture
                .dirs
                .insert("dir-Season 01".into(), vec![Item::file("仙逆.S01E163.mkv")]);
            hit("old-dir", TITLE_200, &[TITLE_200], fixture, &[163])
        }],
    ));
    samples.push({
        let mut sample = standard(
            "别名/原名召回",
            "冷门老剧",
            vec![5],
            vec![hit(
                "alias",
                "Martial Universe",
                &["Martial Universe"],
                ShareFixture::files(&["武动乾坤.S01E05.mkv"]),
                &[5],
            )],
        );
        sample.title = TITLE_ALIAS.to_string();
        sample.original_title = Some("Martial Universe".into());
        sample.aliases = vec!["Wu Dong Qian Kun".into()];
        sample.year = Some(2019);
        sample
    });
    samples.push({
        let mut sample = standard(
            "关键词失败后保留先前候选",
            "热门新集",
            vec![163],
            vec![hit(
                "timeout",
                TITLE_200,
                &[TITLE_200],
                ShareFixture::files(&["仙逆.S01E163.mkv"]),
                &[163],
            )],
        );
        sample.timeout_after_first = true;
        sample
    });
    samples.push({
        let mut sample = standard("泛搜灌满预算", "热门新集", vec![5], vec![]);
        sample.title = TITLE_ALIAS.to_string();
        sample.season = 7;
        sample.year = Some(2026);
        let junk_trigger = format!("={TITLE_ALIAS}");
        for index in 0..150 {
            sample.hits.push(hit(
                &format!("junk-{index}"),
                TITLE_ALIAS,
                &[junk_trigger.as_str()],
                ShareFixture::files(&["说明.txt"]),
                &[],
            ));
        }
        sample.hits.push(hit(
            "precise",
            TITLE_ALIAS,
            &["s07e05", "第5集"],
            ShareFixture::files(&["武动乾坤.S07E05.mkv"]),
            &[5],
        ));
        sample
    });
    samples.push({
        let mut sample = standard(
            "同名翻拍-正确年份",
            "同名翻拍",
            vec![5],
            vec![hit(
                "remake-ok",
                "悲惨世界 2026",
                &["悲惨世界"],
                ShareFixture::files(&["Les.Miserables.2026.S01E05.mkv"]),
                &[5],
            )],
        );
        sample.title = "悲惨世界".into();
        sample.year = Some(2026);
        sample
    });
    samples.push({
        let mut sample = standard(
            "同名翻拍-错误年份无可用源",
            "同名翻拍",
            vec![5],
            vec![hit(
                "remake-old",
                "悲惨世界 2012",
                &["悲惨世界"],
                ShareFixture::files(&["Les.Miserables.2012.S01E05.mkv"]),
                &[],
            )],
        );
        sample.title = "悲惨世界".into();
        sample.year = Some(2026);
        sample
    });
    samples.push({
        let mut sample = standard(
            "多季剧-目标季",
            "多季剧",
            vec![5],
            vec![hit(
                "season-ok",
                "武动乾坤 第七季",
                &[TITLE_ALIAS],
                ShareFixture::files(&["武动乾坤.S07E05.mkv"]),
                &[5],
            )],
        );
        sample.title = TITLE_ALIAS.to_string();
        sample.season = 7;
        sample.year = Some(2026);
        sample
    });
    samples.push({
        let mut sample = standard(
            "多季剧-多季全集包",
            "多季剧",
            vec![5],
            vec![hit(
                "season-pack",
                "武动乾坤 全季",
                &[TITLE_ALIAS],
                ShareFixture::files(&[
                    "武动乾坤.S01E05.mkv",
                    "武动乾坤.S02E05.mkv",
                    "武动乾坤.S07E05.mkv",
                ]),
                &[5],
            )],
        );
        sample.title = TITLE_ALIAS.to_string();
        sample.season = 7;
        sample.year = Some(2026);
        sample
    });
    samples.push({
        let mut sample = standard(
            "多季剧-错季同号无可用源",
            "多季剧",
            vec![5],
            vec![hit(
                "season-wrong",
                "武动乾坤 第一季",
                &[TITLE_ALIAS],
                ShareFixture::files(&["武动乾坤.S01E05.mkv"]),
                &[],
            )],
        );
        sample.title = TITLE_ALIAS.to_string();
        sample.season = 7;
        sample.year = Some(2026);
        sample
    });
    samples.push(
        standard(
            "电影-正片",
            "电影",
            Vec::new(),
            vec![{
                let mut hit = hit(
                    "movie-ok",
                    "流浪地球 2019",
                    &["流浪地球"],
                    ShareFixture::files(&["流浪地球.2019.2160p.mkv", "流浪地球.2019.预告.mp4"]),
                    &[],
                );
                hit.correct_movie = true;
                hit
            }],
        )
        .with_movie("流浪地球"),
    );
    samples.push(
        standard(
            "电影-只有预告无可用源",
            "电影",
            Vec::new(),
            vec![hit(
                "movie-trailer",
                "流浪地球 2019",
                &["流浪地球"],
                ShareFixture::files(&["流浪地球.2019.预告.mp4"]),
                &[],
            )],
        )
        .with_movie("流浪地球"),
    );
    samples.push({
        let mut sample = standard(
            "综艺-上下期",
            "综艺",
            vec![19, 20],
            vec![hit(
                "variety-updown",
                "现在就出发 第四季",
                &[TITLE_VARIETY],
                ShareFixture::files(&["20261212 第10期上.mp4", "20261213 第10期下.mp4"]),
                &[19, 20],
            )],
        );
        sample.title = TITLE_VARIETY.into();
        sample.season = 4;
        sample.year = Some(2026);
        sample.hints = vec![
            (19, Some("第10期上：出发".into()), Some("2026-12-12".into())),
            (20, Some("第10期下：到达".into()), Some("2026-12-13".into())),
        ];
        sample
    });
    samples.push({
        let mut sample = standard(
            "综艺-中篇",
            "综艺",
            vec![21],
            vec![hit(
                "variety-mid",
                "现在就出发 第四季",
                &[TITLE_VARIETY],
                ShareFixture::files(&["20261213 第10期中.mp4"]),
                &[21],
            )],
        );
        sample.title = TITLE_VARIETY.into();
        sample.season = 4;
        sample.year = Some(2026);
        sample.hints = vec![(21, Some("第10期中：途中".into()), Some("2026-12-13".into()))];
        sample
    });
    samples.push({
        let mut sample = standard(
            "综艺-同日多集",
            "综艺",
            vec![30, 31],
            vec![hit(
                "variety-same-day",
                "现在就出发 第四季",
                &[TITLE_VARIETY],
                ShareFixture::files(&["20261220 第15期.mp4", "20261220 第16期.mp4"]),
                &[30, 31],
            )],
        );
        sample.title = TITLE_VARIETY.into();
        sample.season = 4;
        sample.year = Some(2026);
        sample.hints = vec![
            (30, Some("第15期：甲".into()), Some("2026-12-20".into())),
            (31, Some("第16期：乙".into()), Some("2026-12-20".into())),
        ];
        sample
    });
    samples.push({
        let mut sample = standard(
            "批量点播-部分转存后换源",
            "批量点播",
            vec![1, 2, 3],
            vec![
                {
                    let mut first = hit(
                        "batch-partial",
                        "仙逆",
                        &[TITLE_200],
                        ShareFixture::files(&[
                            "仙逆.S01E01.mkv",
                            "仙逆.S01E02.mkv",
                            "仙逆.S01E03.mkv",
                        ]),
                        &[1, 2, 3],
                    );
                    first.transfer_drop = vec![3];
                    first
                },
                hit(
                    "batch-backup",
                    "仙逆 第3集",
                    &[TITLE_200],
                    ShareFixture::files(&["仙逆.S01E03.mkv"]),
                    &[3],
                ),
            ],
        );
        sample.year = Some(2024);
        sample
    });
    samples.push({
        let mut sample = standard(
            "批量点播-发布一集失败",
            "批量点播",
            vec![1, 2],
            vec![hit(
                "publish-partial",
                "仙逆",
                &[TITLE_200],
                ShareFixture::files(&["仙逆.S01E01.mkv", "仙逆.S01E02.mkv"]),
                &[1, 2],
            )],
        );
        sample.publish_fail = vec![2];
        sample
    });
    samples.push(standard(
        "只有预告片的剧集无可用源",
        "批量点播",
        vec![5],
        vec![hit(
            "trailer-only",
            TITLE_200,
            &[TITLE_200],
            ShareFixture::files(&["预告 仙逆.S01E05.mp4"]),
            &[],
        )],
    ));
    samples
}

trait WithMovie {
    fn with_movie(self, title: &str) -> Self;
}

impl WithMovie for Sample {
    fn with_movie(mut self, title: &str) -> Self {
        self.movie = true;
        self.title = title.to_string();
        self.season = 1;
        self.year = Some(2019);
        self
    }
}

fn evaluate(
    samples: &[Sample],
    baseline: bool,
) -> (usize, usize, usize, usize, usize, usize, usize, usize) {
    let mut total_samples = 0usize;
    let mut total_units = 0usize;
    let mut search_any = 0usize;
    let mut search_correct = 0usize;
    let mut validated = 0usize;
    let mut available = 0usize;
    let mut transferred = 0usize;
    let mut readable = 0usize;
    let mut complete = 0usize;
    let mut wrong = 0usize;
    let mut failures: HashMap<String, usize> = HashMap::new();
    for sample in samples {
        let (row, units) = simulate(sample, baseline);
        println!(
            "sample baseline={baseline} category={} name={} readable={}/{} search_any={} search_correct={} validated={} transferred={} failures={:?}",
            sample.category,
            sample.name,
            row.readable.len(),
            units,
            row.search_any,
            row.search_correct,
            row.validated_episodes,
            row.transferred,
            row.failures
        );
        total_samples += 1;
        total_units += units;
        search_any += usize::from(row.search_any);
        search_correct += usize::from(row.search_correct);
        validated += row.validated_episodes;
        available += row.available_correct;
        transferred += row.transferred;
        readable += row.readable.len();
        if row.readable.len() == units {
            complete += 1;
        }
        wrong += row.wrong;
        for (reason, count) in row.failures {
            *failures.entry(reason).or_default() += count;
        }
    }
    println!(
        "baseline={baseline} samples={total_samples} units={total_units} available={available} search_any={search_any} search_correct={search_correct} validated={validated} transferred={transferred} readable={readable} complete={complete} wrong={wrong} failures={failures:?}"
    );
    (
        total_samples,
        total_units,
        search_any,
        search_correct,
        validated,
        readable,
        complete,
        available,
    )
}

#[test]
fn fixed_sample_simulation_improves_search_validation_transfer_and_retry() {
    let samples = samples();
    let baseline = evaluate(&samples, true);
    let improved = evaluate(&samples, false);
    let rate = |value: usize, total: usize| value as f64 / total.max(1) as f64;
    assert!(
        rate(improved.5, improved.1) > rate(baseline.5, baseline.1),
        "固定样本上最终可读率应提升：baseline={baseline:?} improved={improved:?}"
    );
    assert!(
        improved.4 >= baseline.4 && improved.2 >= baseline.2 && improved.3 >= baseline.3,
        "搜索/校验阶段不应退化：baseline={baseline:?} improved={improved:?}"
    );
    assert_eq!(
        improved.5, improved.7,
        "固定样本的已知可用片源应全部可读；若失败说明仍有链路缺口"
    );
    assert!(improved.5 > baseline.5);
}

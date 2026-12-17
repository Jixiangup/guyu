//! PanSou 网盘搜索源（search 扩展）。
//!
//! 接口依据旧实现（已删）的 main.rs：
//! - 搜索请求：`GET {base}/api/search?kw={title}&res=merge&src=all`（main.rs:595-602 原为 src=tg；服务器连不上 Telegram 时 tg 恒为空，所以改用 all），
//!   启用认证时携带 `Authorization: Bearer <token>`（main.rs:600-602）；
//! - 结果解析：`merged_by_type.<网盘类型>[]`，条目字段 url/password/note/datetime/source
//!   （main.rs:1092-1112），note 与片名用 matches_title 过滤（main.rs:394-403）；
//! - 夸克分享链接校验与提取码拼接与 legacy `quark.rs:100-114` 的 share_url 一致。
//! 登录：`POST {base}/api/auth/login`（PanSou 认证 API，legacy README.md:80 引用），
//! 请求体 `{"username","password"}`，响应 `{"token":...}`。
//!
//! 本扩展为同步纯逻辑：网络一律走宿主注入的 `http.fetch`，环境配置经 `kv` 读取。

use guyu_extension_api as guyu;

use guyu::abi::types::{Candidate, MediaKind, SearchQuery, StepOutput};

use guyu::abi::{http, kv};
use guyu::{CallContext, StepInput, StepResult};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use url::Url;

struct Component;

#[cfg(target_arch = "wasm32")]
fn log_info(message: &str) {
    guyu::abi::log::info(message);
}

#[cfg(not(target_arch = "wasm32"))]
fn log_info(_message: &str) {}

#[cfg(target_arch = "wasm32")]
fn log_warn(message: &str) {
    guyu::abi::log::warn(message);
}

#[cfg(not(target_arch = "wasm32"))]
fn log_warn(_message: &str) {}

/// 单次搜索保留的候选上限。候选池要足够大，校验阶段才有机会跨分享凑齐多集；
/// 每个候选只是一条链接，真正昂贵的目录盘点由 validator 分预算控制。
const MAX_CANDIDATES: usize = 120;

/// 读取宿主注入的环境变量（manifest 的 env_keys 声明过才会注入）
fn env_get(key: &str) -> Option<String> {
    kv::get(&format!("env/{key}")).filter(|v| !v.trim().is_empty())
}

/// 与 legacy main.rs:394-403 的 matches_title 对齐：规范化后包含匹配
pub fn matches_title(text: &str, title: &str) -> bool {
    let normal = |value: &str| {
        value
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    normal(text).contains(&normal(title))
}

/// 与 legacy quark.rs:100-114 的 share_url 对齐：只接受 pan.quark.cn 的 https 分享链接
pub fn share_url(input: &str) -> Option<Url> {
    let input = input.trim_end_matches([')', ']', '。', '，', '>']);
    let url = Url::parse(input).ok()?;
    let id = url.path().strip_prefix("/s/")?;
    (url.scheme() == "https"
        && url.host_str() == Some("pan.quark.cn")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')))
    .then_some(url)
}

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(detail) => format!("请求被宿主拒绝:{detail}"),
        http::HttpError::Transport(detail) => format!("网络错误:{detail}"),
        http::HttpError::Timeout => "请求超时".to_string(),
    }
}

/// PanSou 登录：`POST {base}/api/auth/login` → `{"token":...}`（认证留空则调用方跳过）
fn pansou_login(base: &str, user: &str, password: &str) -> Result<String, String> {
    let body = json!({ "username": user, "password": password }).to_string();
    let req = http::HttpRequest {
        method: "POST".to_string(),
        url: format!("{}/api/auth/login", base.trim_end_matches('/')),
        headers: vec![("Content-Type".to_string(), "application/json".to_string())],
        body: Some(body.into_bytes()),
        timeout_ms: Some(10_000),
    };
    let resp = http::fetch(&req).map_err(|e| format!("PanSou 登录失败:{}", http_error(e)))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("PanSou 登录失败(HTTP {})", resp.status));
    }
    let parsed: Value =
        serde_json::from_slice(&resp.body).map_err(|_| "PanSou 登录响应格式错误".to_string())?;
    parsed
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| "PanSou 登录响应缺少 token".to_string())
}

/// PanSou 搜索：legacy main.rs:595-602 的 `GET /api/search?kw&res=merge&src=all`
fn pansou_search(base: &str, token: Option<&str>, title: &str) -> Result<Value, String> {
    let mut url = Url::parse(&format!("{}/api/search", base.trim_end_matches('/')))
        .map_err(|_| "PANSOU_BASE_URL 无效".to_string())?;
    url.query_pairs_mut()
        .append_pair("kw", title)
        .append_pair("res", "merge")
        .append_pair("src", "all");
    let mut headers = Vec::new();
    if let Some(token) = token {
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    let req = http::HttpRequest {
        method: "GET".to_string(),
        url: url.to_string(),
        headers,
        body: None,
        timeout_ms: Some(30_000),
    };
    let resp = http::fetch(&req).map_err(|e| format!("PanSou 查询失败:{}", http_error(e)))?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("PanSou 查询失败(HTTP {})", resp.status));
    }
    serde_json::from_slice(&resp.body).map_err(|_| "PanSou 结果格式错误".to_string())
}

/// 把 PanSou 响应归一化成（网盘类型, 条目）列表。
/// 优先 `merged_by_type`（兼容 legacy main.rs:1093-1095 的 data 包裹）；
/// 为空时回退 `results[].links`（note 用 work_title / 消息 title 兜底）。
pub fn entries_of(root: &Value) -> Vec<(String, Value)> {
    let merged = root
        .get("data")
        .and_then(|d| d.get("merged_by_type"))
        .or_else(|| root.get("merged_by_type"));
    if let Some(map) = merged.and_then(Value::as_object) {
        let mut pairs = Vec::new();
        for (disk_type, list) in map {
            if let Some(arr) = list.as_array() {
                for entry in arr {
                    pairs.push((disk_type.clone(), entry.clone()));
                }
            }
        }
        if !pairs.is_empty() {
            return pairs;
        }
    }
    let mut pairs = Vec::new();
    for res in root
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let msg_title = res.get("title").and_then(Value::as_str).unwrap_or_default();
        let msg_datetime = res
            .get("datetime")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for link in res
            .get("links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let disk_type = link
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("others")
                .to_string();
            let work_title = link
                .get("work_title")
                .and_then(Value::as_str)
                .unwrap_or(msg_title);
            let mut entry = link.clone();
            if let Some(obj) = entry.as_object_mut() {
                if !obj.contains_key("note") {
                    obj.insert("note".to_string(), Value::String(work_title.to_string()));
                }
                if !obj.contains_key("datetime") && !msg_datetime.is_empty() {
                    obj.insert(
                        "datetime".to_string(),
                        Value::String(msg_datetime.to_string()),
                    );
                }
            }
            pairs.push((disk_type, entry));
        }
    }
    pairs
}

pub fn is_full(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["全集", "合集", "全季", "完整", "full"]
        .iter()
        .any(|k| lower.contains(k))
}

/// 中文季号（1–99）：搜索结果里的分享标题常写「第四季」而不是「第4季」，
/// 两种写法都要查，否则会漏掉同一部作品的部分来源。
pub fn chinese_season(number: u32) -> Option<String> {
    const DIGITS: [&str; 10] = ["零", "一", "二", "三", "四", "五", "六", "七", "八", "九"];
    let text = match number {
        1..=9 => DIGITS[number as usize].to_string(),
        10 => "十".to_string(),
        11..=19 => format!("十{}", DIGITS[(number - 10) as usize]),
        20..=99 => {
            let tens = number / 10;
            let ones = number % 10;
            if ones == 0 {
                format!("{}十", DIGITS[tens as usize])
            } else {
                format!("{}十{}", DIGITS[tens as usize], DIGITS[ones as usize])
            }
        }
        _ => return None,
    };
    Some(text)
}

/// 除片名本身外还要查的季号写法。搜索结果标题里的季号和数字写法经常不一致。
pub fn season_queries(title: &str, season: Option<u32>) -> Vec<String> {
    let Some(season) = season.filter(|season| *season > 0) else {
        return Vec::new();
    };
    let mut queries = vec![format!("{title} 第{season}季")];
    if let Some(chinese) = chinese_season(season)
        && chinese != season.to_string()
    {
        queries.push(format!("{title} 第{chinese}季"));
    }
    queries
}

/// 带年份的查询。同名翻拍很多，年份往往是区分版本最便宜的信号。
pub fn year_queries(title: &str, year: Option<u32>) -> Vec<String> {
    year.map(|year| vec![format!("{title} {year}")])
        .unwrap_or_default()
}

/// 一条搜索请求：`title` 是核对 note 时允许匹配的片名（主人名、原名或可靠别名）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuerySpec {
    pub keyword: String,
    pub title: String,
    pub precise: bool,
}

fn episode_number(value: &Value) -> Option<u32> {
    value
        .as_u64()
        .or_else(|| value.get("number").and_then(Value::as_u64))
        .and_then(|number| u32::try_from(number).ok())
}

fn hint_part(name: &str) -> Option<(u32, Option<char>)> {
    let pattern = regex_like_variety(name)?;
    Some(pattern)
}

/// 解析综艺「第 N 期上/中/下」，不依赖额外依赖。
fn regex_like_variety(text: &str) -> Option<(u32, Option<char>)> {
    let mut rest = text;
    while let Some(start) = rest.find('第') {
        rest = &rest[start + '第'.len_utf8()..];
        let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            continue;
        }
        let after = &rest[digits.len()..];
        let after = after.trim_start();
        if !after.starts_with('期') {
            continue;
        }
        let episode = digits.parse::<u32>().ok()?;
        let after = after['期'.len_utf8()..].trim_start_matches(['（', '(', '-', '—', '_', ' ']);
        let part = after
            .chars()
            .next()
            .filter(|part| matches!(part, '上' | '中' | '下'));
        return Some((episode, part));
    }
    None
}

/// 生成有序、去重且有上限的查询计划。
///
/// 先查少量能直接命中具体集的高价值写法（SxxExx、第N集、综艺期号），
/// 再查季/年份，最后才用泛片名兜底；名额和单次查询产出都有上限，
/// 泛搜不会挤掉后面尚未执行的精准查询。
pub fn query_plan(query: &SearchQuery) -> Vec<QuerySpec> {
    let params: Value = serde_json::from_str(&query.params).unwrap_or(Value::Null);
    let mut titles: Vec<String> = Vec::new();
    let mut push_title = |title: &str| {
        let title = title.trim();
        if !title.is_empty()
            && !titles
                .iter()
                .any(|existing| existing.eq_ignore_ascii_case(title))
        {
            titles.push(title.to_string());
        }
    };
    push_title(&query.title);
    if let Some(title) = params.get("media_title").and_then(Value::as_str) {
        push_title(title);
    }
    if let Some(title) = params.get("original_title").and_then(Value::as_str) {
        push_title(title);
    }
    for alias in params
        .get("aliases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        push_title(alias);
    }
    let title = titles.first().cloned().unwrap_or_default();
    if title.is_empty() {
        return Vec::new();
    }

    let mut hints = std::collections::BTreeMap::new();
    for episode in params
        .get("episodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(number) = episode_number(episode) {
            hints.insert(number, episode);
        }
    }
    let mut missing: Vec<u32> = params
        .get("missing_episodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(episode_number)
        .collect();
    if missing.is_empty() {
        missing.extend(hints.keys().copied());
    }
    if missing.is_empty() {
        missing.extend(query.episode);
    }
    missing.sort_unstable();
    missing.dedup();
    // 多集补搜一次只针对少量缺集发精准查询，避免把请求预算全花在少数集上。
    let episode_targets: Vec<u32> = missing.iter().copied().take(6).collect();
    let season = query.season.unwrap_or(1);

    let mut specs: Vec<QuerySpec> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push = |keyword: String, title: &str, precise: bool, specs: &mut Vec<QuerySpec>| {
        let keyword = keyword.split_whitespace().collect::<Vec<_>>().join(" ");
        if keyword.is_empty() || !seen.insert(keyword.to_ascii_lowercase()) {
            return;
        }
        specs.push(QuerySpec {
            keyword,
            title: title.to_string(),
            precise,
        });
    };

    let primary = titles.first().cloned().unwrap_or_default();
    for episode in &episode_targets {
        let hint = hints.get(episode);
        if let Some(name) = hint
            .and_then(|hint| hint.get("name"))
            .and_then(Value::as_str)
        {
            if let Some((issue, part)) = hint_part(name) {
                let base = format!("{primary} 第{issue}期");
                push(base.clone(), &primary, true, &mut specs);
                if let Some(part) = part {
                    push(format!("{base}{part}"), &primary, true, &mut specs);
                }
            }
        }
        if query.kind == MediaKind::Series {
            push(
                format!("{primary} S{season:02}E{episode:02}"),
                &primary,
                true,
                &mut specs,
            );
        }
        if hint_part(
            hint.and_then(|hint| hint.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(""),
        )
        .is_none()
        {
            push(
                format!("{primary} 第{episode}集"),
                &primary,
                true,
                &mut specs,
            );
        }
    }

    for title in &titles {
        for keyword in season_queries(title, query.season) {
            push(keyword, title, false, &mut specs);
        }
        if let Some(year) = query.year {
            push(format!("{title} {year}"), title, false, &mut specs);
            if let Some(season_text) = season_queries(title, query.season).first() {
                push(format!("{season_text} {year}"), title, false, &mut specs);
            }
        }
    }
    for title in &titles {
        push(title.clone(), title, false, &mut specs);
    }
    specs.truncate(MAX_QUERIES);
    specs
}

const MAX_QUERIES: usize = 10;
const MAX_GENERIC_PER_QUERY: usize = 60;

/// 一次搜索的完整统计：正常零命中与查询失败必须可以区分。
#[derive(Debug, Default)]
pub struct SearchReport {
    pub candidates: Vec<Candidate>,
    pub succeeded: usize,
    pub empty: Vec<String>,
    pub failed: Vec<(String, String)>,
    pub queries: usize,
}

impl SearchReport {
    pub fn failure_reason(&self) -> String {
        let detail = self
            .failed
            .iter()
            .map(|(keyword, reason)| format!("{keyword}:{reason}"))
            .collect::<Vec<_>>()
            .join("；");
        if self.queries > 0 && self.failed.len() == self.queries {
            format!(
                "PanSou 搜索服务不可用：{} 个查询全部失败（{}）",
                self.queries, detail
            )
        } else if !self.failed.is_empty() {
            format!(
                "PanSou 搜索无命中：{} 个查询成功但返回 0 条，{} 个查询失败（{}）",
                self.succeeded,
                self.failed.len(),
                detail
            )
        } else {
            format!(
                "PanSou 搜索无命中：{} 个查询均成功但返回 0 条",
                self.succeeded
            )
        }
    }
}

/// 执行查询计划。单条查询失败不会丢掉其它查询已经取得的候选。
pub fn search_with(
    query: &SearchQuery,
    fetch: &mut impl FnMut(&str) -> Result<Value, String>,
) -> SearchReport {
    let specs = query_plan(query);
    let mut report = SearchReport {
        queries: specs.len(),
        ..Default::default()
    };
    let mut seen = HashSet::new();
    let mut idx = 0u32;
    for spec in &specs {
        if report.candidates.len() >= MAX_CANDIDATES {
            break;
        }
        let result = match fetch(&spec.keyword) {
            Ok(result) => result,
            Err(error) => {
                log_warn(&format!(
                    "PanSou 查询失败，继续其它查询：{}（{error}）",
                    spec.keyword
                ));
                report.failed.push((spec.keyword.clone(), error));
                continue;
            }
        };
        let entries = entries_of(&result);
        if entries.is_empty() {
            report.empty.push(spec.keyword.clone());
            report.succeeded += 1;
            continue;
        }
        report.succeeded += 1;
        let cap = if spec.precise {
            MAX_CANDIDATES
        } else {
            MAX_GENERIC_PER_QUERY
        };
        let mut added = 0usize;
        for (disk_type, entry) in entries {
            if report.candidates.len() >= MAX_CANDIDATES || added >= cap {
                break;
            }
            if disk_type != "quark" {
                continue;
            }
            let note = entry
                .get("note")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let matched_title = if note.trim().is_empty() {
                spec.title.clone()
            } else {
                let mut matched = None;
                // 主人名、原名和别名都可能出现在分享摘要里。
                for title in [query.title.as_str(), spec.title.as_str()] {
                    if matches_title(note, title) {
                        matched = Some(title.to_string());
                        break;
                    }
                }
                if matched.is_none() {
                    if let Ok(params) = serde_json::from_str::<Value>(&query.params)
                        && let Some(original) = params.get("original_title").and_then(Value::as_str)
                        && matches_title(note, original)
                    {
                        matched = Some(original.to_string());
                    }
                }
                let Some(title) = matched else {
                    continue;
                };
                title
            };
            if let Some(candidate) = entry_candidate(&mut idx, &disk_type, &entry, &matched_title)
                && seen.insert(candidate.share_url.clone())
            {
                report.candidates.push(candidate);
                added += 1;
            }
        }
    }
    report
}

/// 单个条目 → Candidate。字段缺失时不 panic，直接跳过或留空。
pub fn entry_candidate(
    idx: &mut u32,
    disk_type: &str,
    entry: &Value,
    query_title: &str,
) -> Option<Candidate> {
    let raw_url = entry.get("url")?.as_str()?.trim();
    if raw_url.is_empty() {
        return None;
    }
    let note = entry
        .get("note")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // legacy main.rs:1100-1101：note 与片名不匹配的条目跳过
    if !note.is_empty() && !matches_title(note, query_title) {
        return None;
    }
    let password = entry
        .get("password")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let source = entry
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let base_title = if note.is_empty() { query_title } else { note };

    // 夸克：校验并规范化分享链接（缺提取码时拼 pwd，同 legacy main.rs:1104-1108）；
    // 其它网盘：保留原始链接，title 带来源。
    let (share, title) = if disk_type == "quark" {
        let mut url = share_url(raw_url)?;
        if !password.is_empty() && !url.query_pairs().any(|(field, _)| field == "pwd") {
            url.query_pairs_mut().append_pair("pwd", password);
        }
        (url.to_string(), base_title.to_string())
    } else {
        if !raw_url.starts_with("http://") && !raw_url.starts_with("https://") {
            return None;
        }
        let with_source = if source.is_empty() {
            format!("{base_title}({disk_type}网盘)")
        } else {
            format!("{base_title}({disk_type}网盘·{source})")
        };
        (raw_url.to_string(), with_source)
    };

    // meta：响应里有什么存什么，再补充计算字段
    let mut meta: Map<String, Value> = match entry.as_object() {
        Some(obj) => obj.clone(),
        None => Map::new(),
    };
    meta.insert(
        "disk_type".to_string(),
        Value::String(disk_type.to_string()),
    );
    // 分享者：优先响应自带的 sharer/owner/author，否则从 source 去掉 tg:/plugin: 前缀
    let sharer = entry
        .get("sharer")
        .or_else(|| entry.get("owner"))
        .or_else(|| entry.get("author"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            source
                .split_once(':')
                .map(|(_, name)| name)
                .unwrap_or(source)
        });
    if !sharer.is_empty() {
        meta.insert("sharer".to_string(), Value::String(sharer.to_string()));
    }
    meta.insert(
        "full".to_string(),
        Value::Bool(is_full(note) || is_full(base_title)),
    );

    // size：响应里有数字（或数字字符串）则填
    let size = ["size", "file_size", "size_bytes"]
        .iter()
        .find_map(|key| match entry.get(key) {
            Some(Value::Number(n)) => n.as_u64(),
            Some(Value::String(s)) => s.trim().parse::<u64>().ok(),
            _ => None,
        });
    // files：响应有文件名列表则填
    let files = entry
        .get("files")
        .or_else(|| entry.get("file_names"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    *idx += 1;
    Some(Candidate {
        id: format!("c{idx}"),
        title,
        share_url: share,
        source: "pansou".to_string(),
        size,
        files,
        meta: Value::Object(meta).to_string(),
    })
}

fn connection() -> Result<(String, Option<String>), String> {
    let base = env_get("PANSOU_BASE_URL").ok_or_else(|| "未配置 PANSOU_BASE_URL".to_string())?;
    if !base.starts_with("http://") && !base.starts_with("https://") {
        return Err("PANSOU_BASE_URL 必须是 http(s) 地址".to_string());
    }
    let user = env_get("PANSOU_USER");
    let password = env_get("PANSOU_PASSWORD");
    // 认证可留空：用户名或密码缺失时跳过登录（与 legacy PANSOU_TOKEN 选填一致）
    let token = match (user, password) {
        (Some(user), Some(password)) => Some(pansou_login(&base, &user, &password)?),
        _ => None,
    };
    Ok((base, token))
}

fn perform_search(query: SearchQuery) -> Result<Vec<Candidate>, String> {
    let (base, token) = connection()?;
    let title = query.title.trim();
    if title.is_empty() {
        return Err("搜索标题为空".to_string());
    }
    let report = search_with(&query, &mut |keyword| {
        pansou_search(&base, token.as_deref(), keyword)
    });
    log_info(&format!(
        "PanSou 搜索 {title}：{} 个查询，成功 {}（其中零命中 {}），失败 {}，得到 {} 个候选",
        report.queries,
        report.succeeded,
        report.empty.len(),
        report.failed.len(),
        report.candidates.len()
    ));
    if report.candidates.is_empty() {
        return Err(report.failure_reason());
    }
    if !report.failed.is_empty() {
        log_warn(&format!(
            "PanSou 部分查询失败，仍使用其它查询的 {} 个候选：{}",
            report.candidates.len(),
            report.failure_reason()
        ));
    }
    Ok(report.candidates)
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Query(query) = input else {
            return Ok(StepResult::Failed("search-pansou 只接受 query".into()));
        };
        match perform_search(query) {
            Ok(items) => Ok(StepResult::Done(StepOutput::Candidates(items))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(&mut self, name: String, _ctx: CallContext) -> Result<String, String> {
        if name != "test-connection" {
            return Err(format!("search-pansou 没有动作 {name}"));
        }
        let (base, token) = connection()?;
        pansou_search(&base, token.as_deref(), "guyu")?;
        Ok("PanSou 连接成功".to_string())
    }
}

guyu::register_extension!(Component);

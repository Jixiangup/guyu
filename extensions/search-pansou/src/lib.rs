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

use guyu::abi::types::{Candidate, SearchQuery, StepOutput};

use guyu::abi::{http, kv, log};
use guyu::{CallContext, StepInput, StepResult};
use serde_json::{Map, Value, json};
use url::Url;

struct Component;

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
    let mut keywords = vec![title.to_string()];
    keywords.extend(season_queries(title, query.season));
    keywords.extend(year_queries(title, query.year));
    log::info(&format!(
        "PanSou 搜索:{title}（{} 种关键词）",
        keywords.len()
    ));

    let mut candidates = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut idx = 0u32;
    for keyword in keywords {
        let result = pansou_search(&base, token.as_deref(), &keyword)?;
        for (disk_type, entry) in entries_of(&result) {
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
            // 目前只有 transfer-quark 一个转存扩展，其它网盘的候选选中后必然转存失败，
            // 所以在这里丢掉，也免得它们占满候选上限。
            if disk_type != "quark" {
                continue;
            }
            // 用原始片名核对 note：季号关键词只是为了扩大召回，不改变匹配口径。
            if let Some(candidate) = entry_candidate(&mut idx, &disk_type, &entry, title)
                && seen.insert(candidate.share_url.clone())
            {
                candidates.push(candidate);
            }
        }
        if candidates.len() >= MAX_CANDIDATES {
            break;
        }
    }
    log::info(&format!(
        "PanSou 搜索 {title} 得到 {} 个候选",
        candidates.len()
    ));
    Ok(candidates)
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

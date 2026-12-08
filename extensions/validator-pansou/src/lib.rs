//! PanSou 候选校验（validator 扩展）：链接有效性检测 + 规则过滤 + 排序 + 去重。
//!
//! 规则：
//! a) `PANSOU_BASE_URL` 已配置时调用 PanSou 链接检测 API `POST /api/check/links`
//!    剔除 state=bad 的失效链接（API 不可用时跳过，不报错）；
//! b) 规则过滤：query.episode 为 Some(n) 时含第 n 集文件的候选排最前，其余在后；
//!    title/文件名含 sample/trailer/预告 的剔除；
//! c) 排序：全集标记优先 → 识别出的集数更多优先 → 文件大小降序；
//! d) 同 share_url 去重（保留排序靠前的那条）。
//!
//! 集号识别参考 crates/core/src/organizer.rs:85-127 的 episode_number 的简化移植，
//! 支持 S01E201、EP201、第201集、201.mkv 四种形式。
//! 本扩展为同步纯逻辑：网络一律走宿主注入的 `http.fetch`。

wit_bindgen::generate!({ path: "../../wit", world: "validator-extension" });

use std::{cmp::Reverse, collections::HashSet, path::Path, sync::LazyLock};

use guyu::abi::{http, kv, log};
use regex::Regex;
use serde_json::{Value, json};
use url::Url;

struct Component;

// —— 集号正则（与 organizer.rs:16-28 对齐）——
static SEASON_EPISODE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z0-9])S(\d{1,3})[ ._-]*E(\d{1,4})(?:$|[^a-z0-9])"));
static EPISODE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:第\s*(\d{1,4})\s*[集话話]|(?:^|[^a-z0-9])EP?[ ._-]*(\d{1,4})(?:$|[^a-z0-9]))",
    )
});
static BARE_EPISODE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^\s*(\d{1,4})(?:$|\s|[.\-_(\[])"));
static MULTI_EPISODE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:E\d{1,4}[ ._]*[-~至][ ._]*(?:E|S\d+E)?\d{1,4}|E\d{1,4}E\d{1,4}|第\s*\d{1,4}\s*[-~至]\s*\d{1,4}\s*[集话話])",
    )
});

/// 从文件名解析累计集号（organizer.rs:85-127 的简化移植，无法识别返回 None）
pub fn episode_number(name: &str) -> Option<u16> {
    let stem = Path::new(name).file_stem()?.to_str()?;
    let lower = stem.to_ascii_lowercase();
    if lower.contains("sample")
        || lower.contains("trailer")
        || stem.contains("预告")
        || stem.contains("花絮")
        || stem.contains("特别篇")
        || stem.contains("番外")
        || MULTI_EPISODE.as_ref().ok()?.is_match(stem)
    {
        return None;
    }
    if let Some(parts) = SEASON_EPISODE.as_ref().ok()?.captures(stem) {
        if parts.get(1)?.as_str().parse::<u16>().ok()? != 1 {
            return None;
        }
        return parts
            .get(2)?
            .as_str()
            .parse()
            .ok()
            .filter(|&value| value > 0);
    }
    if let Some(parts) = EPISODE.as_ref().ok()?.captures(stem) {
        return parts
            .get(1)
            .or_else(|| parts.get(2))?
            .as_str()
            .parse()
            .ok()
            .filter(|&value| value > 0);
    }
    BARE_EPISODE
        .as_ref()
        .ok()?
        .captures(stem)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
        .filter(|&value| value > 0 && value != 1080 && value != 2160)
}

fn env_get(key: &str) -> Option<String> {
    kv::get(&format!("env/{key}")).filter(|v| !v.trim().is_empty())
}

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(detail) => format!("请求被宿主拒绝:{detail}"),
        http::HttpError::Transport(detail) => format!("网络错误:{detail}"),
        http::HttpError::Timeout => "请求超时".to_string(),
    }
}

/// PanSou 登录（仅用于链接检测的认证；失败由调用方降级处理）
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

/// PanSou 链接检测 `POST /api/check/links`：返回 state=bad 的失效分享链接集合。
/// 只检测夸克链接；API 不可用/格式异常时返回空集合并记录日志（不报错）。
fn check_links(base: &str, token: Option<&str>, candidates: &[Candidate]) -> HashSet<String> {
    let items: Vec<Value> = candidates
        .iter()
        .filter_map(|c| {
            let url = Url::parse(&c.share_url).ok()?;
            (url.host_str() == Some("pan.quark.cn"))
                .then(|| json!({ "disk_type": "quark", "url": c.share_url }))
        })
        .collect();
    if items.is_empty() {
        return HashSet::new();
    }
    let mut headers = vec![("Content-Type".to_string(), "application/json".to_string())];
    if let Some(token) = token {
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    let req = http::HttpRequest {
        method: "POST".to_string(),
        url: format!("{}/api/check/links", base.trim_end_matches('/')),
        headers,
        body: Some(json!({ "items": items }).to_string().into_bytes()),
        timeout_ms: Some(30_000),
    };
    let resp = match http::fetch(&req) {
        Ok(resp) => resp,
        Err(error) => {
            log::warn(&format!("链接检测不可用,已跳过:{}", http_error(error)));
            return HashSet::new();
        }
    };
    if !(200..300).contains(&resp.status) {
        log::warn(&format!("链接检测返回 HTTP {},已跳过", resp.status));
        return HashSet::new();
    }
    let parsed: Value = match serde_json::from_slice(&resp.body) {
        Ok(parsed) => parsed,
        Err(_) => {
            log::warn("链接检测响应格式错误,已跳过");
            return HashSet::new();
        }
    };
    let mut bad = HashSet::new();
    for result in parsed
        .get("results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        // state=bad 表示链接失效；locked/unsupported/uncertain 保留
        if result.get("state").and_then(Value::as_str) == Some("bad")
            && let Some(url) = result.get("url").and_then(Value::as_str)
        {
            bad.insert(url.to_string());
        }
    }
    bad
}

pub fn is_noise(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.contains("sample") || lower.contains("trailer") || name.contains("预告")
}

pub fn contains_full_keyword(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["全集", "合集", "全季", "完整", "full"]
        .iter()
        .any(|k| lower.contains(k))
}

/// meta 全集标记（搜索扩展写入 meta.full=true）；其它来源按 note/title 关键词兜底
pub fn is_full(c: &Candidate) -> bool {
    if let Ok(meta) = serde_json::from_str::<Value>(&c.meta) {
        if meta.get("full").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        if let Some(note) = meta.get("note").and_then(Value::as_str)
            && contains_full_keyword(note)
        {
            return true;
        }
    }
    contains_full_keyword(&c.title)
}

/// 候选包含的集号集合（files 里识别；files 为空时用 title 兜底识别）
pub fn candidate_episodes(c: &Candidate) -> Vec<u16> {
    let mut episodes: Vec<u16> = c.files.iter().filter_map(|f| episode_number(f)).collect();
    if episodes.is_empty()
        && let Some(n) = episode_number(&c.title)
    {
        episodes.push(n);
    }
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

/// 排序键：episode 匹配优先 → 全集标记 → 集数更多 → 文件大小降序（stable，保持原顺序兜底）
pub fn rank(c: &Candidate, target: Option<u32>) -> (bool, bool, Reverse<usize>, Reverse<u64>) {
    let episodes = candidate_episodes(c);
    let has_target = target.is_some_and(|t| episodes.iter().any(|&n| n as u32 == t));
    (
        !has_target,
        !is_full(c),
        Reverse(episodes.len()),
        Reverse(c.size.unwrap_or(0)),
    )
}

/// 同 share_url 去重（保留先出现的，即排序靠前的那条）
pub fn dedup(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    candidates
        .into_iter()
        .filter(|c| seen.insert(c.share_url.clone()))
        .collect()
}

impl Guest for Component {
    fn validate(q: SearchQuery, candidates: Vec<Candidate>) -> Result<Vec<Candidate>, String> {
        // b) 规则过滤：title 是 sample/trailer/预告 的候选剔除；文件名是这些词的剔除
        let mut candidates: Vec<Candidate> = candidates
            .into_iter()
            .filter(|c| !is_noise(&c.title))
            .filter_map(|mut c| {
                let had_files = !c.files.is_empty();
                c.files.retain(|f| !is_noise(f));
                if had_files && c.files.is_empty() {
                    None
                } else {
                    Some(c)
                }
            })
            .collect();

        // a) 链接检测：PANSOU_BASE_URL 已配置时剔除失效链接（API 不可用时跳过）
        if let Some(base) = env_get("PANSOU_BASE_URL")
            && (base.starts_with("http://") || base.starts_with("https://"))
        {
            let token = match (env_get("PANSOU_USER"), env_get("PANSOU_PASSWORD")) {
                (Some(user), Some(password)) => match pansou_login(&base, &user, &password) {
                    Ok(token) => Some(token),
                    Err(error) => {
                        log::warn(&format!("PanSou 登录失败,链接检测将不带认证:{error}"));
                        None
                    }
                },
                _ => None,
            };
            let bad = check_links(&base, token.as_deref(), &candidates);
            if !bad.is_empty() {
                log::info(&format!("链接检测剔除 {} 个失效候选", bad.len()));
                candidates.retain(|c| !bad.contains(&c.share_url));
            }
        }

        // c) 排序：episode 匹配优先 → 全集/集数更多 → 大小降序
        let target = q.episode;
        candidates.sort_by_key(|c| rank(c, target));

        // d) 同 share_url 去重
        Ok(dedup(candidates))
    }
}

export!(Component);

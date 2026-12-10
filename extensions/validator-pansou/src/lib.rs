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
//! e) 指定了集号时，再逐个查看夸克分享的实际内容（分享详情接口不需要登录），
//!    只保留真的含有目标集文件的候选，并把命中的文件名写进 `files`。已经被清空或取消的分享、
//!    只有别的集的分享都会在这里被剔除，决策扩展不会再选到它们。查看次数与命中数量都有上限。
//!
//! 集号识别参考 crates/core/src/organizer.rs:85-127 的 episode_number 的简化移植，
//! 支持 S01E201、EP201、第201集、201.mkv 四种形式。
//! 本扩展为同步纯逻辑：网络一律走宿主注入的 `http.fetch`。

use guyu_extension_api as guyu;

use std::{cmp::Reverse, collections::HashSet, path::Path, sync::LazyLock};

use guyu::abi::types::{Candidate, SearchQuery, StepOutput};
use guyu::abi::{http, kv, log};
use guyu::{CallContext, StepInput, StepResult};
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

/// 最多查看内容的夸克分享数，以及凑够多少个命中就停止。每个分享要发几次请求，
/// 不设上限会拖慢点播；夸克限速时这些上限保证校验阶段有界结束。
const MAX_INSPECT: usize = 20;
const MAX_MATCHES: usize = 3;
/// 单个分享里最多进入的目录层数与列目录请求数。
const MAX_DEPTH: usize = 3;
const MAX_LISTINGS: usize = 10;
/// 一次校验里所有分享合计的列目录次数上限；用完保留未查验的候选，不再继续请求。
const MAX_TOTAL_LISTINGS: usize = 48;

/// 单个夸克响应允许解析的最大字节数；超出当作「暂时无法查看」保留候选，
/// 而不是硬啃超大 JSON（可能耗尽 wasm 燃料 trap）。
const MAX_QUARK_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

/// 夸克网盘 Web 接口。旧的 `drive-h.quark.cn` 分享接口已下线，官方 SDK 现在把
/// 分享详情代理到 `drive-pc.quark.cn`；这两个接口不需要登录态也能查看公开分享。
const QUARK_BASE: &str = "https://drive-pc.quark.cn";
const QUARK_SHARE_DETAIL: &str = "/1/clouddrive/share/sharepage/v2/detail";
const QUARK_SHARE_PAGE: &str = "/1/clouddrive/share/sharepage/detail";
const QUARK_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// 分享里的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareItem {
    pub fid: String,
    pub name: String,
    pub dir: bool,
}

/// 查看分享内容失败的两种性质：分享本身不可用（应剔除），和暂时没法判断（应保留）。
enum InspectError {
    Invalid(String),
    Unreachable(String),
}

/// 解析夸克分享链接 → (分享 id, 提取码)。不是 pan.quark.cn 的分享链接返回 `None`。
pub fn parse_quark_share(share_url: &str) -> Option<(String, String)> {
    let url = Url::parse(share_url.trim()).ok()?;
    if url.host_str() != Some("pan.quark.cn") {
        return None;
    }
    let mut segments = url.path_segments()?;
    if segments.next()? != "s" {
        return None;
    }
    let id = segments.next().filter(|id| !id.is_empty())?.to_string();
    let passcode = url
        .query_pairs()
        .find(|(key, _)| key == "pwd")
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default();
    Some((id, passcode))
}

/// 可直接入库的媒体文件（视频），或宿主能本地解压的单集压缩包（zip）。
fn is_video(name: &str) -> bool {
    matches!(
        Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("mkv" | "mp4" | "m4v" | "avi" | "mov" | "ts" | "m2ts" | "webm" | "zip")
    )
}

/// 条目里集号等于 `episode` 的视频文件名。
pub fn episode_files(items: &[ShareItem], episode: u32) -> Vec<String> {
    items
        .iter()
        .filter(|item| !item.dir && is_video(&item.name))
        .filter(|item| episode_number(&item.name).is_some_and(|n| u32::from(n) == episode))
        .map(|item| item.name.clone())
        .collect()
}

fn quark_json(method: &str, url: String, body: Option<Value>) -> Result<Value, InspectError> {
    let mut headers = vec![
        ("Referer".to_string(), "https://pan.quark.cn/".to_string()),
        ("Origin".to_string(), "https://pan.quark.cn".to_string()),
        ("User-Agent".to_string(), QUARK_UA.to_string()),
    ];
    if body.is_some() {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
    }
    let response = http::fetch(&http::HttpRequest {
        method: method.to_string(),
        url,
        headers,
        body: body.map(|value| value.to_string().into_bytes()),
        timeout_ms: Some(10_000),
    })
    .map_err(|error| InspectError::Unreachable(http_error(error)))?;
    if response.body.len() > MAX_QUARK_RESPONSE_BYTES {
        return Err(InspectError::Unreachable(format!(
            "响应过大（{} 字节），已跳过",
            response.body.len()
        )));
    }
    let value: Option<Value> = serde_json::from_slice(&response.body).ok();
    // 网盘接口把业务错误也放在 4xx/5xx 里，先按业务码判断分享是否真的不可用。
    if let Some(value) = &value
        && let Some(code) = value.get("code").and_then(Value::as_i64)
        && code != 0
    {
        let message = value
            .get("message")
            .or_else(|| value.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("");
        return Err(classify_quark_error(code, message));
    }
    if !(200..300).contains(&response.status) {
        // 没有业务码的 403/429/5xx 更像限速或风控：保留候选，下次再试。
        if response.status == 429 || response.status == 403 || response.status >= 500 {
            return Err(InspectError::Unreachable(format!(
                "HTTP {}（可能被限速，保留候选）",
                response.status
            )));
        }
        return Err(InspectError::Invalid(format!("HTTP {}", response.status)));
    }
    value.ok_or_else(|| InspectError::Unreachable("响应格式无法识别".to_string()))
}

/// 夸克分享的业务错误码：分享已失效、被封禁、不存在都是「不可用」，应剔除候选；
/// 其余未知错误保留候选，交给下一次校验或决策。
fn classify_quark_error(code: i64, message: &str) -> InspectError {
    let reason = format!("code={code} {message}");
    match code {
        // 410xx 是分享侧错误：不存在、已取消、被封禁、内容违规、参数错误。
        41000..=41099 | 14001 => InspectError::Invalid(reason),
        _ => InspectError::Unreachable(reason),
    }
}

/// 读取分享根目录：一次调用同时拿到 stoken 和顶层列表。
fn quark_share_detail(
    pwd_id: &str,
    passcode: &str,
) -> Result<(String, Vec<ShareItem>), InspectError> {
    let mut url = Url::parse(&format!("{QUARK_BASE}{QUARK_SHARE_DETAIL}"))
        .map_err(|_| InspectError::Unreachable("接口地址无效".to_string()))?;
    url.query_pairs_mut()
        .append_pair("pr", "ucpro")
        .append_pair("fr", "third");
    let value = quark_json(
        "POST",
        url.to_string(),
        Some(json!({
            "pwd_id": pwd_id,
            "passcode": passcode,
            "page": 1,
            "size": 200,
            "force": 0,
        })),
    )?;
    let stoken = value
        .pointer("/data/token_info/stoken")
        .and_then(Value::as_str)
        .filter(|stoken| !stoken.is_empty())
        .map(str::to_string)
        .ok_or_else(|| InspectError::Invalid("没有返回分享 token".to_string()))?;
    let items = parse_share_items(value.pointer("/data/detail_info/list"));
    Ok((stoken, items))
}

fn parse_share_items(list: Option<&Value>) -> Vec<ShareItem> {
    list.and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|entry| {
                    Some(ShareItem {
                        fid: entry.get("fid")?.as_str()?.to_string(),
                        name: entry.get("file_name")?.as_str()?.to_string(),
                        dir: entry.get("dir").and_then(Value::as_bool).unwrap_or(false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn quark_list(pwd_id: &str, stoken: &str, pdir_fid: &str) -> Result<Vec<ShareItem>, InspectError> {
    let mut items = Vec::new();
    for page in 1..=5 {
        let mut url = Url::parse(&format!("{QUARK_BASE}{QUARK_SHARE_PAGE}"))
            .map_err(|_| InspectError::Unreachable("接口地址无效".to_string()))?;
        url.query_pairs_mut()
            .append_pair("pr", "ucpro")
            .append_pair("fr", "third")
            .append_pair("pwd_id", pwd_id)
            .append_pair("stoken", stoken)
            .append_pair("pdir_fid", pdir_fid)
            .append_pair("force", "0")
            .append_pair("_page", &page.to_string())
            .append_pair("_size", "50")
            .append_pair("_fetch_total", "0")
            .append_pair("_fetch_share", "0");
        let value = quark_json("GET", url.to_string(), None)?;
        let list = parse_share_items(value.pointer("/data/list"));
        let count = list.len();
        items.extend(list);
        if count < 50 {
            break;
        }
    }
    Ok(items)
}

/// 在分享里按层查找目标集的文件；层数、单分享与全局限额三重封顶。
fn find_episode_files(
    pwd_id: &str,
    passcode: &str,
    episode: u32,
    total_listings: &mut usize,
) -> Result<Vec<String>, InspectError> {
    let (stoken, root) = quark_share_detail(pwd_id, passcode)?;
    let mut seen_any = !root.is_empty();
    let found = episode_files(&root, episode);
    if !found.is_empty() {
        return Ok(found);
    }

    let mut level: Vec<String> = root
        .into_iter()
        .filter(|item| item.dir)
        .map(|item| item.fid)
        .collect();
    let mut listings = 1;

    for _ in 1..MAX_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for fid in &level {
            if listings >= MAX_LISTINGS {
                return Ok(Vec::new());
            }
            if *total_listings >= MAX_TOTAL_LISTINGS {
                return Err(InspectError::Unreachable(
                    "校验查询预算用尽，保留候选".to_string(),
                ));
            }
            listings += 1;
            *total_listings += 1;
            let items = quark_list(pwd_id, &stoken, fid)?;
            seen_any |= !items.is_empty();
            let found = episode_files(&items, episode);
            if !found.is_empty() {
                return Ok(found);
            }
            next.extend(
                items
                    .into_iter()
                    .filter(|item| item.dir)
                    .map(|item| item.fid),
            );
        }
        level = next;
    }
    if seen_any {
        Ok(Vec::new())
    } else {
        Err(InspectError::Invalid("分享内没有任何文件".to_string()))
    }
}

/// 本地过滤：指定集号时剔除**明显不含**目标集的候选——
/// - 非夸克分享：当前转存链路（transfer-quark）只支持夸克，留着也走不下去；
/// - 能识别出集号（files 或 title）但都不等于目标集的候选，例如只含第 200 集的分享。
///   识别不出任何集号的保留（全集包/未知命名），交给后面的真实内容查看与决策扩展。
///
/// 纯函数不写日志（原生单测里没有宿主 log 实现），剔除统计由调用方记录。
pub fn local_episode_filter(candidates: Vec<Candidate>, target: u32) -> Vec<Candidate> {
    candidates
        .into_iter()
        .filter(|c| {
            if parse_quark_share(&c.share_url).is_none() {
                return false;
            }
            let episodes = candidate_episodes(c);
            episodes.is_empty() || episodes.iter().any(|&episode| u32::from(episode) == target)
        })
        .collect()
}

/// 一次内容查看的统计，用来解释「为什么一个候选都没留下」。
#[derive(Default)]
struct InspectSummary {
    inspected: usize,
    matched: usize,
    no_episode: usize,
    invalid: Vec<String>,
    unreachable: usize,
    unexamined: usize,
}

impl InspectSummary {
    fn failure_message(&self, episode: u32) -> String {
        let mut message = format!("候选校验后无有效资源：查看了 {} 个夸克分享", self.inspected);
        let mut details = Vec::new();
        if !self.invalid.is_empty() {
            let sample = self.invalid.iter().take(3).cloned().collect::<Vec<_>>();
            details.push(format!(
                "{} 个分享已失效或被取消（{}）",
                self.invalid.len(),
                sample.join("；")
            ));
        }
        if self.no_episode > 0 {
            details.push(format!("{} 个分享不含第 {episode} 集", self.no_episode));
        }
        if self.unreachable > 0 {
            details.push(format!("{} 个暂时无法查看", self.unreachable));
        }
        if !details.is_empty() {
            message.push('，');
            message.push_str(&details.join("，"));
        }
        if self.unexamined > 0 {
            message.push_str(&format!(
                "；另有 {} 个候选超出单次校验预算未检查",
                self.unexamined
            ));
        }
        message
    }
}

/// 只保留确实含有目标集文件的夸克候选，并把命中的文件名写进 `files`。
/// 不是夸克链接、或暂时查不了（网络问题）的候选原样保留，不替用户做判断。
fn inspect_candidates(
    candidates: Vec<Candidate>,
    episode: u32,
) -> (Vec<Candidate>, InspectSummary) {
    let mut kept = Vec::new();
    let mut summary = InspectSummary::default();
    let mut total_listings = 0usize;

    for (index, mut candidate) in candidates.into_iter().enumerate() {
        if summary.matched >= MAX_MATCHES {
            break;
        }
        let Some((pwd_id, passcode)) = parse_quark_share(&candidate.share_url) else {
            kept.push(candidate);
            continue;
        };
        if summary.inspected >= MAX_INSPECT {
            summary.unexamined = index;
            break;
        }
        summary.inspected += 1;

        match find_episode_files(&pwd_id, &passcode, episode, &mut total_listings) {
            Ok(files) if !files.is_empty() => {
                log::info(&format!(
                    "分享 {pwd_id} 含第 {episode} 集：{}",
                    files.join("、")
                ));
                candidate.files = files;
                summary.matched += 1;
                kept.push(candidate);
            }
            Ok(_) => {
                summary.no_episode += 1;
                log::info(&format!("分享 {pwd_id} 不含第 {episode} 集，已剔除"));
            }
            Err(InspectError::Invalid(reason)) => {
                summary.invalid.push(reason.clone());
                log::info(&format!("分享 {pwd_id} 不可用（{reason}），已剔除"));
            }
            Err(InspectError::Unreachable(reason)) => {
                summary.unreachable += 1;
                log::warn(&format!("分享 {pwd_id} 暂时无法查看（{reason}），保留候选"));
                kept.push(candidate);
            }
        }
    }
    log::info(&format!(
        "查看了 {} 个夸克分享，{} 个含第 {episode} 集",
        summary.inspected, summary.matched
    ));
    (kept, summary)
}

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

    // a2) 指定了集号时：先本地剔除明显不含该集的候选（非夸克/集号不匹配），
    //     再查看夸克分享的真实内容，只保留含该集的候选
    if let Some(target) = q.episode {
        let before = candidates.len();
        candidates = local_episode_filter(candidates, target);
        let dropped = before.saturating_sub(candidates.len());
        if dropped > 0 {
            log::info(&format!(
                "本地过滤剔除 {dropped} 个不含第 {target} 集的候选"
            ));
        }
        let (kept, summary) = inspect_candidates(candidates, target);
        if kept.is_empty() {
            return Err(summary.failure_message(target));
        }
        candidates = kept;
    }

    // c) 排序：episode 匹配优先 → 全集/集数更多 → 大小降序
    let target = q.episode;
    candidates.sort_by_key(|c| rank(c, target));

    // d) 同 share_url 去重
    Ok(dedup(candidates))
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Candidates(batch) = input else {
            return Ok(StepResult::Failed(
                "validator-pansou 只接受 candidates".into(),
            ));
        };
        match validate(batch.query, batch.items) {
            Ok(items) => Ok(StepResult::Done(StepOutput::Candidates(items))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }
}

guyu::register_extension!(Component);

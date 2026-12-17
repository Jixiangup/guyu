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
//! 集号识别按文件名的 `(季, 集)` 解析：`S07E03`、`第7季 第3集`、`第七季 03` 带季标记，
//! `第3集`、`EP3`、`03.mkv` 只有集号。任务目标季取 `SearchQuery.season.unwrap_or(1)`，
//! 带季标记但季不符的文件不算命中。
//! 本扩展为同步纯逻辑：网络一律走宿主注入的 `http.fetch`。

use guyu_extension_api as guyu;

use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, HashSet},
    path::Path,
    sync::LazyLock,
};

use guyu::abi::types::{Candidate, MediaKind, SearchQuery, StepOutput};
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
        // 综艺按「第 20 期」命名，电视剧按「第 20 集」；两种都要认。
        r"(?i)(?:第\s*(\d{1,4})\s*[集话話期]|(?:^|[^a-z0-9])EP?[ ._-]*(\d{1,4})(?:$|[^a-z0-9]))",
    )
});
/// 综艺的「第 10 期上 / 第 10 期下」。上下两集在元数据里可能是两个连续集号，
/// 例如《现在就出发》第 4 季：第 10 期上 = 第 19 集，第 10 期下 = 第 20 集。
static VARIETY_PART: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"第\s*(\d{1,4})\s*期\s*[（(\-—_\s]*([上中下])?"));
static BARE_EPISODE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^\s*(\d{1,4})(?:$|\s|[.\-_(\[])"));
static MULTI_EPISODE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:E\d{1,4}[ ._]*[-~至][ ._]*(?:E|S\d+E)?\d{1,4}|E\d{1,4}E\d{1,4}|第\s*\d{1,4}\s*[-~至]\s*\d{1,4}\s*[集话話期])",
    )
});
static SEASON_MARKER: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)第\s*([0-9]{1,3}|[零〇一二两三四五六七八九十]{1,3})\s*季|(?:^|[^a-z0-9])S(\d{1,3})(?:$|[^a-z0-9])",
    )
});
/// 标题/文件名里的年份。排除 `1920` 这类分辨率数字。
static YEAR: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?:19|20)\d{2}"));

/// 中文数字（只覆盖 1-99 会用到的字符）。
fn chinese_digit(character: char) -> Option<u32> {
    match character {
        '零' | '〇' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn parse_season_number(text: &str) -> Option<u32> {
    if let Ok(number) = text.parse::<u32>() {
        return (number > 0).then_some(number);
    }

    let mut total = 0u32;
    let mut pending: Option<u32> = None;
    for character in text.chars() {
        if character == '十' {
            let tens = pending.take().unwrap_or(1);
            total = total.checked_add(tens.checked_mul(10)?)?;
            continue;
        }
        if pending.is_some() {
            return None;
        }
        pending = Some(chinese_digit(character)?);
    }

    total
        .checked_add(pending.unwrap_or(0))
        .filter(|number| *number > 0)
}

fn parse_episode_number(text: &str) -> Option<u16> {
    let number = text.parse::<u32>().ok()?;
    u16::try_from(number).ok().filter(|number| *number > 0)
}

/// 从一段文本里找集号：先认「第N集」/「EPN」，再认开头或季标记后面的裸数字。
fn episode_in(text: &str) -> Option<u16> {
    if let Some(parts) = VARIETY_PART.as_ref().ok()?.captures(text) {
        let number = u32::from(parse_episode_number(parts.get(1)?.as_str())?);
        let episode = match parts.get(2).map(|part| part.as_str()) {
            Some("上") => number.checked_mul(2)?.checked_sub(1)?,
            Some("下") => number.checked_mul(2)?,
            // 上/中/下 三期拆分时绝对编号无法只看一个文件名确定；
            // 由宿主传入的集标题做 token 对齐，这里不瞎猜。
            Some("中") => return None,
            _ => number,
        };
        return u16::try_from(episode).ok().filter(|episode| *episode > 0);
    }
    if let Some(parts) = EPISODE.as_ref().ok()?.captures(text) {
        return parse_episode_number(parts.get(1).or_else(|| parts.get(2))?.as_str());
    }
    let parts = BARE_EPISODE.as_ref().ok()?.captures(text)?;
    parse_episode_number(parts.get(1)?.as_str())
        .filter(|episode| *episode != 1080 && *episode != 2160)
}

/// 综艺节目标题里的 `(期号, 上中下)`。用于把候选文件名和目标集的原始标题
/// 按同一套 token 对齐；不依赖每期固定拆几集。
pub fn variety_token(text: &str) -> Option<(u32, Option<char>)> {
    let parts = VARIETY_PART.as_ref().ok()?.captures(text)?;
    let number = parts.get(1)?.as_str().parse::<u32>().ok()?;
    let part = parts.get(2).and_then(|part| part.as_str().chars().next());
    Some((number, part))
}

/// 从文件名解析 `(季, 集)`：季可以没有标记（None）。
///
/// 带季标记时季号必须被核对：第七季的第 3 集不能当成第一季的第 3 集。
/// 多集文件与 sample/trailer/预告/花絮/特别篇/番外 一律返回 None。
pub fn parse_episode(name: &str) -> Option<(Option<u32>, u16)> {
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
        let season = parse_season_number(parts.get(1)?.as_str())?;
        let episode = parse_episode_number(parts.get(2)?.as_str())?;
        return Some((Some(season), episode));
    }

    let (season, remainder) = match SEASON_MARKER.as_ref().ok()?.captures(stem) {
        Some(parts) => {
            let raw = parts.get(1).or_else(|| parts.get(2))?.as_str();
            let season = parse_season_number(raw)?;
            (Some(season), &stem[parts.get(0)?.end()..])
        }
        None => (None, stem),
    };
    // 集号可能写在季标记前面（`第3集 S07`），季标记之后找不到时再整名找一次。
    let episode = episode_in(remainder).or_else(|| season.and_then(|_| episode_in(stem)))?;
    Some((season, episode))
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

/// 把集号压缩成区间文本，如 `[1, 2, 3, 7, 9, 10]` → `1-3、7、9-10`。
///
/// 失败信息里逐条罗列集号会很长，区间文本才能一眼看出「缺 5-12 集」。
pub fn format_episode_ranges(episodes: &[u32]) -> String {
    let mut sorted = episodes.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    let mut parts: Vec<String> = Vec::new();
    let mut iter = sorted.into_iter();
    let Some(first) = iter.next() else {
        return String::new();
    };
    let (mut start, mut end) = (first, first);
    for episode in iter {
        if episode == end + 1 {
            end = episode;
            continue;
        }
        parts.push(range_text(start, end));
        (start, end) = (episode, episode);
    }
    parts.push(range_text(start, end));
    parts.join("、")
}

fn range_text(start: u32, end: u32) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

fn episode_range_label(episodes: &[u32], season: Option<u32>) -> String {
    let ranges = format_episode_ranges(episodes);
    if ranges.is_empty() {
        "无".to_string()
    } else if let Some(season) = season {
        format!("第 {season} 季第 {ranges} 集")
    } else {
        format!("第 {ranges} 集")
    }
}

/// 候选里能识别出的 `(季, 集)`；files 里识别不到时用 title 兜底。
fn candidate_positions(c: &Candidate) -> Vec<(Option<u32>, u16)> {
    let mut positions: Vec<(Option<u32>, u16)> =
        c.files.iter().filter_map(|f| parse_episode(f)).collect();
    if positions.is_empty()
        && let Some(position) = parse_episode(&c.title)
    {
        positions.push(position);
    }
    positions.sort_unstable();
    positions.dedup();
    positions
}

/// 目标季下候选包含的集号集合（季标记缺失的文件算目标季）。
pub fn candidate_episodes(c: &Candidate, season: u32) -> Vec<u16> {
    let mut episodes: Vec<u16> = candidate_positions(c)
        .into_iter()
        .filter(|(file_season, _)| file_season.is_none_or(|file_season| file_season == season))
        .map(|(_, episode)| episode)
        .collect();
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

/// 候选标题里明确写出的季号。分享标题常写「现在就出发 第二季」，
/// 这类候选在盘点前就能判断与目标季无关，不必消耗网络预算。
pub fn candidate_title_season(candidate: &Candidate) -> Option<u32> {
    let parts = SEASON_MARKER.as_ref().ok()?.captures(&candidate.title)?;
    let raw = parts.get(1).or_else(|| parts.get(2))?.as_str();
    parse_season_number(raw)
}

/// 最多查看内容的夸克分享数。每个分享要发几次请求，不设上限会拖慢点播；
/// 夸克限速时这个上限保证校验阶段有界结束。多集任务需要跨分享凑覆盖，
/// 因此比单集任务留出更多余量。
const MAX_INSPECT: usize = 32;
/// 最多保留的候选数。覆盖已经凑齐时还会多留几条备选，供转存失败后换源。
const MAX_KEPT: usize = 12;
/// 单个分享里最多进入的目录层数与列目录请求数。
const MAX_DEPTH: usize = 3;
const MAX_LISTINGS: usize = 10;
/// 分享目录分页每页条数与最多翻页数；页数用尽仍是整页说明分页没读完。
const PAGE_SIZE: usize = 50;
const MAX_PAGES: usize = 5;
/// 一次校验里所有分享合计的列目录次数上限；用完保留未查验的候选，不再继续请求。
const MAX_TOTAL_LISTINGS: usize = 96;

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

/// 这次校验要确认的目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Targets {
    /// 只关心这一季的这些集号（多集任务按 `CallContext.episodes` 给出完整目标）。
    Episodes { season: u32, episodes: Vec<u32> },
    /// 电影：按分享里是否有可读视频文件校验。
    Movie,
    /// 没有目标集号，只做规则过滤与排序。
    Unspecified,
}

/// 目标集的原始标题与首播日期，来自宿主保存的媒体元数据。
///
/// 综艺的集号不能只按数字猜：有的节目一期拆成上/中/下，有的只有一期一集，
/// 还有的特辑临时多拆一段。用港台/元数据里的原始标题对齐文件名，才能把
/// 「第10期下」稳定对应到第 20 集，而不是假设每期固定两集。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeHint {
    pub name: Option<String>,
    pub air_date: Option<String>,
}

/// 分享内一个已确认属于某集的实际文件。
///
/// 文件名本身不能作为身份：同一分享的不同目录可能都有 `01.mp4`。`fid` 是分享内
/// 稳定的文件标识，`path` 是从分享根目录开始的相对路径，两者一起用于后续转存
/// 与下载阶段定位文件，避免同名文件串集。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedFile {
    pub fid: String,
    pub name: String,
    pub path: String,
}

/// 从 `SearchQuery.params` 读取宿主传来的目标集提示。
pub fn episode_hints(params: &str) -> BTreeMap<u32, EpisodeHint> {
    let value: Value = serde_json::from_str(params).unwrap_or(Value::Null);
    let mut hints = BTreeMap::new();
    for episode in value
        .get("episodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some(number) = episode.get("number").and_then(Value::as_u64) else {
            continue;
        };
        let Ok(number) = u32::try_from(number) else {
            continue;
        };
        let name = episode
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .map(str::to_string);
        let air_date = episode
            .get("air_date")
            .and_then(Value::as_str)
            .filter(|date| !date.trim().is_empty())
            .map(str::to_string);
        hints.insert(number, EpisodeHint { name, air_date });
    }
    hints
}

impl Targets {
    fn episodes(&self) -> &[u32] {
        match self {
            Targets::Episodes { episodes, .. } => episodes,
            Targets::Movie | Targets::Unspecified => &[],
        }
    }

    fn season(&self) -> Option<u32> {
        match self {
            Targets::Episodes { season, .. } => Some(*season),
            Targets::Movie | Targets::Unspecified => None,
        }
    }
}

/// 一次内容盘点的覆盖结论。
///
/// 只有检查范围完整（分页读完、目录到过、预算没耗尽）时才可能判定「缺集」；
/// 范围不完整一律是 [`Coverage::Unverified`]，保留已确认的集号，交给下一步再看。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coverage {
    /// 目标集全部命中。
    Complete,
    /// 命中一部分目标集，其余目标集已确认不在分享内。
    Partial,
    /// 检查范围完整，但一个目标集都没命中。
    Missing,
    /// 检查范围不完整，不能判定缺集。
    Unverified,
    /// 有可靠证据表明分享不可用。
    Invalid,
}

impl Coverage {
    /// 写入候选 `meta.coverage` 的稳定拼写。
    pub fn as_str(self) -> &'static str {
        match self {
            Coverage::Complete => "complete",
            Coverage::Partial => "partial",
            Coverage::Missing => "missing",
            Coverage::Unverified => "unverified",
            Coverage::Invalid => "invalid",
        }
    }

    /// 排序档位：验证过的完整覆盖优先，其次是部分覆盖，再次是待验证。
    pub fn rank(self) -> u8 {
        match self {
            Coverage::Complete => 0,
            Coverage::Partial => 1,
            Coverage::Unverified => 2,
            Coverage::Missing => 3,
            Coverage::Invalid => 4,
        }
    }
}

/// 分享不可用的可靠原因。只有拿到明确的分享侧证据才使用这些取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareFailure {
    /// 分享不存在、已失效或已被取消。
    Gone,
    /// 提取码错误或缺失。
    Passcode,
    /// 分享被限制访问（封禁、违规）。
    Restricted,
}

impl ShareFailure {
    /// 从夸克业务码推断可靠原因；证据不足返回 `None`（按待验证处理）。
    pub fn from_code(code: i64, message: &str) -> Option<Self> {
        if message.contains("提取码") || message.to_ascii_lowercase().contains("passcode") {
            return Some(ShareFailure::Passcode);
        }
        match code {
            // 分享不存在 / 地址失效 / 好友取消了分享。
            41006 | 41011 | 41012 | 14001 => Some(ShareFailure::Gone),
            // 分享者封禁、内容违规。
            41010 | 41031 => Some(ShareFailure::Restricted),
            // 其余 410xx 语义未确认：宁可待验证，也不判死链。
            _ => None,
        }
    }

    /// 用户可见的失败说明。
    pub fn label(self) -> &'static str {
        match self {
            ShareFailure::Gone => "分享已失效或被取消",
            ShareFailure::Passcode => "提取码有误",
            ShareFailure::Restricted => "分享访问受限",
        }
    }
}

/// 读取分享时的失败。`Invalid` 只用于有可靠证据的永久失败。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InspectError {
    /// 上游明确拒绝：分享不可用。
    Invalid(ShareFailure, String),
    /// 网络、限流、响应异常或预算耗尽：结论待验证。
    Temporary(String),
}

/// 一次盘点的结果。
#[derive(Debug, Clone)]
pub struct Inspection {
    pub coverage: Coverage,
    /// 每个已确认集号对应的文件名，按集号升序。
    pub episodes: BTreeMap<u32, Vec<String>>,
    /// 每个已确认集号对应的分享内文件条目（稳定 fid 与相对路径）。
    pub episode_entries: BTreeMap<u32, Vec<VerifiedFile>>,
    /// 电影或没有目标集号时命中的可读视频文件。
    pub files: Vec<String>,
    /// 电影目标命中的文件条目。
    pub file_entries: Vec<VerifiedFile>,
    /// 结论说明，写入候选 meta 与日志。
    pub detail: String,
}

impl Inspection {
    fn empty(coverage: Coverage, detail: impl Into<String>) -> Self {
        Self {
            coverage,
            episodes: BTreeMap::new(),
            episode_entries: BTreeMap::new(),
            files: Vec::new(),
            file_entries: Vec::new(),
            detail: detail.into(),
        }
    }

    fn covered_episodes(&self) -> Vec<u32> {
        self.episodes.keys().copied().collect()
    }
}

/// 一次校验共享的列目录预算。所有分享合计，用完即停止继续盘点。
#[derive(Debug, Clone)]
pub struct Budget {
    used: usize,
    limit: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            used: 0,
            limit: MAX_TOTAL_LISTINGS,
        }
    }
}

impl Budget {
    /// 用指定上限创建预算，测试用它复现「预算耗尽」。
    pub fn with_limit(limit: usize) -> Self {
        Self { used: 0, limit }
    }

    /// 已用掉多少次列目录。
    pub fn used(&self) -> usize {
        self.used
    }

    /// 是否还有列目录额度。
    pub fn has_left(&self) -> bool {
        self.used < self.limit
    }

    /// 申请一次列目录额度；没额度时返回 `false`。
    fn take(&mut self) -> bool {
        if self.used >= self.limit {
            return false;
        }
        self.used += 1;
        true
    }
}

/// 读取夸克 JSON 的注入点：正式构建走宿主 `http.fetch`，测试注入受控响应。
pub trait JsonSource {
    /// 发一次请求并解析 JSON。失败要区分「可靠永久失败」与「待验证」。
    fn fetch_json(
        &mut self,
        method: &str,
        url: String,
        body: Option<Value>,
    ) -> Result<Value, InspectError>;
}

/// 把夸克业务码映射成校验错误：只有可靠证据才判永久失败。
pub fn classify_business_error(code: i64, message: &str) -> InspectError {
    let detail = format!("code={code} {message}");
    match ShareFailure::from_code(code, message) {
        Some(failure) => InspectError::Invalid(failure, detail),
        None => InspectError::Temporary(detail),
    }
}

/// 正式构建的宿主 HTTP 实现。
pub struct HostHttp;

impl JsonSource for HostHttp {
    fn fetch_json(
        &mut self,
        method: &str,
        url: String,
        body: Option<Value>,
    ) -> Result<Value, InspectError> {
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
        .map_err(|error| InspectError::Temporary(http_error(error)))?;
        if response.body.len() > MAX_QUARK_RESPONSE_BYTES {
            return Err(InspectError::Temporary(format!(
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
            return Err(classify_business_error(code, message));
        }
        if !(200..300).contains(&response.status) {
            // 没有业务码的 403/429/5xx 更像限速或风控：待验证，稍后再看。
            return Err(InspectError::Temporary(format!(
                "HTTP {}（可能被限速）",
                response.status
            )));
        }
        value.ok_or_else(|| InspectError::Temporary("响应格式无法识别".to_string()))
    }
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

/// 可直接入库的直出视频文件，不含需要宿主解压的压缩包。
fn is_direct_video(name: &str) -> bool {
    matches!(
        Path::new(name)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref(),
        Some("mkv" | "mp4" | "m4v" | "avi" | "mov" | "ts" | "m2ts" | "webm")
    )
}

/// 可直接入库的媒体文件（视频），或宿主能本地解压的单集压缩包（zip）。
fn is_video(name: &str) -> bool {
    is_direct_video(name)
        || matches!(
            Path::new(name)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("zip")
        )
}

/// 把分页响应里的列表读成条目；缺少列表字段说明响应不可用，不能当成「空目录」。
fn parse_share_list(list: Option<&Value>, context: &str) -> Result<Vec<ShareItem>, InspectError> {
    let Some(list) = list.and_then(Value::as_array) else {
        return Err(InspectError::Temporary(format!(
            "{context}缺少文件列表，无法确认目录范围"
        )));
    };
    Ok(list
        .iter()
        .filter_map(|entry| {
            Some(ShareItem {
                fid: entry.get("fid")?.as_str()?.to_string(),
                name: entry.get("file_name")?.as_str()?.to_string(),
                dir: entry.get("dir").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect())
}

/// 根目录每页条数。分享详情接口支持分页；之前只读了第一页，根目录超过一页时
/// 后面的目标集会被误判为缺失。
const ROOT_PAGE_SIZE: usize = 200;

/// 分享根目录：同时拿到 stoken 与顶层列表，并读完根目录的所有页。
/// 返回 `(stoken, 条目, 分页是否读完)`。
fn load_share(
    source: &mut impl JsonSource,
    pwd_id: &str,
    passcode: &str,
) -> Result<(String, Vec<ShareItem>, bool), InspectError> {
    let mut url = Url::parse(&format!("{QUARK_BASE}{QUARK_SHARE_DETAIL}"))
        .map_err(|_| InspectError::Temporary("接口地址无效".to_string()))?;
    url.query_pairs_mut()
        .append_pair("pr", "ucpro")
        .append_pair("fr", "third");
    let mut stoken: Option<String> = None;
    let mut items = Vec::new();
    let mut complete = false;
    for page in 1..=MAX_PAGES {
        let value = source.fetch_json(
            "POST",
            url.to_string(),
            Some(json!({
                "pwd_id": pwd_id,
                "passcode": passcode,
                "page": page,
                "size": ROOT_PAGE_SIZE,
                "force": 0,
            })),
        )?;
        if stoken.is_none() {
            stoken = Some(
                value
                    .pointer("/data/token_info/stoken")
                    .and_then(Value::as_str)
                    .filter(|stoken| !stoken.is_empty())
                    .map(str::to_string)
                    .ok_or_else(|| {
                        // 没有 stoken 可能是提取码问题，也可能是服务端换了响应：按待验证处理。
                        InspectError::Temporary("分享详情里没有 stoken".to_string())
                    })?,
            );
        }
        let list = parse_share_list(value.pointer("/data/detail_info/list"), "分享根目录")?;
        let count = list.len();
        items.extend(list);
        if count < ROOT_PAGE_SIZE {
            complete = true;
            break;
        }
    }
    let stoken =
        stoken.ok_or_else(|| InspectError::Temporary("分享详情里没有 stoken".to_string()))?;
    Ok((stoken, items, complete))
}

/// 列一个分享目录的全部页。返回 `(条目, 分页是否读完)`。
fn load_dir(
    source: &mut impl JsonSource,
    pwd_id: &str,
    stoken: &str,
    pdir_fid: &str,
) -> Result<(Vec<ShareItem>, bool), InspectError> {
    let mut items = Vec::new();
    let mut previous_page: Option<Vec<(String, String, bool)>> = None;
    for page in 1..=MAX_PAGES {
        let mut url = Url::parse(&format!("{QUARK_BASE}{QUARK_SHARE_PAGE}"))
            .map_err(|_| InspectError::Temporary("接口地址无效".to_string()))?;
        url.query_pairs_mut()
            .append_pair("pr", "ucpro")
            .append_pair("fr", "third")
            .append_pair("pwd_id", pwd_id)
            .append_pair("stoken", stoken)
            .append_pair("pdir_fid", pdir_fid)
            .append_pair("force", "0")
            .append_pair("_page", &page.to_string())
            .append_pair("_size", &PAGE_SIZE.to_string())
            .append_pair("_fetch_total", "0")
            .append_pair("_fetch_share", "0");
        let value = source.fetch_json("GET", url.to_string(), None)?;
        let list = parse_share_list(value.pointer("/data/list"), "分享子目录")?;
        let snapshot: Vec<(String, String, bool)> = list
            .iter()
            .map(|item| (item.fid.clone(), item.name.clone(), item.dir))
            .collect();
        // 某些网关在页码越界时会重复返回上一页；同样的整页反复出现不能当成
        // 「还有很多页」或「已读完」，而是范围不完整。
        if page > 1 && previous_page.as_ref() == Some(&snapshot) {
            return Ok((items, false));
        }
        let count = list.len();
        let total = value
            .pointer("/data/total")
            .and_then(Value::as_u64)
            .or_else(|| value.get("total").and_then(Value::as_u64))
            .map(|total| total as usize);
        items.extend(list);
        previous_page = Some(snapshot);
        let reached_total = total.is_some_and(|total| items.len() >= total);
        if reached_total || (total.is_none() && count < PAGE_SIZE) {
            return Ok((items, true));
        }
    }
    // 页数用尽仍有整页数据：分页没读完，范围不完整。
    Ok((items, false))
}

/// 文件名里的播出日期，例如 `20261213` 或 `2026-12-13`，统一成 8 位数字。
fn file_air_date(name: &str) -> Option<String> {
    let mut digits = String::new();
    let mut result = None;
    for character in name.chars() {
        if character.is_ascii_digit() {
            digits.push(character);
            if digits.len() == 8 && result.is_none() {
                if digits.starts_with("19") || digits.starts_with("20") {
                    result = Some(digits.clone());
                }
                digits.clear();
            }
        } else {
            digits.clear();
        }
    }
    result
}

/// 文件与目标集之间的匹配证据强度：越大越可靠。
fn variety_match_strength(
    file: &str,
    episode: u32,
    episodes: &[u32],
    hints: &BTreeMap<u32, EpisodeHint>,
) -> Option<u8> {
    let hint = hints.get(&episode);
    let file_token = variety_token(file);
    if let (Some(file_token), Some(hint_name)) = (file_token, hint.and_then(|h| h.name.as_deref()))
        && let Some(target_token) = variety_token(hint_name)
    {
        if file_token != target_token {
            return None;
        }
        // 文件名明确写出同一期的同一段（上/中/下），这是最强证据。
        return Some(3);
    }

    let parsed = parse_episode(file).map(|(_, episode)| u32::from(episode));
    if parsed == Some(episode) {
        // 文件名里明确写着目标集号。
        return Some(2);
    }

    // 日期只能辅助：同一天有多集时，日期无法区分是哪一集。
    if let Some(compact) = file_air_date(file) {
        let same_date: Vec<u32> = episodes
            .iter()
            .copied()
            .filter(|number| {
                hints.get(number).is_some_and(|hint| {
                    hint.air_date.as_deref().is_some_and(|date| {
                        date.chars()
                            .filter(char::is_ascii_digit)
                            .collect::<String>()
                            == compact
                    })
                })
            })
            .collect();
        if same_date == [episode] {
            // 若目标集标题明确带期号/上下段，而文件没有任何期号证据，
            // 仅凭日期仍不足以排除同日另一集混在别的合辑里；这里只在文件
            // 没有明确冲突的期号时使用，留作弱证据。
            if hint
                .and_then(|h| h.name.as_deref())
                .and_then(variety_token)
                .is_none()
                || file_token.is_none()
            {
                return Some(1);
            }
        }
    }
    None
}

/// 在一批目标集里给单个文件找出唯一匹配的集号。
/// 强证据（期号上下段）优先于文件名集号，文件名集号优先于唯一日期。
fn match_file_to_episode(
    file: &str,
    episodes: &[u32],
    hints: &BTreeMap<u32, EpisodeHint>,
) -> Option<u32> {
    let mut scored: Vec<(u8, u32)> = episodes
        .iter()
        .filter_map(|episode| {
            variety_match_strength(file, *episode, episodes, hints).map(|score| (score, *episode))
        })
        .collect();
    if scored.is_empty() {
        return None;
    }
    scored.sort_unstable_by(|left, right| right.cmp(left));
    let best = scored.first()?.0;
    let mut winners: Vec<u32> = scored
        .iter()
        .filter(|(score, _)| *score == best)
        .map(|(_, episode)| *episode)
        .collect();
    winners.sort_unstable();
    winners.dedup();
    (winners.len() == 1).then_some(winners[0])
}

fn join_share_path(prefix: &str, name: &str) -> String {
    if prefix.is_empty() {
        name.to_string()
    } else {
        format!("{prefix}/{name}")
    }
}

fn path_season(prefix: &str) -> Option<u32> {
    for component in prefix.split('/').rev().filter(|part| !part.is_empty()) {
        if let Some(parts) = SEASON_MARKER.as_ref().ok()?.captures(component) {
            let raw = parts.get(1).or_else(|| parts.get(2))?.as_str();
            if let Some(season) = parse_season_number(raw) {
                return Some(season);
            }
        }
    }
    None
}

fn component_episode(
    component: &str,
    season: u32,
    episodes: &[u32],
    hints: &BTreeMap<u32, EpisodeHint>,
) -> Option<u32> {
    if let Some((Some(component_season), _)) = parse_episode(component)
        && component_season != season
    {
        return None;
    }
    match_file_to_episode(component, episodes, hints)
}

/// 先按文件名判断；文件名无法区分时（同名文件、只有日期/期号的子目录），
/// 用目录路径里的季集、期号或日期证据定位。多个目录给出冲突证据时保持未知。
fn match_path_to_episode(
    prefix: &str,
    name: &str,
    season: u32,
    episodes: &[u32],
    hints: &BTreeMap<u32, EpisodeHint>,
) -> Option<u32> {
    if let Some(episode) = match_file_to_episode(name, episodes, hints) {
        return Some(episode);
    }
    let mut matched: Option<u32> = None;
    for component in prefix.split('/').rev().filter(|part| !part.is_empty()) {
        let Some(episode) = component_episode(component, season, episodes, hints) else {
            continue;
        };
        match matched {
            None => matched = Some(episode),
            Some(previous) if previous == episode => {}
            Some(_) => return None,
        }
    }
    matched
}

/// 扫描一批条目，把命中目标季目标集的视频记进结果。
fn scan_items(
    items: &[ShareItem],
    prefix: &str,
    targets: &Targets,
    inspection: &mut Inspection,
    hints: &BTreeMap<u32, EpisodeHint>,
) {
    for item in items
        .iter()
        .filter(|item| !item.dir && is_video(&item.name))
    {
        // 预告/花絮/样片即使扩展名是视频，也不能当成正片或目标集。
        if is_noise(&item.name)
            || parse_episode(&item.name).is_none()
                && (item.name.to_lowercase().contains("sample")
                    || item.name.to_lowercase().contains("trailer")
                    || item.name.contains("预告")
                    || item.name.contains("花絮")
                    || item.name.contains("特别篇")
                    || item.name.contains("番外"))
        {
            continue;
        }
        let path = join_share_path(prefix, &item.name);
        match targets {
            Targets::Episodes { season, episodes } => {
                let file_season = file_season(&item.name).or_else(|| path_season(prefix));
                if file_season.is_some_and(|file_season| file_season != *season) {
                    continue;
                }
                let Some(episode) =
                    match_path_to_episode(prefix, &item.name, *season, episodes, hints)
                else {
                    continue;
                };
                inspection
                    .episodes
                    .entry(episode)
                    .or_default()
                    .push(path.clone());
                inspection
                    .episode_entries
                    .entry(episode)
                    .or_default()
                    .push(VerifiedFile {
                        fid: item.fid.clone(),
                        name: item.name.clone(),
                        path,
                    });
            }
            Targets::Movie => {
                inspection.files.push(path.clone());
                inspection.file_entries.push(VerifiedFile {
                    fid: item.fid.clone(),
                    name: item.name.clone(),
                    path,
                });
            }
            Targets::Unspecified => {}
        }
    }
}

/// 文件名里写明的季号；没写返回 `None`。
fn file_season(name: &str) -> Option<u32> {
    if let Some((Some(season), _)) = parse_episode(name) {
        return Some(season);
    }
    let parts = SEASON_MARKER.as_ref().ok()?.captures(name)?;
    let raw = parts.get(1).or_else(|| parts.get(2))?.as_str();
    parse_season_number(raw)
}

struct DirNode {
    fid: String,
    path: String,
}

fn child_dirs(items: &[ShareItem], prefix: &str) -> Vec<DirNode> {
    items
        .iter()
        .filter(|item| item.dir)
        .map(|item| DirNode {
            fid: item.fid.clone(),
            path: join_share_path(prefix, &item.name),
        })
        .collect()
}

fn satisfied(targets: &Targets, inspection: &Inspection) -> bool {
    match targets {
        Targets::Episodes { episodes, .. } => episodes
            .iter()
            .all(|episode| inspection.episodes.contains_key(episode)),
        Targets::Movie => !inspection.files.is_empty(),
        Targets::Unspecified => true,
    }
}

/// 盘点一个分享：遍历一次目录，同时确认所有目标集。
///
/// 命中全部目标就提前结束；否则把目录走完再下结论。分页、深度或预算耗尽时返回
/// [`Coverage::Unverified`]，已经确认的集号仍保留在结果里。
pub fn inspect_share(
    source: &mut impl JsonSource,
    pwd_id: &str,
    passcode: &str,
    targets: &Targets,
    budget: &mut Budget,
) -> Inspection {
    inspect_share_with_hints(source, pwd_id, passcode, targets, budget, &BTreeMap::new())
}

/// 带目标集标题提示的盘点。提示只用于把文件名与原始标题对齐，不改变覆盖判定。
pub fn inspect_share_with_hints(
    source: &mut impl JsonSource,
    pwd_id: &str,
    passcode: &str,
    targets: &Targets,
    budget: &mut Budget,
    hints: &BTreeMap<u32, EpisodeHint>,
) -> Inspection {
    let mut inspection = Inspection::empty(Coverage::Unverified, "");
    if matches!(targets, Targets::Unspecified) {
        inspection.coverage = Coverage::Complete;
        inspection.detail = "没有目标集号，只做规则排序".to_string();
        return inspection;
    }
    if !budget.take() {
        inspection.detail = "校验列目录预算已用尽".to_string();
        return inspection;
    }
    let (stoken, root, root_complete) = match load_share(source, pwd_id, passcode) {
        Ok(loaded) => loaded,
        Err(InspectError::Invalid(failure, reason)) => {
            inspection.coverage = Coverage::Invalid;
            inspection.detail = format!("{}（{reason}）", failure.label());
            return inspection;
        }
        Err(InspectError::Temporary(reason)) => {
            inspection.detail = reason;
            return inspection;
        }
    };
    let mut scope_complete = root_complete;
    scan_items(&root, "", targets, &mut inspection, hints);
    if satisfied(targets, &inspection) {
        inspection.coverage = Coverage::Complete;
        inspection.detail = "检查范围完整，目标集全部命中".to_string();
        return inspection;
    }

    let mut level = child_dirs(&root, "");
    for _ in 1..MAX_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for (listing, dir) in level.iter().enumerate() {
            if listing >= MAX_LISTINGS {
                scope_complete = false;
                break;
            }
            if !budget.take() {
                scope_complete = false;
                break;
            }
            match load_dir(source, pwd_id, &stoken, &dir.fid) {
                Ok((items, pagination_complete)) => {
                    if !pagination_complete {
                        scope_complete = false;
                    }
                    scan_items(&items, &dir.path, targets, &mut inspection, hints);
                    next.extend(child_dirs(&items, &dir.path));
                }
                Err(InspectError::Invalid(failure, reason)) => {
                    // 已确认的命中仍有价值：保留它们，但整体按待验证处理。
                    inspection.coverage = Coverage::Unverified;
                    inspection.detail = format!("目录读取失败：{}（{reason}）", failure.label());
                    return inspection;
                }
                Err(InspectError::Temporary(reason)) => {
                    inspection.coverage = Coverage::Unverified;
                    inspection.detail = format!("目录读取未完成：{reason}");
                    return inspection;
                }
            }
        }
        level = next;
        if satisfied(targets, &inspection) {
            inspection.coverage = Coverage::Complete;
            inspection.detail = "检查范围完整，目标集全部命中".to_string();
            return inspection;
        }
    }
    if !level.is_empty() {
        // 还有未进入的子目录：深度不够，不能确认缺集。
        scope_complete = false;
    }

    let episodes = targets.episodes();
    let missing: Vec<u32> = episodes
        .iter()
        .copied()
        .filter(|episode| !inspection.episodes.contains_key(episode))
        .collect();
    let season = targets.season();
    inspection.coverage = match (inspection.episodes.is_empty(), scope_complete) {
        (false, true) => Coverage::Partial,
        (true, true) if matches!(targets, Targets::Movie) && !inspection.files.is_empty() => {
            Coverage::Complete
        }
        (true, true) => Coverage::Missing,
        _ => Coverage::Unverified,
    };
    let covered = inspection.covered_episodes();
    inspection.detail = match inspection.coverage {
        Coverage::Partial => format!(
            "已确认{}，缺{}",
            episode_range_label(&covered, season),
            episode_range_label(&missing, season)
        ),
        Coverage::Missing => format!(
            "检查范围完整，分享内没有目标集：缺{}",
            episode_range_label(&missing, season)
        ),
        Coverage::Complete => "检查范围完整，目标已命中".to_string(),
        Coverage::Unverified | Coverage::Invalid => format!(
            "检查范围不完整（已确认{}，待验证{}）",
            episode_range_label(&covered, season),
            episode_range_label(&missing, season)
        ),
    };
    inspection
}

/// 把盘点结论写进候选：命中的文件名写 `files`，覆盖结论写 `meta`。
fn annotate(candidate: &mut Candidate, inspection: &Inspection, targets: &Targets) {
    let mut files: Vec<String> = inspection
        .episodes
        .values()
        .flatten()
        .cloned()
        .chain(inspection.files.iter().cloned())
        .collect();
    files.sort();
    files.dedup();
    if !files.is_empty() {
        candidate.files = files;
    }
    let covered = inspection.covered_episodes();
    let missing: Vec<u32> = targets
        .episodes()
        .iter()
        .copied()
        .filter(|episode| !inspection.episodes.contains_key(episode))
        .collect();
    let mut meta: Value = serde_json::from_str(&candidate.meta).unwrap_or(Value::Null);
    if !meta.is_object() {
        meta = json!({});
    }
    if let Some(object) = meta.as_object_mut() {
        object.insert("coverage".to_string(), json!(inspection.coverage.as_str()));
        object.insert("covered_episodes".to_string(), json!(covered));
        object.insert("missing_episodes".to_string(), json!(missing));
        object.insert("verify_detail".to_string(), json!(inspection.detail));
        let episode_files: BTreeMap<&str, u32> = inspection
            .episodes
            .iter()
            .flat_map(|(episode, files)| files.iter().map(move |file| (file.as_str(), *episode)))
            .collect();
        object.insert("episode_files".to_string(), json!(episode_files));
        let mut entries: Vec<Value> = inspection
            .episode_entries
            .iter()
            .flat_map(|(episode, files)| {
                files.iter().map(move |file| {
                    json!({
                        "episode": episode,
                        "fid": file.fid,
                        "name": file.name,
                        "path": file.path,
                    })
                })
            })
            .collect();
        entries.sort_by(|left, right| {
            let key = |value: &Value| {
                (
                    value.get("episode").and_then(Value::as_u64).unwrap_or(0),
                    value
                        .get("path")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string(),
                )
            };
            key(left).cmp(&key(right))
        });
        object.insert("episode_entries".to_string(), json!(entries));
        let file_entries: Vec<Value> = inspection
            .file_entries
            .iter()
            .map(|file| {
                json!({
                    "fid": file.fid,
                    "name": file.name,
                    "path": file.path,
                })
            })
            .collect();
        object.insert("file_entries".to_string(), json!(file_entries));
    }
    candidate.meta = meta.to_string();
}

/// 候选的覆盖信息：`(coverage, 已确认目标集数)`。搜索阶段的旧候选没有这些字段。
pub fn candidate_coverage(candidate: &Candidate) -> (Coverage, usize) {
    let meta = serde_json::from_str::<Value>(&candidate.meta).unwrap_or(Value::Null);
    let coverage = meta
        .get("coverage")
        .and_then(Value::as_str)
        .map(|value| match value {
            "complete" => Coverage::Complete,
            "partial" => Coverage::Partial,
            "missing" => Coverage::Missing,
            "invalid" => Coverage::Invalid,
            _ => Coverage::Unverified,
        })
        .unwrap_or(Coverage::Unverified);
    let covered = meta
        .get("covered_episodes")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    (coverage, covered)
}

/// 候选是否明确写明了目标季：优先看标题，其次看已经命中的文件名。
///
/// 标题只写「剧集 4K 全集超高清在线观看资源」的通用包没有季信息，不能仅凭
/// 「全集」两个字排在明确写着「第七季」的版本前面。
fn candidate_names_season(candidate: &Candidate, season: u32) -> bool {
    candidate_title_season(candidate) == Some(season)
        || candidate
            .files
            .iter()
            .any(|file| file_season(file) == Some(season))
}

/// 排序键：覆盖结论 → 已确认集数 → 明确标出目标季 → 有直出视频而非压缩包 →
/// 作品/分集/年份/全集/来源可信度信号 → 命中文件数 → 大小降序。
///
/// 媒体身份与分集匹配永远排在清晰度、体积等偏好之前。`target` 是 `(季, 集)`：
/// 带季标记但季不符的文件不能因为集号相同就被排在前面。所有字段都用稳定排序。
fn normalized_text(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn candidate_note(candidate: &Candidate) -> Option<String> {
    serde_json::from_str::<Value>(&candidate.meta)
        .ok()
        .and_then(|meta| meta.get("note").and_then(Value::as_str).map(str::to_string))
}

fn candidate_summary_episode(candidate: &Candidate) -> Option<u32> {
    let mut texts = vec![candidate.title.clone()];
    if let Some(note) = candidate_note(candidate) {
        if note != candidate.title {
            texts.push(note);
        }
    }
    texts
        .into_iter()
        .find_map(|text| parse_episode(&text).map(|(_, episode)| u32::from(episode)))
}

fn source_trust_penalty(candidate: &Candidate) -> usize {
    if candidate.source == "manual" {
        return 0;
    }
    let meta: Value = serde_json::from_str(&candidate.meta).unwrap_or(Value::Null);
    if meta
        .get("source")
        .and_then(Value::as_str)
        .is_some_and(|source| !source.trim().is_empty())
        || meta
            .get("sharer")
            .and_then(Value::as_str)
            .is_some_and(|sharer| !sharer.trim().is_empty())
    {
        0
    } else {
        1
    }
}

fn rank_with_titles(
    candidate: &Candidate,
    target: Option<(u32, u32)>,
    titles: &[String],
    year: Option<u32>,
) -> (u8, Reverse<usize>, bool, bool, usize, usize, Reverse<u64>) {
    let (coverage, covered) = candidate_coverage(candidate);
    let has_target = target.is_some_and(|(season, episode)| {
        candidate_episodes(candidate, season)
            .iter()
            .any(|&number| u32::from(number) == episode)
    });
    let covered = if covered > 0 {
        covered
    } else {
        usize::from(has_target)
    };
    let (season_penalty, direct_video_penalty, file_count) = match target {
        Some((season, _)) => (
            !candidate_names_season(candidate, season),
            !candidate.files.iter().any(|file| is_direct_video(file)),
            candidate.files.len(),
        ),
        None => (false, false, 0),
    };
    let title_miss = if titles.is_empty() {
        0
    } else {
        let title_text = normalized_text(&candidate.title);
        let note = candidate_note(candidate).map(|note| normalized_text(&note));
        let hit = titles.iter().any(|title| {
            let needle = normalized_text(title);
            !needle.is_empty()
                && (title_text.contains(&needle)
                    || note.as_deref().is_some_and(|note| note.contains(&needle)))
        });
        usize::from(!hit)
    };
    let episode_penalty = match (target, candidate_summary_episode(candidate)) {
        (Some((_, episode)), Some(found)) if found == episode => 0,
        (Some(_), Some(_)) => 2,
        _ => 1,
    };
    let year_mismatch = usize::from(year.is_some_and(|year| {
        let years = candidate_years(candidate);
        !years.is_empty() && !years.contains(&year)
    }));
    let full_penalty = usize::from(!is_full(candidate));
    let source_penalty = source_trust_penalty(candidate);
    let signal_rank = title_miss * 32
        + source_penalty * 16
        + episode_penalty * 4
        + year_mismatch * 2
        + full_penalty;
    (
        coverage.rank(),
        Reverse(covered),
        season_penalty,
        direct_video_penalty,
        signal_rank,
        file_count,
        Reverse(candidate.size.unwrap_or(0)),
    )
}

/// 与 [`rank`] 相同的排序键；附加查询片名、别名与目标年份作为作品身份信号。
pub fn rank_for_query(
    candidate: &Candidate,
    target: Option<(u32, u32)>,
    titles: &[String],
    year: Option<u32>,
) -> (u8, Reverse<usize>, bool, bool, usize, usize, Reverse<u64>) {
    rank_with_titles(candidate, target, titles, year)
}

/// 仅凭候选与目标 `(季, 集)` 排序的兼容入口。
pub fn rank(
    candidate: &Candidate,
    target: Option<(u32, u32)>,
) -> (u8, Reverse<usize>, bool, bool, usize, usize, Reverse<u64>) {
    rank_with_titles(candidate, target, &[], None)
}

/// 分享身份：同一个分享 id 加同一个提取码才算等价。不同提取码可能是不同内容。
pub fn share_identity(share_url: &str) -> String {
    match parse_quark_share(share_url) {
        Some((pwd_id, passcode)) => format!("{pwd_id}#{passcode}"),
        None => share_url.trim().to_string(),
    }
}

/// 合并等价候选（同分享 + 同提取码），保留先出现的那条。
pub fn dedup(candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut seen = HashSet::new();
    let mut kept = Vec::new();
    for candidate in candidates {
        let identity = share_identity(&candidate.share_url);
        if seen.insert(identity) {
            kept.push(candidate);
        }
    }
    kept
}

/// 一次内容查看的统计，用来解释「为什么一个候选都没留下」。
#[derive(Default)]
struct InspectSummary {
    inspected: usize,
    complete: usize,
    partial: usize,
    missing: usize,
    invalid: Vec<&'static str>,
    unverified: usize,
    unexamined: usize,
    /// 所有被保留的候选合起来还缺哪些目标集，失败信息里用区间说明缺口。
    missing_episodes: Vec<u32>,
    /// 目标季号；失败信息要写清是「第 4 季第 20 集」，不能只写集号。
    season: Option<u32>,
}

impl InspectSummary {
    fn failure_message(&self) -> String {
        let mut message = format!("候选校验后无有效资源：查看了 {} 个夸克分享", self.inspected);
        let mut details = Vec::new();
        if !self.invalid.is_empty() {
            let mut counts: BTreeMap<&'static str, usize> = BTreeMap::new();
            for reason in &self.invalid {
                *counts.entry(reason).or_default() += 1;
            }
            details.push(format!(
                "{} 个分享不可用（{}）",
                self.invalid.len(),
                counts
                    .iter()
                    .map(|(reason, count)| format!("{reason} {count} 个"))
                    .collect::<Vec<_>>()
                    .join("，")
            ));
        }
        if self.missing > 0 {
            let detail = format!("{} 个分享确认没有目标集", self.missing);
            details.push(detail);
        }
        if self.unverified > 0 {
            details.push(format!(
                "{} 个待验证（网络/限流/预算不足）",
                self.unverified
            ));
        }
        if !details.is_empty() {
            message.push('，');
            message.push_str(&details.join("，"));
        }
        if !self.missing_episodes.is_empty() {
            message.push_str(&format!(
                "；所有候选中仍未找到{}",
                episode_range_label(&self.missing_episodes, self.season)
            ));
        }
        if self.unexamined > 0 {
            message.push_str(&format!(
                "；另有 {} 个候选超出单次校验预算未检查，可重试任务继续",
                self.unexamined
            ));
        }
        message
    }
}

/// 盘点候选人分享，保留确认覆盖或待验证的候选，并把命中文件与覆盖结论写回。
fn inspect_candidates(
    source: &mut impl JsonSource,
    candidates: Vec<Candidate>,
    targets: &Targets,
    budget: &mut Budget,
    hints: &BTreeMap<u32, EpisodeHint>,
    log_enabled: bool,
) -> (Vec<Candidate>, InspectSummary) {
    let mut kept = Vec::new();
    let mut summary = InspectSummary::default();
    let target_episodes = targets.episodes();
    summary.season = targets.season();
    let mut covered = BTreeSet::new();
    let mut verified_kept = 0usize;
    let candidate_count = candidates.len();

    for (index, mut candidate) in candidates.into_iter().enumerate() {
        // 覆盖已凑齐且留够「已验证」的备选就停止；待验证的候选不算备选，
        // 否则会被限流/不完整盘点占满名额，只剩一条真正可用的片源可选。
        let coverage_complete =
            !target_episodes.is_empty() && target_episodes.iter().all(|ep| covered.contains(ep));
        if coverage_complete && verified_kept >= 3 {
            break;
        }
        let Some((pwd_id, passcode)) = parse_quark_share(&candidate.share_url) else {
            // 非夸克链接：当前转存链路走不下去，本地过滤已经剔除；这里再兜一层。
            continue;
        };
        if summary.inspected >= MAX_INSPECT || kept.len() >= MAX_KEPT || !budget.has_left() {
            summary.unexamined = candidate_count.saturating_sub(index);
            break;
        }
        summary.inspected += 1;

        let inspection =
            inspect_share_with_hints(source, &pwd_id, &passcode, targets, budget, hints);
        covered.extend(inspection.episodes.keys().copied());
        annotate(&mut candidate, &inspection, targets);
        match inspection.coverage {
            Coverage::Complete => {
                summary.complete += 1;
                verified_kept += 1;
                if log_enabled {
                    log::info(&format!(
                        "候选 {}（分享 {}…）覆盖完整：{}",
                        candidate.id,
                        short_id(&pwd_id),
                        inspection.detail
                    ));
                }
                kept.push(candidate);
            }
            Coverage::Partial => {
                summary.partial += 1;
                verified_kept += 1;
                if log_enabled {
                    log::info(&format!(
                        "候选 {}（分享 {}…）部分覆盖：{}",
                        candidate.id,
                        short_id(&pwd_id),
                        inspection.detail
                    ));
                }
                kept.push(candidate);
            }
            Coverage::Unverified => {
                summary.unverified += 1;
                if log_enabled {
                    log::warn(&format!(
                        "候选 {}（分享 {}…）待验证：{}",
                        candidate.id,
                        short_id(&pwd_id),
                        inspection.detail
                    ));
                }
                kept.push(candidate);
            }
            Coverage::Missing => {
                summary.missing += 1;
                if log_enabled {
                    log::info(&format!(
                        "候选 {}（分享 {}…）已确认没有目标：{}",
                        candidate.id,
                        short_id(&pwd_id),
                        inspection.detail
                    ));
                }
            }
            Coverage::Invalid => {
                summary.invalid.push(match inspection.detail.as_str() {
                    detail if detail.starts_with(ShareFailure::Passcode.label()) => {
                        ShareFailure::Passcode.label()
                    }
                    detail if detail.starts_with(ShareFailure::Restricted.label()) => {
                        ShareFailure::Restricted.label()
                    }
                    _ => ShareFailure::Gone.label(),
                });
                if log_enabled {
                    log::info(&format!(
                        "候选 {}（分享 {}…）不可用：{}",
                        candidate.id,
                        short_id(&pwd_id),
                        inspection.detail
                    ));
                }
            }
        }
    }
    summary.missing_episodes = target_episodes
        .iter()
        .copied()
        .filter(|episode| !covered.contains(episode))
        .collect();
    if log_enabled {
        log::info(&format!(
            "查看 {} 个夸克分享：完整 {}、部分 {}、确认缺集 {}、待验证 {}、不可用 {}",
            summary.inspected,
            summary.complete,
            summary.partial,
            summary.missing,
            summary.unverified,
            summary.invalid.len()
        ));
    }
    (kept, summary)
}

/// 日志里只显示分享 id 的前 8 位，避免把完整分享链接写进日志。
fn short_id(pwd_id: &str) -> &str {
    &pwd_id[..pwd_id.len().min(8)]
}

/// 校验入口：链接检测 → 本地规则过滤 → 按目标集盘点内容 → 排序 → 去重。
fn validate(
    q: SearchQuery,
    ctx_episodes: &[u32],
    candidates: Vec<Candidate>,
) -> Result<Vec<Candidate>, String> {
    let mut source = HostHttp;
    validate_core(q, ctx_episodes, candidates, &mut source, true)
}

/// 用注入的响应源执行完整校验流程，供固定样本测试复现各阶段网络结果。
pub fn validate_with_source(
    q: SearchQuery,
    ctx_episodes: &[u32],
    candidates: Vec<Candidate>,
    source: &mut impl JsonSource,
) -> Result<Vec<Candidate>, String> {
    validate_core(q, ctx_episodes, candidates, source, false)
}

fn validate_core(
    q: SearchQuery,
    ctx_episodes: &[u32],
    candidates: Vec<Candidate>,
    source: &mut impl JsonSource,
    check_pansou_links: bool,
) -> Result<Vec<Candidate>, String> {
    let targets = targets_of(&q, ctx_episodes);
    let hints = episode_hints(&q.params);
    let mut rank_titles = vec![q.title.clone()];
    if let Ok(params) = serde_json::from_str::<Value>(&q.params) {
        for field in ["original_title", "media_title"] {
            if let Some(title) = params.get(field).and_then(Value::as_str)
                && !title.trim().is_empty()
            {
                rank_titles.push(title.to_string());
            }
        }
        for alias in params
            .get("aliases")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !alias.trim().is_empty() {
                rank_titles.push(alias.to_string());
            }
        }
    }
    rank_titles.sort();
    rank_titles.dedup();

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

    // 先按便宜信号排序再按分享身份合并：同一个分享的重复候选只盘点一次，不重复消耗预算。
    let target = q
        .episode
        .map(|episode| (targets.season().unwrap_or(1), episode));
    candidates.sort_by_key(|c| rank_for_query(c, target, &rank_titles, q.year));
    let before = candidates.len();
    candidates = dedup(candidates);
    if check_pansou_links && candidates.len() != before {
        log::info(&format!(
            "合并 {} 个等价候选（同分享同提取码），不重复盘点",
            before - candidates.len()
        ));
    }

    // 同名翻拍：年份是身份的一部分，选错版本比没有资源更糟。
    let (filtered, rejected_years) = local_year_filter(candidates, q.year);
    if filtered.is_empty() && !rejected_years.is_empty() {
        let years: Vec<String> = rejected_years.iter().map(u32::to_string).collect();
        return Err(format!(
            "没有找到 {} 年的版本；搜索到的候选是 {} 年的",
            q.year.unwrap_or_default(),
            years.join("、")
        ));
    }
    if check_pansou_links && !rejected_years.is_empty() {
        log::info(&format!(
            "年份过滤剔除 {} 个其它年份的候选（目标 {} 年）",
            rejected_years.len(),
            q.year.unwrap_or_default()
        ));
    }
    candidates = filtered;

    // a) 链接检测：PANSOU_BASE_URL 已配置时剔除 state=bad 的失效链接（API 不可用时跳过）
    if check_pansou_links
        && let Some(base) = env_get("PANSOU_BASE_URL")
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

    // 有目标时就按实际内容盘点：多集任务用完整目标集号，不再只看第一集。
    if !matches!(targets, Targets::Unspecified) {
        let before = candidates.len();
        let local = local_episode_filter(candidates, &targets);
        let dropped = before.saturating_sub(local.len());
        if check_pansou_links && dropped > 0 {
            log::info(&format!("本地规则先剔除 {dropped} 个明显不含目标的候选"));
        }
        let mut budget = Budget::default();
        let (kept, summary) = inspect_candidates(
            source,
            local,
            &targets,
            &mut budget,
            &hints,
            check_pansou_links,
        );
        if kept.is_empty() {
            return Err(summary.failure_message());
        }
        candidates = kept;
    }

    // 盘点后文件名已经回填，再按年份过滤一次：搜索阶段 meta 里的标题常常没有年份，
    // 年份只写在分享内文件名里（`Les.Miserables.2012...`）。
    let (filtered, rejected_years) = local_year_filter(candidates, q.year);
    if filtered.is_empty() && !rejected_years.is_empty() {
        let years: Vec<String> = rejected_years.iter().map(u32::to_string).collect();
        return Err(format!(
            "没有找到 {} 年的版本；搜索到的候选是 {} 年的",
            q.year.unwrap_or_default(),
            years.join("、")
        ));
    }
    candidates = filtered;

    // c) 排序：覆盖结论优先，再按已确认集数、全集标记与大小
    candidates.sort_by_key(|c| rank_for_query(c, target, &rank_titles, q.year));

    // d) 再去重一次：盘点后候选顺序变了，等价候选只保留排在前面的
    Ok(dedup(candidates))
}

/// 目标来源：`CallContext.episodes` 优先，其次 `query.episode`；电影按文件校验。
/// 目标季取 `query.season`，未指定时按第 1 季处理。
fn targets_of(q: &SearchQuery, ctx_episodes: &[u32]) -> Targets {
    let season = q.season.unwrap_or(1);
    if !ctx_episodes.is_empty() {
        let mut episodes = ctx_episodes.to_vec();
        episodes.sort_unstable();
        episodes.dedup();
        return Targets::Episodes { season, episodes };
    }
    if let Some(episode) = q.episode {
        return Targets::Episodes {
            season,
            episodes: vec![episode],
        };
    }
    if q.kind == MediaKind::Movie {
        return Targets::Movie;
    }
    Targets::Unspecified
}

/// 本地规则过滤：剔除能识别出集号但没有一个落在目标季目标集里的候选。
///
/// 识别不出集号的候选保留（全集包、未知命名），交给内容盘点确认；
/// 只带别的季的集号的候选则明显不含目标，直接剔除。
pub fn local_episode_filter(candidates: Vec<Candidate>, targets: &Targets) -> Vec<Candidate> {
    let Targets::Episodes { season, episodes } = targets else {
        return candidates;
    };
    candidates
        .into_iter()
        .filter(|candidate| {
            // 当前转存链路只支持夸克分享，非夸克候选留着也走不下去。
            if parse_quark_share(&candidate.share_url).is_none() {
                return false;
            }
            // 标题写明别的季时直接剔除：这类分享的目录再翻也不会有目标集。
            if candidate_title_season(candidate).is_some_and(|title_season| title_season != *season)
            {
                return false;
            }
            let positions = candidate_positions(candidate);
            positions.is_empty()
                || positions.iter().any(|(file_season, episode)| {
                    file_season.is_none_or(|file_season| file_season == *season)
                        && episodes.contains(&u32::from(*episode))
                })
        })
        .collect()
}

/// 候选里能确认出的年份（标题、note、文件名）。
pub fn candidate_years(candidate: &Candidate) -> BTreeSet<u32> {
    let mut text = candidate.title.clone();
    if !candidate.files.is_empty() {
        text.push(' ');
        text.push_str(&candidate.files.join(" "));
    }
    if let Ok(meta) = serde_json::from_str::<Value>(&candidate.meta)
        && let Some(note) = meta.get("note").and_then(Value::as_str)
    {
        text.push(' ');
        text.push_str(note);
    }
    YEAR.as_ref()
        .map(|regex| {
            regex
                .find_iter(&text)
                .filter_map(|found| found.as_str().parse::<u32>().ok())
                .filter(|year| *year != 1920)
                .collect()
        })
        .unwrap_or_default()
}

/// 年份不匹配的候选直接剔除。同名翻拍很常见，选错年份比没有资源更糟。
///
/// 返回 `(保留的候选, 被剔除候选里出现过的年份)`。
pub fn local_year_filter(
    candidates: Vec<Candidate>,
    year: Option<u32>,
) -> (Vec<Candidate>, BTreeSet<u32>) {
    let Some(year) = year else {
        return (candidates, BTreeSet::new());
    };
    let mut rejected_years = BTreeSet::new();
    let kept = candidates
        .into_iter()
        .filter(|candidate| {
            let years = candidate_years(candidate);
            if years.is_empty() || years.contains(&year) {
                return true;
            }
            rejected_years.extend(years);
            false
        })
        .collect();
    (kept, rejected_years)
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Candidates(batch) = input else {
            return Ok(StepResult::Failed(
                "validator-pansou 只接受 candidates".into(),
            ));
        };
        match validate(batch.query, &ctx.episodes, batch.items) {
            Ok(items) => Ok(StepResult::Done(StepOutput::Candidates(items))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }
}

guyu::register_extension!(Component);

//! metadata-tmdb：用 TMDb 补全任务的展示元数据，并查出剧集已播出到第几集。
//!
//! 剧集和动画查 `/3/search/tv`，电影查 `/3/search/movie`；`params` 里给了
//! `{"tmdb_id": N}` 就直接按 ID 取详情，不再搜索。剧集还会取目标季的集列表用于自动补全；
//! 电影的集数字段为空。
//!
//! 目标季按 `query.season` → 标题里的季后缀（`第X季`、`第X部`、`Season X`）→ 第 1 季的
//! 顺序确定；搜索与选剧都用去掉季后缀的标题，因为 TMDb 的剧名通常不带季号。
//!
//! 名称没有明确匹配时返回 `no-match`，而不是退而求其次选第一条：选错剧会把别的剧的
//! 集号当缺集去补。接口或凭据错误才返回失败。

use guyu_extension_api as guyu;

use guyu::abi::types::{LookupStatus, MediaInfo, MediaKind, StepOutput};
use guyu::abi::{http, kv, log};
use guyu::{CallContext, StepInput, StepResult};
use serde_json::Value;
use url::Url;

struct Component;

/// 默认接口地址；`TMDB_BASE_URL` 可改成镜像或代理。
pub const DEFAULT_BASE: &str = "https://api.themoviedb.org";
/// 默认海报地址前缀；`TMDB_IMAGE_BASE` 可改成镜像。
pub const DEFAULT_IMAGE_BASE: &str = "https://image.tmdb.org/t/p/w342";
const ANIMATION_GENRE_ID: i64 = 16;

/// TMDb 有两种凭据：v3 的 32 位 api_key（放查询参数），v4 的读取令牌（JWT，放请求头）。
pub enum Credential {
    ApiKey(String),
    Bearer(String),
}

pub fn credential(key: &str) -> Credential {
    let key = key.trim();
    if key.starts_with("eyJ") {
        Credential::Bearer(key.to_string())
    } else {
        Credential::ApiKey(key.to_string())
    }
}

/// 只留字母数字并转小写，空格、标点、大小写都不影响比较。
pub fn normalize(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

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

/// 季号既可能是阿拉伯数字，也可能是「第七季」这样的中文数字。
fn season_number(text: &str) -> Option<u32> {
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

fn is_season_digit(character: char) -> bool {
    character == '十' || character.is_ascii_digit() || chinese_digit(character).is_some()
}

/// 标题里的季标记位置：`(标记起点, 标记终点, 季号)`。多处出现时取最后一处。
fn season_marker(title: &str) -> Option<(usize, usize, u32)> {
    let mut marker = None;

    for (start, _) in title.match_indices('第') {
        let digits_start = start + '第'.len_utf8();
        let rest = &title[digits_start..];
        let digits_end = rest
            .char_indices()
            .take_while(|(_, character)| is_season_digit(*character))
            .map(|(index, character)| index + character.len_utf8())
            .last()
            .unwrap_or(0);
        if digits_end == 0 {
            continue;
        }
        let Some(unit) = rest[digits_end..].chars().next() else {
            continue;
        };
        if unit != '季' && unit != '部' {
            continue;
        }
        let Some(season) =
            season_number(&rest[..digits_end]).filter(|season| (1..=99).contains(season))
        else {
            continue;
        };
        marker = Some((start, digits_start + digits_end + unit.len_utf8(), season));
    }

    let lowered = title.to_ascii_lowercase();
    for (start, _) in lowered.match_indices("season") {
        if title[..start]
            .chars()
            .last()
            .is_some_and(|previous| previous.is_ascii_alphanumeric())
        {
            continue;
        }
        let after = start + "season".len();
        let rest = &title[after..];
        let trimmed = rest.trim_start();
        let digits_end = trimmed
            .chars()
            .take_while(|character| character.is_ascii_digit())
            .count();
        if digits_end == 0 || digits_end > 4 {
            continue;
        }
        let Some(season) =
            season_number(&trimmed[..digits_end]).filter(|season| (1..=99).contains(season))
        else {
            continue;
        };
        marker = Some((
            start,
            after + (rest.len() - trimmed.len()) + digits_end,
            season,
        ));
    }

    marker
}

/// 季后缀后面允许出现的收尾符号，例如「凡人修仙传 第七季（已完结）」里的括号内容不算收尾。
fn is_trailing_decoration(character: char) -> bool {
    character.is_whitespace()
        || matches!(
            character,
            ')' | '）'
                | ']'
                | '】'
                | '」'
                | '』'
                | '》'
                | '。'
                | '.'
                | '!'
                | '！'
                | '?'
                | '？'
                | ','
                | '，'
                | '、'
                | ';'
                | '；'
                | ':'
                | '：'
                | '~'
                | '～'
        )
}

fn trim_title_separators(title: &str) -> &str {
    title.trim_end_matches(|character: char| {
        character.is_whitespace()
            || matches!(
                character,
                '-' | '—' | '_' | '.' | '·' | '、' | ':' | '：' | '(' | '（' | '[' | '【'
            )
    })
}

/// 拆出标题末尾的季标记：返回 `(去掉季标记的标题, 季号)`。
///
/// 搜索与选剧必须用去掉「第七季」这类后缀的标题：TMDb 里的剧名通常不带季号，
/// 带后缀去比对会匹配失败。标题本身只有季标记时无法再缩短，保留原标题。
pub fn split_season_suffix(title: &str) -> (String, Option<u32>) {
    let Some((start, end, season)) = season_marker(title) else {
        return (title.to_string(), None);
    };
    if !title[end..].chars().all(is_trailing_decoration) {
        return (title.to_string(), None);
    }
    let base = trim_title_separators(&title[..start]);
    if base.is_empty() {
        return (title.to_string(), Some(season));
    }
    (base.to_string(), Some(season))
}

/// 目标季：`query.season` 优先，其次是标题里的季后缀，都没有时按第 1 季处理。
pub fn resolve_title_season(query_season: Option<u32>, title: &str) -> (String, u32) {
    let (base, suffix_season) = split_season_suffix(title);
    (base, query_season.or(suffix_season).unwrap_or(1))
}

/// 目标季：请求里指定了就用指定的；没指定时取最新播出的那一季。
///
/// 多季动画（例如出到第 7 季的《武动乾坤》）如果一直退回第 1 季，界面上就永远
/// 只能看到开播那一季。没有播出信息时再退回第 1 季。
pub fn resolved_season(details: &Value, requested: Option<u32>) -> u32 {
    requested.unwrap_or_else(|| {
        last_episode_to_air(details)
            .map(|(season, _)| season)
            .unwrap_or(1)
    })
}

/// 从搜索结果里挑出所有名称相关的剧，按相似度排序。
///
/// 规则：名称（或原名）规范化后与剧名完全相等的优先，其次是包含剧名的；
/// 同一档里，`anime` 优先动画类（类型 16），`tv` 优先非动画；再同档保持 TMDb 给的热度顺序。
/// 同名剧可能有真人版和动画版，指定季时按这个顺序逐个核对季是否存在。
pub fn pick_shows(results: &Value, title: &str, anime: bool) -> Vec<(u64, String)> {
    let wanted = normalize(title);
    if wanted.is_empty() {
        return Vec::new();
    }

    let mut ranked: Vec<((u8, u8, usize), u64, String)> = Vec::new();
    for (index, show) in results.as_array().into_iter().flatten().enumerate() {
        let Some(id) = show.get("id").and_then(Value::as_u64) else {
            continue;
        };
        let name = show.get("name").and_then(Value::as_str).unwrap_or_default();
        let original = show
            .get("original_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let names = [normalize(name), normalize(original)];

        let name_rank = if names.contains(&wanted) {
            0
        } else if names.iter().any(|n| !n.is_empty() && n.contains(&wanted)) {
            1
        } else {
            continue;
        };
        let is_animation = show
            .get("genre_ids")
            .and_then(Value::as_array)
            .is_some_and(|ids| ids.iter().any(|g| g.as_i64() == Some(ANIMATION_GENRE_ID)));
        let genre_rank = u8::from(is_animation != anime);

        ranked.push(((name_rank, genre_rank, index), id, name.to_string()));
    }
    ranked.sort_by_key(|(rank, _, _)| *rank);
    ranked.into_iter().map(|(_, id, name)| (id, name)).collect()
}

/// 从搜索结果里选出最像的一部剧，返回 `(id, 名称)`。
pub fn pick_show(results: &Value, title: &str, anime: bool) -> Option<(u64, String)> {
    pick_shows(results, title, anime).into_iter().next()
}

/// 剧集详情里是否真的有这一季（特别篇是第 0 季，不算）。
pub fn has_season(details: &Value, season: u32) -> bool {
    let season = u64::from(season);
    details
        .get("seasons")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("season_number").and_then(Value::as_u64) == Some(season)
                    && item
                        .get("episode_count")
                        .and_then(Value::as_u64)
                        .is_some_and(|count| count > 0)
            })
        })
}

/// 从电影搜索结果里选出最像的一部，返回 `(id, 名称)`。规则与 [`pick_show`] 相同，
/// 只是电影用 `title` / `original_title`，且没有动画分类参与。
pub fn pick_movie(results: &Value, title: &str) -> Option<(u64, String)> {
    let wanted = normalize(title);
    if wanted.is_empty() {
        return None;
    }

    let mut best: Option<((u8, usize), u64, String)> = None;
    for (index, movie) in results.as_array()?.iter().enumerate() {
        let id = movie.get("id").and_then(Value::as_u64)?;
        let name = movie
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let original = movie
            .get("original_title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let names = [normalize(name), normalize(original)];
        let name_rank = if names.contains(&wanted) {
            0
        } else if names.iter().any(|n| !n.is_empty() && n.contains(&wanted)) {
            1
        } else {
            continue;
        };
        let rank = (name_rank, index);
        if best.as_ref().is_none_or(|(current, _, _)| rank < *current) {
            best = Some((rank, id, name.to_string()));
        }
    }
    best.map(|(_, id, name)| (id, name))
}

/// 从详情的 `poster_path` 拼出可展示的海报地址。
pub fn poster_url(image_base: &str, details: &Value) -> Option<String> {
    let path = details.get("poster_path").and_then(Value::as_str)?;
    if path.is_empty() {
        return None;
    }
    Some(format!(
        "{}/{}",
        image_base.trim_end_matches('/'),
        path.trim_start_matches('/')
    ))
}

/// 从 `first_air_date` / `release_date` 取发行年份。
pub fn release_year(details: &Value, field: &str) -> Option<u32> {
    let date = details.get(field).and_then(Value::as_str)?;
    date.get(..4)?.parse::<u32>().ok()
}

fn text(details: &Value, field: &str) -> Option<String> {
    details
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 详情里的 `last_episode_to_air` → `(季, 集)`。
pub fn last_episode_to_air(details: &Value) -> Option<(u32, u32)> {
    let last = details.get("last_episode_to_air")?;
    let season = u32::try_from(last.get("season_number")?.as_u64()?).ok()?;
    let episode = u32::try_from(last.get("episode_number")?.as_u64()?).ok()?;
    Some((season, episode))
}

/// 目标季里已播出的集号，升序。
///
/// 最新播出的一集在本季时，只算不超过它的集；在更晚的季时说明这一季早已播完，
/// 列出的集都算已播出；在更早的季时说明这一季还没开播，返回空。
/// 没有最新播出信息也同样说明还没开播。
pub fn aired_episodes(season: &Value, last: Option<(u32, u32)>, target_season: u32) -> Vec<u32> {
    let Some((last_season, last_episode)) = last else {
        return Vec::new();
    };
    if target_season > last_season {
        return Vec::new();
    }
    let mut episodes: Vec<u32> = season
        .get("episodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|episode| episode.get("episode_number")?.as_u64())
        .filter_map(|number| u32::try_from(number).ok())
        .filter(|number| *number > 0)
        .filter(|number| last_season != target_season || *number <= last_episode)
        .collect();
    episodes.sort_unstable();
    episodes.dedup();
    episodes
}

fn config() -> Value {
    match kv::get("config") {
        Some(raw) => serde_json::from_str(&raw).unwrap_or(Value::Null),
        None => Value::Null,
    }
}

fn env_value(cfg: &Value, key: &str) -> Option<String> {
    if let Some(value) = cfg.get(key).and_then(Value::as_str)
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    kv::get(&format!("env/{key}")).filter(|v| !v.is_empty())
}

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(msg) => format!("TMDb 域名不在白名单:{msg}"),
        http::HttpError::Transport(msg) => format!("无法连接 TMDb:{msg}"),
        http::HttpError::Timeout => "TMDb 请求超时".to_string(),
    }
}

fn get_json(
    base: &str,
    credential: &Credential,
    path: &str,
    query: &[(&str, &str)],
) -> Result<Value, String> {
    let mut url = Url::parse(&format!("{}{path}", base.trim_end_matches('/')))
        .map_err(|_| "TMDB_BASE_URL 无效".to_string())?;
    {
        let mut pairs = url.query_pairs_mut();
        for (key, value) in query {
            pairs.append_pair(key, value);
        }
        if let Credential::ApiKey(key) = credential {
            pairs.append_pair("api_key", key);
        }
    }
    let mut headers = Vec::new();
    if let Credential::Bearer(token) = credential {
        headers.push(("Authorization".to_string(), format!("Bearer {token}")));
    }
    let response = http::fetch(&http::HttpRequest {
        method: "GET".to_string(),
        url: url.to_string(),
        headers,
        body: None,
        timeout_ms: Some(20_000),
    })
    .map_err(http_error)?;
    match response.status {
        200..=299 => {}
        401 => return Err("TMDb 拒绝访问，请核对 TMDB_API_KEY".to_string()),
        404 => return Err(format!("TMDb 上找不到 {path}")),
        status => return Err(format!("TMDb 请求失败（HTTP {status}）：{path}")),
    }
    serde_json::from_slice(&response.body).map_err(|_| "TMDb 返回了无法识别的响应".to_string())
}

/// 元数据源名称，展示在任务详情里。
const SOURCE: &str = "tmdb";

fn parse_override(params: &str) -> Option<u64> {
    serde_json::from_str::<Value>(params)
        .ok()
        .and_then(|value| value.get("tmdb_id")?.as_u64())
}

fn no_match(kind: MediaKind, title: &str) -> MediaInfo {
    log::info(&format!(
        "metadata-tmdb：{title} 没有匹配的{}",
        kind_label(kind)
    ));
    MediaInfo {
        status: LookupStatus::NoMatch,
        source: SOURCE.to_string(),
        media_id: String::new(),
        title: title.to_string(),
        year: None,
        overview: None,
        poster_url: None,
        season: 0,
        latest_aired: None,
        aired: Vec::new(),
    }
}

fn kind_label(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Movie => "电影",
        MediaKind::Variety => "综艺",
        MediaKind::Tv | MediaKind::Anime => "剧集",
    }
}

/// 一次查询共用的 TMDb 接口参数。
///
/// 剧集和电影分支都要带同一组值；打包成结构后，新增季号这类查询条件时调用点不再堆参数。
struct Endpoint<'a> {
    base: &'a str,
    image_base: &'a str,
    credential: &'a Credential,
    language: &'a str,
}

fn lookup(
    title: String,
    season: Option<u32>,
    kind: MediaKind,
    params: String,
) -> Result<MediaInfo, String> {
    let cfg = config();
    let key = env_value(&cfg, "TMDB_API_KEY")
        .ok_or_else(|| "未配置 TMDB_API_KEY（TMDb 的 API Key 或 v4 读取令牌）".to_string())?;
    let base = env_value(&cfg, "TMDB_BASE_URL").unwrap_or_else(|| DEFAULT_BASE.to_string());
    let image_base =
        env_value(&cfg, "TMDB_IMAGE_BASE").unwrap_or_else(|| DEFAULT_IMAGE_BASE.to_string());
    let language = env_value(&cfg, "TMDB_LANGUAGE").unwrap_or_else(|| "zh-CN".to_string());
    let credential = credential(&key);
    let overridden = parse_override(&params);
    let endpoint = Endpoint {
        base: &base,
        image_base: &image_base,
        credential: &credential,
        language: &language,
    };

    if kind == MediaKind::Movie {
        lookup_movie(&endpoint, &title, overridden)
    } else {
        lookup_show(&endpoint, &title, season, kind, overridden)
    }
}

/// 同名剧最多核对几部；超过就不再为「这一季是否存在」额外拉详情。
const SEASON_CANDIDATES: usize = 5;

fn lookup_show(
    endpoint: &Endpoint<'_>,
    title: &str,
    query_season: Option<u32>,
    kind: MediaKind,
    overridden: Option<u64>,
) -> Result<MediaInfo, String> {
    let (search_title, suffix_season) = split_season_suffix(title);
    let requested = query_season.or(suffix_season);
    let (id, details) = match overridden {
        Some(id) => {
            let details = get_json(
                endpoint.base,
                endpoint.credential,
                &format!("/3/tv/{id}"),
                &[("language", endpoint.language)],
            )?;
            (id, details)
        }
        None => {
            let found = get_json(
                endpoint.base,
                endpoint.credential,
                "/3/search/tv",
                &[
                    ("query", search_title.as_str()),
                    ("language", endpoint.language),
                ],
            )?;
            let results = found.get("results").cloned().unwrap_or(Value::Null);
            let candidates = pick_shows(&results, &search_title, matches!(kind, MediaKind::Anime));
            if candidates.is_empty() {
                return Ok(no_match(kind, title));
            }
            // 指定了季就逐个核对，避免同名动画/真人版选错；没指定季时取名字最像的
            // 一部，季号稍后交给「最新播出的季」。
            let mut chosen = None;
            let mut first: Option<(String, Value)> = None;
            for (id, name) in candidates.iter().take(SEASON_CANDIDATES) {
                let details = get_json(
                    endpoint.base,
                    endpoint.credential,
                    &format!("/3/tv/{id}"),
                    &[("language", endpoint.language)],
                )?;
                let matches = requested.is_none_or(|season| has_season(&details, season));
                if matches {
                    chosen = Some((*id, details));
                    break;
                }
                if first.is_none() {
                    first = Some((name.clone(), details));
                }
            }
            match chosen {
                Some(found) => found,
                None => {
                    let name = first
                        .map(|(name, _)| name)
                        .unwrap_or_else(|| search_title.clone());
                    return Err(format!(
                        "TMDb 上《{name}》没有第 {} 季；可在 decision_params 里用 tmdb_id 指定剧集，或改为指定集号",
                        requested.unwrap_or(1)
                    ));
                }
            }
        }
    };

    let season = resolved_season(&details, requested);
    log::info(&format!(
        "metadata-tmdb：{search_title} → TMDb 剧集 {id}（第 {season} 季）"
    ));

    let matched_title = text(&details, "name")
        .or_else(|| text(&details, "original_name"))
        .unwrap_or_else(|| title.to_string());
    if requested.is_some() && !has_season(&details, season) {
        return Err(format!(
            "TMDb 上《{matched_title}》没有第 {season} 季；可在 decision_params 里用 tmdb_id 指定剧集，或改为指定集号"
        ));
    }
    let last = last_episode_to_air(&details);
    // 季列表里出现过但详情缺失（刚建季或接口抽风）时按「还没有已播出的集」处理，
    // 不要因为一个 404 让整个任务失败。
    let season_details = match get_json(
        endpoint.base,
        endpoint.credential,
        &format!("/3/tv/{id}/season/{season}"),
        &[("language", endpoint.language)],
    ) {
        Ok(value) => value,
        Err(error) if error.starts_with("TMDb 上找不到") => Value::Null,
        Err(error) => return Err(error),
    };
    let aired = aired_episodes(&season_details, last, season);
    let latest_aired = aired.last().copied();
    if let Some(latest) = latest_aired {
        log::info(&format!(
            "metadata-tmdb：TMDb 剧集 {id} 第 {season} 季已播出 {} 集，最新第 {latest} 集",
            aired.len()
        ));
    }
    Ok(MediaInfo {
        status: LookupStatus::Matched,
        source: SOURCE.to_string(),
        media_id: id.to_string(),
        title: matched_title,
        year: release_year(&details, "first_air_date"),
        overview: text(&details, "overview"),
        poster_url: poster_url(endpoint.image_base, &details),
        season,
        latest_aired,
        aired,
    })
}

fn lookup_movie(
    endpoint: &Endpoint<'_>,
    title: &str,
    overridden: Option<u64>,
) -> Result<MediaInfo, String> {
    let id = match overridden {
        Some(id) => id,
        None => {
            let found = get_json(
                endpoint.base,
                endpoint.credential,
                "/3/search/movie",
                &[("query", title), ("language", endpoint.language)],
            )?;
            let results = found.get("results").cloned().unwrap_or(Value::Null);
            match pick_movie(&results, title) {
                Some((id, _)) => id,
                None => return Ok(no_match(MediaKind::Movie, title)),
            }
        }
    };
    log::info(&format!("metadata-tmdb：{title} → TMDb 电影 {id}"));

    let details = get_json(
        endpoint.base,
        endpoint.credential,
        &format!("/3/movie/{id}"),
        &[("language", endpoint.language)],
    )?;
    let matched_title = text(&details, "title")
        .or_else(|| text(&details, "original_title"))
        .unwrap_or_else(|| title.to_string());
    Ok(MediaInfo {
        status: LookupStatus::Matched,
        source: SOURCE.to_string(),
        media_id: id.to_string(),
        title: matched_title,
        year: release_year(&details, "release_date"),
        overview: text(&details, "overview"),
        poster_url: poster_url(endpoint.image_base, &details),
        season: 0,
        latest_aired: None,
        aired: Vec::new(),
    })
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Query(query) = input else {
            return Ok(StepResult::Failed("metadata-tmdb 只接受 query".into()));
        };
        match lookup(query.title, query.season, query.kind, query.params) {
            Ok(info) => Ok(StepResult::Done(StepOutput::Media(info))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }
}

guyu::register_extension!(Component);

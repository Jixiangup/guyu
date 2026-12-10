//! metadata-tmdb：用 TMDb 补全任务的展示元数据，并查出剧集已播出到第几集。
//!
//! 剧集和动画查 `/3/search/tv`，电影查 `/3/search/movie`；`params` 里给了
//! `{"tmdb_id": N}` 就直接按 ID 取详情，不再搜索。剧集还会取第一季的集列表用于自动补全；
//! 电影的集数字段为空。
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

/// 从搜索结果里选出最像的一部剧，返回 `(id, 名称)`。
///
/// 规则：名称（或原名）规范化后与剧名完全相等的优先，其次是包含剧名的；
/// 同一档里，`anime` 优先动画类（类型 16），`tv` 优先非动画；再同档保持 TMDb 给的热度顺序。
/// 没有任何名称相关的结果就返回 `None`。
pub fn pick_show(results: &Value, title: &str, anime: bool) -> Option<(u64, String)> {
    let wanted = normalize(title);
    if wanted.is_empty() {
        return None;
    }

    let mut best: Option<((u8, u8, usize), u64, String)> = None;
    for (index, show) in results.as_array()?.iter().enumerate() {
        let id = show.get("id").and_then(Value::as_u64)?;
        let name = show.get("name").and_then(Value::as_str).unwrap_or_default();
        let original = show
            .get("original_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let names = [normalize(name), normalize(original)];

        let name_rank = if names.iter().any(|n| *n == wanted) {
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

        let rank = (name_rank, genre_rank, index);
        if best.as_ref().is_none_or(|(current, _, _)| rank < *current) {
            best = Some((rank, id, name.to_string()));
        }
    }
    best.map(|(_, id, name)| (id, name))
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
        let name_rank = if names.iter().any(|n| *n == wanted) {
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

/// 第一季里已播出的集号，升序。
///
/// 最新播出的一集在第一季时，只算不超过它的集；在别的季（说明第一季早已播完）时，
/// 第一季列出的集都算已播出；没有最新播出信息说明还没开播，返回空。
pub fn aired_episodes(season: &Value, last: Option<(u32, u32)>) -> Vec<u32> {
    let Some((last_season, last_episode)) = last else {
        return Vec::new();
    };
    let mut episodes: Vec<u32> = season
        .get("episodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|episode| episode.get("episode_number")?.as_u64())
        .filter_map(|number| u32::try_from(number).ok())
        .filter(|number| *number > 0)
        .filter(|number| last_season != 1 || *number <= last_episode)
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
        latest_aired: None,
        aired: Vec::new(),
    }
}

fn kind_label(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Movie => "电影",
        MediaKind::Tv | MediaKind::Anime => "剧集",
    }
}

fn lookup(title: String, kind: MediaKind, params: String) -> Result<MediaInfo, String> {
    let cfg = config();
    let key = env_value(&cfg, "TMDB_API_KEY")
        .ok_or_else(|| "未配置 TMDB_API_KEY（TMDb 的 API Key 或 v4 读取令牌）".to_string())?;
    let base = env_value(&cfg, "TMDB_BASE_URL").unwrap_or_else(|| DEFAULT_BASE.to_string());
    let image_base =
        env_value(&cfg, "TMDB_IMAGE_BASE").unwrap_or_else(|| DEFAULT_IMAGE_BASE.to_string());
    let language = env_value(&cfg, "TMDB_LANGUAGE").unwrap_or_else(|| "zh-CN".to_string());
    let credential = credential(&key);
    let overridden = parse_override(&params);

    if kind == MediaKind::Movie {
        lookup_movie(
            &base,
            &image_base,
            &credential,
            &language,
            &title,
            overridden,
        )
    } else {
        lookup_show(
            &base,
            &image_base,
            &credential,
            &language,
            &title,
            kind,
            overridden,
        )
    }
}

fn lookup_show(
    base: &str,
    image_base: &str,
    credential: &Credential,
    language: &str,
    title: &str,
    kind: MediaKind,
    overridden: Option<u64>,
) -> Result<MediaInfo, String> {
    let id = match overridden {
        Some(id) => id,
        None => {
            let found = get_json(
                base,
                credential,
                "/3/search/tv",
                &[("query", title), ("language", language)],
            )?;
            let results = found.get("results").cloned().unwrap_or(Value::Null);
            match pick_show(&results, title, matches!(kind, MediaKind::Anime)) {
                Some((id, _)) => id,
                None => return Ok(no_match(kind, title)),
            }
        }
    };
    log::info(&format!("metadata-tmdb：{title} → TMDb 剧集 {id}"));

    let details = get_json(
        base,
        credential,
        &format!("/3/tv/{id}"),
        &[("language", language)],
    )?;
    let matched_title = text(&details, "name")
        .or_else(|| text(&details, "original_name"))
        .unwrap_or_else(|| title.to_string());
    let last = last_episode_to_air(&details);
    let season = get_json(
        base,
        credential,
        &format!("/3/tv/{id}/season/1"),
        &[("language", language)],
    )?;
    let aired = aired_episodes(&season, last);
    let latest_aired = aired.last().copied();
    if let Some(latest) = latest_aired {
        log::info(&format!(
            "metadata-tmdb：TMDb 剧集 {id} 第一季已播出 {} 集，最新第 {latest} 集",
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
        poster_url: poster_url(image_base, &details),
        latest_aired,
        aired,
    })
}

fn lookup_movie(
    base: &str,
    image_base: &str,
    credential: &Credential,
    language: &str,
    title: &str,
    overridden: Option<u64>,
) -> Result<MediaInfo, String> {
    let id = match overridden {
        Some(id) => id,
        None => {
            let found = get_json(
                base,
                credential,
                "/3/search/movie",
                &[("query", title), ("language", language)],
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
        base,
        credential,
        &format!("/3/movie/{id}"),
        &[("language", language)],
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
        poster_url: poster_url(image_base, &details),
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
        match lookup(query.title, query.kind, query.params) {
            Ok(info) => Ok(StepResult::Done(StepOutput::Media(info))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }
}

guyu::register_extension!(Component);

//! metadata-tmdb：从 TMDb 查一部剧已经播出到第几集，用来算出「还缺哪几集」。
//!
//! 流程：
//! 1. 按剧名 `GET /3/search/tv` 找到剧（`params` 里给了 `{"tmdb_id": N}` 就直接用，不再搜索）；
//! 2. `GET /3/tv/{id}` 取 `last_episode_to_air`，它就是「已播出的最新一集」，所以不需要时钟；
//! 3. `GET /3/tv/{id}/season/1` 取第一季的集列表。宿主的媒体库统一放 `Season 01`，
//!    分享里的文件名也是累计集号（`S01E203`），与 TMDb 第一季的编号一致。
//!
//! 搜不到明确匹配的剧时返回错误，而不是退而求其次选第一条：选错剧会把别的剧的集号当缺集去补。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::{MediaKind, SeriesInfo, StepOutput};

use guyu::abi::{http, kv, log};
use serde_json::Value;
use url::Url;
// MediaKind、SeriesInfo 由 generate! 宏在 crate 根导出。

struct Component;

/// 默认接口地址；`TMDB_BASE_URL` 可改成镜像或代理。
pub const DEFAULT_BASE: &str = "https://api.themoviedb.org";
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

fn lookup(title: String, kind: MediaKind, params: String) -> Result<SeriesInfo, String> {
    let cfg = config();
    let key = env_value(&cfg, "TMDB_API_KEY")
        .ok_or_else(|| "未配置 TMDB_API_KEY（TMDb 的 API Key 或 v4 读取令牌）".to_string())?;
    let base = env_value(&cfg, "TMDB_BASE_URL").unwrap_or_else(|| DEFAULT_BASE.to_string());
    let language = env_value(&cfg, "TMDB_LANGUAGE").unwrap_or_else(|| "zh-CN".to_string());
    let credential = credential(&key);

    let overridden = serde_json::from_str::<Value>(&params)
        .ok()
        .and_then(|value| value.get("tmdb_id")?.as_u64());
    let (id, name) = match overridden {
        Some(id) => (id, title.clone()),
        None => {
            let found = get_json(
                &base,
                &credential,
                "/3/search/tv",
                &[("query", title.as_str()), ("language", language.as_str())],
            )?;
            let results = found.get("results").cloned().unwrap_or(Value::Null);
            pick_show(&results, &title, matches!(kind, MediaKind::Anime)).ok_or_else(|| {
                    format!(
                        "TMDb 上没有名称匹配「{title}」的剧；可在任务的 decision_params 里用 {{\"tmdb_id\": 数字}} 指定"
                    )
                })?
        }
    };
    log::info(&format!("metadata-tmdb：{title} → TMDb {id}（{name}）"));

    let details = get_json(
        &base,
        &credential,
        &format!("/3/tv/{id}"),
        &[("language", language.as_str())],
    )?;
    let last = last_episode_to_air(&details);
    let season = get_json(
        &base,
        &credential,
        &format!("/3/tv/{id}/season/1"),
        &[("language", language.as_str())],
    )?;
    let aired = aired_episodes(&season, last);
    let Some(latest) = aired.last().copied() else {
        return Err(format!("TMDb {id}（{name}）的第一季还没有已播出的集"));
    };
    log::info(&format!(
        "metadata-tmdb：TMDb {id} 第一季已播出 {} 集，最新第 {latest} 集",
        aired.len()
    ));
    Ok(SeriesInfo {
        name,
        latest_aired: latest,
        aired,
    })
}

impl Guest for Component {
    fn run(input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Query(query) = input else {
            return Ok(StepResult::Failed("metadata-tmdb 只接受 query".into()));
        };
        match lookup(query.title, query.kind, query.params) {
            Ok(info) => Ok(StepResult::Done(StepOutput::Series(info))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(name: String, _ctx: CallContext) -> Result<String, String> {
        Err(format!("metadata-tmdb 没有动作 {name}"))
    }
}

export!(Component);

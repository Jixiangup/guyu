//! notifier-jellyfin:触发 Jellyfin 库扫描并验证目标文件已入库。
//!
//! 流程(对齐旧实现):
//! 1. notify_scan:POST {JELLYFIN_URL}/Library/Refresh(Authorization: MediaBrowser Token 认证;Jellyfin 12 起不再接受 X-Emby-Token 头),
//!    媒体根非空时带 Path 查询参数定位到库目录;
//! 2. verify_indexed:GET /Items(取最近入库的条目),按「媒体根 + 相对路径」比对 Path,
//!    验证目标文件已出现在 Jellyfin 条目里。扫描是异步的，调用方负责重试等待。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::StepOutput;

use std::fmt::Write as _;

use guyu::abi::http;
use guyu::abi::kv;
use guyu::abi::log;

struct Component;

// ---------- 配置读取 ----------

/// 宿主注入的扩展配置:kv.get("config") 为 env_keys 的 JSON 对象,
/// 单键可通过 kv.get("env/<KEY>") 兜底。
fn config() -> serde_json::Value {
    match kv::get("config") {
        Some(raw) => serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    }
}

pub fn env_value(cfg: &serde_json::Value, key: &str) -> Option<String> {
    if let Some(v) = cfg.get(key).and_then(|v| v.as_str()) {
        if !v.is_empty() {
            return Some(v.to_string());
        }
    }
    kv::get(&format!("env/{key}")).filter(|v| !v.is_empty())
}

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(msg) => format!("Jellyfin 域名不在白名单:{msg}"),
        http::HttpError::Transport(msg) => format!("无法连接 JELLYFIN_URL:{msg}"),
        http::HttpError::Timeout => "Jellyfin 请求超时".to_string(),
    }
}

/// RFC 3986 非保留字符外全部百分号编码(UTF-8 字节逐个编码)。
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 3);
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

// ---------- Jellyfin API ----------

/// /Items 响应(字段以 legacy jellyfin.rs 为准)。
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Items {
    items: Vec<Item>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    #[serde(default)]
    path: Option<String>,
}

fn auth_header(key: &str) -> (String, String) {
    (
        "Authorization".to_string(),
        format!("MediaBrowser Token=\"{key}\""),
    )
}

/// GET 查询并返回所有条目的 Path 列表。
fn get_items(url: &str, key: &str) -> Result<Vec<String>, String> {
    let resp = http::fetch(&http::HttpRequest {
        method: "GET".to_string(),
        url: url.to_string(),
        headers: vec![auth_header(key)],
        body: None,
        timeout_ms: Some(30_000),
    })
    .map_err(http_error)?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("Jellyfin 查询失败(HTTP {})", resp.status));
    }
    let items: Items = serde_json::from_slice(&resp.body)
        .map_err(|_| "Jellyfin 返回的媒体清单格式无效".to_string())?;
    Ok(items
        .items
        .into_iter()
        .filter_map(|item| item.path)
        .collect())
}

/// `relative` 是文件在媒体库内的相对路径（如 `tv/剧名/Season 01/剧名 S01E01.mp4`）。
///
/// 配置了 `JELLYFIN_MEDIA_ROOT` 时要求 Jellyfin 里的路径恰好是 `{根}/{相对路径}`；
/// 没配置时无从得知 Jellyfin 的根，退而比对「以 `/{相对路径}` 结尾」。
pub fn is_indexed(media_root: &str, relative: &str, indexed: &[String]) -> bool {
    let relative = relative.trim_matches('/');
    if relative.is_empty() {
        return false;
    }
    let media_root = media_root.trim_end_matches('/');
    indexed.iter().any(|path| {
        let path = path.trim_end_matches('/');
        if media_root.is_empty() {
            path == relative || path.ends_with(&format!("/{relative}"))
        } else {
            path == format!("{media_root}/{relative}")
        }
    })
}

fn notify_scan(lib: String) -> Result<(), String> {
    let cfg = config();
    let base = env_value(&cfg, "JELLYFIN_URL")
        .ok_or_else(|| "未配置 JELLYFIN_URL/JELLYFIN_API_KEY".to_string())?;
    let key = env_value(&cfg, "JELLYFIN_API_KEY")
        .ok_or_else(|| "未配置 JELLYFIN_URL/JELLYFIN_API_KEY".to_string())?;
    let media_root = env_value(&cfg, "JELLYFIN_MEDIA_ROOT").unwrap_or_default();
    let media_root = media_root.trim_end_matches('/');
    let lib = lib.trim_start_matches('/').to_string();
    let mut url = format!("{}/Library/Refresh", base.trim_end_matches('/'));
    // Path 可选:媒体根非空时定位到库目录;本地开发媒体根为空则触发全库扫描。
    if !media_root.is_empty() && !lib.is_empty() {
        let _ = write!(
            url,
            "?Path={}",
            percent_encode(&format!("{media_root}/{lib}"))
        );
    } else {
        log::info("JELLYFIN_MEDIA_ROOT 未配置,触发 Jellyfin 全库扫描");
    }
    let resp = http::fetch(&http::HttpRequest {
        method: "POST".to_string(),
        url,
        headers: vec![auth_header(&key)],
        body: None,
        timeout_ms: Some(30_000),
    })
    .map_err(http_error)?;
    match resp.status {
        200..=299 => {
            log::info("已触发 Jellyfin 库扫描");
            Ok(())
        }
        401 | 403 => Err("Jellyfin 拒绝访问,请核对 JELLYFIN_API_KEY".to_string()),
        status => Err(format!("Jellyfin 扫描请求失败(HTTP {status})")),
    }
}

fn verify_indexed(path: String) -> Result<bool, String> {
    let cfg = config();
    let base = env_value(&cfg, "JELLYFIN_URL")
        .ok_or_else(|| "未配置 JELLYFIN_URL/JELLYFIN_API_KEY".to_string())?;
    let key = env_value(&cfg, "JELLYFIN_API_KEY")
        .ok_or_else(|| "未配置 JELLYFIN_URL/JELLYFIN_API_KEY".to_string())?;
    let media_root = env_value(&cfg, "JELLYFIN_MEDIA_ROOT").unwrap_or_default();

    // 条目名在拿到元数据后会变成剧集标题，不再等于文件名，所以不能按文件名搜索；
    // 改为取最近入库的条目，用路径比对。
    let recent = format!(
        "{}/Items?Recursive=true&Fields=Path&IncludeItemTypes=Episode,Movie&SortBy=DateCreated&SortOrder=Descending&Limit=200",
        base.trim_end_matches('/'),
    );
    let indexed = get_items(&recent, &key)?;
    Ok(is_indexed(&media_root, &path, &indexed))
}

impl Guest for Component {
    fn run(input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Notify(request) = input else {
            return Ok(StepResult::Failed("notifier-jellyfin 只接受 notify".into()));
        };
        if request.path.is_empty() {
            return match notify_scan(request.library) {
                Ok(()) => Ok(StepResult::Done(StepOutput::Indexed(false))),
                Err(message) => Ok(StepResult::Failed(message)),
            };
        }
        match verify_indexed(request.path) {
            Ok(indexed) => Ok(StepResult::Done(StepOutput::Indexed(indexed))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(name: String, _ctx: CallContext) -> Result<String, String> {
        Err(format!("notifier-jellyfin 没有动作 {name}"))
    }
}

export!(Component);

//! notifier-jellyfin:触发 Jellyfin 库扫描并验证目标文件已入库。
//!
//! 流程(对齐 media-bot-legacy/src/jellyfin.rs):
//! 1. notify_scan:POST {JELLYFIN_URL}/Library/Refresh(X-Emby-Token 认证),
//!    媒体根非空时带 Path 查询参数定位到库目录;
//! 2. verify_indexed:GET /Items(SearchTerm=文件名 + Path 精确匹配,
//!    并以按路径查询兜底),验证目标路径已出现在 Jellyfin 条目 Path 中。

wit_bindgen::generate!({ path: "../../wit", world: "notifier-plugin" });

use std::fmt::Write as _;

use media_bot::abi::http;
use media_bot::abi::kv;
use media_bot::abi::log;

struct Component;

// ---------- 配置读取 ----------

/// 宿主注入的插件配置:kv.get("config") 为 env_keys 的 JSON 对象,
/// 单键可通过 kv.get("env/<KEY>") 兜底。
fn config() -> serde_json::Value {
    match kv::get("config") {
        Some(raw) => serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    }
}

fn env_value(cfg: &serde_json::Value, key: &str) -> Option<String> {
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
fn percent_encode(s: &str) -> String {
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

/// GET 查询并返回所有条目的 Path 列表。
fn get_items(url: &str, key: &str) -> Result<Vec<String>, String> {
    let resp = http::fetch(&http::HttpRequest {
        method: "GET".to_string(),
        url: url.to_string(),
        headers: vec![("X-Emby-Token".to_string(), key.to_string())],
        body: None,
        timeout_ms: Some(30_000),
    })
    .map_err(http_error)?;
    if !(200..300).contains(&resp.status) {
        return Err(format!("Jellyfin 查询失败(HTTP {})", resp.status));
    }
    let items: Items = serde_json::from_slice(&resp.body)
        .map_err(|_| "Jellyfin 返回的媒体清单格式无效".to_string())?;
    Ok(items.items.into_iter().filter_map(|item| item.path).collect())
}

impl Guest for Component {
    fn notify_scan(lib: String, _params: String) -> Result<(), String> {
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
            let _ = write!(url, "?Path={}", percent_encode(&format!("{media_root}/{lib}")));
        } else {
            log::info("JELLYFIN_MEDIA_ROOT 未配置,触发 Jellyfin 全库扫描");
        }
        let resp = http::fetch(&http::HttpRequest {
            method: "POST".to_string(),
            url,
            headers: vec![("X-Emby-Token".to_string(), key)],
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

    fn verify_indexed(path: String, _params: String) -> Result<bool, String> {
        let cfg = config();
        let base = env_value(&cfg, "JELLYFIN_URL")
            .ok_or_else(|| "未配置 JELLYFIN_URL/JELLYFIN_API_KEY".to_string())?;
        let key = env_value(&cfg, "JELLYFIN_API_KEY")
            .ok_or_else(|| "未配置 JELLYFIN_URL/JELLYFIN_API_KEY".to_string())?;
        // path 为 Jellyfin 容器视角完整路径(宿主已拼好前缀);
        // JELLYFIN_MEDIA_ROOT 为空(本地开发)时同样按 path 原样查询。
        let target = path.trim_end_matches('/');
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        // 1) 按 legacy jellyfin.rs 的 indexed():SearchTerm=文件名 + Path 精确匹配。
        let search = format!(
            "{}/Items?SearchTerm={}&Recursive=true&Fields=Path&IncludeItemTypes=Episode,Movie",
            base.trim_end_matches('/'),
            percent_encode(&name)
        );
        let indexed = get_items(&search, &key)?;
        if indexed.iter().any(|p| p.trim_end_matches('/') == target) {
            return Ok(true);
        }
        // 2) 兜底:按媒体路径直接查询。
        let by_path = format!(
            "{}/Items?Path={}&Recursive=true&Fields=Path",
            base.trim_end_matches('/'),
            percent_encode(&path)
        );
        let indexed = get_items(&by_path, &key)?;
        Ok(indexed.iter().any(|p| p.trim_end_matches('/') == target))
    }
}

export!(Component);

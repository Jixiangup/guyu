//! downloader-openlist:通过 OpenList(夸克挂载)下载文件到宿主暂存目录并核对大小。
//!
//! 流程(对齐旧实现):
//! 1. 挂载下路径 = OPENLIST_ROOT + 云内路径;
//! 2. POST {OPENLIST_URL}/api/fs/list 列出父目录(Authorization: token),
//!    按文件名匹配条目拿到 size 与 sign;
//! 3. 下载 URL = {OPENLIST_URL}/p{挂载路径}(sign 非空时带 ?sign=),由宿主流式搬运;
//! 4. 云上 size 与实际字节数不符时报错跳过;清单 size 不符仅告警。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::{CloudFile, DownloadedFile, StepOutput};

use std::fmt::Write as _;

use guyu::abi::filesystem;
use guyu::abi::http;
use guyu::abi::kv;
use guyu::abi::log;
// CloudFile / DownloadedFile 由 generate! 宏在 crate 根直接导出,无需再 use。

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

// ---------- OpenList API ----------

/// POST /api/fs/list 响应(字段以 legacy openlist.rs 为准)。
#[derive(serde::Deserialize)]
struct ApiResponse {
    code: u16,
    data: Option<Listing>,
}

#[derive(serde::Deserialize)]
struct Listing {
    #[serde(default)]
    content: Vec<Entry>,
    total: usize,
}

#[derive(Clone, serde::Deserialize)]
struct Entry {
    name: String,
    size: u64,
    #[serde(default)]
    is_dir: bool,
    #[serde(default)]
    sign: String,
}

/// 列目录(分页),对应 legacy openlist.rs 的 `list()`。
fn list_dir(base: &str, token: &str, path: &str) -> Result<Vec<Entry>, String> {
    let url = format!("{}/api/fs/list", base.trim_end_matches('/'));
    let mut entries: Vec<Entry> = Vec::new();
    for page in 1u32..=100 {
        let body = serde_json::json!({
            "path": path,
            "page": page,
            "per_page": 100,
            "refresh": page == 1,
        })
        .to_string()
        .into_bytes();
        let resp = http::fetch(&http::HttpRequest {
            method: "POST".to_string(),
            url: url.clone(),
            headers: vec![
                ("Authorization".to_string(), token.to_string()),
                ("Content-Type".to_string(), "application/json".to_string()),
            ],
            body: Some(body),
            timeout_ms: Some(30_000),
        })
        .map_err(http_error)?;
        if !(200..300).contains(&resp.status) {
            return Err(format!("OpenList 列目录失败(HTTP {})", resp.status));
        }
        let parsed: ApiResponse = serde_json::from_slice(&resp.body)
            .map_err(|_| "OpenList 列目录返回了无法识别的响应".to_string())?;
        match parsed.code {
            200 => {}
            401 | 403 => {
                return Err("OpenList 拒绝访问,请核对 OPENLIST_TOKEN 和目录权限".to_string());
            }
            code => {
                return Err(format!(
                    "OpenList 无法读取 {path}({code})。请检查挂载路径和夸克登录状态"
                ));
            }
        }
        let data = parsed
            .data
            .ok_or_else(|| "OpenList 缺少目录数据".to_string())?;
        let empty = data.content.is_empty();
        entries.extend(data.content);
        if entries.len() >= data.total {
            return Ok(entries);
        }
        if empty {
            return Err("OpenList 目录分页返回不完整,请重试".to_string());
        }
    }
    Err("OpenList 目录条目过多,请为剧集设置独立的存放目录".to_string())
}

/// OpenList 按目录缓存列表，`refresh` 只刷新被列的那一层。刚转存出来的目录如果挂在
/// 已缓存的旧父目录下，会报「object not found」，所以从挂载根逐层往下刷新到 `parent` 的上一层。
fn refresh_ancestors(base: &str, token: &str, root: &str, parent: &str) -> Result<(), String> {
    let root = root.trim_end_matches('/');
    let relative = parent
        .strip_prefix(root)
        .unwrap_or_default()
        .trim_matches('/');
    let parts: Vec<&str> = relative
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let Some((_, ancestors)) = parts.split_last() else {
        return Ok(());
    };

    let mut current = if root.is_empty() {
        "/".to_string()
    } else {
        root.to_string()
    };
    list_dir(base, token, &current)?;
    for part in ancestors {
        // 同样保持 `/` 分隔,不能走 filesystem::join(Windows 上会变成 `\`)。
        current = format!("{}/{}", current.trim_end_matches('/'), part);
        list_dir(base, token, &current)?;
    }
    Ok(())
}

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(msg) => format!("OpenList 域名不在白名单:{msg}"),
        http::HttpError::Transport(msg) => {
            format!("无法连接 OpenList,请检查 OPENLIST_URL 和服务状态:{msg}")
        }
        http::HttpError::Timeout => "OpenList 请求超时".to_string(),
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

/// OpenList 下载 URL:{base}/p/{挂载路径}(sign 非空时追加 ?sign=),
/// 对应 legacy openlist.rs 的 `url()` 与 `download()`。
pub fn download_url(base: &str, path: &str, sign: &str) -> String {
    let encoded = path
        .trim_start_matches('/')
        .split('/')
        .map(percent_encode)
        .collect::<Vec<_>>()
        .join("/");
    let mut url = format!("{}/p/{encoded}", base.trim_end_matches('/'));
    if !sign.is_empty() {
        let _ = write!(url, "?sign={}", percent_encode(sign));
    }
    url
}

/// 目录列表里等待新文件出现的最多尝试次数。
const LIST_ATTEMPTS: usize = 8;

fn download_one(
    base: &str,
    token: &str,
    root: &str,
    file: &CloudFile,
) -> Result<DownloadedFile, String> {
    if file.id.is_empty() {
        return Err("云内路径为空".to_string());
    }
    // 挂载下路径 = OPENLIST_ROOT + 云内路径。
    // 这是 OpenList 的 API 路径,必须用 `/` 分隔:宿主的 filesystem::join 在 Windows
    // 上会输出 `\`,OpenList 解析不了会报 500。云内路径也先把 `\` 归一化为 `/`。
    let relative = file.id.replace('\\', "/");
    let relative = relative.trim_start_matches('/');
    let mounted = format!("{}/{}", root.trim_end_matches('/'), relative);
    // 列出父目录,按文件名匹配条目拿到 size 与 sign。
    let parent = match mounted.rfind('/') {
        Some(0) => "/".to_string(),
        Some(pos) => mounted[..pos].to_string(),
        None => root.to_string(),
    };
    let last = mounted.rsplit('/').next().unwrap_or_default();
    // 夸克刚转存完的文件要隔一会儿才出现在目录列表里。扩展里没有 sleep，
    // 每次重试自带的几次网络往返就是间隔。
    let mut entry = None;
    let mut listed: Vec<String> = Vec::new();
    for _ in 0..LIST_ATTEMPTS {
        refresh_ancestors(base, token, root, &parent)?;
        let entries = list_dir(base, token, &parent)?;
        listed = entries.iter().map(|e| e.name.clone()).collect();
        entry = entries
            .iter()
            .find(|e| !e.is_dir && e.name == last)
            .or_else(|| entries.iter().find(|e| !e.is_dir && e.name == file.name))
            .cloned();
        if entry.is_some() {
            break;
        }
    }
    let Some(entry) = entry else {
        return Err(format!(
            "OpenList 挂载目录下未找到文件 {}({mounted})，列目录 {parent} 实际有 {} 个条目：{}",
            file.name,
            listed.len(),
            listed.join(" | ")
        ));
    };
    // 云盘路径以 `/` 开始，暂存接口接收的是相对路径。
    let dest = relative.to_string();
    if let Some((parent, _)) = dest.rsplit_once('/')
        && !parent.is_empty()
    {
        filesystem::create_dir_all(parent)
            .map_err(|error| format!("无法创建暂存子目录:{error}"))?;
    }
    let url = download_url(base, &mounted, &entry.sign);
    let actual = filesystem::download(
        &url,
        &[("Authorization".to_string(), token.to_string())],
        &dest,
    )
    .map_err(|e| format!("OpenList 下载失败:{e}"))?;
    log::info(&format!("OpenList 已下载 {}({actual} 字节)", file.name));
    // 云上 size 已知且与实际不符:报错跳过。
    if entry.size > 0 && entry.size != actual {
        log::warn(&format!(
            "{} 云上记录大小 {} 字节与实际下载 {} 字节不符,跳过",
            file.name, entry.size, actual
        ));
        return Err(format!(
            "大小核对失败:云上记录 {} 字节,实际下载 {} 字节",
            entry.size, actual
        ));
    }
    // 清单 size 与实际不符:仅告警,不强制失败。
    if let Some(expected) = file.size {
        if expected != actual {
            log::warn(&format!(
                "{} 清单大小 {} 与实际下载 {} 字节不符",
                file.name, expected, actual
            ));
        }
    }
    Ok(DownloadedFile {
        path: dest,
        size: actual,
    })
}

fn download(files: Vec<CloudFile>) -> Result<Vec<DownloadedFile>, String> {
    let cfg = config();
    let base = env_value(&cfg, "OPENLIST_URL").ok_or_else(|| "未配置 OPENLIST_URL".to_string())?;
    // OpenList 未开启 API 认证时没有令牌，留空即可：Authorization 头带空值不影响无认证实例。
    let token = env_value(&cfg, "OPENLIST_TOKEN").unwrap_or_default();
    let root = env_value(&cfg, "OPENLIST_ROOT").unwrap_or_else(|| "/quark-tv".to_string());
    let root = root.trim_end_matches('/').to_string();
    if !root.starts_with('/') {
        return Err("OPENLIST_ROOT 应填写完整的挂载路径,例如 /quark-tv".to_string());
    }
    let mut downloaded = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for file in &files {
        match download_one(&base, &token, &root, file) {
            Ok(df) => downloaded.push(df),
            Err(reason) => failures.push(format!("{}:{reason}", file.name)),
        }
    }
    if !failures.is_empty() {
        return Err(format!("下载失败:{}", failures.join(";")));
    }
    if downloaded.is_empty() {
        return Err("没有可下载的文件".to_string());
    }
    Ok(downloaded)
}

impl Guest for Component {
    fn run(input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::RemoteFiles(files) = input else {
            return Ok(StepResult::Failed(
                "downloader-openlist 只接受 remote-files".into(),
            ));
        };
        match download(files) {
            Ok(files) => Ok(StepResult::Done(StepOutput::LocalFiles(files))),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(name: String, _ctx: CallContext) -> Result<String, String> {
        Err(format!("downloader-openlist 没有动作 {name}"))
    }
}

export!(Component);

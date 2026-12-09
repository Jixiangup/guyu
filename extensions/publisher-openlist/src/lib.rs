//! publisher-openlist：整理完成后，把成品经 OpenList 上传到媒体库所在的机器。
//!
//! 宿主和媒体库（如 Jellyfin 所在的 NAS）不在同一台机器时，整理好的文件还在宿主本地。
//! 本扩展把它们通过 OpenList 的 `PUT /api/fs/put` 送到 `PUBLISH_OPENLIST_ROOT` 指向的目录，
//! 该目录在 OpenList 里应是一个挂载了媒体库目录的 Local 存储。
//!
//! 流程：
//! 1. 目标路径 = `PUBLISH_OPENLIST_ROOT` + 文件在媒体库里的相对路径；
//! 2. `POST /api/fs/get` 查目标是否已存在且大小一致，是则跳过，重试任务不会重复上传；
//! 3. 宿主流式上传字节（扩展自己不接触文件内容）；
//! 4. 再次 `fs/get` 核对大小，不一致即失败。
//!
//! 未配置 `PUBLISH_OPENLIST_ROOT` 时本扩展什么都不做，视为宿主本机就是媒体库。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::{PublishedFile, StepOutput};

use std::fmt::Write as _;

use guyu::abi::{filesystem, http, kv, log};
// PublishedFile 由 generate! 宏在 crate 根导出。

struct Component;

/// 宿主注入的扩展配置:kv.get("config") 为 env_keys 的 JSON 对象。
fn config() -> serde_json::Value {
    match kv::get("config") {
        Some(raw) => serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    }
}

fn env_value(cfg: &serde_json::Value, key: &str) -> Option<String> {
    if let Some(value) = cfg.get(key).and_then(|v| v.as_str())
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    kv::get(&format!("env/{key}")).filter(|v| !v.is_empty())
}

/// RFC 3986 非保留字符外全部百分号编码（UTF-8 字节逐个编码）。
pub fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 3);
    for &byte in text.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

/// 拼出文件在 OpenList 里的绝对路径。
///
/// `root` 必须以 `/` 开头；`target` 是媒体库内的相对路径。路径里出现 `..` 或空段会被拒绝，
/// 免得一个畸形的剧名把文件写到挂载目录之外。
pub fn remote_path(root: &str, target: &str) -> Result<String, String> {
    if !root.starts_with('/') {
        return Err(format!(
            "PUBLISH_OPENLIST_ROOT 应填写 OpenList 里的完整挂载路径，例如 /nas-media，当前是 {root}"
        ));
    }
    let mut parts: Vec<&str> = root.split('/').filter(|part| !part.is_empty()).collect();
    let root_len = parts.len();
    for part in target.split('/').filter(|part| !part.is_empty()) {
        if part == ".." || part == "." {
            return Err(format!("目标路径含有非法片段 {part}：{target}"));
        }
        parts.push(part);
    }
    if parts.len() == root_len {
        return Err("目标路径为空".to_string());
    }
    Ok(format!("/{}", parts.join("/")))
}

/// `PUT /api/fs/put` 的请求头。路径放在 `File-Path` 里，必须百分号编码。
pub fn put_headers(token: &str, path: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), token.to_string()),
        ("File-Path".to_string(), percent_encode(path)),
        (
            "Content-Type".to_string(),
            "application/octet-stream".to_string(),
        ),
    ]
}

/// OpenList 的统一响应：HTTP 状态通常是 200，成败看 body 里的 `code`。
#[derive(serde::Deserialize)]
pub struct ApiReply {
    pub code: u16,
    #[serde(default)]
    pub message: String,
    pub data: Option<serde_json::Value>,
}

/// 解析 OpenList 响应体。
pub fn parse_reply(body: &[u8]) -> Result<ApiReply, String> {
    serde_json::from_slice(body).map_err(|_| "OpenList 返回了无法识别的响应".to_string())
}

/// 从 `fs/get` 的响应里取出文件大小；对象不存在返回 `None`。
pub fn remote_size(reply: &ApiReply) -> Option<u64> {
    if reply.code != 200 {
        return None;
    }
    reply.data.as_ref()?.get("size")?.as_u64()
}

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(msg) => format!("OpenList 域名不在白名单:{msg}"),
        http::HttpError::Transport(msg) => {
            format!("无法连接 OpenList，请检查 OPENLIST_URL 和服务状态:{msg}")
        }
        http::HttpError::Timeout => "OpenList 请求超时".to_string(),
    }
}

/// 查远端文件大小；不存在返回 `Ok(None)`。
fn stat_remote(base: &str, token: &str, path: &str) -> Result<Option<u64>, String> {
    let body = serde_json::json!({ "path": path, "password": "", "page": 1, "per_page": 0 })
        .to_string()
        .into_bytes();
    let response = http::fetch(&http::HttpRequest {
        method: "POST".to_string(),
        url: format!("{}/api/fs/get", base.trim_end_matches('/')),
        headers: vec![
            ("Authorization".to_string(), token.to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ],
        body: Some(body),
        timeout_ms: Some(30_000),
    })
    .map_err(http_error)?;
    if matches!(response.status, 401 | 403) {
        return Err("OpenList 拒绝访问，请核对 OPENLIST_TOKEN".to_string());
    }
    let reply = parse_reply(&response.body)?;
    if reply.code == 401 || reply.code == 403 {
        return Err("OpenList 拒绝访问，请核对 OPENLIST_TOKEN 和目录权限".to_string());
    }
    Ok(remote_size(&reply))
}

fn publish_one(base: &str, token: &str, root: &str, file: &PublishedFile) -> Result<(), String> {
    let path = remote_path(root, &file.target)?;

    if stat_remote(base, token, &path)? == Some(file.size) {
        log::info(&format!(
            "publisher-openlist：{path} 已存在且大小一致，跳过上传"
        ));
        return Ok(());
    }

    log::info(&format!(
        "publisher-openlist：上传 {} → {path}（{} 字节）",
        file.source, file.size
    ));
    let url = format!("{}/api/fs/put", base.trim_end_matches('/'));
    let response = filesystem::upload(&file.source, &url, "PUT", &put_headers(token, &path))
        .map_err(|e| format!("上传 {} 失败:{e}", file.target))?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "OpenList 上传 {} 失败（HTTP {}）",
            file.target, response.status
        ));
    }
    let reply = parse_reply(&response.body)?;
    if reply.code != 200 {
        return Err(format!(
            "OpenList 拒绝写入 {path}（{}：{}）。请确认该路径是可写的 Local 存储",
            reply.code, reply.message
        ));
    }

    match stat_remote(base, token, &path)? {
        Some(size) if size == file.size => Ok(()),
        Some(size) => Err(format!(
            "上传后大小核对失败：{path} 远端 {size} 字节，本地 {} 字节",
            file.size
        )),
        None => Err(format!("上传后在 OpenList 里找不到 {path}")),
    }
}

fn publish(files: &[PublishedFile]) -> Result<bool, String> {
    let cfg = config();
    let Some(root) = env_value(&cfg, "PUBLISH_OPENLIST_ROOT") else {
        log::info(
            "publisher-openlist：未配置 PUBLISH_OPENLIST_ROOT，视为宿主本机就是媒体库，跳过发布",
        );
        return Ok(false);
    };
    let base = env_value(&cfg, "OPENLIST_URL")
        .ok_or_else(|| "未配置 OPENLIST_URL/OPENLIST_TOKEN".to_string())?;
    let token = env_value(&cfg, "OPENLIST_TOKEN")
        .ok_or_else(|| "未配置 OPENLIST_URL/OPENLIST_TOKEN".to_string())?;

    for file in files {
        publish_one(&base, &token, &root, file)?;
    }
    log::info(&format!(
        "publisher-openlist：已发布 {} 个文件",
        files.len()
    ));
    Ok(true)
}

impl Guest for Component {
    fn run(input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::LibraryFiles(files) = input else {
            return Ok(StepResult::Failed(
                "publisher-openlist 只接受 library-files".into(),
            ));
        };
        match publish(&files) {
            Ok(true) => Ok(StepResult::Done(StepOutput::LibraryFiles(files))),
            Ok(false) => Ok(StepResult::Skip),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(name: String, _ctx: CallContext) -> Result<String, String> {
        Err(format!("publisher-openlist 没有动作 {name}"))
    }
}

export!(Component);

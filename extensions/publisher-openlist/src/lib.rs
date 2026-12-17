//! publisher-openlist：整理完成后，把成品经 OpenList 上传到媒体库所在的机器。
//!
//! 宿主和媒体库（如 Jellyfin 所在的 NAS）不在同一台机器时，整理好的文件还在宿主本地。
//! 本扩展把它们通过 OpenList 送到 `PUBLISH_OPENLIST_ROOT` 指向的目录，该目录在 OpenList
//! 里应是一个挂载了媒体库目录的 Local 存储。
//!
//! 流程：
//! 1. 目标路径 = `PUBLISH_OPENLIST_ROOT` + 文件在媒体库里的相对路径；
//! 2. `POST /api/fs/get` 查目标是否已存在且大小一致，是则跳过，重试任务不会重复上传；
//! 3. 算本地 sha256，走 OpenList v4.2.9 的多段上传协议：
//!    `multipart/init` → 按已收块补传缺失块 → `multipart/complete`；
//!    服务端不支持或禁用了多段上传时回退到单次 `PUT /api/fs/put`；
//! 4. 上传后再查一次大小，并用流式 GET 算远端 sha256 与本地比对。
//!
//! 扩展自己不接触文件内容：分块上传用 `filesystem::upload-range` 只发文件的一个字节区间，
//! 远端校验用 `http::digest` 流式计算摘要。
//!
//! 未配置 `PUBLISH_OPENLIST_ROOT` 时本扩展什么都不做，视为宿主本机就是媒体库。

use guyu_extension_api as guyu;

use std::fmt::Write as _;

use guyu::abi::types::{PublishedFile, StepOutput};
use guyu::abi::{clock, filesystem, http, kv, log};
use guyu::{CallContext, StepInput, StepResult};

struct Component;

/// 多段上传 init 时建议的块大小：取 8 MiB，服务端有更小的上限时会在响应里回传实际值。
const SUGGESTED_CHUNK_SIZE: u64 = 8 * 1024 * 1024;

/// 单个块遇到 429/409 时的最大重试次数（含退避等待）。
const CHUNK_RETRIES: u64 = 8;

/// 抽样校验每段的大小。
const SAMPLE_SEGMENT: u64 = 4 * 1024 * 1024;

/// 上传后校验档位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    /// 完整 sha256：现有行为，读取远端整份文件。
    Full,
    /// 抽样校验：首/中/尾各 4 MiB；文件不足 12 MiB 时退化为完整校验。
    Sample,
    /// 只比大小，不做内容校验。
    Size,
}

impl VerifyMode {
    /// 解析配置值。缺失视为 `full`，未知值必须报错并带上原值。
    pub fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None | Some("") | Some("full") => Ok(Self::Full),
            Some("sample") => Ok(Self::Sample),
            Some("size") => Ok(Self::Size),
            Some(other) => Err(format!(
                "未知的上传后校验档位「{other}」，可选 full、sample、size"
            )),
        }
    }
}

/// 退避起点毫秒数；OpenList 的并发窗口一般在一个网络往返内释放。
const CHUNK_BACKOFF_BASE_MS: u64 = 150;

/// 退避步长与上限；宿主单次 sleep 也有上限，别把工作线程睡太久。
const CHUNK_BACKOFF_STEP_MS: u64 = 50;
const CHUNK_BACKOFF_MAX_MS: u64 = 500;

// ---------- 配置读取 ----------

/// 宿主注入的扩展配置:kv.get("config") 为 env_keys 的 JSON 对象。
fn config() -> serde_json::Value {
    match kv::get("config") {
        Some(raw) => serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null),
        None => serde_json::Value::Null,
    }
}

/// 读取配置项：优先取宿主注入的 JSON，再退回 `env/<KEY>` 单键。
pub fn env_value(cfg: &serde_json::Value, key: &str) -> Option<String> {
    if let Some(value) = cfg.get(key).and_then(|v| v.as_str())
        && !value.is_empty()
    {
        return Some(value.to_string());
    }
    kv::get(&format!("env/{key}")).filter(|value| !value.is_empty())
}

// ---------- 路径与请求头 ----------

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

/// 只有 `Authorization` 的请求头：查询、校验等不带请求体的接口用。
pub fn auth_headers(token: &str) -> Vec<(String, String)> {
    vec![("Authorization".to_string(), token.to_string())]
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

/// `POST /api/fs/multipart/init` 的请求头。
///
/// `File-Path` 放百分号编码后的完整远端路径；`X-File-Sha256` 让服务端能提前校验，
/// 同时也把本地摘要留在了服务端日志里，出问题时可对照。
///
/// 不带 `Content-Type`：OpenList 把 init 的 Content-Type 当成**文件的 MIME**（缺省才按扩展名
/// 推断），写成 `application/json` 会让媒体库把视频记成 JSON。
pub fn init_headers(
    token: &str,
    path: &str,
    size: u64,
    chunk_size: u64,
    sha256: &str,
) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), token.to_string()),
        ("File-Path".to_string(), percent_encode(path)),
        ("X-File-Size".to_string(), size.to_string()),
        ("X-Chunk-Size".to_string(), chunk_size.to_string()),
        ("X-File-Sha256".to_string(), sha256.to_string()),
    ]
}

/// `PUT /api/fs/multipart/chunk` 的请求头；块序号从 0 开始。
pub fn chunk_headers(token: &str, upload_id: &str, index: u64) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), token.to_string()),
        ("X-Upload-Id".to_string(), upload_id.to_string()),
        ("X-Chunk-Index".to_string(), index.to_string()),
        (
            "Content-Type".to_string(),
            "application/octet-stream".to_string(),
        ),
    ]
}

/// `POST /api/fs/multipart/complete` 的请求头。
pub fn complete_headers(token: &str, upload_id: &str) -> Vec<(String, String)> {
    vec![
        ("Authorization".to_string(), token.to_string()),
        ("X-Upload-Id".to_string(), upload_id.to_string()),
        ("Content-Type".to_string(), "application/json".to_string()),
    ]
}

// ---------- 响应解析 ----------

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

/// `multipart/init` 响应里的 `data`。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MultipartUpload {
    pub upload_id: String,
    #[serde(default)]
    pub state: String,
    /// 服务端最终采用的块大小，分块计划必须以它为准。
    pub chunk_size: u64,
    pub total_chunks: u64,
    /// 已收到的块索引闭区间；新会话为 `null`（实测 init 响应即如此）。
    #[serde(default)]
    pub received: Option<Vec<[u64; 2]>>,
    #[serde(default)]
    pub received_bytes: u64,
    /// 服务端是否命中了旧的上传会话。
    #[serde(default)]
    pub resumed: bool,
}

/// 解析 `multipart/init` 的响应 `data`。
pub fn parse_multipart_upload(reply: &ApiReply) -> Result<MultipartUpload, String> {
    let data = reply.data.as_ref().ok_or_else(|| {
        format!(
            "OpenList 多段上传 init 响应缺少 data（code {}，message {}）",
            reply.code, reply.message
        )
    })?;
    serde_json::from_value(data.clone())
        .map_err(|error| format!("OpenList 多段上传 init 响应无法解析：{error}"))
}

/// `multipart/complete` 响应里的 `data`。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MultipartCompletion {
    /// 只有 `completed` 才算真正完成。
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub attempt: Option<u64>,
}

/// 解析 `multipart/complete` 的响应 `data`。
pub fn parse_multipart_completion(reply: &ApiReply) -> Result<MultipartCompletion, String> {
    let data = reply.data.as_ref().ok_or_else(|| {
        format!(
            "OpenList 多段上传 complete 响应缺少 data（code {}，message {}）",
            reply.code, reply.message
        )
    })?;
    serde_json::from_value(data.clone())
        .map_err(|error| format!("OpenList 多段上传 complete 响应无法解析：{error}"))
}

/// `GET /api/fs/multipart/status` 响应里的 `data`；complete 没完成时用它补充诊断信息。
#[derive(Debug, Clone, serde::Deserialize)]
pub struct MultipartStatus {
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub attempt: Option<u64>,
    #[serde(default)]
    pub received_bytes: u64,
    #[serde(default)]
    pub size: u64,
}

/// 解析 `multipart/status` 的响应 `data`。
pub fn parse_multipart_status(reply: &ApiReply) -> Result<MultipartStatus, String> {
    let data = reply.data.as_ref().ok_or_else(|| {
        format!(
            "OpenList 多段上传 status 响应缺少 data（code {}，message {}）",
            reply.code, reply.message
        )
    })?;
    serde_json::from_value(data.clone())
        .map_err(|error| format!("OpenList 多段上传 status 响应无法解析：{error}"))
}

// ---------- 分块计划 ----------

/// 一个待上传的块；`index` 是 OpenList 的块序号（从 0 开始）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk {
    pub index: u64,
    pub offset: u64,
    pub length: u64,
}

/// 由 init 返回的块大小与 `received` 区间算出还缺哪些块。
///
/// `received` 是服务端已收到的**块索引闭区间**列表，实测传完 3 块后返回 `[[0,2]]`。
/// 收到的区间只用来跳过已上传的块；块边界始终按服务端回传的 `chunk_size` 重算，
/// 不信任客户端最初建议的块大小。
pub fn missing_chunks(
    total_size: u64,
    chunk_size: u64,
    total_chunks: u64,
    received: &[[u64; 2]],
) -> Result<Vec<Chunk>, String> {
    if total_size == 0 {
        return Ok(Vec::new());
    }
    if chunk_size == 0 {
        return Err(
            "OpenList 多段上传返回的块大小为 0，无法规划分块。请升级 OpenList 后重试".to_string(),
        );
    }
    if total_chunks == 0 {
        return Err(
            "OpenList 多段上传返回的 total_chunks 为 0，无法规划分块。请升级 OpenList 后重试"
                .to_string(),
        );
    }
    let expected_chunks = total_size.div_ceil(chunk_size);
    if total_chunks != expected_chunks {
        return Err(format!(
            "OpenList 多段上传的分块计划不一致：服务端 total_chunks={total_chunks}，按 {total_size} 字节与块大小 {chunk_size} 计算应为 {expected_chunks}。请确认服务端没有裁剪 X-Chunk-Size"
        ));
    }

    let chunk_count = usize::try_from(total_chunks)
        .map_err(|_| format!("OpenList 返回的 total_chunks {total_chunks} 超出本机可表示范围"))?;
    let mut covered = vec![false; chunk_count];
    for range in received {
        let [start, end] = *range;
        if start > end {
            return Err(format!(
                "OpenList 返回的 received 区间非法：[{start}, {end}]。请检查 OpenList 日志"
            ));
        }
        // 区间尾部越界时按总块数截断：宁可漏算已收（complete 会报未完成），也不要重传已收块。
        let last = end.min(total_chunks - 1);
        if start > last {
            continue;
        }
        for index in start..=last {
            let slot = usize::try_from(index)
                .map_err(|_| format!("OpenList 返回的块序号 {index} 超出本机可表示范围"))?;
            if let Some(flag) = covered.get_mut(slot) {
                *flag = true;
            }
        }
    }

    let mut chunks = Vec::new();
    for (index, is_covered) in covered.iter().enumerate() {
        if *is_covered {
            continue;
        }
        let index = index as u64;
        let offset = index * chunk_size;
        let length = chunk_size.min(total_size - offset);
        chunks.push(Chunk {
            index,
            offset,
            length,
        });
    }
    Ok(chunks)
}

/// 429（服务端接收窗口满）与 409（同一块正在处理）是暂时性的，可以退避后重试同一块。
pub fn chunk_retryable(http_status: u16, code: u16) -> bool {
    matches!(http_status, 429 | 409) || matches!(code, 429 | 409)
}

/// 第 `retry` 次重试（从 0 开始）前的等待毫秒数；线性退避并封顶。
pub fn chunk_backoff_ms(retry: u64) -> u64 {
    CHUNK_BACKOFF_BASE_MS
        .saturating_add(retry.saturating_mul(CHUNK_BACKOFF_STEP_MS))
        .min(CHUNK_BACKOFF_MAX_MS)
}

/// 判断 init 失败是否说明服务端不支持/禁用了多段上传，需要回退到单次 PUT。
pub fn multipart_unsupported(http_status: u16, code: u16, message: &str) -> bool {
    http_status == 404 || code == 404 || message.to_ascii_lowercase().contains("disabled")
}

// ---------- 错误文本 ----------

/// 单块上传失败的可行动错误：第几块、字节范围、已发送量、HTTP 状态与 OpenList message 都要有。
#[allow(clippy::too_many_arguments)]
pub fn chunk_failure_message(
    index: u64,
    total_chunks: u64,
    offset: u64,
    length: u64,
    sent: u64,
    total_size: u64,
    http_status: u16,
    code: u16,
    message: &str,
) -> String {
    format!(
        "第 {}/{} 块上传失败（字节 {offset}..{}）：已发送 {sent} / {total_size} 字节；HTTP {http_status}；OpenList code {code}：{message}。请重试发布；若反复失败，请检查 OpenList 的并发上传限制与磁盘空间",
        index + 1,
        total_chunks,
        offset.saturating_add(length)
    )
}

/// 远端摘要与本地不一致时的错误文本；两个摘要都给出，便于判断是哪一步出的问题。
pub fn digest_mismatch_message(path: &str, local_digest: &str, remote_digest: &str) -> String {
    format!(
        "上传后摘要核对失败：{path} 本地 sha256={local_digest}，远端 sha256={remote_digest}。可能原因：上传过程中文件被改动、OpenList 存储写入不完整或远端读取到了旧文件；请重试发布"
    )
}

// ---------- HTTP 辅助 ----------

fn http_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(msg) => format!("OpenList 域名不在白名单:{msg}"),
        http::HttpError::Transport(msg) => {
            format!("无法连接 OpenList，请检查 OPENLIST_URL 和服务状态:{msg}")
        }
        http::HttpError::Timeout => "OpenList 请求超时".to_string(),
    }
}

/// `http.digest` 的错误文案：宿主的摘要接口把非 2xx 也归到 `Transport`，
/// 这里不能再写成「无法连接」，否则用户会去查网络而不是查文件状态。
fn digest_error(error: http::HttpError) -> String {
    match error {
        http::HttpError::Denied(msg) => format!("校验域名不在白名单:{msg}"),
        http::HttpError::Transport(msg) => format!("读取远端文件失败:{msg}"),
        http::HttpError::Timeout => "读取远端文件超时".to_string(),
    }
}

/// 拼出 OpenList API 地址，`path` 形如 `fs/get`、`fs/multipart/init`。
fn api_url(base: &str, path: &str) -> String {
    format!("{}/api/{path}", base.trim_end_matches('/'))
}

/// 发一个 OpenList 请求并统一补上操作名，HTTP 层失败时错误可直接展示给用户。
fn openlist_fetch(
    action: &str,
    method: &str,
    url: &str,
    headers: Vec<(String, String)>,
    body: Option<Vec<u8>>,
    timeout_ms: u32,
) -> Result<http::HttpResponse, String> {
    http::fetch(&http::HttpRequest {
        method: method.to_string(),
        url: url.to_string(),
        headers,
        body,
        timeout_ms: Some(timeout_ms),
    })
    .map_err(|error| format!("{action}失败:{}", http_error(error)))
}

/// 把已解析的响应压成「code + message」；解析失败时说明响应不是 OpenList JSON。
fn reply_detail(reply: Option<&ApiReply>) -> String {
    match reply {
        Some(reply) => format!("code {}，message {}", reply.code, reply.message),
        None => "响应不是 OpenList JSON".to_string(),
    }
}

// ---------- 远端查询与上传 ----------

/// `fs/get` 返回的远端文件信息。
#[derive(Debug, Clone)]
pub struct RemoteFile {
    /// 远端字节数。
    pub size: u64,
    /// 可直接 GET 的地址（OpenList 返回的 `raw_url`，已带签名）。
    pub raw_url: Option<String>,
}

/// 从 `fs/get` 的 `data` 里解析文件信息；不是文件（目录/缺失）返回 `None`。
///
/// `raw_url` 带 OpenList 的签名，上传后核对摘要必须用它，`/p/` 直链裸访问会 401。
pub fn parse_remote_file(data: &serde_json::Value) -> Option<RemoteFile> {
    if data.get("is_dir").and_then(serde_json::Value::as_bool) == Some(true) {
        return None;
    }
    let size = data.get("size").and_then(serde_json::Value::as_u64)?;
    let raw_url = data
        .get("raw_url")
        .and_then(serde_json::Value::as_str)
        .filter(|url| !url.is_empty())
        .map(str::to_string);
    Some(RemoteFile { size, raw_url })
}

/// 查远端文件；不存在返回 `Ok(None)`。
fn remote_file(base: &str, token: &str, path: &str) -> Result<Option<RemoteFile>, String> {
    let body = serde_json::json!({ "path": path, "password": "", "page": 1, "per_page": 0 })
        .to_string()
        .into_bytes();
    let response = openlist_fetch(
        "查询远端文件",
        "POST",
        &api_url(base, "fs/get"),
        vec![
            ("Authorization".to_string(), token.to_string()),
            ("Content-Type".to_string(), "application/json".to_string()),
        ],
        Some(body),
        30_000,
    )?;
    if matches!(response.status, 401 | 403) {
        return Err("OpenList 拒绝访问，请核对 OPENLIST_TOKEN".to_string());
    }
    let reply = parse_reply(&response.body)?;
    if reply.code == 401 || reply.code == 403 {
        return Err("OpenList 拒绝访问，请核对 OPENLIST_TOKEN 和目录权限".to_string());
    }
    Ok(reply.data.as_ref().and_then(parse_remote_file))
}

/// 多段上传的结局。
enum MultipartAttempt {
    /// 多段上传与 complete 都成功。
    Completed,
    /// 服务端不支持或禁用了多段上传，调用方改用单次 PUT。
    Unsupported { status: u16, message: String },
}

/// 走多段上传协议：init 拿上传会话与已收块，补传缺失块，再 complete。
fn upload_multipart(
    base: &str,
    token: &str,
    path: &str,
    file: &PublishedFile,
    local_size: u64,
    local_digest: &str,
) -> Result<MultipartAttempt, String> {
    let response = openlist_fetch(
        "多段上传 init",
        "POST",
        &api_url(base, "fs/multipart/init"),
        init_headers(token, path, local_size, SUGGESTED_CHUNK_SIZE, local_digest),
        Some(Vec::new()),
        30_000,
    )?;
    let reply = parse_reply(&response.body).ok();
    let code = reply.as_ref().map_or(0, |reply| reply.code);
    let message = reply
        .as_ref()
        .map_or_else(String::new, |reply| reply.message.clone());
    if multipart_unsupported(response.status, code, &message) {
        return Ok(MultipartAttempt::Unsupported {
            status: response.status,
            message,
        });
    }
    if !(200..300).contains(&response.status) || code != 200 {
        return Err(format!(
            "OpenList 多段上传 init 失败（HTTP {}，{}）。请确认 OpenList 版本不低于 v4.2.9，且服务端没有禁用多段上传",
            response.status,
            reply_detail(reply.as_ref())
        ));
    }
    let reply = reply.ok_or_else(|| "OpenList 多段上传 init 返回了无法识别的响应".to_string())?;
    let upload = parse_multipart_upload(&reply)?;
    if upload.upload_id.is_empty() {
        return Err(format!(
            "OpenList 多段上传 init 未返回 upload_id（state={}），请检查 OpenList 日志",
            upload.state
        ));
    }

    let received = upload.received.as_deref().unwrap_or_default();
    let chunks = missing_chunks(local_size, upload.chunk_size, upload.total_chunks, received)?;
    log::info(&format!(
        "publisher-openlist：{path} 多段上传 upload_id={}，共 {} 块（每块 {} 字节），服务端已收 {} 字节{}，本次需传 {} 块",
        upload.upload_id,
        upload.total_chunks,
        upload.chunk_size,
        upload.received_bytes,
        if upload.resumed {
            "（续传会话）"
        } else {
            ""
        },
        chunks.len()
    ));

    let mut sent_bytes = upload.received_bytes;
    for chunk in &chunks {
        upload_chunk(
            base,
            token,
            &upload.upload_id,
            &file.source,
            local_size,
            upload.total_chunks,
            chunk,
            sent_bytes,
        )?;
        sent_bytes = sent_bytes.saturating_add(chunk.length);
    }
    complete_multipart(base, token, path, &upload.upload_id)?;
    Ok(MultipartAttempt::Completed)
}

/// 上传单个块；429/409 退避后重试同一块，其余失败直接报错。
#[allow(clippy::too_many_arguments)]
fn upload_chunk(
    base: &str,
    token: &str,
    upload_id: &str,
    source: &str,
    total_size: u64,
    total_chunks: u64,
    chunk: &Chunk,
    sent_before: u64,
) -> Result<(), String> {
    let url = api_url(base, "fs/multipart/chunk");
    let headers = chunk_headers(token, upload_id, chunk.index);
    let mut retries: u64 = 0;
    loop {
        let response = filesystem::upload_range(
            source,
            &url,
            "PUT",
            &headers,
            chunk.offset,
            chunk.length,
            total_size,
        )
        .map_err(|error| {
            format!(
                "第 {}/{} 块上传中断（字节 {}..{}）：已完成 {sent_before} / {total_size} 字节；{error}",
                chunk.index + 1,
                total_chunks,
                chunk.offset,
                chunk.offset.saturating_add(chunk.length)
            )
        })?;
        let status = response.status;
        let reply = parse_reply(&response.body).ok();
        let code = reply.as_ref().map_or(0, |reply| reply.code);
        let succeeded =
            (200..300).contains(&status) && reply.as_ref().is_none_or(|reply| reply.code == 200);
        if succeeded {
            log::debug(&format!(
                "publisher-openlist：{source} 第 {}/{} 块完成",
                chunk.index + 1,
                total_chunks
            ));
            return Ok(());
        }
        if chunk_retryable(status, code) && retries < CHUNK_RETRIES {
            let wait = chunk_backoff_ms(retries);
            log::warn(&format!(
                "publisher-openlist：{source} 第 {}/{} 块收到暂时性错误（HTTP {status}，code {code}），{wait}ms 后重试（{}/{CHUNK_RETRIES}）",
                chunk.index + 1,
                total_chunks,
                retries + 1
            ));
            clock::sleep_ms(wait);
            retries += 1;
            continue;
        }
        let openlist_message = reply
            .as_ref()
            .map_or_else(String::new, |reply| reply.message.clone());
        let mut message = chunk_failure_message(
            chunk.index,
            total_chunks,
            chunk.offset,
            chunk.length,
            sent_before.saturating_add(chunk.length),
            total_size,
            status,
            code,
            &openlist_message,
        );
        if let Some(reply) = reply.as_ref() {
            message.push_str(&snapshot_suffix(reply));
        }
        return Err(message);
    }
}

/// 收尾多段上传；只有 `data.state == "completed"` 才算成功。
fn complete_multipart(base: &str, token: &str, path: &str, upload_id: &str) -> Result<(), String> {
    let response = openlist_fetch(
        "多段上传 complete",
        "POST",
        &api_url(base, "fs/multipart/complete"),
        complete_headers(token, upload_id),
        Some(Vec::new()),
        60_000,
    )?;
    let reply = parse_reply(&response.body).map_err(|error| {
        format!(
            "OpenList 多段上传 complete 失败（HTTP {}）：{error}",
            response.status
        )
    })?;
    if !(200..300).contains(&response.status) || reply.code != 200 {
        let snapshot = snapshot_suffix(&reply);
        return Err(format!(
            "OpenList 多段上传 complete 失败（HTTP {}，{}）{snapshot}。请重试发布",
            response.status,
            reply_detail(Some(&reply))
        ));
    }
    let completion = parse_multipart_completion(&reply)?;
    if completion.state != "completed" {
        let status = describe_multipart_status(base, token, upload_id);
        let attempt = completion
            .attempt
            .map_or_else(|| "未知".to_string(), |attempt| attempt.to_string());
        return Err(format!(
            "OpenList 多段上传未完成：{path} state={}，attempt={attempt}；{status}。请重试发布",
            completion.state
        ));
    }
    Ok(())
}

/// 从错误响应附带的会话快照里取状态；解析不了就返回空串，不让它盖过原始错误。
fn snapshot_suffix(reply: &ApiReply) -> String {
    match parse_multipart_status(reply) {
        Ok(status) => {
            let attempt = status
                .attempt
                .map_or_else(|| "未知".to_string(), |attempt| attempt.to_string());
            format!(
                "；服务端 state={}，attempt={attempt}，received_bytes={}/{}",
                status.state, status.received_bytes, status.size
            )
        }
        Err(_) => String::new(),
    }
}

/// complete 没完成时查一次 status，把服务端的接收进度带进错误信息。
fn describe_multipart_status(base: &str, token: &str, upload_id: &str) -> String {
    let url = format!(
        "{}?upload_id={}",
        api_url(base, "fs/multipart/status"),
        percent_encode(upload_id)
    );
    let response = match openlist_fetch(
        "查询多段上传 status",
        "GET",
        &url,
        auth_headers(token),
        None,
        30_000,
    ) {
        Ok(response) => response,
        Err(error) => return format!("status 查询也失败：{error}"),
    };
    match parse_reply(&response.body).and_then(|reply| parse_multipart_status(&reply)) {
        Ok(status) => {
            let attempt = status
                .attempt
                .map_or_else(|| "未知".to_string(), |attempt| attempt.to_string());
            format!(
                "status 显示 state={}，attempt={attempt}，received_bytes={}/{}",
                status.state, status.received_bytes, status.size
            )
        }
        Err(error) => format!("status 查询结果无法解析：{error}"),
    }
}

/// 多段上传不可用时的回退：一次 PUT 发送整份文件。
fn upload_single(base: &str, token: &str, path: &str, file: &PublishedFile) -> Result<(), String> {
    let response = filesystem::upload(
        &file.source,
        &api_url(base, "fs/put"),
        "PUT",
        &put_headers(token, path),
    )
    .map_err(|error| format!("单次上传 {} 失败：{error}", file.target))?;
    if !(200..300).contains(&response.status) {
        return Err(format!(
            "OpenList 单次上传 {path} 失败（HTTP {}）。请确认该路径是可写的 Local 存储",
            response.status
        ));
    }
    let reply = parse_reply(&response.body)?;
    if reply.code != 200 {
        return Err(format!(
            "OpenList 拒绝写入 {path}（code {}：{}）。请确认该路径是可写的 Local 存储",
            reply.code, reply.message
        ));
    }
    Ok(())
}

/// 上传后的核对：先比大小，再流式 GET 远端算 sha256 与本地比对。
///
/// 远端地址必须用 `fs/get` 返回的 `raw_url`：`/p/` 直链在没有 `sign` 时会返回 401。
fn verify_remote(
    base: &str,
    token: &str,
    path: &str,
    local_source: &str,
    local_size: u64,
    local_digest: &str,
    display_name: &str,
    mode: VerifyMode,
) -> Result<(), String> {
    let Some(remote) = remote_file(base, token, path)? else {
        return Err(format!(
            "上传后在 OpenList 里找不到 {path}，请检查 PUBLISH_OPENLIST_ROOT 是否指向可写的 Local 存储"
        ));
    };
    if remote.size != local_size {
        return Err(format!(
            "上传后大小核对失败：{path} 远端 {} 字节，本地 {local_size} 字节。请重试发布；若反复出现，请检查 OpenList 存储空间与写入状态",
            remote.size
        ));
    }
    if mode == VerifyMode::Size {
        log::warn(&format!(
            "publisher-openlist：{path} 只比大小（{local_size} 字节），未做内容校验"
        ));
        return Ok(());
    }
    let Some(raw_url) = remote.raw_url else {
        return Err(format!(
            "上传后 OpenList 没有返回 {path} 的可访问地址（raw_url），无法做摘要校验。请确认该文件在 OpenList 里可见、存储未禁用直链"
        ));
    };
    if mode == VerifyMode::Sample && local_size >= SAMPLE_SEGMENT * 3 {
        let ranges = sample_ranges(local_size, SAMPLE_SEGMENT)?;
        for (index, (offset, length)) in ranges.iter().copied().enumerate() {
            let local = filesystem::digest_range(local_source, "sha256", offset, length).map_err(
                |error| {
                    format!(
                        "抽样校验第 {} 段本地摘要失败（{offset}-{}）：{error}",
                        index + 1,
                        offset + length - 1
                    )
                },
            )?;
            let remote = http::digest_range(
                &raw_url,
                &auth_headers(token),
                "sha256",
                display_name,
                offset,
                length,
            )
            .map_err(|error| {
                format!(
                    "抽样校验第 {} 段远端摘要失败（{offset}-{}）：{}",
                    index + 1,
                    offset + length - 1,
                    digest_error(error)
                )
            })?;
            if local != remote {
                return Err(format!(
                    "抽样校验第 {} 段不一致（字节 {offset}-{}）：本地 {local}，远端 {remote}",
                    index + 1,
                    offset + length - 1
                ));
            }
        }
        log::info(&format!(
            "publisher-openlist：{path} 抽样校验通过（首/中/尾各 4 MiB）"
        ));
        return Ok(());
    }

    let remote_digest = http::digest(&raw_url, &auth_headers(token), "sha256", display_name)
        .map_err(|error| {
            format!(
                "上传后读取远端文件算摘要失败：{path}（{}）。文件已上传但无法校验，请重试发布",
                digest_error(error)
            )
        })?;
    if remote_digest != local_digest {
        return Err(digest_mismatch_message(path, local_digest, &remote_digest));
    }
    log::info(&format!(
        "publisher-openlist：{path} 校验通过（{local_size} 字节，sha256 一致）"
    ));
    Ok(())
}

/// 首/中/尾三段抽样区间，保证不重叠、不越界。
/// 中段以文件中点为中心，避免 12–16 MiB 文件的中段与尾段相交。
pub fn sample_ranges(size: u64, segment: u64) -> Result<Vec<(u64, u64)>, String> {
    if segment == 0 {
        return Err("抽样段大小不能为 0".to_string());
    }
    if size < segment.saturating_mul(3) {
        return Ok(Vec::new());
    }
    let tail = size - segment;
    let middle = size / 2 - segment / 2;
    Ok(vec![(0, segment), (middle, segment), (tail, segment)])
}

/// 取 target 的最后一段作为展示名：`http.digest` 用它上报「校验第 N 集」的进度。
fn display_name(target: &str) -> &str {
    target.rsplit('/').next().unwrap_or(target)
}

fn publish_one(
    base: &str,
    token: &str,
    root: &str,
    file: &PublishedFile,
    mode: VerifyMode,
) -> Result<(), String> {
    let path = remote_path(root, &file.target)?;
    let local_size = filesystem::size(&file.source)
        .map_err(|error| format!("读取本地文件 {} 的大小失败：{error}", file.source))?;
    if local_size == 0 {
        return Err(format!(
            "本地文件 {} 不存在或为空（清单记录 {} 字节），请检查上一步整理是否成功",
            file.source, file.size
        ));
    }
    if local_size != file.size {
        return Err(format!(
            "本地文件 {} 当前 {local_size} 字节，与清单记录的 {} 字节不一致，请检查整理后文件是否被改动",
            file.source, file.size
        ));
    }

    if let Some(remote) = remote_file(base, token, &path)?
        && remote.size == local_size
    {
        log::info(&format!(
            "publisher-openlist：{path} 已存在且大小一致（{local_size} 字节），跳过上传"
        ));
        return Ok(());
    }

    let local_digest = filesystem::digest(&file.source, "sha256")
        .map_err(|error| format!("计算本地文件 {} 的 sha256 失败：{error}", file.source))?;
    log::info(&format!(
        "publisher-openlist：上传 {} → {path}（{local_size} 字节，sha256 {local_digest}）",
        file.source
    ));

    match upload_multipart(base, token, &path, file, local_size, &local_digest)? {
        MultipartAttempt::Completed => {}
        MultipartAttempt::Unsupported { status, message } => {
            log::warn(&format!(
                "publisher-openlist：OpenList 多段上传不可用（HTTP {status}，message {message}），回退为单次 PUT 上传 {path}"
            ));
            upload_single(base, token, &path, file)?;
        }
    }

    verify_remote(
        base,
        token,
        &path,
        &file.source,
        local_size,
        &local_digest,
        display_name(&file.target),
        mode,
    )
}

fn publish(files: &[PublishedFile]) -> Result<(bool, Vec<PublishedFile>), String> {
    let cfg = config();
    let Some(root) = env_value(&cfg, "PUBLISH_OPENLIST_ROOT") else {
        log::info(
            "publisher-openlist：未配置 PUBLISH_OPENLIST_ROOT，视为宿主本机就是媒体库，跳过发布",
        );
        return Ok((false, files.to_vec()));
    };
    let base = env_value(&cfg, "OPENLIST_URL")
        .ok_or_else(|| "未配置 OPENLIST_URL/OPENLIST_TOKEN".to_string())?;
    let token = env_value(&cfg, "OPENLIST_TOKEN")
        .ok_or_else(|| "未配置 OPENLIST_URL/OPENLIST_TOKEN".to_string())?;
    let verify = env_value(&cfg, "PUBLISH_OPENLIST_VERIFY");
    let mode = VerifyMode::parse(verify.as_deref())?;

    let mut published = Vec::new();
    let mut failures = Vec::new();
    for file in files {
        match publish_one(&base, &token, &root, file, mode) {
            Ok(()) => published.push(file.clone()),
            Err(error) => {
                log::warn(&format!(
                    "publisher-openlist：发布 {} 失败，其余文件继续：{error}",
                    file.target
                ));
                failures.push(format!("{}:{error}", file.target));
            }
        }
    }
    let published = finish_publish(published, &failures)?;
    if !failures.is_empty() {
        log::warn(&format!(
            "publisher-openlist：{} 个文件发布失败，已发布 {}/{} 个文件：{}",
            failures.len(),
            published.len(),
            files.len(),
            failures.join("；")
        ));
    }
    log::info(&format!(
        "publisher-openlist：已发布 {} 个文件",
        published.len()
    ));
    Ok((true, published))
}

/// 聚合逐文件发布结果：成功发布的文件继续进入索引核对，全部失败才报错。
pub fn finish_publish(
    published: Vec<PublishedFile>,
    failures: &[String],
) -> Result<Vec<PublishedFile>, String> {
    if published.is_empty() && !failures.is_empty() {
        return Err(format!("发布失败:{}", failures.join("；")));
    }
    Ok(published)
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::LibraryFiles(files) = input else {
            return Ok(StepResult::Failed(
                "publisher-openlist 只接受 library-files".into(),
            ));
        };
        match publish(&files) {
            Ok((true, published)) => Ok(StepResult::Done(StepOutput::LibraryFiles(published))),
            Ok((false, _)) => Ok(StepResult::Skip),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }
}

guyu::register_extension!(Component);

//! downloader-openlist：通过 OpenList（夸克挂载）把云端文件下载到宿主暂存目录。
//!
//! 流程：
//! 1. 挂载下路径 = `OPENLIST_ROOT` + 云内路径；
//! 2. `POST /api/fs/list` 列出父目录（`Authorization: token`），按文件名匹配条目拿到
//!    `size` 与 `sign`；
//! 3. 下载 URL = `{OPENLIST_URL}/p{挂载路径}`（`sign` 非空时带 `?sign=`），由宿主流式搬运；
//! 4. 按本地已有字节数决定跳过、续传（`download-range`）或重下，下载后核对云上大小。
//!
//! 断点续传只发生在单个文件内部：字节搬运由宿主完成，扩展只决定从哪里开始。重试任务时
//! 本地暂存文件还在，已下载的部分不会白费。

use guyu_extension_api as guyu;

use std::fmt::Write as _;

use guyu::abi::types::{CloudFile, DownloadedFile, StepOutput};
use guyu::abi::{clock, filesystem, http, kv, log};
use guyu::{CallContext, StepInput, StepResult};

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

/// 读取配置项：优先取宿主注入的 JSON，再退回 `env/<KEY>` 单键。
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

// ---------- 续传判定 ----------

/// 下载前的下一步动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadPlan {
    /// 本地文件已经是完整大小，直接复用。
    Skip,
    /// 从 `offset` 字节处继续下载。
    Resume { offset: u64 },
    /// 清掉本地文件从头下载。
    Restart,
}

/// 期望的字节数：优先用列目录返回的云上 size，其次用清单里记录的大小。
///
/// size 为 0 视为「未知」而不是「空文件」：OpenList 对部分存储的条目会报 0，
/// 清单也可能没填；按未知处理会退化为从头下载，比误跳过安全。
pub fn expected_size(cloud_size: u64, manifest_size: Option<u64>) -> Option<u64> {
    if cloud_size > 0 {
        return Some(cloud_size);
    }
    manifest_size.filter(|size| *size > 0)
}

/// 根据本地已有字节数决定跳过、续传还是重下。
///
/// 本地比云上大说明上次写入了多余数据（截断、拼接出错），必须清掉重来，不能续传。
pub fn plan_download(local_size: u64, expected: Option<u64>) -> DownloadPlan {
    match expected {
        Some(expected) if local_size == expected => DownloadPlan::Skip,
        Some(expected) if local_size > 0 && local_size < expected => {
            DownloadPlan::Resume { offset: local_size }
        }
        _ => DownloadPlan::Restart,
    }
}

/// 下载完成后大小不符的错误文本；同时给出两边字节数，方便判断是服务端异常还是本地截断。
pub fn size_mismatch_message(name: &str, source: &str, expected: u64, actual: u64) -> String {
    format!(
        "{name} 大小核对失败:{source}记录 {expected} 字节,实际下载 {actual} 字节。请重试;若反复出现,请确认 OPENLIST_ROOT 下的文件是否被转码或仍在写入"
    )
}

/// 聚合逐文件失败，沿用现有任务失败信息的风格。
pub fn download_failure_message(failures: &[String]) -> String {
    format!("下载失败:{}", failures.join(";"))
}

// ---------- 下载执行 ----------

/// 目录列表里等待新文件出现的最多尝试次数。
const LIST_ATTEMPTS: usize = 8;

/// 两次列目录之间的等待：夸克刚转存完的文件要过几秒才出现在 OpenList 列表里。
const LIST_RETRY_SLEEP_MS: u64 = 500;

/// 把期望大小写成日志里可读的文本；未知时也写明，免得用户以为在无谓重下。
fn expected_text(expected: Option<u64>) -> String {
    expected.map_or_else(|| "未知".to_string(), |size| format!("{size} 字节"))
}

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
    let mut entry = None;
    let mut listed: Vec<String> = Vec::new();
    for attempt in 0..LIST_ATTEMPTS {
        refresh_ancestors(base, token, root, &parent)?;
        let entries = list_dir(base, token, &parent)?;
        listed = entries.iter().map(|entry| entry.name.clone()).collect();
        entry = entries
            .iter()
            .find(|entry| !entry.is_dir && entry.name == last)
            .or_else(|| {
                entries
                    .iter()
                    .find(|entry| !entry.is_dir && entry.name == file.name)
            })
            .cloned();
        if entry.is_some() {
            break;
        }
        if attempt + 1 < LIST_ATTEMPTS {
            clock::sleep_ms(LIST_RETRY_SLEEP_MS);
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
    let headers = [("Authorization".to_string(), token.to_string())];
    let local = filesystem::size(&dest)
        .map_err(|error| format!("无法读取暂存文件 {dest} 的大小:{error}"))?;
    let expected = expected_size(entry.size, file.size);
    let plan = plan_download(local, expected);
    let actual = match plan {
        DownloadPlan::Skip => {
            log::info(&format!(
                "OpenList:{} 已存在且大小一致({local} 字节),跳过下载",
                file.name
            ));
            // 跳过时也核对一次，清单大小与本地不符仍要告警。
            check_downloaded(file, entry.size, local)?;
            return Ok(DownloadedFile {
                path: dest,
                size: local,
            });
        }
        DownloadPlan::Resume { offset } => {
            log::info(&format!(
                "OpenList:{} 本地已有 {offset} 字节,目标 {},断点续传",
                file.name,
                expected_text(expected)
            ));
            filesystem::download_range(&url, &headers, &dest, offset)
                .map_err(|error| format!("OpenList 下载失败:{error}"))?
        }
        DownloadPlan::Restart => {
            if local > 0 {
                log::info(&format!(
                    "OpenList:{} 本地 {local} 字节无法续传,清空后从头下载(目标 {})",
                    file.name,
                    expected_text(expected)
                ));
            } else {
                log::info(&format!(
                    "OpenList:{} 从头下载(目标 {})",
                    file.name,
                    expected_text(expected)
                ));
            }
            filesystem::remove(&dest)
                .map_err(|error| format!("清空暂存文件 {dest} 失败:{error}"))?;
            filesystem::download(&url, &headers, &dest)
                .map_err(|error| format!("OpenList 下载失败:{error}"))?
        }
    };
    log::info(&format!("OpenList 已下载 {}({actual} 字节)", file.name));
    check_downloaded(file, entry.size, actual)?;
    Ok(DownloadedFile {
        path: dest,
        size: actual,
    })
}

/// 下载完成后的核对：期望大小不符要失败，风险只落在清单大小上时仅告警。
fn check_downloaded(file: &CloudFile, cloud_size: u64, actual: u64) -> Result<(), String> {
    if let Some(expected) = expected_size(cloud_size, file.size)
        && expected != actual
    {
        let source = if cloud_size > 0 { "云上" } else { "清单" };
        return Err(size_mismatch_message(&file.name, source, expected, actual));
    }
    if let Some(manifest) = file.size
        && manifest != actual
    {
        log::warn(&format!(
            "{} 清单大小 {} 与实际下载 {} 字节不符",
            file.name, manifest, actual
        ));
    }
    Ok(())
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
            Ok(downloaded_file) => downloaded.push(downloaded_file),
            Err(reason) => failures.push(format!("{}:{reason}", file.name)),
        }
    }
    let result = finish_download(downloaded, &failures);
    if result.is_ok() && !failures.is_empty() {
        // 部分文件失败不丢弃已经下载成功的分集：宿主会按缺失的集记录失败，
        // 已成功下载的集继续整理与发布，重试时只处理失败分集。
        log::warn(&format!(
            "OpenList:{} 个文件下载失败，保留成功文件：{}",
            failures.len(),
            download_failure_message(&failures)
        ));
    }
    result
}

/// 聚合逐文件下载结果：只要有成功文件就返回它，全部失败才报错并附带原因。
pub fn finish_download(
    downloaded: Vec<DownloadedFile>,
    failures: &[String],
) -> Result<Vec<DownloadedFile>, String> {
    if downloaded.is_empty() {
        if failures.is_empty() {
            return Err("没有可下载的文件".to_string());
        }
        return Err(download_failure_message(failures));
    }
    Ok(downloaded)
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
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
}

guyu::register_extension!(Component);

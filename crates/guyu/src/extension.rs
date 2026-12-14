//! WASM 运行时：组件加载、宿主能力（kv/http/log/filesystem）实现、按 kind 调用扩展。

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;
use wasmtime::component::{Component, Linker};
use wasmtime::{Config as WasmConfig, Engine as WasmEngine, Store};

use guyu_api as api_transfer;
use guyu_api::{
    CatalogVersion, ErrorCode, ExtensionCatalogSnapshot, ExtensionSummary, InstallResult,
    PublishExtensionResult, ReloadExtensionsResult,
};
use guyu_core::{
    ABI, AuthorizeError, Candidate, CapabilityRequest, CloudFile, ConfigValueType, Decision,
    DecisionContext, DownloadedFile, ExtensionDeclaration, ExtensionKind, ExtensionManifest, Grant,
    HostFact, MediaInfo, MediaKind, MediaPage, MediaRef, Profile, PublishedFile, SearchQuery,
    authorize,
    kernel::{
        CAP_FS_STAGE_DOWNLOAD, CAP_FS_STAGE_READ, CAP_FS_STAGE_UPLOAD, CAP_FS_STAGE_WRITE,
        CAP_HTTP_FETCH, CAP_KV_SELF,
    },
    resolve_config, validate_grant,
};
use guyu_wasm_abi as abi;
use guyu_wasm_abi::extension::guyu::abi::types as wit;

use crate::config::Config;
use crate::installer::{InstallerError, StagedPublish};
use crate::manifests::{LoadedManifest, load_manifests};
use crate::state::State;

/// 每次扩展调用的燃料预算（防死循环）。
/// 校验扩展要解析多个夸克分享目录（每个可达数百 KB 的 JSON），
/// 预算太小会在 serde_json 解析中途耗尽燃料而 trap，所以给足一个数量级。
const FUEL_PER_CALL: u64 = 1_000_000_000;

/// 扩展单次 HTTP 响应允许读取的最大字节数：超出返回传输错误，
/// 而不是把超大响应塞进 wasm 内存（既保护内存，也避免解析中途耗尽燃料 trap）。
const MAX_EXTENSION_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// 一次文件传输的进度采样：方向、文件身份、字节与速率。
///
/// 由引擎在调用下载/发布扩展前注入，宿主流式搬运时周期上报；同线程同步调用，不能阻塞。
#[derive(Debug, Clone)]
pub struct TransferSample {
    /// 下载还是上传。
    pub direction: api_transfer::TransferDirection,
    /// 文件标识（云内路径或暂存相对路径）。
    pub file_id: String,
    /// 展示用文件名。
    pub file_name: String,
    /// 文件对应的集号；识别不出时为空。
    pub episode: Option<u32>,
    /// 已处理字节。
    pub bytes: u64,
    /// 总字节；未知为 0。
    pub total: u64,
    /// 速率，字节/秒。
    pub rate: f64,
    /// 当前阶段。
    pub phase: api_transfer::TransferPhase,
}

/// 传输进度回调。宿主流式下载与上传都会按约一秒的节奏上报。
pub type TransferProgressFn = Box<dyn Fn(TransferSample) + Send + Sync>;

/// 一个扩展实例内的命名锁表。锁按扩展隔离，调用结束时由 [`HostState`] 自动释放。
#[derive(Default)]
struct ExtensionLocks {
    held: Mutex<HashSet<String>>,
    released: Condvar,
}

impl ExtensionLocks {
    fn acquire(&self, name: &str) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        while held.contains(name) {
            held = self
                .released
                .wait(held)
                .unwrap_or_else(PoisonError::into_inner);
        }
        held.insert(name.to_string());
    }

    fn release(&self, name: &str) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(name);
        self.released.notify_all();
    }
}

/// 扩展调用时可见的宿主状态（实现各 world 的 Host trait）
pub struct HostState {
    pub extension_name: Arc<str>,
    pub state: Arc<State>,
    pub http: Arc<reqwest::blocking::Client>,
    capabilities: Vec<CapabilityRequest>,
    config_values: serde_json::Map<String, serde_json::Value>,
    staging_root: std::path::PathBuf,
    download_progress: Option<Arc<TransferProgressFn>>,
    upload_progress: Option<Arc<TransferProgressFn>>,
    locks: Arc<ExtensionLocks>,
    held_locks: Vec<String>,
}

impl Drop for HostState {
    fn drop(&mut self) {
        for name in self.held_locks.drain(..) {
            self.locks.release(&name);
        }
    }
}

impl HostState {
    fn kv_key(&self, k: &str) -> String {
        format!("{}/{}", self.extension_name, k)
    }

    fn require(&self, capability: &str, host: Option<&str>) -> Result<(), String> {
        let grants = self
            .state
            .grants_for(&self.extension_name)
            .map_err(|error| format!("读取能力批准失败:{error:#}"))?;
        authorize(&self.capabilities, &grants, capability, host).map_err(|error| error.to_string())
    }

    fn check_allowlist(&self, url: &url::Url) -> Result<(), String> {
        if !matches!(url.scheme(), "http" | "https") {
            return Err("只允许 HTTP 或 HTTPS 地址".to_string());
        }
        let host = url.host_str().ok_or_else(|| "地址没有域名".to_string())?;
        self.require(CAP_HTTP_FETCH, Some(host))
    }

    fn staging_path(&self, path: &str) -> Result<std::path::PathBuf, String> {
        use std::path::{Component, Path};

        let root = self
            .staging_root
            .canonicalize()
            .map_err(|error| format!("暂存目录不可用:{error}"))?;
        let path = Path::new(path);
        let relative = if path.is_absolute() {
            path.strip_prefix(&root)
                .or_else(|_| path.strip_prefix(&self.staging_root))
                .map_err(|_| format!("路径越界:{}", path.display()))?
        } else {
            path
        };
        let mut resolved = root;
        for component in relative.components() {
            let Component::Normal(part) = component else {
                return Err(format!("路径越界:{}", path.display()));
            };
            resolved.push(part);
            match std::fs::symlink_metadata(&resolved) {
                Ok(metadata) if metadata.is_symlink() => {
                    return Err(format!("暂存路径不能包含符号链接:{}", path.display()));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(format!("检查暂存路径失败:{error}")),
            }
        }
        Ok(resolved)
    }
}

fn legacy_config_key(extension: &str, key: &str) -> bool {
    let keys: &[&str] = match extension {
        "search-pansou" | "validator-pansou" => {
            &["PANSOU_BASE_URL", "PANSOU_USER", "PANSOU_PASSWORD"]
        }
        "decider-ai" => &["AI_BASE_URL", "AI_API_KEY", "AI_MODEL"],
        "transfer-quark" => &["QUARK_COOKIE", "QUARK_STAGE_FID"],
        "downloader-openlist" => &["OPENLIST_URL", "OPENLIST_TOKEN", "OPENLIST_ROOT"],
        "publisher-openlist" => &["OPENLIST_URL", "OPENLIST_TOKEN", "PUBLISH_OPENLIST_ROOT"],
        "metadata-tmdb" => &["TMDB_API_KEY", "TMDB_BASE_URL", "TMDB_LANGUAGE"],
        "notifier-jellyfin" => &["JELLYFIN_URL", "JELLYFIN_API_KEY", "JELLYFIN_MEDIA_ROOT"],
        _ => &[],
    };
    keys.contains(&key)
}

fn configured_values(
    config: &Config,
    declaration: &ExtensionDeclaration,
    saved: &HashMap<String, String>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    use serde_json::Value;

    let mut values = serde_json::Map::new();
    for field in &declaration.config {
        let key = &field.key;
        let fallback = || {
            legacy_config_key(&declaration.name, key)
                .then(|| config.envs.get(key))
                .flatten()
        };
        if let Some(raw) = saved
            .get(key)
            .or_else(fallback)
            .filter(|raw| !raw.is_empty())
        {
            let value = match field.value_type {
                ConfigValueType::Number | ConfigValueType::Bool => serde_json::from_str(raw)
                    .with_context(|| {
                        format!("扩展 {} 的配置项 {key} 类型错误", declaration.name)
                    })?,
                _ => Value::String(raw.clone()),
            };
            field.matches(&value)?;
            values.insert(key.clone(), value);
        } else if let Some(default) = &field.default {
            values.insert(key.clone(), default.clone());
        }
    }
    Ok(values)
}

fn effective_capabilities(
    declaration: &ExtensionDeclaration,
    values: &serde_json::Map<String, serde_json::Value>,
) -> Vec<CapabilityRequest> {
    let mut capabilities = declaration.capabilities.clone();
    if let Some(http) = capabilities
        .iter_mut()
        .find(|capability| capability.id == CAP_HTTP_FETCH)
    {
        for field in declaration
            .config
            .iter()
            .filter(|field| field.value_type == ConfigValueType::Url)
        {
            if let Some(url) = values.get(&field.key).and_then(serde_json::Value::as_str)
                && let Ok(url) = url::Url::parse(url)
                && let Some(host) = url.host_str()
                && !http.hosts.iter().any(|declared| declared == host)
            {
                http.hosts.push(host.to_string());
            }
        }
    }
    capabilities
}

pub(crate) fn validate_grants(
    capabilities: &[CapabilityRequest],
    grants: &BTreeMap<String, Grant>,
) -> Result<(), AuthorizeError> {
    for (id, grant) in grants {
        let request = capabilities
            .iter()
            .find(|request| &request.id == id)
            .ok_or_else(|| AuthorizeError::Undeclared {
                capability: id.clone(),
            })?;
        validate_grant(request, grant)?;
    }
    Ok(())
}

/// 为每个 world 实现宿主能力 trait。
/// bindgen! 为每个 world 生成独立的 kv/http/log 接口模块与 trait，
/// 因此用宏展开 6 份实现（方法体相同，类型来自各自模块）。
macro_rules! impl_host_traits {
    ($m:ident, $with_fs:tt) => {
        impl abi::$m::guyu::abi::kv::Host for HostState {
            fn get(&mut self, k: String) -> Option<String> {
                // 旧版官方扩展通过这两个保留键读取本次调用的配置。
                if k == "config" {
                    return Some(serde_json::Value::Object(self.config_values.clone()).to_string());
                }
                if let Some(key) = k.strip_prefix("env/") {
                    return self.config_values.get(key).and_then(|value| value.as_str()).map(str::to_owned);
                }
                self.require(CAP_KV_SELF, None).ok()?;
                self.state.kv_get(&self.kv_key(&k))
            }
            fn set(&mut self, k: String, v: String) -> Result<(), String> {
                if k == "config" || k.starts_with("env/") {
                    return Err("配置只能通过宿主更新".to_string());
                }
                self.require(CAP_KV_SELF, None)?;
                self.state
                    .kv_set(&self.kv_key(&k), &v)
                    .map_err(|e| e.to_string())
            }
            fn delete(&mut self, k: String) -> Result<(), String> {
                if k == "config" || k.starts_with("env/") {
                    return Err("配置只能通过宿主更新".to_string());
                }
                self.require(CAP_KV_SELF, None)?;
                self.state
                    .kv_delete(&self.kv_key(&k))
                    .map_err(|e| e.to_string())
            }
        }

        // ---------- 扩展出站 HTTP：白名单 + 大小上限 ----------

        impl abi::$m::guyu::abi::http::Host for HostState {
            fn fetch(
                &mut self,
                req: abi::$m::guyu::abi::http::HttpRequest,
            ) -> Result<abi::$m::guyu::abi::http::HttpResponse, abi::$m::guyu::abi::http::HttpError>
            {
                use abi::$m::guyu::abi::http::{HttpError, HttpResponse};
                let url = match url::Url::parse(&req.url) {
                    Ok(u) => u,
                    Err(e) => return Err(HttpError::Transport(e.to_string())),
                };
                if let Err(reason) = self.check_allowlist(&url) {
                    return Err(HttpError::Denied(reason));
                }
                let method = match reqwest::Method::from_bytes(req.method.as_bytes()) {
                    Ok(m) => m,
                    Err(e) => return Err(HttpError::Transport(e.to_string())),
                };
                let mut rb = self.http.request(method, url);
                for (k, v) in req.headers {
                    rb = rb.header(k, v);
                }
                if let Some(body) = req.body {
                    rb = rb.body(body);
                }
                if let Some(ms) = req.timeout_ms {
                    rb = rb.timeout(std::time::Duration::from_millis(ms as u64));
                }
                match rb.send() {
                    Ok(resp) => {
                        let status = resp.status().as_u16();
                        let headers = resp
                            .headers()
                            .iter()
                            .map(|(k, v)| {
                                (
                                    k.as_str().to_string(),
                                    v.to_str().unwrap_or_default().to_string(),
                                )
                            })
                            .collect();
                        match resp.bytes() {
                            Ok(body) if body.len() <= MAX_EXTENSION_RESPONSE_BYTES => {
                                Ok(HttpResponse {
                                    status,
                                    headers,
                                    body: body.to_vec(),
                                })
                            }
                            Ok(_) => Err(HttpError::Transport(format!(
                                "响应超过 {} MiB 上限",
                                MAX_EXTENSION_RESPONSE_BYTES / (1024 * 1024)
                            ))),
                            Err(e) => Err(HttpError::Transport(e.to_string())),
                        }
                    }
                    Err(e) => Err(HttpError::Transport(e.to_string())),
                }
            }

            fn digest(
                &mut self,
                url: String,
                headers: Vec<(String, String)>,
                algorithm: String,
                label: String,
            ) -> Result<String, abi::$m::guyu::abi::http::HttpError> {
                use abi::$m::guyu::abi::http::HttpError;
                let parsed = url::Url::parse(&url)
                    .map_err(|error| HttpError::Transport(format!("地址无效:{error}")))?;
                if let Err(reason) = self.check_allowlist(&parsed) {
                    return Err(HttpError::Denied(reason));
                }
                digest_url(
                    &self.http,
                    &self.upload_progress,
                    &parsed,
                    &headers,
                    &algorithm,
                    &label,
                )
                .map_err(HttpError::Transport)
            }

            fn digest_range(
                &mut self,
                url: String,
                headers: Vec<(String, String)>,
                algorithm: String,
                label: String,
                offset: u64,
                length: u64,
            ) -> Result<String, abi::$m::guyu::abi::http::HttpError> {
                use abi::$m::guyu::abi::http::HttpError;
                let parsed = url::Url::parse(&url)
                    .map_err(|error| HttpError::Transport(format!("地址无效:{error}")))?;
                if let Err(reason) = self.check_allowlist(&parsed) {
                    return Err(HttpError::Denied(reason));
                }
                digest_url_range(
                    &self.http,
                    &self.upload_progress,
                    &parsed,
                    &headers,
                    &algorithm,
                    &label,
                    offset,
                    length,
                )
                .map_err(HttpError::Transport)
            }
        }

        impl abi::$m::guyu::abi::lock::Host for HostState {
            fn acquire(&mut self, name: String) -> Result<(), String> {
                if name.trim().is_empty() {
                    return Err("锁名不能为空".to_string());
                }
                if self.held_locks.iter().any(|held| held == &name) {
                    return Ok(());
                }
                self.locks.acquire(&name);
                self.held_locks.push(name);
                Ok(())
            }

            fn release(&mut self, name: String) -> Result<(), String> {
                let Some(index) = self.held_locks.iter().position(|held| held == &name) else {
                    return Ok(());
                };
                self.held_locks.remove(index);
                self.locks.release(&name);
                Ok(())
            }
        }

        impl abi::$m::guyu::abi::clock::Host for HostState {
            fn now_ms(&mut self) -> u64 {
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_millis() as u64)
                    .unwrap_or_default()
            }

            fn sleep_ms(&mut self, ms: u64) {
                // 分块上传的流控退避：按服务端一次窗口的量级给个上限，免得扩展把工作线程睡死。
                std::thread::sleep(std::time::Duration::from_millis(ms.min(MAX_EXTENSION_SLEEP_MS)));
            }
        }

        impl abi::$m::guyu::abi::log::Host for HostState {
            fn trace(&mut self, msg: String) {
                tracing::trace!(extension = %self.extension_name, "{msg}");
            }
            fn debug(&mut self, msg: String) {
                tracing::debug!(extension = %self.extension_name, "{msg}");
            }
            fn info(&mut self, msg: String) {
                tracing::info!(extension = %self.extension_name, "{msg}");
            }
            fn warn(&mut self, msg: String) {
                tracing::warn!(extension = %self.extension_name, "{msg}");
            }
            fn error(&mut self, msg: String) {
                tracing::error!(extension = %self.extension_name, "{msg}");
            }
        }

        impl abi::$m::guyu::abi::types::Host for HostState {}

        define_fs_host!($m, $with_fs);
    };
}

/// transfer/downloader world 额外 import 了 filesystem 接口。
/// 全部文件操作限制在 staging_root 内；download 由宿主流式执行。
macro_rules! define_fs_host {
    ($m:ident, true) => {
        impl abi::$m::guyu::abi::filesystem::Host for HostState {
            fn join(&mut self, base: String, rel: String) -> String {
                std::path::Path::new(&base)
                    .join(&rel)
                    .to_string_lossy()
                    .into_owned()
            }

            fn create_dir_all(&mut self, path: String) -> Result<(), String> {
                self.require(CAP_FS_STAGE_WRITE, None)?;
                let p = self.staging_path(&path)?;
                std::fs::create_dir_all(&p).map_err(|e| e.to_string())
            }

            fn download(
                &mut self,
                url: String,
                headers: Vec<(String, String)>,
                dest: String,
            ) -> Result<u64, String> {
                self.download_range(url, headers, dest, 0)
            }

            fn download_range(
                &mut self,
                url: String,
                headers: Vec<(String, String)>,
                dest: String,
                offset: u64,
            ) -> Result<u64, String> {
                self.require(CAP_FS_STAGE_DOWNLOAD, None)?;
                let parsed = url::Url::parse(&url).map_err(|e| format!("下载地址无效:{e}"))?;
                self.check_allowlist(&parsed)?;
                let dest_path = self.staging_path(&dest)?;
                download_into(
                    &self.http,
                    &self.download_progress,
                    &parsed,
                    &headers,
                    &dest_path,
                    &dest,
                    offset,
                )
            }

            fn upload(
                &mut self,
                src: String,
                url: String,
                method: String,
                headers: Vec<(String, String)>,
            ) -> Result<abi::$m::guyu::abi::filesystem::UploadResponse, String> {
                let length = file_length(&self.staging_path(&src)?, &src)?;
                self.upload_range(src, url, method, headers, 0, length, length)
            }

            fn upload_range(
                &mut self,
                src: String,
                url: String,
                method: String,
                headers: Vec<(String, String)>,
                offset: u64,
                length: u64,
                total: u64,
            ) -> Result<abi::$m::guyu::abi::filesystem::UploadResponse, String> {
                self.require(CAP_FS_STAGE_READ, None)?;
                self.require(CAP_FS_STAGE_UPLOAD, None)?;
                let parsed = url::Url::parse(&url).map_err(|e| format!("上传地址无效:{e}"))?;
                self.check_allowlist(&parsed)?;
                let src_path = self.staging_path(&src)?;
                let (status, body) = upload_segment(
                    &self.http,
                    &self.upload_progress,
                    &src_path,
                    &src,
                    parsed,
                    method,
                    headers,
                    offset,
                    length,
                    total,
                )?;
                Ok(abi::$m::guyu::abi::filesystem::UploadResponse { status, body })
            }

            fn exists(&mut self, path: String) -> bool {
                if self.require(CAP_FS_STAGE_READ, None).is_err() {
                    return false;
                }
                match self.staging_path(&path) {
                    Ok(p) => p.exists(),
                    Err(_) => false,
                }
            }

            fn size(&mut self, path: String) -> Result<u64, String> {
                // 下载能力本身已经隐含“可以看暂存文件有多大”，下载扩展不必额外申请读权限，
                // 否则升级后旧批准会缺一项，任务要等用户重新批准才能续跑。
                if self.require(CAP_FS_STAGE_READ, None).is_err() {
                    self.require(CAP_FS_STAGE_DOWNLOAD, None)?;
                }
                let p = self.staging_path(&path)?;
                match std::fs::metadata(&p) {
                    Ok(metadata) if metadata.is_file() => Ok(metadata.len()),
                    Ok(_) => Err(format!("暂存路径不是文件:{path}")),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
                    Err(error) => Err(format!("读取文件大小失败:{error}")),
                }
            }

            fn digest(&mut self, path: String, algorithm: String) -> Result<String, String> {
                self.require(CAP_FS_STAGE_READ, None)?;
                let p = self.staging_path(&path)?;
                digest_file(&p, &path, &algorithm)
            }

            fn digest_range(
                &mut self,
                path: String,
                algorithm: String,
                offset: u64,
                length: u64,
            ) -> Result<String, String> {
                self.require(CAP_FS_STAGE_READ, None)?;
                let p = self.staging_path(&path)?;
                digest_file_range(&p, &path, &algorithm, offset, Some(length))
            }

            fn remove(&mut self, path: String) -> Result<(), String> {
                self.require(CAP_FS_STAGE_WRITE, None)?;
                let p = self.staging_path(&path)?;
                match std::fs::remove_file(&p) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(error) => Err(format!("删除暂存文件失败:{error}")),
                }
            }

            fn list_dir(&mut self, path: String) -> Result<Vec<String>, String> {
                self.require(CAP_FS_STAGE_READ, None)?;
                let p = self.staging_path(&path)?;
                let mut out = Vec::new();
                for entry in std::fs::read_dir(&p).map_err(|e| e.to_string())? {
                    let entry = entry.map_err(|e| e.to_string())?;
                    if let Some(name) = entry.file_name().to_str() {
                        out.push(name.to_string());
                    }
                }
                Ok(out)
            }

            fn read(&mut self, path: String) -> Result<Vec<u8>, String> {
                self.require(CAP_FS_STAGE_READ, None)?;
                let p = self.staging_path(&path)?;
                std::fs::read(&p).map_err(|e| e.to_string())
            }

            fn write(&mut self, path: String, data: Vec<u8>) -> Result<(), String> {
                self.require(CAP_FS_STAGE_WRITE, None)?;
                let p = self.staging_path(&path)?;
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(&p, data).map_err(|e| e.to_string())
            }
        }
    };
    ($m:ident, false) => {};
}

impl_host_traits!(extension, true);

/// 扩展单次 sleep 的毫秒上限，避免扩展把宿主工作线程睡死。
const MAX_EXTENSION_SLEEP_MS: u64 = 2_000;

/// 计算暂存文件字节数；文件不存在返回 0，其他 IO 失败返回错误。
pub fn file_length(path: &Path, display: &str) -> Result<u64, String> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(metadata.len()),
        Ok(_) => Err(format!("暂存路径不是文件:{display}")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(error) => Err(format!("读取待上传文件 {display} 的大小失败:{error}")),
    }
}

/// 目前只支持 SHA-256：和扩展内容摘要用同一个算法，也便于对应 OpenList 的 X-File-Sha256。
fn new_hasher(algorithm: &str) -> Result<Sha256, String> {
    match algorithm {
        "sha256" => Ok(Sha256::new()),
        other => Err(format!("不支持的摘要算法 {other}，目前只支持 sha256")),
    }
}

/// 流式计算暂存文件的摘要，不把整份文件读进内存。
pub fn digest_file(path: &Path, display: &str, algorithm: &str) -> Result<String, String> {
    digest_file_range(path, display, algorithm, 0, None)
}

/// 暂存文件一个字节区间的摘要。`length` 为 `None` 时读到文件末尾。
///
/// 区间超出文件大小时按实际可读字节算，但返回错误并写明实际读到的字节数，
/// 让调用方知道抽样区间没有覆盖到预期内容。
pub fn digest_file_range(
    path: &Path,
    display: &str,
    algorithm: &str,
    offset: u64,
    length: Option<u64>,
) -> Result<String, String> {
    let mut hasher = new_hasher(algorithm)?;
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("无法读取待校验文件 {display}:{error}"))?;
    if offset > 0 {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset))
            .map_err(|error| format!("定位待校验文件 {display} 到 {offset} 失败:{error}"))?;
    }
    let mut reader = std::io::Read::take(&mut file, length.unwrap_or(u64::MAX));
    let mut buffer = vec![0u8; 1024 * 1024];
    let mut read_total = 0u64;
    loop {
        let read = std::io::Read::read(&mut reader, &mut buffer)
            .map_err(|error| format!("读取待校验文件 {display} 失败:{error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        read_total += read as u64;
    }
    if let Some(length) = length
        && read_total != length
    {
        return Err(format!(
            "请求区间超出文件大小：offset={offset}，请求 {length} 字节，实际只读到 {read_total} 字节（{display}）"
        ));
    }
    Ok(hex::encode(hasher.finalize()))
}

/// GET 远端 URL 并流式计算响应体摘要，用于核对刚上传的文件。
///
/// 边读边按「校验中」上报进度，界面据此显示「校验第 N 集」；`label` 是展示用文件名。
pub fn digest_url(
    http: &reqwest::blocking::Client,
    progress: &Option<Arc<TransferProgressFn>>,
    url: &url::Url,
    headers: &[(String, String)],
    algorithm: &str,
    label: &str,
) -> Result<String, String> {
    let mut hasher = new_hasher(algorithm)?;
    let mut request = http
        .get(url.clone())
        .timeout(std::time::Duration::from_secs(UPLOAD_TIMEOUT_SECS));
    for (key, value) in headers {
        request = request.header(key, value);
    }
    let mut response = request
        .send()
        .map_err(|error| format!("读取远端文件失败:{}", root_cause(&error)))?;
    if !response.status().is_success() {
        return Err(format!(
            "读取远端文件失败（HTTP {}）",
            response.status().as_u16()
        ));
    }
    let total = response.content_length().unwrap_or(0);
    let episode = guyu_core::episode_number(label).map(u32::from);
    let mut meter = TransferMeter::new(
        progress.clone(),
        api_transfer::TransferDirection::Upload,
        url.to_string(),
        label.to_string(),
        episode,
        total,
    );
    read_and_hash(&mut response, &mut hasher, &mut meter, None)?;
    meter.report(api_transfer::TransferPhase::Verifying);
    Ok(hex::encode(hasher.finalize()))
}

/// 读取响应体并更新摘要；`limit` 为 `Some(n)` 时最多读 n 字节，读满立即停止。
///
/// 返回实际读取的字节数。两种 digest 共用这一段循环，避免区间逻辑和完整逻辑各写一遍。
fn read_and_hash(
    reader: &mut impl std::io::Read,
    hasher: &mut Sha256,
    meter: &mut TransferMeter,
    limit: Option<u64>,
) -> Result<u64, String> {
    let mut buffer = vec![0u8; 256 * 1024];
    let mut remaining = limit.unwrap_or(u64::MAX);
    let mut read_total = 0u64;
    loop {
        if remaining == 0 {
            break;
        }
        let capacity = buffer
            .len()
            .min(usize::try_from(remaining).unwrap_or(usize::MAX));
        let read = std::io::Read::read(reader, &mut buffer[..capacity])
            .map_err(|error| format!("读取远端文件失败:{}", root_cause(&error)))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        meter.record(read as u64);
        read_total += read as u64;
        remaining = remaining.saturating_sub(read as u64);
        if meter.should_report() {
            meter.report(api_transfer::TransferPhase::Verifying);
        }
    }
    Ok(read_total)
}

/// 读取远端文件的一个区间并计算摘要。
///
/// 服务端支持 Range 时返回 206；忽略 Range 返回 200 时只允许从 0 开始抽样，
/// 否则说明存储不支持区间读取，必须换完整校验或只比大小。
pub fn digest_url_range(
    http: &reqwest::blocking::Client,
    progress: &Option<Arc<TransferProgressFn>>,
    url: &url::Url,
    headers: &[(String, String)],
    algorithm: &str,
    label: &str,
    offset: u64,
    length: u64,
) -> Result<String, String> {
    if length == 0 {
        return Err("区间长度不能为 0".to_string());
    }
    let end = offset
        .checked_add(length)
        .and_then(|value| value.checked_sub(1))
        .ok_or_else(|| format!("区间越界：offset={offset} length={length}"))?;
    let mut hasher = new_hasher(algorithm)?;
    let mut request = http
        .get(url.clone())
        .timeout(std::time::Duration::from_secs(UPLOAD_TIMEOUT_SECS))
        .header("Range", format!("bytes={offset}-{end}"));
    for (key, value) in headers {
        request = request.header(key, value);
    }
    let mut response = request
        .send()
        .map_err(|error| format!("读取远端文件失败:{}", root_cause(&error)))?;
    let status = response.status();
    if status.as_u16() == 416 {
        return Err(format!("读取远端区间失败（HTTP 416，区间 {offset}-{end}）"));
    }
    if !status.is_success() {
        return Err(format!(
            "读取远端区间失败（HTTP {}，区间 {offset}-{end}）",
            status.as_u16()
        ));
    }
    if status.as_u16() == 200 && offset != 0 {
        return Err(format!(
            "存储不支持区间请求，无法抽样校验，请把上传后校验改为完整 sha256 或只比大小（HTTP 200，区间 {offset}-{end}）"
        ));
    }
    let episode = guyu_core::episode_number(label).map(u32::from);
    let mut meter = TransferMeter::new(
        progress.clone(),
        api_transfer::TransferDirection::Upload,
        url.to_string(),
        label.to_string(),
        episode,
        length,
    );
    let read = read_and_hash(&mut response, &mut hasher, &mut meter, Some(length))?;
    meter.report(api_transfer::TransferPhase::Verifying);
    if read != length {
        return Err(format!(
            "远端区间不完整：请求 {length} 字节，实际读到 {read} 字节（区间 {offset}-{end}）"
        ));
    }
    Ok(hex::encode(hasher.finalize()))
}

/// 拼出最内层的错误原因：`reqwest` 的 Display 只有一句「request or response body error」，
/// 真正的中断原因（连接被重置、超时）在 source 链里。
fn root_cause(error: &dyn std::error::Error) -> String {
    let message = error.to_string();
    let mut current = error;
    let mut deepest = String::new();
    while let Some(source) = current.source() {
        deepest = source.to_string();
        current = source;
    }
    if deepest.is_empty() || deepest == message {
        message
    } else {
        format!("{message}:{deepest}")
    }
}

/// 流式下载到暂存文件；`offset` 是已下载字节数，续传时带 `Range` 头。
///
/// 服务端不支持区间（对 Range 请求回 200）时截断文件从头写，宁可重下也不拼出一个坏文件。
#[allow(clippy::too_many_arguments)]
pub fn download_into(
    http: &reqwest::blocking::Client,
    progress: &Option<Arc<TransferProgressFn>>,
    url: &url::Url,
    headers: &[(String, String)],
    dest_path: &Path,
    dest_display: &str,
    offset: u64,
) -> Result<u64, String> {
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| format!("创建暂存目录失败:{error}"))?;
    }

    let resuming = offset > 0 && dest_path.exists();
    let mut request = http.get(url.clone());
    for (key, value) in headers {
        request = request.header(key, value);
    }
    if resuming {
        request = request.header("Range", format!("bytes={offset}-"));
    }

    let mut response = request
        .send()
        .map_err(|error| format!("下载失败:{}", root_cause(&error)))?;
    let status = response.status();
    let (mut start, append) = match (status.as_u16(), resuming) {
        (206, _) => (offset, true),
        // 区间越界说明本地已经下满，交给调用方按大小核对。
        (416, _) => {
            return Ok(std::fs::metadata(dest_path).map(|m| m.len()).unwrap_or(0));
        }
        (200, true) => (0, false),
        (200, false) => (0, false),
        _ => return Err(format!("下载失败:HTTP {}", status.as_u16())),
    };
    if !append {
        start = 0;
    }

    let (file_id, file_name, episode) = transfer_identity(dest_display);
    let total = start + response.content_length().unwrap_or(0);
    let mut meter = TransferMeter::resume(
        progress.clone(),
        api_transfer::TransferDirection::Download,
        file_id,
        file_name,
        episode,
        total,
        start,
    );
    let mut file = if append {
        std::fs::OpenOptions::new()
            .append(true)
            .open(dest_path)
            .map_err(|error| format!("打开暂存文件 {dest_display} 失败:{error}"))?
    } else {
        std::fs::File::create(dest_path)
            .map_err(|error| format!("创建暂存文件 {dest_display} 失败:{error}"))?
    };
    let mut buffer = vec![0u8; 256 * 1024];
    loop {
        match std::io::Read::read(&mut response, &mut buffer) {
            Ok(0) => break,
            Ok(read) => {
                std::io::Write::write_all(&mut file, &buffer[..read])
                    .map_err(|error| format!("写入暂存文件 {dest_display} 失败:{error}"))?;
                meter.advance(read as u64);
            }
            Err(error) => {
                return Err(format!(
                    "下载中断:{}；已写入 {} 字节",
                    root_cause(&error),
                    meter.bytes()
                ));
            }
        }
    }
    // 收尾上报一次完整进度，避免最后不足 1 秒的片段丢失。
    meter.finish();
    Ok(meter.bytes())
}

/// 流式上传暂存文件的 `[offset, offset + length)` 这一段；进度按整份文件 `total` 计算。
#[allow(clippy::too_many_arguments)]
pub fn upload_segment(
    http: &reqwest::blocking::Client,
    progress: &Option<Arc<TransferProgressFn>>,
    src_path: &Path,
    src_display: &str,
    url: url::Url,
    method: String,
    headers: Vec<(String, String)>,
    offset: u64,
    length: u64,
    total: u64,
) -> Result<(u16, Vec<u8>), String> {
    let mut file = std::fs::File::open(src_path)
        .map_err(|error| format!("无法读取待上传文件 {src_display}:{error}"))?;
    let available = file
        .metadata()
        .map_err(|error| format!("无法获取待上传文件 {src_display} 的大小:{error}"))?
        .len();
    if offset.checked_add(length).is_none_or(|end| end > available) {
        return Err(format!(
            "上传区间越界:{src_display} 实际 {available} 字节，需要 {offset}..{}",
            offset.saturating_add(length)
        ));
    }
    if offset > 0 {
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(offset))
            .map_err(|error| format!("定位待上传文件 {src_display} 失败:{error}"))?;
    }

    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|error| format!("上传方法无效:{error}"))?;
    let (file_id, file_name, episode) = transfer_identity(src_display);
    let final_chunk = offset.saturating_add(length) >= total;
    let meter = TransferMeter::resume(
        progress.clone(),
        api_transfer::TransferDirection::Upload,
        file_id,
        file_name,
        episode,
        total,
        offset,
    );
    let sent = Arc::new(AtomicU64::new(offset));
    let body = SegmentReader {
        file,
        remaining: length,
        sent: Arc::clone(&sent),
        meter,
        final_chunk,
    };
    let mut request = http
        .request(method, url)
        .timeout(std::time::Duration::from_secs(UPLOAD_TIMEOUT_SECS))
        .body(reqwest::blocking::Body::sized(body, length));
    for (key, value) in headers {
        request = request.header(key, value);
    }

    let response = request.send().map_err(|error| {
        format!(
            "上传中断:{}；已发送 {} / {} 字节",
            root_cause(&error),
            sent.load(Ordering::Relaxed),
            total
        )
    })?;
    let status = response.status().as_u16();
    let body = response
        .bytes()
        .map_err(|error| format!("读取上传响应失败:{}", root_cause(&error)))?
        .to_vec();
    tracing::debug!(status, bytes = length, "上传分段完成");
    Ok((status, body))
}

/// 从文件路径推出传输身份：标识、展示名与集号。
fn transfer_identity(path: &str) -> (String, String, Option<u32>) {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
    let episode = guyu_core::episode_number(&name).map(u32::from);
    (path.to_string(), name, episode)
}

/// 按约一秒的节奏上报一次采样，并保证收尾阶段只上报一次。
pub struct TransferMeter {
    progress: Option<Arc<TransferProgressFn>>,
    direction: api_transfer::TransferDirection,
    file_id: String,
    file_name: String,
    episode: Option<u32>,
    total: u64,
    bytes: u64,
    started: std::time::Instant,
    last_report: std::time::Instant,
    finished: bool,
}

impl TransferMeter {
    /// 新建一个计量器；`total` 为 0 表示总量未知。
    pub fn new(
        progress: Option<Arc<TransferProgressFn>>,
        direction: api_transfer::TransferDirection,
        file_id: String,
        file_name: String,
        episode: Option<u32>,
        total: u64,
    ) -> Self {
        let now = std::time::Instant::now();
        Self {
            progress,
            direction,
            file_id,
            file_name,
            episode,
            total,
            bytes: 0,
            started: now,
            last_report: now,
            finished: false,
        }
    }

    /// 从已传输 `start` 字节处继续计量：断点续传与分块上传共用。
    pub fn resume(
        progress: Option<Arc<TransferProgressFn>>,
        direction: api_transfer::TransferDirection,
        file_id: String,
        file_name: String,
        episode: Option<u32>,
        total: u64,
        start: u64,
    ) -> Self {
        let mut meter = Self::new(progress, direction, file_id, file_name, episode, total);
        meter.bytes = start;
        meter
    }

    /// 累计已处理字节；跨过一秒就上报一次进行中的采样。
    pub fn advance(&mut self, bytes: u64) {
        self.record(bytes);
        if self.should_report() {
            self.report(api_transfer::TransferPhase::Sending);
        }
    }

    /// 只累计字节，不触发采样；校验阶段自己决定上报什么阶段。
    pub fn record(&mut self, bytes: u64) {
        self.bytes += bytes;
    }

    /// 距离上次上报是否已经跨过约一秒。
    pub fn should_report(&self) -> bool {
        self.last_report.elapsed().as_secs_f64() >= 1.0
    }

    /// 收尾：上传在请求体读完时报告「已发送」，下载直接报告完成。
    pub fn finish(&mut self) {
        self.report(api_transfer::TransferPhase::Done);
    }

    /// 立即上报一次指定阶段的采样。
    pub fn report(&mut self, phase: api_transfer::TransferPhase) {
        if matches!(phase, api_transfer::TransferPhase::Done) && self.finished {
            return;
        }
        if matches!(phase, api_transfer::TransferPhase::Done) {
            self.finished = true;
        }
        self.last_report = std::time::Instant::now();
        let Some(progress) = self.progress.as_ref() else {
            return;
        };
        let elapsed = self.started.elapsed().as_secs_f64().max(0.001);
        let rate = self.bytes as f64 / elapsed;
        progress(TransferSample {
            direction: self.direction,
            file_id: self.file_id.clone(),
            file_name: self.file_name.clone(),
            episode: self.episode,
            bytes: self.bytes,
            total: self.total,
            rate,
            phase,
        });
    }

    /// 已处理字节数。
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// 上传请求体：只发送一个字节区间，读满 `length` 才算完成，边读边计量。
///
/// 分块上传时每块一个 `SegmentReader`；只有最后一块（`offset + length == total`）在读完时
/// 回报一次完成，前面的块只推进进度，免得界面把第一块当成整个文件传完。
pub struct SegmentReader {
    file: std::fs::File,
    remaining: u64,
    sent: Arc<AtomicU64>,
    meter: TransferMeter,
    final_chunk: bool,
}

impl std::io::Read for SegmentReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.remaining == 0 {
            return Ok(0);
        }
        let limit = buf.len().min(self.remaining as usize);
        let read = std::io::Read::read(&mut self.file, &mut buf[..limit])?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "待上传文件在预定区间之前就结束了",
            ));
        }
        self.remaining -= read as u64;
        self.sent.fetch_add(read as u64, Ordering::Relaxed);
        self.meter.advance(read as u64);
        if self.final_chunk && self.remaining == 0 {
            self.meter.finish();
        }
        Ok(read)
    }
}

/// 单次上传请求的总超时（秒）。
const UPLOAD_TIMEOUT_SECS: u64 = 4 * 60 * 60;

/// 扩展包的来源，写入安装目录的 `.guyu-package.json`，重启后用来区分商店安装与本地发布。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSource {
    /// 官方商店安装。
    Store,
    /// 本地显式发布，包括 HTTP 上传与开发监听。
    Local,
    /// 旧版本布局，目录里没有发布记录。
    Legacy,
}

/// 安装目录中记录包来源与内容摘要的元数据文件名。
pub const PACKAGE_METADATA_FILE: &str = ".guyu-package.json";

/// 发布到安装目录的包元数据，用于磁盘与内存的版本、来源和内容摘要核对。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageMetadata {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    pub content_hash: String,
    pub source: PackageSource,
    pub published: bool,
}

/// 一个待激活的完整扩展包：清单原始字节、组件原始字节、可选版本与来源。
#[derive(Debug, Clone)]
pub struct CandidatePackage {
    pub manifest: Vec<u8>,
    pub wasm: Vec<u8>,
    pub version: Option<String>,
    pub source: PackageSource,
}

impl CandidatePackage {
    /// 清单字节与组件字节拼接后的 SHA-256（小写十六进制），用于重复发布判定。
    pub fn content_hash(&self) -> String {
        content_hash(&self.manifest, &self.wasm)
    }
}

/// 内容摘要 = sha256(manifest 原始字节 || wasm 原始字节)。
pub(crate) fn content_hash(manifest: &[u8], wasm: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(manifest);
    hasher.update(wasm);
    hex::encode(hasher.finalize())
}

/// 激活候选包对目录的影响。`changed == false` 表示内容与当前快照相同，没有递增修订号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActivationReport {
    pub revision: u64,
    pub changed: bool,
}

/// 预检、发布或激活失败。发布只有「磁盘与内存都成功」才算成功，不存在落盘后未激活的返回态。
#[derive(Debug)]
pub enum PublishError {
    /// 预检或提交失败；磁盘与内存都已经回滚到调用前的版本。
    Rejected { code: ErrorCode, message: String },
    /// 调用方声明的目录版本已变化；HTTP 层返回 409 并带上当前实例号与修订号。
    CatalogChanged {
        /// 当前宿主进程实例号。
        instance_id: String,
        /// 当前目录修订号。
        revision: u64,
    },
    /// 本地存储、配置、状态读取或磁盘回滚失败；需要人工核查安装目录。
    Storage(String),
}

impl PublishError {
    /// 稳定的错误码，HTTP 层据此决定状态码。
    pub fn code(&self) -> ErrorCode {
        match self {
            Self::Rejected { code, .. } => *code,
            Self::CatalogChanged { .. } => ErrorCode::ExtensionCatalogChanged,
            Self::Storage(_) => ErrorCode::InternalError,
        }
    }

    /// 给人看的错误说明。
    pub fn message(&self) -> &str {
        match self {
            Self::Rejected { message, .. } | Self::Storage(message) => message,
            Self::CatalogChanged { .. } => "扩展目录已变化，请重新读取目录后重试",
        }
    }

    fn rejected(code: ErrorCode, message: impl Into<String>) -> Self {
        Self::Rejected {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for PublishError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.message())
    }
}

impl std::error::Error for PublishError {}

/// 一个已加载的扩展组件。激活后不可变，快照替换时未变化的实例通过 `Arc` 复用。
pub struct LoadedExtension {
    pub manifest: ExtensionManifest,
    pub version: Option<String>,
    pub content_hash: String,
    component: Component,
    engine: WasmEngine,
    state: Arc<State>,
    config: Arc<RwLock<Config>>,
    http: Arc<reqwest::blocking::Client>,
    locks: Arc<ExtensionLocks>,
}

fn build_engine() -> Result<WasmEngine> {
    let mut cfg = WasmConfig::new();
    cfg.wasm_component_model(true);
    cfg.consume_fuel(true);
    cfg.wasm_backtrace_details(wasmtime::WasmBacktraceDetails::Disable);
    let engine = WasmEngine::new(&cfg).map_err(|e| anyhow!("创建 wasmtime 引擎失败:{e}"))?;
    Ok(engine)
}

pub(crate) fn validate_component(bytes: &[u8]) -> Result<()> {
    let engine = build_engine()?;
    // `Component::new` 同时接受 wasm 二进制与 WAT 文本，测试夹具用后者。
    let component =
        Component::new(&engine, bytes).map_err(|error| anyhow!("组件编译失败：{error}"))?;
    let linker = extension_linker(&engine)?;
    let instance = linker
        .instantiate_pre(&component)
        .map_err(|error| anyhow!("组件导入不符合宿主 ABI：{error}"))?;
    abi::extension::ExtensionPre::new(instance)
        .map_err(|error| anyhow!("组件导出不符合宿主 ABI：{error}"))?;
    Ok(())
}

fn extension_linker(engine: &WasmEngine) -> Result<Linker<HostState>> {
    let mut linker = Linker::new(engine);
    abi::extension::Extension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(
        &mut linker,
        |state| state,
    )?;
    Ok(linker)
}

impl LoadedExtension {
    /// 从安装目录读取并加载一个扩展。`version` 来自目录里的发布记录，旧布局为 `None`。
    fn load(
        loaded: &LoadedManifest,
        version: Option<String>,
        state: Arc<State>,
        config: Arc<RwLock<Config>>,
        http: Arc<reqwest::blocking::Client>,
    ) -> Result<Self> {
        let wasm = loaded.read_component()?;
        Self::from_bytes(
            loaded.manifest.clone(),
            &loaded.manifest_raw,
            version,
            &wasm,
            state,
            config,
            http,
        )
        .with_context(|| format!("检查组件 ABI 失败:{}", loaded.component_path.display()))
    }

    /// 从内存字节构建扩展：编译组件、校验导入导出 ABI，并记录内容摘要。
    ///
    /// # Errors
    /// 组件不是合法的 WASM 组件或导入导出不符合宿主 ABI 时返回错误。
    pub fn from_bytes(
        manifest: ExtensionManifest,
        manifest_raw: &[u8],
        version: Option<String>,
        wasm: &[u8],
        state: Arc<State>,
        config: Arc<RwLock<Config>>,
        http: Arc<reqwest::blocking::Client>,
    ) -> Result<Self> {
        let engine = build_engine()?;
        let declaration_name = manifest.declaration.name.clone();
        // 与 validate_component 一致：同时接受 wasm 二进制与 WAT 文本。
        let component =
            Component::new(&engine, wasm).map_err(|error| anyhow!("组件编译失败：{error}"))?;
        let extension = Self {
            manifest,
            version,
            content_hash: content_hash(manifest_raw, wasm),
            component,
            engine,
            state,
            config,
            http,
            locks: Arc::new(ExtensionLocks::default()),
        };
        let config = extension
            .config
            .read()
            .map_err(|_| anyhow!("读取扩展生效配置失败"))?;
        extension
            .instantiate(&config, Default::default(), None, None)
            .with_context(|| format!("检查扩展 {declaration_name} 组件 ABI 失败"))?;
        drop(config);
        Ok(extension)
    }

    fn instantiate(
        &self,
        config: &Config,
        config_values: serde_json::Map<String, serde_json::Value>,
        download_progress: Option<Arc<TransferProgressFn>>,
        upload_progress: Option<Arc<TransferProgressFn>>,
    ) -> Result<(Store<HostState>, abi::extension::Extension)> {
        let declaration = &self.manifest.declaration;
        let capabilities = effective_capabilities(declaration, &config_values);
        let mut store = Store::new(
            &self.engine,
            HostState {
                extension_name: Arc::from(declaration.name.as_str()),
                state: self.state.clone(),
                http: self.http.clone(),
                capabilities,
                config_values,
                staging_root: config.staging_dir.clone(),
                download_progress,
                upload_progress,
                locks: self.locks.clone(),
                held_locks: Vec::new(),
            },
        );
        store
            .set_fuel(FUEL_PER_CALL)
            .map_err(|error| anyhow!("无法设置扩展燃料:{error}"))?;
        let mut linker = Linker::new(&self.engine);
        abi::extension::Extension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(
            &mut linker,
            |state| state,
        )?;
        let bindings =
            abi::extension::Extension::instantiate(&mut store, &self.component, &linker)?;
        Ok((store, bindings))
    }

    pub(crate) fn configured_values(
        &self,
        saved: &HashMap<String, String>,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        let config = self
            .config
            .read()
            .map_err(|_| anyhow!("读取扩展生效配置失败"))?;
        configured_values(&config, &self.manifest.declaration, saved)
    }

    pub(crate) fn capabilities(&self) -> Result<Vec<CapabilityRequest>> {
        let declaration = &self.manifest.declaration;
        let saved = self.state.extension_settings(&declaration.name)?;
        let values = self.configured_values(&saved)?;
        Ok(effective_capabilities(declaration, &values))
    }

    fn prepare_call(
        &self,
        params: &str,
        episodes: &[u32],
        progress: Option<Arc<TransferProgressFn>>,
        upload_progress: Option<Arc<TransferProgressFn>>,
    ) -> Result<(
        Store<HostState>,
        abi::extension::Extension,
        wit::CallContext,
    )> {
        let declaration = &self.manifest.declaration;
        let config = self
            .config
            .read()
            .map_err(|_| anyhow!("读取扩展生效配置失败"))?
            .clone();
        let saved = self.state.extension_settings(&declaration.name)?;
        let values = configured_values(&config, declaration, &saved)?;
        let values = resolve_config(&declaration.config, &values)
            .with_context(|| format!("扩展 {} 配置无效", declaration.name))?;

        let mut input: serde_json::Map<String, serde_json::Value> = serde_json::from_str(params)
            .with_context(|| format!("扩展 {} 调用参数必须是 JSON 对象", declaration.name))?;
        input.retain(|key, _| !declaration.config.iter().any(|field| &field.key == key));
        input.extend(values.clone());
        let context = wit::CallContext {
            config_json: serde_json::to_string(&input)?,
            library_root: declaration
                .needs
                .contains(&HostFact::LibraryRoot)
                .then(|| config.media_root.display().to_string()),
            staging_dir: declaration
                .needs
                .contains(&HostFact::StagingDir)
                .then(|| config.staging_dir.display().to_string()),
            episodes: episodes.to_vec(),
        };
        let (store, bindings) = self.instantiate(&config, values, progress, upload_progress)?;
        Ok((store, bindings, context))
    }

    fn call_run(
        &self,
        input: wit::StepInput,
        config_json: &str,
        episodes: &[u32],
        progress: Option<Arc<TransferProgressFn>>,
        upload_progress: Option<Arc<TransferProgressFn>>,
    ) -> Result<wit::StepResult> {
        let (mut store, bindings, context) =
            self.prepare_call(config_json, episodes, progress, upload_progress)?;
        let name = &self.manifest.declaration.name;
        bindings
            .call_run(&mut store, &input, &context)
            .map_err(|error| anyhow!("扩展 {name} 调用失败:{error}"))?
            .map_err(|error| anyhow!("扩展 {name} 返回错误:{error}"))
    }

    /// 执行声明过的管理动作，返回本次调用的结果，不生成任务。
    pub fn call_action(&self, action: &str) -> Result<String> {
        let declaration = &self.manifest.declaration;
        if !declaration.actions.iter().any(|entry| entry.id == action) {
            bail!("扩展 {} 未声明动作 {action}", declaration.name);
        }
        let (mut store, bindings, context) = self.prepare_call("{}", &[], None, None)?;
        bindings
            .call_act(&mut store, action, &context)
            .map_err(|error| anyhow!("扩展 {} 动作调用失败:{error}", declaration.name))?
            .map_err(|error| anyhow!("扩展 {} 动作执行失败:{error}", declaration.name))
    }

    pub fn call_search(&self, query: SearchQuery, episodes: &[u32]) -> Result<Vec<Candidate>> {
        let wit_query: wit::SearchQuery = query.into();
        match self.call_run(wit::StepInput::Query(wit_query), "{}", episodes, None, None)? {
            wit::StepResult::Done(wit::StepOutput::Candidates(items)) => {
                Ok(items.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("search 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_validate(
        &self,
        query: SearchQuery,
        candidates: Vec<Candidate>,
        episodes: &[u32],
    ) -> Result<Vec<Candidate>> {
        let input = wit::StepInput::Candidates(wit::CandidateBatch {
            query: query.into(),
            items: candidates.into_iter().map(Into::into).collect(),
        });
        match self.call_run(input, "{}", episodes, None, None)? {
            wit::StepResult::Done(wit::StepOutput::Candidates(items)) => {
                Ok(items.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("validator 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_decide(&self, context: DecisionContext) -> Result<Decision> {
        let episodes = context.task.episodes.clone();
        let query = wit::SearchQuery {
            title: context.task.title.clone(),
            episode: (episodes.len() == 1).then(|| episodes[0]),
            season: context.task.season,
            year: None,
            kind: context.task.kind.into(),
            categories: context
                .task
                .categories
                .iter()
                .copied()
                .map(Into::into)
                .collect(),
            params: context.params.clone(),
        };
        let input = wit::StepInput::Candidates(wit::CandidateBatch {
            query,
            items: context.candidates.into_iter().map(Into::into).collect(),
        });
        match self.call_run(input, &context.params, &episodes, None, None)? {
            wit::StepResult::Park => Ok(Decision::AwaitUser),
            wit::StepResult::Failed(message) => Ok(Decision::RejectAll(message)),
            wit::StepResult::Done(wit::StepOutput::Choice(candidate)) => {
                Ok(Decision::Pick(candidate.id))
            }
            _ => bail!("decider 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_transfer(
        &self,
        query: SearchQuery,
        candidate: &Candidate,
        episodes: &[u32],
    ) -> Result<Vec<CloudFile>> {
        let input = wit::StepInput::Choice(wit::Chosen {
            query: query.into(),
            candidate: candidate.clone().into(),
        });
        match self.call_run(input, "{}", episodes, None, None)? {
            wit::StepResult::Done(wit::StepOutput::RemoteFiles(files)) => {
                Ok(files.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("transfer 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_download(
        &self,
        files: Vec<CloudFile>,
        episodes: &[u32],
        progress: Option<Arc<TransferProgressFn>>,
    ) -> Result<Vec<DownloadedFile>> {
        let input = wit::StepInput::RemoteFiles(files.into_iter().map(Into::into).collect());
        match self.call_run(input, "{}", episodes, progress, None)? {
            wit::StepResult::Done(wit::StepOutput::LocalFiles(files)) => {
                Ok(files.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("downloader 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_lookup(
        &self,
        title: &str,
        kind: MediaKind,
        season: Option<u32>,
        params: &str,
    ) -> Result<MediaInfo> {
        let input = wit::StepInput::Query(wit::SearchQuery {
            title: title.to_string(),
            episode: None,
            season,
            year: None,
            kind: kind.into(),
            categories: Vec::new(),
            params: params.to_string(),
        });
        match self.call_run(input, params, &[], None, None)? {
            wit::StepResult::Done(wit::StepOutput::Media(info)) => Ok(info.into()),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("metadata 扩展返回了无法识别的结果"),
        }
    }

    /// 在数据源里按片名搜索作品。
    ///
    /// `kind` 为空时由扩展决定要不要同时搜剧集与电影。
    pub fn call_discover(
        &self,
        text: &str,
        kind: Option<MediaKind>,
        page: u32,
        params: &str,
    ) -> Result<MediaPage> {
        let input = wit::StepInput::Discover(wit::MediaQuery {
            text: text.to_string(),
            kind: kind.map(Into::into),
            page,
            params: params.to_string(),
        });
        match self.call_run(input, params, &[], None, None)? {
            wit::StepResult::Done(wit::StepOutput::MediaList(page)) => Ok(page.into()),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("metadata 扩展返回了无法识别的结果"),
        }
    }

    /// 按数据源条目读取作品详情，含全部分季。
    pub fn call_media_detail(&self, reference: &MediaRef) -> Result<MediaInfo> {
        let input = wit::StepInput::Media(reference.clone().into());
        match self.call_run(input, "{}", &[], None, None)? {
            wit::StepResult::Done(wit::StepOutput::Media(info)) => Ok(info.into()),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("metadata 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_publish(
        &self,
        files: Vec<PublishedFile>,
        episodes: &[u32],
        upload_progress: Option<Arc<TransferProgressFn>>,
    ) -> Result<Vec<PublishedFile>> {
        let input = wit::StepInput::LibraryFiles(files.iter().cloned().map(Into::into).collect());
        match self.call_run(input, "{}", episodes, None, upload_progress)? {
            wit::StepResult::Done(wit::StepOutput::LibraryFiles(output)) => {
                Ok(output.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Skip => Ok(files),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("publisher 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_notify_scan(&self, library: &str, episodes: &[u32]) -> Result<()> {
        let input = wit::StepInput::Notify(wit::NotifyRequest {
            library: library.to_string(),
            path: String::new(),
        });
        match self.call_run(input, "{}", episodes, None, None)? {
            wit::StepResult::Done(_) | wit::StepResult::Skip => Ok(()),
            wit::StepResult::Failed(message) => bail!("{message}"),
            wit::StepResult::Park => bail!("notifier 扩展不能把任务挂起"),
        }
    }

    pub fn call_verify_indexed(&self, path: &str, episodes: &[u32]) -> Result<bool> {
        let input = wit::StepInput::Notify(wit::NotifyRequest {
            library: String::new(),
            path: path.to_string(),
        });
        match self.call_run(input, "{}", episodes, None, None)? {
            wit::StepResult::Done(wit::StepOutput::Indexed(indexed)) => Ok(indexed),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("notifier 扩展返回了无法识别的结果"),
        }
    }
}

/// 一份不可变的已激活扩展集合。任务的一次运行、请求的一次处理都固定在同一份快照上，
/// 因此热重载只替换快照，不会让进行中的任务一半用旧扩展、一半用新扩展。
pub struct ExtensionSnapshot {
    extensions: BTreeMap<String, Arc<LoadedExtension>>,
    defaults: HashMap<ExtensionKind, String>,
    instance_id: String,
    revision: u64,
    catalog: Arc<ExtensionCatalogSnapshot>,
}

impl ExtensionSnapshot {
    fn build(
        extensions: BTreeMap<String, Arc<LoadedExtension>>,
        defaults: HashMap<ExtensionKind, String>,
        instance_id: String,
        revision: u64,
    ) -> Self {
        let catalog = Arc::new(ExtensionCatalogSnapshot {
            instance_id: instance_id.clone(),
            revision,
            extensions: extensions
                .values()
                .map(|extension| ExtensionSummary {
                    name: extension.manifest.declaration.name.clone(),
                    label: extension.manifest.declaration.label.clone(),
                    page: extension.manifest.declaration.console.page,
                    version: extension.version.clone(),
                })
                .collect(),
        });
        Self {
            extensions,
            defaults,
            instance_id,
            revision,
            catalog,
        }
    }

    /// 生成该目录的宿主进程实例号；宿主重启后会变化。
    pub fn instance_id(&self) -> &str {
        &self.instance_id
    }

    /// 本快照的目录修订号；内容相同的重复发布不会改变它，宿主重启后从 1 重新开始。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 本快照的完整目录版本，用于跨进程比较。
    pub fn catalog_version(&self) -> CatalogVersion {
        CatalogVersion {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
        }
    }

    /// 按扩展名取已激活的扩展；拿到的 `Arc` 在快照被替换后仍然可用。
    pub fn get(&self, name: &str) -> Option<Arc<LoadedExtension>> {
        self.extensions.get(name).cloned()
    }

    /// 按 kind 取扩展：显式名字优先，其次默认扩展。
    ///
    /// # Errors
    /// 显式名字不存在，或该 kind 没有默认扩展时返回带扩展名/种类的错误。
    pub fn require(&self, kind: ExtensionKind, name: Option<&str>) -> Result<Arc<LoadedExtension>> {
        if let Some(name) = name {
            return self
                .extensions
                .get(name)
                .cloned()
                .ok_or_else(|| anyhow!("扩展 {name} 未安装或未构建"));
        }
        let Some(default) = self.defaults.get(&kind) else {
            anyhow::bail!("没有可用的 {} 扩展（扩展目录为空？）", kind.as_str());
        };
        self.extensions
            .get(default)
            .cloned()
            .ok_or_else(|| anyhow!("默认 {} 扩展 {default} 未找到", kind.as_str()))
    }

    /// 该 kind 的所有扩展，按名字排序。
    pub fn by_kind(&self, kind: ExtensionKind) -> Vec<Arc<LoadedExtension>> {
        self.extensions
            .values()
            .filter(|extension| extension.manifest.kind == kind)
            .cloned()
            .collect()
    }

    /// 已激活扩展的调度声明，用来校验已保存方案的输入输出。
    pub fn declarations(&self) -> BTreeMap<String, ExtensionDeclaration> {
        self.extensions
            .iter()
            .map(|(name, extension)| (name.clone(), extension.manifest.declaration.clone()))
            .collect()
    }

    /// 已激活扩展数量。
    pub fn count(&self) -> usize {
        self.extensions.len()
    }

    /// 诊断用的 `(name, kind)` 摘要，按名字排序。
    pub fn summaries(&self) -> Vec<(String, String)> {
        self.extensions
            .values()
            .map(|extension| {
                (
                    extension.manifest.declaration.name.clone(),
                    format!(
                        "kind={}{}",
                        extension.manifest.kind.as_str(),
                        if extension.manifest.default {
                            " (default)"
                        } else {
                            ""
                        }
                    ),
                )
            })
            .collect()
    }

    /// 供目录订阅与 HTTP 响应使用的公开快照；同一份内存快照只构建一次。
    pub fn catalog(&self) -> Arc<ExtensionCatalogSnapshot> {
        self.catalog.clone()
    }
}

/// 扩展注册表：持有不可变快照，发布/激活串行化，目录变化通过 watch 通道广播。
///
/// 读取方只拿 `Arc<ExtensionSnapshot>`/`Arc<LoadedExtension>`，不在持锁期间执行 WASM 或 IO。
pub struct ExtensionRegistry {
    snapshot: RwLock<Arc<ExtensionSnapshot>>,
    state: Option<Arc<State>>,
    config: Option<Arc<RwLock<Config>>>,
    http: Option<Arc<reqwest::blocking::Client>>,
    catalog: watch::Sender<Arc<ExtensionCatalogSnapshot>>,
    publish_gate: Mutex<()>,
    commit_gate: Mutex<()>,
    last_watch_error: Mutex<Option<String>>,
}

impl ExtensionRegistry {
    /// 扫描安装目录并构建初始快照。
    ///
    /// # Errors
    /// 扩展目录无法读取、清单/组件无效、重名或同种类存在多个默认扩展时返回错误。
    pub fn load(config: &Config, state: Arc<State>) -> Result<Self> {
        let http = Arc::new(
            reqwest::blocking::Client::builder()
                .user_agent("guyu/0.1")
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .context("创建 HTTP 客户端失败")?,
        );
        let shared_config = Arc::new(RwLock::new(config.clone()));
        let manifests = load_manifests(&config.extensions_dir)?;
        let mut extensions = BTreeMap::new();
        let mut defaults = HashMap::new();
        for loaded in manifests {
            let name = loaded.manifest.declaration.name.clone();
            let kind = loaded.manifest.kind;
            if extensions.contains_key(&name) {
                bail!("重复安装扩展 {name}");
            }
            let metadata = read_package_metadata(loaded.component_path.parent());
            let version = metadata.as_ref().and_then(|entry| entry.version.clone());
            let extension = LoadedExtension::load(
                &loaded,
                version,
                state.clone(),
                shared_config.clone(),
                http.clone(),
            )?;
            if let Some(metadata) = &metadata
                && metadata.content_hash != extension.content_hash
            {
                tracing::warn!(
                    extension = %name,
                    recorded = %metadata.content_hash,
                    actual = %extension.content_hash,
                    "扩展目录内容与发布记录不一致，按磁盘文件加载"
                );
            }
            if extension.manifest.default && defaults.insert(kind, name.clone()).is_some() {
                bail!("{kind:?} 存在多个默认扩展");
            }
            tracing::info!(extension = %name, ?kind, "已加载扩展");
            extensions.insert(name, Arc::new(extension));
        }
        let snapshot = Arc::new(ExtensionSnapshot::build(
            extensions,
            defaults,
            new_instance_id(),
            1,
        ));
        let catalog = watch::Sender::new(snapshot.catalog());
        Ok(Self {
            snapshot: RwLock::new(snapshot),
            state: Some(state),
            config: Some(shared_config),
            http: Some(http),
            catalog,
            publish_gate: Mutex::new(()),
            commit_gate: Mutex::new(()),
            last_watch_error: Mutex::new(None),
        })
    }

    /// 不含任何扩展的注册表，用于只验证 HTTP 层的测试与示例；初始修订号为 1。
    pub fn empty() -> Self {
        let snapshot = Arc::new(ExtensionSnapshot::build(
            BTreeMap::new(),
            HashMap::new(),
            new_instance_id(),
            1,
        ));
        let catalog = watch::Sender::new(snapshot.catalog());
        Self {
            snapshot: RwLock::new(snapshot),
            state: None,
            config: None,
            http: None,
            catalog,
            publish_gate: Mutex::new(()),
            commit_gate: Mutex::new(()),
            last_watch_error: Mutex::new(None),
        }
    }

    /// 当前不可变快照。调用方应按需取一次并贯穿整个任务/请求。
    pub fn snapshot(&self) -> Arc<ExtensionSnapshot> {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 订阅目录快照；每次激活新快照都会推送一次完整目录。
    pub fn subscribe(&self) -> watch::Receiver<Arc<ExtensionCatalogSnapshot>> {
        self.catalog.subscribe()
    }

    /// 更新官方扩展兼容配置的来源，保留用户批准记录。
    pub(crate) fn update_config(&self, config: &Config) -> Result<()> {
        if let Some(shared_config) = &self.config {
            *shared_config
                .write()
                .map_err(|_| anyhow!("更新扩展生效配置失败"))? = config.clone();
        }
        Ok(())
    }

    /// 最近一次后台监听/重载失败的原因；成功后由监听器清除。
    pub fn last_watch_error(&self) -> Option<String> {
        self.last_watch_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// 记录后台监听/重载失败，供 `GET /extensions` 排障展示。
    pub fn note_watch_error(&self, message: impl Into<String>) {
        let message = message.into();
        tracing::warn!(%message, "扩展热重载失败");
        *self
            .last_watch_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(message);
    }

    /// 清除后台监听错误（恢复成功后调用）。
    pub fn clear_watch_error(&self) {
        *self
            .last_watch_error
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    // ---------- 发布与激活 ----------

    /// 只改内存快照：编译并预检候选包后提交，磁盘上的文件已由调用方写好。
    ///
    /// # Errors
    /// 候选包无效、与既有契约/授权/方案/配置冲突，或提交期间目录变化时返回错误；
    /// 预检失败时内存与磁盘都不会改变。
    pub fn activate_candidate(
        &self,
        package: CandidatePackage,
    ) -> Result<ActivationReport, PublishError> {
        let prepared = self.prepare_candidate(&package)?;
        self.activate_prepared(&prepared)
    }

    /// 完整本地发布：预检 → 原子换位 → 内存提交 → 删除回滚日志。
    ///
    /// 只有磁盘与内存都提交成功时才返回成功；提交失败会恢复上一版，调用方不会看到
    /// 「已落盘但未激活」的中间态。`expected` 是调用方读到的目录版本，在发布临界区内复核。
    ///
    /// # Errors
    /// 预检失败、目录版本已变化、同内容重复发布以外的冲突，或磁盘回滚失败时返回错误。
    /// 预检与提交失败时磁盘和内存都保持调用前的版本；回滚也失败时返回存储错误并保留激活日志，
    /// 下次启动按日志继续回滚。
    pub fn publish_local(
        &self,
        package: CandidatePackage,
        expected: Option<&CatalogVersion>,
    ) -> Result<PublishExtensionResult, PublishError> {
        // 先按清单取出名字和内容摘要：相同内容重复发布直接返回，不重新编译组件。
        let manifest = parse_manifest_bytes(&package.manifest)?;
        let name = manifest.declaration.name;
        let content_hash = package.content_hash();
        let snapshot = self.snapshot();
        check_catalog_version(expected, &snapshot)?;
        if let Some(existing) = snapshot.extensions.get(&name)
            && existing.content_hash == content_hash
        {
            return Ok(no_op_result(existing, &snapshot));
        }

        let prepared = self.prepare_candidate(&package)?;
        let _publish = self.lock_publish()?;
        let current = self.snapshot();
        check_catalog_version(expected, &current)?;
        if let Some(existing) = current.extensions.get(&prepared.name)
            && existing.content_hash == prepared.content_hash
        {
            // 预检期间别的发布已经提交了同一内容：仍按幂等处理，不递增修订号。
            return Ok(no_op_result(existing, &current));
        }

        let config = self.config_snapshot()?;
        self.check_compatibility(&current, &prepared)?;
        let staged =
            stage_publish(&config, &prepared.name, &package, true).map_err(map_installer_error)?;

        match self.commit_staged_publish(&current, &prepared, &staged) {
            Ok(revision) => Ok(PublishExtensionResult {
                name: prepared.name,
                version: prepared.version,
                content_hash: prepared.content_hash,
                instance_id: current.instance_id().to_string(),
                revision,
                changed: true,
            }),
            Err(error) => {
                self.rollback_after_failed_commit(&staged, &error);
                Err(error)
            }
        }
    }

    /// 商店安装：目标目录必须不存在（沿用拒绝覆盖规则）→ 磁盘换位 → 内存激活。
    ///
    /// 只有磁盘与内存都提交成功时才返回成功；失败会恢复原状（首次安装则保持未安装）。
    ///
    /// # Errors
    /// 候选包无效、目录版本已变化、扩展已安装或磁盘/激活失败时返回错误。
    pub fn install_store_package(
        &self,
        package: CandidatePackage,
        expected: Option<&CatalogVersion>,
    ) -> Result<InstallResult, PublishError> {
        let prepared = self.prepare_candidate(&package)?;
        let _publish = self.lock_publish()?;
        let current = self.snapshot();
        check_catalog_version(expected, &current)?;
        if current.extensions.contains_key(&prepared.name) {
            return Err(PublishError::rejected(
                ErrorCode::DuplicateExtension,
                format!("扩展 {} 已激活，商店安装不覆盖已有版本", prepared.name),
            ));
        }

        let config = self.config_snapshot()?;
        self.check_compatibility(&current, &prepared)?;
        let staged =
            stage_publish(&config, &prepared.name, &package, false).map_err(map_installer_error)?;

        match self.commit_staged_publish(&current, &prepared, &staged) {
            Ok(revision) => Ok(InstallResult {
                name: prepared.name,
                version: prepared.version.unwrap_or_default(),
                instance_id: current.instance_id().to_string(),
                revision,
            }),
            Err(error) => {
                self.rollback_after_failed_commit(&staged, &error);
                Err(error)
            }
        }
    }

    /// 重新扫描安装目录并激活磁盘上的版本；用于手动重载与开发监听。
    ///
    /// 整个扫描与激活在发布临界区内完成，前置的目录版本也在这里复核。无法激活的包不会
    /// 进入内存快照，错误写入 `last_watch_error` 并跳过该扩展。
    ///
    /// # Errors
    /// 目录版本已变化、无法读取配置或安装目录时返回错误；单个扩展激活失败不影响其它扩展。
    pub fn reload_from_disk(
        &self,
        expected: Option<&CatalogVersion>,
    ) -> Result<ReloadExtensionsResult, PublishError> {
        let config = self.config_snapshot()?;
        let _publish = self.lock_publish()?;
        check_catalog_version(expected, &self.snapshot())?;

        if let Err(error) = recover_pending_publications(&config) {
            let message = format!("恢复未完成的扩展发布失败：{error}");
            self.note_watch_error(&message);
            return Err(PublishError::Storage(message));
        }

        let mut results = Vec::new();
        let mut seen = BTreeSet::new();
        for path in installed_package_dirs(&config.extensions_dir)? {
            let package = match read_package_dir(&path) {
                Ok(package) => package,
                Err(error) => {
                    self.note_watch_error(format!("读取扩展目录 {} 失败：{error}", path.display()));
                    continue;
                }
            };
            let Ok(manifest) = parse_manifest_bytes(&package.manifest) else {
                self.note_watch_error(format!("扩展目录 {} 的清单无效，已跳过", path.display()));
                continue;
            };
            let name = manifest.declaration.name;
            if !seen.insert(name.clone()) {
                self.note_watch_error(format!("安装目录中存在重复的扩展 {name}"));
                continue;
            }
            let current = self.snapshot();
            if current
                .extensions
                .get(&name)
                .is_some_and(|existing| existing.content_hash == package.content_hash())
            {
                continue;
            }

            let prepared = match self.prepare_candidate(&package) {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.note_watch_error(format!("扩展 {name} 无法激活：{error}"));
                    continue;
                }
            };
            match self.commit_snapshot(&current, &prepared) {
                Ok(revision) => results.push(PublishExtensionResult {
                    name: prepared.name,
                    version: prepared.version,
                    content_hash: prepared.content_hash,
                    instance_id: current.instance_id().to_string(),
                    revision,
                    changed: true,
                }),
                Err(error) => self.note_watch_error(format!("扩展 {name} 无法激活：{error}")),
            }
        }
        results.sort_by(|left, right| left.name.cmp(&right.name));
        let snapshot = self.snapshot();
        Ok(ReloadExtensionsResult {
            instance_id: snapshot.instance_id().to_string(),
            revision: snapshot.revision(),
            extensions: results,
        })
    }

    /// 提交失败后回滚磁盘。激活日志已不在时说明磁盘已提交、只是内存未切换，保留新包即可，
    /// 下次启动会加载这个已通过全部预检的版本。
    fn rollback_after_failed_commit(&self, staged: &StagedPublish, error: &PublishError) {
        if !staged.journal_exists() {
            tracing::warn!(
                extension = staged.name(),
                "扩展发布回滚失败：激活日志已删除，保留新包等待下次启动加载（{error}）"
            );
            return;
        }
        if let Err(rollback_error) = rollback_staged(staged) {
            tracing::error!(
                extension = staged.name(),
                "扩展发布失败且回滚未完成：{rollback_error}（原始错误：{error}）"
            );
        }
    }

    /// 在提交临界区里复核目录版本、复核兼容性、删除回滚日志并切换内存快照。
    fn commit_staged_publish(
        &self,
        base: &ExtensionSnapshot,
        prepared: &PreparedCandidate,
        staged: &StagedPublish,
    ) -> Result<u64, PublishError> {
        let _commit = self.lock_commit()?;
        let current = self.snapshot();
        if !same_base(base, &current) {
            return Err(catalog_changed_error(&current));
        }
        self.check_compatibility(&current, prepared)?;
        let next = build_next_snapshot(&current, prepared);
        commit_staged(staged).map_err(|error| {
            PublishError::Storage(format!("扩展已通过预检，但无法提交安装目录：{error}"))
        })?;
        self.swap_snapshot(next)
    }

    /// 在 `commit_gate` 下复核最新快照、方案与配置后替换快照并广播新目录。
    fn commit_snapshot(
        &self,
        base: &ExtensionSnapshot,
        prepared: &PreparedCandidate,
    ) -> Result<u64, PublishError> {
        let _commit = self.lock_commit()?;
        let current = self.snapshot();
        if !same_base(base, &current) {
            return Err(catalog_changed_error(&current));
        }
        self.check_compatibility(&current, prepared)?;
        let next = build_next_snapshot(&current, prepared);
        self.swap_snapshot(next)
    }

    fn swap_snapshot(&self, next: Arc<ExtensionSnapshot>) -> Result<u64, PublishError> {
        let revision = next.revision();
        {
            let mut slot = self
                .snapshot
                .write()
                .unwrap_or_else(PoisonError::into_inner);
            *slot = next.clone();
        }
        self.catalog.send_replace(next.catalog());
        Ok(revision)
    }

    fn activate_prepared(
        &self,
        prepared: &PreparedCandidate,
    ) -> Result<ActivationReport, PublishError> {
        let _publish = self.lock_publish()?;
        let current = self.snapshot();
        if current
            .extensions
            .get(&prepared.name)
            .is_some_and(|existing| existing.content_hash == prepared.content_hash)
        {
            return Ok(ActivationReport {
                revision: current.revision(),
                changed: false,
            });
        }
        self.check_compatibility(&current, prepared)?;
        let revision = self.commit_snapshot(&current, prepared)?;
        Ok(ActivationReport {
            revision,
            changed: true,
        })
    }

    // ---------- 内部步骤 ----------

    fn prepare_candidate(
        &self,
        package: &CandidatePackage,
    ) -> Result<PreparedCandidate, PublishError> {
        let manifest = parse_manifest_bytes(&package.manifest)?;
        let name = manifest.declaration.name.clone();
        validate_component(&package.wasm).map_err(|error| {
            PublishError::rejected(
                ErrorCode::InvalidPackage,
                format!("扩展 {name} 的组件无效：{error:#}"),
            )
        })?;
        let loaded = LoadedExtension::from_bytes(
            manifest,
            &package.manifest,
            package.version.clone(),
            &package.wasm,
            self.state()?,
            self.shared_config()?,
            self.http_client()?,
        )
        .map_err(|error| {
            PublishError::rejected(
                ErrorCode::InvalidPackage,
                format!("扩展 {name} 无法加载：{error:#}"),
            )
        })?;
        Ok(PreparedCandidate {
            name,
            version: package.version.clone(),
            content_hash: package.content_hash(),
            loaded: Arc::new(loaded),
        })
    }

    /// 兼容性预检：同名契约、默认冲突、已保存配置、既有授权与全部已保存方案。
    fn check_compatibility(
        &self,
        current: &ExtensionSnapshot,
        prepared: &PreparedCandidate,
    ) -> Result<(), PublishError> {
        let candidate = &prepared.loaded.manifest;
        let name = &prepared.name;

        if let Some(existing) = current.extensions.get(name) {
            let previous = &existing.manifest;
            let mut changed = Vec::new();
            if previous.kind != candidate.kind {
                changed.push("kind");
            }
            if previous.declaration.input != candidate.declaration.input {
                changed.push("input");
            }
            if previous.declaration.output != candidate.declaration.output {
                changed.push("output");
            }
            if previous.declaration.produces != candidate.declaration.produces {
                changed.push("produces");
            }
            if previous.declaration.accepts != candidate.declaration.accepts {
                changed.push("accepts");
            }
            if !changed.is_empty() {
                return Err(PublishError::rejected(
                    ErrorCode::ExtensionContractChanged,
                    format!(
                        "扩展 {name} 的 {} 与已激活版本不一致；同名替换只允许改实现，不能改调度契约",
                        changed.join("、")
                    ),
                ));
            }
        }

        if candidate.default
            && let Some(default) = current.defaults.get(&candidate.kind)
            && default != name
        {
            return Err(PublishError::rejected(
                ErrorCode::DefaultConflict,
                format!(
                    "{} 已经有默认扩展 {default}，不能再把 {name} 设为默认",
                    candidate.kind.as_str()
                ),
            ));
        }

        let state = self.state()?;
        let config = self.config_snapshot()?;
        let saved = state.extension_settings(name).map_err(|error| {
            PublishError::Storage(format!("读取扩展 {name} 的已保存配置失败：{error:#}"))
        })?;
        check_saved_config(&candidate.declaration, &saved)?;

        let grants = state.grants_for(name).map_err(|error| {
            PublishError::Storage(format!("读取扩展 {name} 的既有授权失败：{error:#}"))
        })?;
        if !grants.is_empty() {
            let values =
                configured_values(&config, &candidate.declaration, &saved).map_err(|error| {
                    PublishError::rejected(
                        ErrorCode::IncompatibleConfig,
                        format!("扩展 {name} 的已保存配置无法按新声明解析：{error:#}"),
                    )
                })?;
            let capabilities = effective_capabilities(&candidate.declaration, &values);
            validate_grants(&capabilities, &grants).map_err(|error| {
                PublishError::rejected(
                    ErrorCode::IncompatibleGrant,
                    format!("扩展 {name} 的既有能力批准不再适用（不能扩大已批准范围）：{error}"),
                )
            })?;
        }

        let current_declarations = current.declarations();
        let mut declarations = current_declarations.clone();
        declarations.insert(name.clone(), candidate.declaration.clone());
        for (profile_name, profile) in self.saved_profiles()? {
            // 只拦「原本能跑、发布后跑不了」的方案；已因其它扩展缺失而失效的方案不归这次发布负责。
            if profile.check(&current_declarations).is_err() {
                continue;
            }
            profile.check(&declarations).map_err(|error| {
                PublishError::rejected(
                    ErrorCode::IncompatibleProfile,
                    format!("方案「{profile_name}」与扩展 {name} 的新版本不兼容：{error}"),
                )
            })?;
        }
        Ok(())
    }

    fn saved_profiles(&self) -> Result<Vec<(String, Profile)>, PublishError> {
        let state = self.state()?;
        let conn = state.conn();
        let mut statement = conn
            .prepare("SELECT name, body FROM profile")
            .map_err(|error| PublishError::Storage(format!("准备读取已保存方案失败：{error}")))?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| PublishError::Storage(format!("查询已保存方案失败：{error}")))?;
        let mut profiles = Vec::new();
        for row in rows {
            let (name, body) = row
                .map_err(|error| PublishError::Storage(format!("读取已保存方案行失败：{error}")))?;
            let profile = match Profile::parse(&body) {
                Ok(profile) => profile,
                Err(error) => {
                    // 正文损坏与本次发布无关，交给方案接口报错；这里只记录，不阻塞扩展发布。
                    tracing::warn!(profile = %name, %error, "已保存方案正文无法解析，跳过预检");
                    continue;
                }
            };
            profiles.push((name, profile));
        }
        Ok(profiles)
    }

    fn lock_publish(&self) -> Result<MutexGuard<'_, ()>, PublishError> {
        self.publish_gate
            .lock()
            .map_err(|_| PublishError::Storage("扩展发布锁已损坏，请重启宿主".into()))
    }

    fn lock_commit(&self) -> Result<MutexGuard<'_, ()>, PublishError> {
        self.commit_gate
            .lock()
            .map_err(|_| PublishError::Storage("扩展提交锁已损坏，请重启宿主".into()))
    }

    fn state(&self) -> Result<Arc<State>, PublishError> {
        self.state
            .clone()
            .ok_or_else(|| PublishError::Storage("扩展注册表没有运行时状态，无法发布扩展".into()))
    }

    fn shared_config(&self) -> Result<Arc<RwLock<Config>>, PublishError> {
        self.config
            .clone()
            .ok_or_else(|| PublishError::Storage("扩展注册表没有生效配置，无法发布扩展".into()))
    }

    fn config_snapshot(&self) -> Result<Config, PublishError> {
        self.shared_config()?
            .read()
            .map(|config| config.clone())
            .map_err(|_| PublishError::Storage("读取扩展生效配置失败".into()))
    }

    fn http_client(&self) -> Result<Arc<reqwest::blocking::Client>, PublishError> {
        self.http
            .clone()
            .ok_or_else(|| PublishError::Storage("扩展注册表没有 HTTP 客户端，无法加载扩展".into()))
    }
}

struct PreparedCandidate {
    name: String,
    version: Option<String>,
    content_hash: String,
    loaded: Arc<LoadedExtension>,
}

/// 宿主进程实例号：随机生成，重启后变化，与进程内 revision 一起构成目录版本。
fn new_instance_id() -> String {
    format!("{:016x}{:016x}", fastrand::u64(..), fastrand::u64(..))
}

/// 同一进程内的快照只能按实例号 + 修订号比较；跨进程的 revision 数字没有可比性。
fn same_base(base: &ExtensionSnapshot, current: &ExtensionSnapshot) -> bool {
    base.instance_id() == current.instance_id() && base.revision() == current.revision()
}

fn catalog_changed_error(current: &ExtensionSnapshot) -> PublishError {
    PublishError::CatalogChanged {
        instance_id: current.instance_id().to_string(),
        revision: current.revision(),
    }
}

/// 调用方声明的目录版本与当前快照不一致时拒绝写操作。
pub(crate) fn check_catalog_version(
    expected: Option<&CatalogVersion>,
    current: &ExtensionSnapshot,
) -> Result<(), PublishError> {
    if let Some(expected) = expected
        && (expected.instance_id != current.instance_id()
            || expected.revision != current.revision())
    {
        return Err(PublishError::CatalogChanged {
            instance_id: current.instance_id().to_string(),
            revision: current.revision(),
        });
    }
    Ok(())
}

fn no_op_result(existing: &LoadedExtension, current: &ExtensionSnapshot) -> PublishExtensionResult {
    PublishExtensionResult {
        name: existing.manifest.declaration.name.clone(),
        version: existing.version.clone(),
        content_hash: existing.content_hash.clone(),
        instance_id: current.instance_id().to_string(),
        revision: current.revision(),
        changed: false,
    }
}

fn build_next_snapshot(
    current: &ExtensionSnapshot,
    prepared: &PreparedCandidate,
) -> Arc<ExtensionSnapshot> {
    let mut extensions = current.extensions.clone();
    let previous = extensions.insert(prepared.name.clone(), prepared.loaded.clone());
    let mut defaults = current.defaults.clone();
    if let Some(previous) = &previous
        && previous.manifest.default
    {
        defaults.remove(&previous.manifest.kind);
    }
    if prepared.loaded.manifest.default {
        defaults.insert(prepared.loaded.manifest.kind, prepared.name.clone());
    }
    let revision = current.revision().saturating_add(1);
    Arc::new(ExtensionSnapshot::build(
        extensions,
        defaults,
        current.instance_id().to_string(),
        revision,
    ))
}

/// 解析候选包的清单字节，并把 ABI 不匹配与其它清单错误区分开。
fn parse_manifest_bytes(bytes: &[u8]) -> Result<ExtensionManifest, PublishError> {
    let text = std::str::from_utf8(bytes).map_err(|error| {
        PublishError::rejected(
            ErrorCode::InvalidPackage,
            format!("扩展清单不是 UTF-8：{error}"),
        )
    })?;
    if let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(text)
        && let Some(abi) = value.get("abi").and_then(serde_yaml::Value::as_str)
        && abi != ABI
    {
        return Err(PublishError::rejected(
            ErrorCode::IncompatibleAbi,
            format!("扩展要求 ABI {abi}，当前宿主支持 {ABI}"),
        ));
    }
    ExtensionManifest::parse(text).map_err(|error| {
        PublishError::rejected(
            ErrorCode::InvalidPackage,
            format!("扩展清单无效：{error:#}"),
        )
    })
}

/// 已保存配置按新声明逐项校验：未知键与类型不匹配都列出来，不迁移、不清空。
fn check_saved_config(
    declaration: &ExtensionDeclaration,
    saved: &HashMap<String, String>,
) -> Result<(), PublishError> {
    let mut problems = Vec::new();
    for (key, raw) in saved {
        if raw.is_empty() {
            continue;
        }
        let Some(field) = declaration.config.iter().find(|field| &field.key == key) else {
            problems.push(format!("配置项 {key} 在新声明里已不存在"));
            continue;
        };
        let value = match field.value_type {
            ConfigValueType::Number | ConfigValueType::Bool => {
                match serde_json::from_str::<serde_json::Value>(raw) {
                    Ok(value) => value,
                    Err(_) => {
                        let expected = if field.value_type == ConfigValueType::Number {
                            "数字"
                        } else {
                            "布尔值"
                        };
                        problems.push(format!("配置项 {key} 的值 {raw:?} 不是合法{expected}"));
                        continue;
                    }
                }
            }
            _ => serde_json::Value::String(raw.clone()),
        };
        if let Err(error) = field.matches(&value) {
            problems.push(error.to_string());
        }
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(PublishError::rejected(
        ErrorCode::IncompatibleConfig,
        format!(
            "扩展 {} 的已保存配置与新版本不兼容：{}",
            declaration.name,
            problems.join("；")
        ),
    ))
}

/// 读取安装目录里由 installer 写下的包元数据；不存在或损坏时当作旧布局，不拒绝加载。
fn read_package_metadata(dir: Option<&Path>) -> Option<PackageMetadata> {
    let path = dir?.join(PACKAGE_METADATA_FILE);
    let raw = match std::fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "读取扩展发布记录失败");
            return None;
        }
    };
    match serde_json::from_str(&raw) {
        Ok(metadata) => Some(metadata),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "扩展发布记录无法解析");
            None
        }
    }
}

/// 安装目录下每个扩展子目录，忽略以 `.` 开头的目录（包括发布暂存区）。
fn installed_package_dirs(root: &Path) -> Result<Vec<PathBuf>, PublishError> {
    let entries = match std::fs::read_dir(root) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(PublishError::Storage(format!(
                "读取扩展安装目录 {} 失败：{error}",
                root.display()
            )));
        }
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            PublishError::Storage(format!("读取扩展安装目录 {} 失败：{error}", root.display()))
        })?;
        let file_name = entry.file_name();
        if file_name.to_str().is_some_and(|name| name.starts_with('.')) {
            continue;
        }
        let file_type = entry.file_type().map_err(|error| {
            PublishError::Storage(format!(
                "检查扩展目录 {} 失败：{error}",
                entry.path().display()
            ))
        })?;
        if file_type.is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    Ok(dirs)
}

// ---------- installer 磁盘发布接口的唯一边界 ----------
// installer 的实现可能随集成调整签名；对不齐时只改这几个包装函数。

fn stage_publish(
    config: &Config,
    name: &str,
    package: &CandidatePackage,
    replace: bool,
) -> std::result::Result<StagedPublish, InstallerError> {
    crate::installer::stage_publish(config, name, package, replace)
}

fn commit_staged(staged: &StagedPublish) -> std::result::Result<(), InstallerError> {
    crate::installer::commit_staged(staged)
}

fn rollback_staged(staged: &StagedPublish) -> std::result::Result<(), InstallerError> {
    crate::installer::rollback_staged(staged)
}

fn read_package_dir(path: &Path) -> std::result::Result<CandidatePackage, InstallerError> {
    crate::installer::read_package_dir(path)
}

fn recover_pending_publications(
    config: &Config,
) -> std::result::Result<Vec<String>, InstallerError> {
    crate::installer::recover_pending_publications(config)
}

fn map_installer_error(error: InstallerError) -> PublishError {
    match error {
        InstallerError::AlreadyInstalled(message) => {
            PublishError::rejected(ErrorCode::DuplicateExtension, message)
        }
        InstallerError::Incompatible(message) => {
            PublishError::rejected(ErrorCode::IncompatibleAbi, message)
        }
        InstallerError::InvalidPackage(message) | InstallerError::InvalidIndex(message) => {
            PublishError::rejected(ErrorCode::InvalidPackage, message)
        }
        InstallerError::InvalidSelection(message) | InstallerError::NotFound(message) => {
            PublishError::rejected(ErrorCode::InvalidPackage, message)
        }
        InstallerError::Source(message) | InstallerError::Storage(message) => {
            PublishError::Storage(message)
        }
    }
}

/// 引擎唤醒句柄：新任务、重试、确认候选之后通知 serve 模式的 worker 去执行。
/// 与注册表解耦（不持有 Engine），所以没有循环引用。
pub struct EngineHandle {
    wake: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
}

impl EngineHandle {
    pub fn new() -> Self {
        Self {
            wake: Mutex::new(None),
        }
    }

    /// 注册唤醒回调。没有注册（`on-demand` CLI、测试）时 [`EngineHandle::wake`] 什么都不做。
    pub fn set_wake(&self, f: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.wake.lock().unwrap_or_else(PoisonError::into_inner) = Some(f);
    }

    pub fn wake(&self, id: &str) {
        let wake = self
            .wake
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(wake) = wake {
            wake(id);
        }
    }
}

impl Default for EngineHandle {
    fn default() -> Self {
        Self::new()
    }
}

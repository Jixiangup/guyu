//! WASM 运行时：组件加载、宿主能力（kv/http/log/filesystem）实现、按 kind 调用扩展。

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, PoisonError, RwLock},
};

use anyhow::{Context, Result, anyhow, bail};
use wasmtime::component::{Component, Linker};
use wasmtime::{Config as WasmConfig, Engine as WasmEngine, Store};

use guyu_core::{
    AuthorizeError, Candidate, CapabilityRequest, CloudFile, ConfigValueType, Decision,
    DecisionContext, DownloadedFile, ExtensionDeclaration, ExtensionKind, ExtensionManifest, Grant,
    HostFact, MediaKind, PublishedFile, SearchQuery, SeriesInfo, authorize,
    kernel::{
        CAP_FS_STAGE_DOWNLOAD, CAP_FS_STAGE_READ, CAP_FS_STAGE_UPLOAD, CAP_FS_STAGE_WRITE,
        CAP_HTTP_FETCH, CAP_KV_SELF,
    },
    resolve_config, validate_grant,
};
use guyu_wasm_abi as abi;
use guyu_wasm_abi::extension::guyu::abi::types as wit;

use crate::config::Config;
use crate::manifests::load_manifests;
use crate::state::State;

/// 每次扩展调用的燃料预算（防死循环）。
/// 校验扩展要解析多个夸克分享目录（每个可达数百 KB 的 JSON），
/// 预算太小会在 serde_json 解析中途耗尽燃料而 trap，所以给足一个数量级。
const FUEL_PER_CALL: u64 = 1_000_000_000;

/// 扩展单次 HTTP 响应允许读取的最大字节数：超出返回传输错误，
/// 而不是把超大响应塞进 wasm 内存（既保护内存，也避免解析中途耗尽燃料 trap）。
const MAX_EXTENSION_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

/// 下载进度回调：已下字节数、总量（未知为 0）、平均速率（字节/秒）。
/// 由引擎在调用下载扩展前注入，宿主流式下载时周期上报；同线程同步调用，不能阻塞。
pub type DownloadProgressFn = Box<dyn Fn(u64, u64, f64) + Send + Sync>;

/// 扩展调用时可见的宿主状态（实现各 world 的 Host trait）
pub struct HostState {
    pub extension_name: Arc<str>,
    pub state: Arc<State>,
    pub http: Arc<reqwest::blocking::Client>,
    capabilities: Vec<CapabilityRequest>,
    config_values: serde_json::Map<String, serde_json::Value>,
    staging_root: std::path::PathBuf,
    download_progress: Option<DownloadProgressFn>,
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
                self.require(CAP_FS_STAGE_DOWNLOAD, None)?;
                let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
                self.check_allowlist(&parsed)?;
                let dest_path = self.staging_path(&dest)?;
                if let Some(parent) = dest_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                let mut rb = self.http.get(parsed);
                for (k, v) in headers {
                    rb = rb.header(k, v);
                }
                let mut resp = rb.send().map_err(|e| e.to_string())?;
                if !resp.status().is_success() {
                    return Err(format!("下载失败:HTTP {}", resp.status()));
                }
                let mut file = std::fs::File::create(&dest_path).map_err(|e| e.to_string())?;
                // 分块拷贝并周期上报下载进度（字节数/总量/平均速率），供引擎更新任务进度。
                let total_len = resp.content_length().unwrap_or(0);
                let progress = &self.download_progress;
                let started = std::time::Instant::now();
                let mut last_report = std::time::Instant::now();
                let mut done: u64 = 0;
                let mut buffer = vec![0u8; 256 * 1024];
                loop {
                    let read = std::io::Read::read(&mut resp, &mut buffer)
                        .map_err(|e| e.to_string())?;
                    if read == 0 {
                        break;
                    }
                    std::io::Write::write_all(&mut file, &buffer[..read])
                        .map_err(|e| e.to_string())?;
                    done += read as u64;
                    if last_report.elapsed().as_secs_f64() >= 1.0 {
                        last_report = std::time::Instant::now();
                        if let Some(callback) = progress.as_ref() {
                            let elapsed = started.elapsed().as_secs_f64().max(0.001);
                            callback(done, total_len, done as f64 / elapsed);
                        }
                    }
                }
                // 收尾上报一次完整进度，避免最后不足 1 秒的片段丢失。
                if let Some(callback) = progress.as_ref() {
                    let elapsed = started.elapsed().as_secs_f64().max(0.001);
                    callback(done, total_len, done as f64 / elapsed);
                }
                Ok(done)
            }

            fn upload(
                &mut self,
                src: String,
                url: String,
                method: String,
                headers: Vec<(String, String)>,
            ) -> Result<abi::$m::guyu::abi::filesystem::UploadResponse, String> {
                self.require(CAP_FS_STAGE_READ, None)?;
                self.require(CAP_FS_STAGE_UPLOAD, None)?;
                let parsed = url::Url::parse(&url).map_err(|e| format!("上传地址无效:{e}"))?;
                self.check_allowlist(&parsed)?;
                let src_path = self.staging_path(&src)?;
                let file = std::fs::File::open(&src_path)
                    .map_err(|e| format!("无法读取待上传文件 {src}:{e}"))?;
                let length = file
                    .metadata()
                    .map_err(|e| format!("无法获取待上传文件 {src} 的大小:{e}"))?
                    .len();
                let method = reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|e| format!("上传方法无效:{e}"))?;

                tracing::debug!(extension = %self.extension_name, length, "开始上传");
                // 大文件上传耗时由网速决定，默认的 30 秒总超时会把正常上传截断。
                let mut request = self
                    .http
                    .request(method, parsed)
                    .timeout(std::time::Duration::from_secs(UPLOAD_TIMEOUT_SECS))
                    .body(reqwest::blocking::Body::sized(file, length));
                for (key, value) in headers {
                    request = request.header(key, value);
                }
                let response = request.send().map_err(|e| format!("上传请求失败:{e}"))?;
                let status = response.status().as_u16();
                let body = response
                    .bytes()
                    .map_err(|e| format!("读取上传响应失败:{e}"))?
                    .to_vec();
                tracing::debug!(extension = %self.extension_name, %src, status, "上传完成");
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

/// 单次上传请求的总超时（秒）。
const UPLOAD_TIMEOUT_SECS: u64 = 4 * 60 * 60;

/// 一个已加载的扩展组件
pub struct LoadedExtension {
    pub manifest: ExtensionManifest,
    component: Component,
    engine: WasmEngine,
    state: Arc<State>,
    config: Arc<RwLock<Config>>,
    http: Arc<reqwest::blocking::Client>,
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
    let component =
        Component::from_binary(&engine, bytes).map_err(|error| anyhow!("组件编译失败：{error}"))?;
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
    fn load(
        component_path: &std::path::Path,
        manifest: ExtensionManifest,
        state: Arc<State>,
        config: Arc<RwLock<Config>>,
        http: Arc<reqwest::blocking::Client>,
    ) -> Result<Self> {
        let engine = build_engine()?;
        let component = Component::from_file(&engine, component_path)
            .map_err(|error| anyhow!("加载组件失败 {}:{error}", component_path.display()))?;
        let extension = Self {
            manifest,
            component,
            engine,
            state,
            config,
            http,
        };
        let config = extension
            .config
            .read()
            .map_err(|_| anyhow!("读取扩展生效配置失败"))?;
        extension
            .instantiate(&config, Default::default(), None)
            .with_context(|| format!("检查组件 ABI 失败:{}", component_path.display()))?;
        drop(config);
        Ok(extension)
    }

    fn instantiate(
        &self,
        config: &Config,
        config_values: serde_json::Map<String, serde_json::Value>,
        download_progress: Option<DownloadProgressFn>,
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
        progress: Option<DownloadProgressFn>,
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
        let (store, bindings) = self.instantiate(&config, values, progress)?;
        Ok((store, bindings, context))
    }

    fn call_run(
        &self,
        input: wit::StepInput,
        config_json: &str,
        episodes: &[u32],
        progress: Option<DownloadProgressFn>,
    ) -> Result<wit::StepResult> {
        let (mut store, bindings, context) = self.prepare_call(config_json, episodes, progress)?;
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
        let (mut store, bindings, context) = self.prepare_call("{}", &[], None)?;
        bindings
            .call_act(&mut store, action, &context)
            .map_err(|error| anyhow!("扩展 {} 动作调用失败:{error}", declaration.name))?
            .map_err(|error| anyhow!("扩展 {} 动作执行失败:{error}", declaration.name))
    }

    pub fn call_search(&self, query: SearchQuery, episodes: &[u32]) -> Result<Vec<Candidate>> {
        let wit_query: wit::SearchQuery = query.into();
        match self.call_run(wit::StepInput::Query(wit_query), "{}", episodes, None)? {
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
        match self.call_run(input, "{}", episodes, None)? {
            wit::StepResult::Done(wit::StepOutput::Candidates(items)) => {
                Ok(items.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("validator 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_decide(&self, context: DecisionContext) -> Result<Decision> {
        let episodes = if context.task.episodes.is_empty() {
            context.task.episode.into_iter().collect()
        } else {
            context.task.episodes.clone()
        };
        let query = wit::SearchQuery {
            title: context.task.title.clone(),
            episode: context.task.episode,
            season: None,
            kind: context.task.kind.into(),
            params: context.params.clone(),
        };
        let input = wit::StepInput::Candidates(wit::CandidateBatch {
            query,
            items: context.candidates.into_iter().map(Into::into).collect(),
        });
        match self.call_run(input, &context.params, &episodes, None)? {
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
        match self.call_run(input, "{}", episodes, None)? {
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
        progress: Option<DownloadProgressFn>,
    ) -> Result<Vec<DownloadedFile>> {
        let input = wit::StepInput::RemoteFiles(files.into_iter().map(Into::into).collect());
        match self.call_run(input, "{}", episodes, progress)? {
            wit::StepResult::Done(wit::StepOutput::LocalFiles(files)) => {
                Ok(files.into_iter().map(Into::into).collect())
            }
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("downloader 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_lookup(&self, title: &str, kind: MediaKind, params: &str) -> Result<SeriesInfo> {
        let input = wit::StepInput::Query(wit::SearchQuery {
            title: title.to_string(),
            episode: None,
            season: None,
            kind: kind.into(),
            params: params.to_string(),
        });
        match self.call_run(input, params, &[], None)? {
            wit::StepResult::Done(wit::StepOutput::Series(info)) => Ok(info.into()),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("metadata 扩展返回了无法识别的结果"),
        }
    }

    pub fn call_publish(
        &self,
        files: Vec<PublishedFile>,
        episodes: &[u32],
    ) -> Result<Vec<PublishedFile>> {
        let input = wit::StepInput::LibraryFiles(files.iter().cloned().map(Into::into).collect());
        match self.call_run(input, "{}", episodes, None)? {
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
        match self.call_run(input, "{}", episodes, None)? {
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
        match self.call_run(input, "{}", episodes, None)? {
            wit::StepResult::Done(wit::StepOutput::Indexed(indexed)) => Ok(indexed),
            wit::StepResult::Failed(message) => bail!("{message}"),
            _ => bail!("notifier 扩展返回了无法识别的结果"),
        }
    }
}

/// 扩展注册表：按 kind 与名字索引
pub struct ExtensionRegistry {
    extensions: HashMap<String, LoadedExtension>,
    defaults: HashMap<ExtensionKind, String>,
    config: Option<Arc<RwLock<Config>>>,
}

impl ExtensionRegistry {
    pub fn load(config: &Config, state: Arc<State>) -> Result<Self> {
        let http = Arc::new(
            reqwest::blocking::Client::builder()
                .user_agent("guyu/0.1")
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .context("创建 HTTP 客户端失败")?,
        );
        let manifests = load_manifests(&config.extensions_dir)?;
        let shared_config = Arc::new(RwLock::new(config.clone()));
        let mut extensions = HashMap::new();
        let mut defaults = HashMap::new();
        for loaded in manifests {
            let name = loaded.manifest.declaration.name.clone();
            let kind = loaded.manifest.kind;
            if extensions.contains_key(&name) {
                bail!("重复安装扩展 {name}");
            }
            let extension = LoadedExtension::load(
                &loaded.component_path,
                loaded.manifest,
                state.clone(),
                shared_config.clone(),
                http.clone(),
            )?;
            if extension.manifest.default && defaults.insert(kind, name.clone()).is_some() {
                bail!("{kind:?} 存在多个默认扩展");
            }
            tracing::info!(extension = %name, ?kind, "已加载扩展");
            extensions.insert(name, extension);
        }
        Ok(Self {
            extensions,
            defaults,
            config: Some(shared_config),
        })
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

    /// 返回已加载扩展的调度声明，用来校验已保存方案的输入输出。
    pub fn declarations(&self) -> BTreeMap<String, ExtensionDeclaration> {
        self.extensions
            .iter()
            .map(|(name, extension)| (name.clone(), extension.manifest.declaration.clone()))
            .collect()
    }

    /// 不含任何扩展的注册表，用于只验证 HTTP 层的测试与示例。
    pub fn empty() -> Self {
        Self {
            extensions: HashMap::new(),
            defaults: HashMap::new(),
            config: None,
        }
    }

    pub fn count(&self) -> usize {
        self.extensions.len()
    }

    pub fn summaries(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = self
            .extensions
            .values()
            .map(|p| {
                (
                    p.manifest.declaration.name.clone(),
                    format!(
                        "kind={}{}",
                        p.manifest.kind.as_str(),
                        if p.manifest.default { " (default)" } else { "" }
                    ),
                )
            })
            .collect();
        out.sort();
        out
    }

    pub fn get(&self, name: &str) -> Option<&LoadedExtension> {
        self.extensions.get(name)
    }

    /// 按 kind 取扩展：显式名字优先，其次默认扩展
    pub fn require(&self, kind: ExtensionKind, name: Option<&str>) -> Result<&LoadedExtension> {
        if let Some(name) = name {
            return self
                .extensions
                .get(name)
                .ok_or_else(|| anyhow!("扩展 {name} 未安装或未构建"));
        }
        let Some(default) = self.defaults.get(&kind) else {
            anyhow::bail!("没有可用的 {} 扩展（扩展目录为空？）", kind.as_str());
        };
        self.extensions
            .get(default)
            .ok_or_else(|| anyhow!("默认 {} 扩展 {default} 未找到", kind.as_str()))
    }

    /// 该 kind 的所有扩展，按名字排序
    pub fn by_kind(&self, kind: ExtensionKind) -> Vec<&LoadedExtension> {
        let mut out: Vec<_> = self
            .extensions
            .values()
            .filter(|p| p.manifest.kind == kind)
            .collect();
        out.sort_by_key(|p| p.manifest.declaration.name.as_str());
        out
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

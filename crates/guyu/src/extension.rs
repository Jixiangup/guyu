//! WASM 运行时：组件加载、宿主能力（kv/http/log/filesystem）实现、按 kind 调用扩展。

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError},
};

use anyhow::{Context, Result, anyhow};
use wasmtime::component::{Component, Linker};
use wasmtime::{Config as WasmConfig, Engine as WasmEngine, Store};

use guyu_core::*;
use guyu_wasm_abi as abi;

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
#[derive(Clone)]
pub struct HostState {
    pub extension_name: Arc<str>,
    pub config: Config,
    pub state: Arc<State>,
    pub http: Arc<reqwest::blocking::Client>,
    /// HTTP 白名单域名；设置页改了配置里的 URL 后热更新。
    pub allowlist: Arc<std::sync::RwLock<Arc<[String]>>>,
    /// 扩展可访问的本地暂存目录（文件系统操作被限制在其中）
    pub staging_root: std::path::PathBuf,
    /// 本次调用的下载进度回调（每个调用共享同一个槽，调用结束即失效）。
    pub download_progress: Arc<Mutex<Option<DownloadProgressFn>>>,
}

impl HostState {
    fn kv_key(&self, k: &str) -> String {
        format!("{}/{}", self.extension_name, k)
    }

    fn check_allowlist(&self, url: &url::Url) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        self.allowlist
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .any(|a| host == a || host.ends_with(&format!(".{a}")))
    }

    /// 文件系统操作统一入口：路径必须落在暂存目录内
    fn staging_path(&self, path: &str) -> Result<std::path::PathBuf, String> {
        let root = self
            .staging_root
            .canonicalize()
            .map_err(|e| format!("暂存目录不可用:{e}"))?;
        let joined = if std::path::Path::new(path).is_absolute() {
            root.join(path.trim_start_matches('/'))
        } else {
            root.join(path)
        };
        let normalized = joined.components().collect::<std::path::PathBuf>();
        if !normalized.starts_with(&root) {
            return Err(format!("路径越界:{path}"));
        }
        Ok(joined)
    }
}

/// 为每个 world 实现宿主能力 trait。
/// bindgen! 为每个 world 生成独立的 kv/http/log 接口模块与 trait，
/// 因此用宏展开 6 份实现（方法体相同，类型来自各自模块）。
macro_rules! impl_host_traits {
    ($m:ident, $with_fs:tt) => {
        impl abi::$m::guyu::abi::kv::Host for HostState {
            fn get(&mut self, k: String) -> Option<String> {
                self.state.kv_get(&self.kv_key(&k))
            }
            fn set(&mut self, k: String, v: String) -> Result<(), String> {
                self.state
                    .kv_set(&self.kv_key(&k), &v)
                    .map_err(|e| e.to_string())
            }
            fn delete(&mut self, k: String) -> Result<(), String> {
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
                if !self.check_allowlist(&url) {
                    return Err(HttpError::Denied(format!(
                        "域名 {} 不在扩展 {} 的 http_allowlist 内",
                        url.host_str().unwrap_or_default(),
                        self.extension_name
                    )));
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
                let p = self.staging_path(&path)?;
                std::fs::create_dir_all(&p).map_err(|e| e.to_string())
            }

            fn download(
                &mut self,
                url: String,
                headers: Vec<(String, String)>,
                dest: String,
            ) -> Result<u64, String> {
                let parsed = url::Url::parse(&url).map_err(|e| e.to_string())?;
                if !self.check_allowlist(&parsed) {
                    return Err(format!(
                        "域名 {} 不在扩展 {} 的 http_allowlist 内",
                        parsed.host_str().unwrap_or_default(),
                        self.extension_name
                    ));
                }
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
                let progress = self
                    .download_progress
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner);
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
                drop(progress);
                Ok(done)
            }

            fn upload(
                &mut self,
                src: String,
                url: String,
                method: String,
                headers: Vec<(String, String)>,
            ) -> Result<abi::$m::guyu::abi::filesystem::UploadResponse, String> {
                let parsed = url::Url::parse(&url).map_err(|e| format!("上传地址无效:{e}"))?;
                if !self.check_allowlist(&parsed) {
                    return Err(format!(
                        "域名 {} 不在扩展 {} 的 http_allowlist 内",
                        parsed.host_str().unwrap_or_default(),
                        self.extension_name
                    ));
                }
                let src_path = self.staging_path(&src)?;
                let file = std::fs::File::open(&src_path)
                    .map_err(|e| format!("无法读取待上传文件 {src}:{e}"))?;
                let length = file
                    .metadata()
                    .map_err(|e| format!("无法获取待上传文件 {src} 的大小:{e}"))?
                    .len();
                let method = reqwest::Method::from_bytes(method.as_bytes())
                    .map_err(|e| format!("上传方法无效:{e}"))?;

                tracing::debug!(extension = %self.extension_name, %src, length, %url, "开始上传");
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
                match self.staging_path(&path) {
                    Ok(p) => p.exists(),
                    Err(_) => false,
                }
            }

            fn list_dir(&mut self, path: String) -> Result<Vec<String>, String> {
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
                let p = self.staging_path(&path)?;
                std::fs::read(&p).map_err(|e| e.to_string())
            }

            fn write(&mut self, path: String, data: Vec<u8>) -> Result<(), String> {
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

impl_host_traits!(search, false);
impl_host_traits!(validator, false);
impl_host_traits!(decider, false);
impl_host_traits!(transfer, true);
impl_host_traits!(downloader, true);
impl_host_traits!(publisher, true);
impl_host_traits!(metadata, false);
impl_host_traits!(notifier, false);

/// 单次上传请求的总超时（秒）。
const UPLOAD_TIMEOUT_SECS: u64 = 4 * 60 * 60;

/// 一个已加载的扩展组件
pub struct LoadedExtension {
    pub manifest: ExtensionManifest,
    component: Component,
    engine: WasmEngine,
    state: HostState,
}

fn build_engine() -> Result<WasmEngine> {
    let mut cfg = WasmConfig::new();
    cfg.wasm_component_model(true);
    cfg.consume_fuel(true);
    cfg.wasm_backtrace_details(wasmtime::WasmBacktraceDetails::Disable);
    let engine = WasmEngine::new(&cfg).map_err(|e| anyhow!("创建 wasmtime 引擎失败:{e}"))?;
    Ok(engine)
}

impl LoadedExtension {
    pub fn load(
        component_path: &std::path::Path,
        manifest: ExtensionManifest,
        state: HostState,
    ) -> Result<Self> {
        let engine = build_engine()?;
        let component = Component::from_file(&engine, component_path)
            .map_err(|e| anyhow!("加载组件失败 {}:{e}", component_path.display()))?;
        Ok(Self {
            manifest,
            component,
            engine,
            state,
        })
    }

    // ---------- search ----------

    pub fn call_search(&self, q: SearchQuery) -> Result<Vec<Candidate>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::search::SearchExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(
            &mut linker,
            |x| x,
        )?;
        let bindings =
            abi::search::SearchExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_q: abi::search::guyu::abi::types::SearchQuery = q.into();
        let res = bindings
            .call_perform_search(&mut store, &wit_q)?
            .map_err(|e| anyhow!("search 扩展返回错误:{e}"))?;
        Ok(res.into_iter().map(Into::into).collect())
    }

    // ---------- validator ----------

    pub fn call_validate(
        &self,
        q: SearchQuery,
        candidates: Vec<Candidate>,
    ) -> Result<Vec<Candidate>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::validator::ValidatorExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings =
            abi::validator::ValidatorExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_q: abi::validator::guyu::abi::types::SearchQuery = q.into();
        let wit_cands: Vec<abi::validator::guyu::abi::types::Candidate> =
            candidates.into_iter().map(Into::into).collect();
        let res = bindings
            .call_validate(&mut store, &wit_q, &wit_cands)?
            .map_err(|e| anyhow!("validator 扩展返回错误:{e}"))?;
        Ok(res.into_iter().map(Into::into).collect())
    }

    // ---------- decider ----------

    pub fn call_decide(&self, ctx: DecisionContext) -> Result<Decision> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::decider::DeciderExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(
            &mut linker,
            |x| x,
        )?;
        let bindings =
            abi::decider::DeciderExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_ctx: abi::decider::guyu::abi::types::DecisionContext = ctx.into();
        let res = bindings
            .call_decide(&mut store, &wit_ctx)?
            .map_err(|e| anyhow!("decider 扩展返回错误:{e}"))?;
        Ok(res.into())
    }

    // ---------- transfer ----------

    pub fn call_transfer(&self, c: &Candidate, dest: &str, params: &str) -> Result<TransferResult> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::transfer::TransferExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings =
            abi::transfer::TransferExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_c: abi::transfer::guyu::abi::types::Candidate = c.clone().into();
        let res = bindings
            .call_transfer(&mut store, &wit_c, dest, params)?
            .map_err(|e| anyhow!("transfer 扩展返回错误:{e}"))?;
        Ok(res.into())
    }

    // ---------- downloader ----------

    pub fn call_download(
        &self,
        files: Vec<CloudFile>,
        staging: &str,
        params: &str,
        progress: Option<DownloadProgressFn>,
    ) -> Result<Vec<DownloadedFile>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        if let Some(callback) = progress {
            *store
                .data_mut()
                .download_progress
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(callback);
        }
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::downloader::DownloaderExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings = abi::downloader::DownloaderExtension::instantiate(
            &mut store,
            &self.component,
            &linker,
        )?;
        let wit_files: Vec<abi::downloader::guyu::abi::types::CloudFile> =
            files.into_iter().map(Into::into).collect();
        let res = bindings
            .call_download(&mut store, &wit_files, staging, params)?
            .map_err(|e| anyhow!("downloader 扩展返回错误:{e}"))?;
        Ok(res.into_iter().map(Into::into).collect())
    }

    // ---------- metadata ----------

    pub fn call_lookup(&self, title: &str, kind: MediaKind, params: &str) -> Result<SeriesInfo> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::metadata::MetadataExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings =
            abi::metadata::MetadataExtension::instantiate(&mut store, &self.component, &linker)?;
        let info = bindings
            .call_lookup(&mut store, title, kind.into(), params)?
            .map_err(|e| anyhow!("metadata 扩展返回错误:{e}"))?;
        Ok(info.into())
    }

    // ---------- publisher ----------

    pub fn call_publish(&self, files: Vec<PublishedFile>, params: &str) -> Result<()> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::publisher::PublisherExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings =
            abi::publisher::PublisherExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_files: Vec<abi::publisher::guyu::abi::types::PublishedFile> =
            files.into_iter().map(Into::into).collect();
        bindings
            .call_publish(&mut store, &wit_files, params)?
            .map_err(|e| anyhow!("publisher 扩展返回错误:{e}"))
    }

    // ---------- notifier ----------

    pub fn call_notify_scan(&self, lib: &str, params: &str) -> Result<()> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::notifier::NotifierExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings =
            abi::notifier::NotifierExtension::instantiate(&mut store, &self.component, &linker)?;
        bindings
            .call_notify_scan(&mut store, lib, params)?
            .map_err(|e| anyhow!("notifier 扩展返回错误:{e}"))
    }

    pub fn call_verify_indexed(&self, path: &str, params: &str) -> Result<bool> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::notifier::NotifierExtension::add_to_linker::<
            _,
            wasmtime::component::HasSelf<HostState>,
        >(&mut linker, |x| x)?;
        let bindings =
            abi::notifier::NotifierExtension::instantiate(&mut store, &self.component, &linker)?;
        bindings
            .call_verify_indexed(&mut store, path, params)?
            .map_err(|e| anyhow!("notifier 扩展返回错误:{e}"))
    }
}

/// 扩展注册表：按 kind 与名字索引
pub struct ExtensionRegistry {
    extensions: HashMap<String, LoadedExtension>,
    defaults: HashMap<ExtensionKind, String>,
}

impl ExtensionRegistry {
    pub fn load(config: &Config, state: Arc<State>) -> Result<Self> {
        let http = Arc::new(
            reqwest::blocking::Client::builder()
                .user_agent("guyu/0.1")
                .build()
                .context("创建 HTTP 客户端失败")?,
        );
        let mut extensions = HashMap::new();
        let mut defaults = HashMap::new();
        for loaded in load_manifests(&config.extensions_dir)? {
            let name = loaded.manifest.name.clone();
            let kind = loaded.manifest.kind;
            // 配置注入：扩展通过 kv.get("config") / kv.get("env/<KEY>") 读取
            let config_json = config.extension_config(&loaded.manifest);
            state.kv_set(&format!("{name}/config"), &config_json)?;
            for key in &loaded.manifest.config.env_keys {
                if let Some(v) = config.envs.get(key) {
                    state.kv_set(&format!("{name}/env/{key}"), v)?;
                }
            }
            // env 中的 URL 域名自动加入白名单（如 PANSOU_BASE_URL 是用户配置的域名）
            let mut allowlist: Vec<String> = loaded.manifest.config.http_allowlist.clone();
            for key in &loaded.manifest.config.env_keys {
                if let Some(v) = config.envs.get(key)
                    && let Ok(u) = url::Url::parse(v)
                    && let Some(h) = u.host_str()
                {
                    allowlist.push(h.to_string());
                }
            }
            let host_state = HostState {
                extension_name: name.clone().into(),
                config: config.clone(),
                state: state.clone(),
                http: http.clone(),
                allowlist: Arc::new(std::sync::RwLock::new(allowlist.into())),
                staging_root: config.staging_dir.clone(),
                download_progress: Arc::new(Mutex::new(None)),
            };
            let extension =
                LoadedExtension::load(&loaded.component_path, loaded.manifest, host_state)?;
            if extension.manifest.default {
                defaults.insert(kind, name.clone());
            }
            tracing::info!("已加载扩展 {name}（{kind:?}）");
            extensions.insert(name, extension);
        }
        Ok(Self {
            extensions,
            defaults,
        })
    }

    /// 设置页保存后热更新：把变更的键重新注入所有已加载扩展的 kv（`config` 与 `env/<KEY>`），
    /// 并同步白名单域名。扩展每次调用都重新读 kv，因此下一次调用即用上新值，无需重启。
    pub fn reinject_config(&self, config: &Config, changed: &HashSet<String>) -> Result<()> {
        for (name, loaded) in &self.extensions {
            let manifest = &loaded.manifest;
            if !manifest
                .config
                .env_keys
                .iter()
                .any(|key| changed.contains(key.as_str()))
            {
                continue;
            }

            loaded.state.state.kv_set(
                &format!("{name}/config"),
                &config.extension_config(manifest),
            )?;
            for key in &manifest.config.env_keys {
                let env_key = format!("{name}/env/{key}");
                match config.envs.get(key) {
                    Some(value) => loaded.state.state.kv_set(&env_key, value)?,
                    None => loaded.state.state.kv_delete(&env_key)?,
                }
            }

            let mut allowlist: Vec<String> = manifest.config.http_allowlist.clone();
            for key in &manifest.config.env_keys {
                if let Some(value) = config.envs.get(key)
                    && let Ok(parsed) = url::Url::parse(value)
                    && let Some(host) = parsed.host_str()
                {
                    allowlist.push(host.to_string());
                }
            }
            *loaded
                .state
                .allowlist
                .write()
                .map_err(|_| anyhow!("扩展 {name} 白名单写锁中毒"))? = allowlist.into();
        }
        Ok(())
    }

    /// 不含任何扩展的注册表，用于只验证 HTTP 层的测试与示例。
    pub fn empty() -> Self {
        Self {
            extensions: HashMap::new(),
            defaults: HashMap::new(),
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
                    p.manifest.name.clone(),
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
        out.sort_by_key(|p| p.manifest.name.as_str());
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

//! WASM 运行时：组件加载、宿主能力（kv/http/log/pipeline）实现、按 kind 调用扩展。

use std::{collections::HashMap, sync::Mutex, sync::Arc};

use anyhow::{anyhow, Context, Result};
use wasmtime::component::{Component, Linker};
use wasmtime::{Config as WasmConfig, Engine as WasmEngine, Store};

use guyu_core::*;
use guyu_wasm_abi as abi;

use crate::config::Config;
use crate::manifests::load_manifests;
use crate::state::State;

/// 每次扩展调用的燃料预算（防死循环）
const FUEL_PER_CALL: u64 = 200_000_000;

/// 扩展调用时可见的宿主状态（实现各 world 的 Host trait）
#[derive(Clone)]
pub struct HostState {
    pub extension_name: Arc<str>,
    pub config: Config,
    pub state: Arc<State>,
    pub engine: Arc<EngineHandle>,
    pub http: Arc<reqwest::blocking::Client>,
    pub allowlist: Arc<[String]>,
    /// 扩展可访问的本地暂存目录（文件系统操作被限制在其中）
    pub staging_root: std::path::PathBuf,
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
/// 因此用宏展开 7 份实现（方法体相同，类型来自各自模块）。
macro_rules! impl_host_traits {
    ($m:ident, $with_pipeline:tt, $with_fs:tt) => {
        impl abi::$m::guyu::abi::kv::Host for HostState {
            fn get(&mut self, k: String) -> Option<String> {
                self.state.kv_get(&self.kv_key(&k))
            }
            fn set(&mut self, k: String, v: String) -> Result<(), String> {
                self.state.kv_set(&self.kv_key(&k), &v).map_err(|e| e.to_string())
            }
            fn delete(&mut self, k: String) -> Result<(), String> {
                self.state.kv_delete(&self.kv_key(&k)).map_err(|e| e.to_string())
            }
        }

        impl abi::$m::guyu::abi::http::Host for HostState {
            fn fetch(
                &mut self,
                req: abi::$m::guyu::abi::http::HttpRequest,
            ) -> Result<
                abi::$m::guyu::abi::http::HttpResponse,
                abi::$m::guyu::abi::http::HttpError,
            > {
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
                                (k.as_str().to_string(), v.to_str().unwrap_or_default().to_string())
                            })
                            .collect();
                        match resp.bytes() {
                            Ok(body) => Ok(HttpResponse {
                                status,
                                headers,
                                body: body.to_vec(),
                            }),
                            Err(e) => Err(HttpError::Transport(e.to_string())),
                        }
                    }
                    Err(e) => Err(HttpError::Transport(e.to_string())),
                }
            }
        }

        impl abi::$m::guyu::abi::log::Host for HostState {
            fn trace(&mut self, msg: String) {
                tracing::trace!("[{}] {}", self.extension_name, msg);
            }
            fn debug(&mut self, msg: String) {
                tracing::debug!("[{}] {}", self.extension_name, msg);
            }
            fn info(&mut self, msg: String) {
                tracing::info!("[{}] {}", self.extension_name, msg);
            }
            fn warn(&mut self, msg: String) {
                tracing::warn!("[{}] {}", self.extension_name, msg);
            }
            fn error(&mut self, msg: String) {
                tracing::error!("[{}] {}", self.extension_name, msg);
            }
        }

        impl abi::$m::guyu::abi::types::Host for HostState {}

        define_pipeline_host!($m, $with_pipeline);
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
                let total =
                    std::io::copy(&mut resp, &mut file).map_err(|e| e.to_string())?;
                Ok(total)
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

/// frontend world 额外 import 了 pipeline 接口
macro_rules! define_pipeline_host {
    ($m:ident, true) => {
        impl abi::$m::guyu::abi::pipeline::Host for HostState {
            fn start_task(
                &mut self,
                req: abi::$m::guyu::abi::types::TaskRequest,
            ) -> Result<String, String> {
                let req: TaskRequest = req.into();
                self.engine.start_task(req).map_err(|e| e.to_string())
            }
            fn get_status(
                &mut self,
                id: String,
            ) -> Option<abi::$m::guyu::abi::types::TaskStatus> {
                match self.state.get_task(&id) {
                    Ok(Some(rec)) => {
                        let status = TaskStatus {
                            id: rec.id,
                            stage: rec.stage,
                            progress: rec.progress,
                            message: rec.message,
                            candidates: rec.candidates,
                            chosen: rec.chosen,
                            error: rec.error,
                        };
                        Some(status.into())
                    }
                    Ok(None) => None,
                    Err(_) => None,
                }
            }
            fn confirm_candidate(&mut self, id: String, candidate_id: String) -> Result<(), String> {
                self.engine
                    .confirm_candidate(&id, &candidate_id)
                    .map_err(|e| e.to_string())
            }
            fn cancel_task(&mut self, id: String) -> Result<(), String> {
                self.engine.cancel_task(&id).map_err(|e| e.to_string())
            }
        }
    };
    ($m:ident, false) => {};
}

impl_host_traits!(search, false, false);
impl_host_traits!(validator, false, false);
impl_host_traits!(decider, false, false);
impl_host_traits!(transfer, false, true);
impl_host_traits!(downloader, false, true);
impl_host_traits!(notifier, false, false);
impl_host_traits!(frontend, true, false);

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
        abi::search::SearchExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
        let bindings =
            abi::search::SearchExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_q: abi::search::guyu::abi::types::SearchQuery = q.into();
        let res = bindings
            .call_perform_search(&mut store, &wit_q)?
            .map_err(|e| anyhow!("search 扩展返回错误:{e}"))?;
        Ok(res.into_iter().map(Into::into).collect())
    }

    // ---------- validator ----------

    pub fn call_validate(&self, q: SearchQuery, candidates: Vec<Candidate>) -> Result<Vec<Candidate>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::validator::ValidatorExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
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
        abi::decider::DeciderExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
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
        abi::transfer::TransferExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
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
    ) -> Result<Vec<DownloadedFile>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::downloader::DownloaderExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
        let bindings =
            abi::downloader::DownloaderExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_files: Vec<abi::downloader::guyu::abi::types::CloudFile> =
            files.into_iter().map(Into::into).collect();
        let res = bindings
            .call_download(&mut store, &wit_files, staging, params)?
            .map_err(|e| anyhow!("downloader 扩展返回错误:{e}"))?;
        Ok(res.into_iter().map(Into::into).collect())
    }

    // ---------- notifier ----------

    pub fn call_notify_scan(&self, lib: &str, params: &str) -> Result<()> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::notifier::NotifierExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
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
        abi::notifier::NotifierExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
        let bindings =
            abi::notifier::NotifierExtension::instantiate(&mut store, &self.component, &linker)?;
        bindings
            .call_verify_indexed(&mut store, path, params)?
            .map_err(|e| anyhow!("notifier 扩展返回错误:{e}"))
    }

    // ---------- frontend ----------

    pub fn call_init(&self, config_json: &str) -> Result<()> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::frontend::FrontendExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
        let bindings =
            abi::frontend::FrontendExtension::instantiate(&mut store, &self.component, &linker)?;
        bindings
            .call_init(&mut store, config_json)?
            .map_err(|e| anyhow!("frontend 扩展返回错误:{e}"))
    }

    pub fn call_handle_message(&self, ev: MessageEvent) -> Result<Vec<Action>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::frontend::FrontendExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
        let bindings =
            abi::frontend::FrontendExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_ev: abi::frontend::guyu::abi::types::MessageEvent = ev.into();
        let res = bindings.call_handle_message(&mut store, &wit_ev)?;
        Ok(res.into_iter().map(Into::into).collect())
    }

    pub fn call_handle_task_event(&self, ev: TaskEvent) -> Result<Vec<Action>> {
        let mut store = Store::new(&self.engine, self.state.clone());
        store.set_fuel(FUEL_PER_CALL).ok();
        let mut linker = Linker::new(&self.engine);
        abi::frontend::FrontendExtension::add_to_linker::<_, wasmtime::component::HasSelf<HostState>>(&mut linker, |x| x)?;
        let bindings =
            abi::frontend::FrontendExtension::instantiate(&mut store, &self.component, &linker)?;
        let wit_ev: abi::frontend::guyu::abi::types::TaskEvent = ev.into();
        let res = bindings.call_handle_task_event(&mut store, &wit_ev)?;
        Ok(res.into_iter().map(Into::into).collect())
    }
}

/// 扩展注册表：按 kind 与名字索引
pub struct ExtensionRegistry {
    extensions: HashMap<String, LoadedExtension>,
    defaults: HashMap<ExtensionKind, String>,
}

impl ExtensionRegistry {
    pub fn load(config: &Config, state: Arc<State>, engine: Arc<EngineHandle>) -> Result<Self> {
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
                engine: engine.clone(),
                http: http.clone(),
                allowlist: allowlist.into(),
                staging_root: config.staging_dir.clone(),
            };
            let extension = LoadedExtension::load(&loaded.component_path, loaded.manifest, host_state)?;
            if extension.manifest.default {
                defaults.insert(kind, name.clone());
            }
            tracing::info!("已加载扩展 {name}（{kind:?}）");
            extensions.insert(name, extension);
        }
        Ok(Self { extensions, defaults })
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

    /// 该 kind 的所有扩展（frontend 事件广播用）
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

/// 供扩展（pipeline host 函数）反向驱动的引擎句柄。
/// 循环引用解耦：句柄只持 state + 唤醒回调，注册表由 Engine 顶层持有。
pub struct EngineHandle {
    pub state: Arc<State>,
    wake: Mutex<Option<Arc<dyn Fn(&str) + Send + Sync>>>,
}

impl EngineHandle {
    pub fn new(state: Arc<State>) -> Self {
        Self {
            state,
            wake: Mutex::new(None),
        }
    }

    pub fn set_wake(&self, f: Arc<dyn Fn(&str) + Send + Sync>) {
        *self.wake.lock().unwrap() = Some(f);
    }

    fn wake(&self, id: &str) {
        if let Some(f) = self.wake.lock().unwrap().as_ref() {
            f(id);
        }
    }

    pub fn start_task(&self, req: TaskRequest) -> Result<String> {
        let id = self.state.create_task(&req)?;
        self.wake(&id);
        Ok(id)
    }

    /// 启动任务并关联聊天会话(事件回流用),先落库再唤醒,避免事件丢失
    pub fn start_task_with_chat(&self, req: TaskRequest, chat: &str) -> Result<String> {
        let id = self.state.create_task(&req)?;
        self.state.kv_set(&format!("host/task/{id}/chat"), chat)?;
        self.wake(&id);
        Ok(id)
    }

    pub fn confirm_candidate(&self, id: &str, candidate_id: &str) -> Result<()> {
        let Some(rec) = self.state.get_task(id)? else {
            anyhow::bail!("任务 {id} 不存在");
        };
        if rec.stage != TaskStage::Deciding {
            anyhow::bail!("任务 {id} 不在决策等待阶段");
        }
        if !rec.candidates.iter().any(|c| c.id == candidate_id) {
            anyhow::bail!("候选 {candidate_id} 不在任务 {id} 的候选列表");
        }
        self.state.update_task(
            id,
            TaskStage::Deciding,
            25,
            None,
            None,
            Some(candidate_id),
            None,
        )?;
        self.wake(id);
        Ok(())
    }

    pub fn cancel_task(&self, id: &str) -> Result<()> {
        self.state.mark_cancelled(id)
    }
}

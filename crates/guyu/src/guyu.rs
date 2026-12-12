//! guyu 宿主库入口：编排引擎 + HTTP 服务。
//!
//! 宿主只对外提供 HTTP API 与事件出口（WebSocket / SSE / webhook），
//! 聊天 bot、社区前端等接入方都是外部进程，业务全走 HTTP，见 [`http`]。
//! 命令行工具在 `guyu-cli` crate，它依赖本库并持有所有 CLI 逻辑。
//!
//! 相邻 crate：`guyu-core` 提供领域类型与统一事件 [`guyu_core::TaskEvent`]，
//! `guyu-wasm-abi` 负责宿主与 WASM 扩展之间的类型转换。
//!
//! # Examples
//!
//! 构造路由并发一次健康检查（不监听端口）：
//!
//! ```rust
//! use std::sync::Arc;
//! use guyu_host::{
//!     Config, Engine, ExtensionRegistry, State,
//!     events::{BusOptions, EventBus},
//!     http::{AppState, router},
//! };
//!
//! # fn main() -> anyhow::Result<()> {
//! let config = Config::from_envs(Default::default())?;
//! let state = Arc::new(State::open_in_memory()?);
//! let registry = Arc::new(ExtensionRegistry::empty());
//! let engine = Arc::new(Engine::new(config, state.clone(), registry));
//! let bus = Arc::new(EventBus::new(state, BusOptions::default()));
//! let webhooks = Arc::new(tokio::sync::RwLock::new(None));
//! let _app = router(AppState::new(engine, bus, webhooks));
//! # Ok(())
//! # }
//! ```

pub mod config;
pub mod devwatch;
pub mod engine;
pub mod events;
pub mod extension;
pub mod http;
pub mod installer;
pub mod logging;
pub mod manifests;
pub mod media;
pub mod metadata;
pub mod state;
pub mod transport;
pub mod webhook;

pub use config::{Config, DEFAULT_API_KEY, DEFAULT_LISTEN_ADDR};
pub use engine::Engine;
pub use extension::{EngineHandle, ExtensionRegistry};
pub use manifests::load_manifests;
pub use state::State;

use std::sync::Arc;

use anyhow::Result;
use tracing::info;

/// server 主循环：合并设置页保存的配置、构建事件总线、启动 worker 与 HTTP 服务，
/// 直到收到关停信号。
///
/// # Errors
///
/// webhook 配置不完整、`GUYU_LISTEN_ADDR` 非法或端口被占用时返回错误。
pub fn serve() -> Result<()> {
    let mut config = Config::load()?;
    config.webhook_target()?;

    // 设置页保存的配置放在 SQLite 里，合并后重建配置：扩展注入、API Key、
    // 补全上限等全部读到同一份「生效配置」。
    let state = Arc::new(State::open(&config.state_dir)?);
    config.apply_stored(&state.config_all()?)?;
    config.webhook_target()?;

    // 上次发布可能在换位的任意一步中断；先按激活日志回滚未确认的发布，再加载扩展，
    // 这样 registry 看到的一定是上一版完整包，不会加载未激活的新包。
    let recovered = installer::recover_pending_publications(&config)?;
    if !recovered.is_empty() {
        info!("已回滚未确认的扩展发布：{}", recovered.join("、"));
    }

    let registry = Arc::new(ExtensionRegistry::load(&config, state.clone())?);
    let engine = Arc::new(Engine::new(config.clone(), state, registry));
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(transport::serve(config, engine))
}

/// `guyu doctor`：配置与扩展自检
pub fn doctor() -> Result<()> {
    let mut config = Config::load()?;
    let state = Arc::new(State::open(&config.state_dir)?);
    config.apply_stored(&state.config_all()?)?;

    println!("== 配置检查 ==");
    println!("media root:   {}", config.media_root.display());
    println!("extensions:   {}", config.extensions_dir.display());
    println!("state dir:    {}", config.state_dir.display());
    println!("staging dir:  {}", config.staging_dir.display());
    println!("listen addr:  {}", config.listen_addr);
    println!(
        "api key:      {}",
        if config.api_key.is_some() {
            "已配置"
        } else {
            "未配置（使用默认值 guyu，仅建议本机回环使用）"
        }
    );
    println!(
        "webhook:      {}",
        match config.webhook_target()? {
            Some(_) => "已配置全局回调",
            None => "未配置",
        }
    );
    let extensions = ExtensionRegistry::load(&config, state.clone())?;
    let snapshot = extensions.snapshot();
    if snapshot.count() > 0
        && let Some(profile) = state.default_profile()?
    {
        profile.check(&snapshot.declarations())?;
        println!(
            "默认方案:     {}（{} 步）",
            profile.name,
            profile.steps.len()
        );
    }
    println!("== 扩展检查 ==");
    if snapshot.count() == 0 {
        println!("  （无扩展：扩展目录为空。先运行 scripts/build-extensions.sh）");
    }
    for (name, kind) in snapshot.summaries() {
        println!("  [ok] {name}  {kind}");
    }
    println!("doctor 完成:{} 个扩展已加载", snapshot.count());
    info!("doctor ok");
    Ok(())
}

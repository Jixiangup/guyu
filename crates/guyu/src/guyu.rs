//! guyu 宿主库入口：编排引擎 + HTTP 服务。
//!
//! 宿主只对外提供 HTTP API 与事件出口（WebSocket / SSE / webhook），
//! 聊天 bot、社区前端等接入方都是外部进程，业务全走 HTTP，见 [`http`]。
//! `main.rs` 只负责解析参数再调用本 crate 的 `serve` / `on_demand` / `doctor`。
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
//! let _app = router(AppState::new(engine, bus, "a-random-token-of-24-chars"));
//! # Ok(())
//! # }
//! ```

pub mod config;
pub mod engine;
pub mod events;
pub mod extension;
pub mod http;
pub mod manifests;
pub mod state;
pub mod transport;
pub mod webhook;

pub use config::Config;
pub use engine::{Engine, on_demand};
pub use extension::{EngineHandle, ExtensionRegistry};
pub use manifests::load_manifests;
pub use state::State;

use std::sync::Arc;

use anyhow::Result;
use tracing::info;

/// `guyu serve`：构建事件总线、启动 worker 与 HTTP 服务，直到收到关停信号。
///
/// # Errors
///
/// 缺少 `GUYU_API_TOKEN`、`GUYU_LISTEN_ADDR` 非法或端口被占用时返回错误。
pub fn serve() -> Result<()> {
    let config = Config::load()?;
    // 先于加载扩展检查，缺令牌时立刻报错，不必等扩展加载完。
    config.require_api_token()?;
    config.webhook_target()?;

    let state = Arc::new(State::open(&config.state_dir)?);
    let registry = Arc::new(ExtensionRegistry::load(&config, state.clone())?);
    let engine = Arc::new(Engine::new(config.clone(), state, registry));
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(transport::serve(config, engine))
}

/// `guyu doctor`：配置与扩展自检
pub fn doctor() -> Result<()> {
    let config = Config::load()?;
    println!("== 配置检查 ==");
    println!("media root:   {}", config.media_root.display());
    println!("extensions:   {}", config.extensions_dir.display());
    println!("state dir:    {}", config.state_dir.display());
    println!("staging dir:  {}", config.staging_dir.display());
    println!("listen addr:  {}", config.listen_addr);
    println!(
        "api token:    {}",
        if config.api_token.is_some() {
            "已配置"
        } else {
            "未配置（serve 将拒绝启动）"
        }
    );
    println!(
        "webhook:      {}",
        match config.webhook_target()? {
            Some(_) => "已配置全局回调",
            None => "未配置",
        }
    );
    let state = Arc::new(State::open(&config.state_dir)?);
    let extensions = ExtensionRegistry::load(&config, state)?;
    println!("== 扩展检查 ==");
    if extensions.count() == 0 {
        println!("  （无扩展：扩展目录为空。先运行 scripts/build-extensions.sh）");
    }
    for (name, kind) in extensions.summaries() {
        println!("  [ok] {name}  {kind}");
    }
    println!("doctor 完成:{} 个扩展已加载", extensions.count());
    info!("doctor ok");
    Ok(())
}

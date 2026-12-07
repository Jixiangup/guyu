//! guyu 宿主库入口：引擎、状态、扩展注册、传输器与 CLI 动作都在这里，
//! `main.rs` 只负责解析参数再调用本 crate 的 `serve` / `on_demand` / `doctor`。

pub mod config;
pub mod engine;
pub mod manifests;
pub mod extension;
pub mod state;
pub mod transport;

pub use config::Config;
pub use engine::{Engine, on_demand};
pub use manifests::load_manifests;
pub use extension::{EngineHandle, ExtensionRegistry};
pub use state::State;

use std::sync::Arc;

use anyhow::Result;
use tracing::info;

/// `guyu serve`：引擎 + 传输器
pub fn serve() -> Result<()> {
    let config = Config::load()?;
    let state = Arc::new(State::open(&config.state_dir)?);
    let handle = Arc::new(EngineHandle::new(state.clone()));
    let registry = Arc::new(ExtensionRegistry::load(&config, state.clone(), handle.clone())?);
    let engine = Arc::new(Engine::new(config.clone(), state.clone(), registry.clone()));
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(transport::serve(config, state, registry, engine))
}

/// `guyu doctor`：配置与扩展自检
pub fn doctor() -> Result<()> {
    let config = Config::load()?;
    println!("== 配置检查 ==");
    println!("media root:   {}", config.media_root.display());
    println!("extensions:   {}", config.extensions_dir.display());
    println!("state dir:    {}", config.state_dir.display());
    println!("staging dir:  {}", config.staging_dir.display());
    println!(
        "telegram:      {}",
        if config.telegram_bot_token.is_some() {
            "已配置 token"
        } else {
            "未配置（本地 CLI 模式）"
        }
    );
    if let Some(proxy) = &config.telegram_proxy_url {
        println!("tg proxy:      {proxy}");
    }
    let state = Arc::new(State::open(&config.state_dir)?);
    let handle = Arc::new(EngineHandle::new(state.clone()));
    let extensions = ExtensionRegistry::load(&config, state, handle)?;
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

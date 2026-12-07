//! media-bot-host 库入口（binary 薄壳，逻辑在 lib 便于测试）。

pub mod config;
pub mod engine;
pub mod manifests;
pub mod plugin;
pub mod state;
pub mod transport;

pub use config::Config;
pub use engine::{Engine, on_demand};
pub use manifests::load_manifests;
pub use plugin::{EngineHandle, PluginRegistry};
pub use state::State;

use std::sync::Arc;

use anyhow::Result;
use tracing::info;

/// `media-bot serve`：引擎 + 传输器
pub fn serve() -> Result<()> {
    let config = Config::load()?;
    let state = Arc::new(State::open(&config.state_dir)?);
    let handle = Arc::new(EngineHandle::new(state.clone()));
    let registry = Arc::new(PluginRegistry::load(&config, state.clone(), handle.clone())?);
    let engine = Arc::new(Engine::new(config.clone(), state.clone(), registry.clone()));
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(transport::serve(config, state, registry, engine))
}

/// `media-bot doctor`：配置与插件自检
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
    let plugins = PluginRegistry::load(&config, state, handle)?;
    println!("== 插件检查 ==");
    if plugins.count() == 0 {
        println!("  （无插件：extensions/ 为空。先运行 scripts/build-plugins.sh）");
    }
    for (name, kind) in plugins.summaries() {
        println!("  [ok] {name}  {kind}");
    }
    println!("doctor 完成:{} 个插件已加载", plugins.count());
    info!("doctor ok");
    Ok(())
}

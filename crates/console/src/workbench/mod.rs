//! 桌面控制台工作台：标题栏、任务／扩展面板、文档标签、底部面板、状态栏与命令面板。
//!
//! 纯状态逻辑在 [`state`]，视口与网络会话在私有子模块；Web 入口仍使用原有的
//! 单页外壳，不受这里影响。

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod app;
/// 桌面端图标资源源。
#[cfg(not(target_arch = "wasm32"))]
pub mod assets;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod connection;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod connection_setup;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod preferences;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod settings_window;
pub mod state;
#[allow(dead_code)]
pub(crate) mod theme;
/// 底部面板与任务详情页共用的实时传输条。
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod transfer;

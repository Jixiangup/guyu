//! 桌面控制台工作台：标题栏、任务／扩展面板、文档标签、底部面板、状态栏与命令面板。
//!
//! 纯状态逻辑在 [`state`]，视口与网络会话在私有子模块；Web 入口仍使用原有的
//! 单页外壳，不受这里影响。

#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod app;
pub mod state;
#[allow(dead_code)]
pub(crate) mod theme;

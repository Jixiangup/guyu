//! 控制台的新界面层：视图模型、应用状态、外壳与各页面。
//!
//! 这一层只依赖 `guyu-ui`、`guyu-client` 与 GPUI base，不依赖 `gpui-kit` 的
//! styled component 层。旧的工作台界面在迁移完成前保留，完成后删除。

pub mod fixtures;
pub mod login;
pub mod model;
pub mod platform;
pub mod state;

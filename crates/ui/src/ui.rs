//! Guyu 控制台共享界面组件，供 `console` 以及构建同类界面的社区应用复用。
//!
//! # 边界
//!
//! 本 crate 只依赖 `gpui-kit`，不依赖 `guyu-api`、`guyu-client` 或任何宿主业务
//! 类型：组件只描述布局与反馈语义，状态、请求、键盘命令和业务文案全部由调用方
//! 持有。`console` 依赖本 crate 并负责页面的会话与数据生命周期，`guyu-ui` 永远
//! 不反向依赖控制台。颜色、间距和圆角读取 [`theme::GuyuTheme`] 的语义令牌，
//! 因此「夜 / 纸」两套主题与未来的主题包会一起生效。
//!
//! # 组件
//!
//! - [`Workspace`]：页面外壳，固定头部加唯一的纵向滚动内容区；
//! - [`PageHeader`]：页面标题栏，左侧标题、右侧页面级操作；
//! - [`Heading`]：带 `Heading` 角色的页面级或分区标题；
//! - [`Feedback`]：动态状态、成功与错误反馈行，通过 Live Region 播报变化；
//! - [`MutedText`]：空状态、加载提示、字段帮助等次要说明；
//! - [`ListRow`]：列表条目的统一容器（顶部细线、内边距与间距）。
//!
//! # Examples
//!
//! ```rust
//! use gpui_kit::{ParentElement as _, Styled as _, div, prelude::FluentBuilder as _};
//! use guyu_ui::{Feedback, MutedText, PageHeader, Workspace};
//!
//! let page = Workspace::new(
//!     "console-workspace",
//!     div()
//!         .flex()
//!         .flex_col()
//!         .gap_4()
//!         .child(
//!             PageHeader::new("extensions-header", "扩展")
//!                 .action(div().text_sm().child("刷新")),
//!         )
//!         .child(MutedText::new("extensions-empty", "这台服务器没有已加载的扩展。"))
//!         .child(Feedback::error("extensions-error", "无法读取扩展列表。")),
//! )
//! .header(div().px_5().py_3().child("Guyu 控制台"));
//! ```
//!
//! 组件由拥有状态的视图在 `render` 中组装；反馈文本变化时保留身份重新渲染即可
//! 让辅助技术播报，无需另行安装订阅。

#![deny(missing_docs)]

mod feedback;
mod heading;
mod list_row;
mod muted_text;
mod page_header;
mod workspace;

pub use feedback::{Feedback, FeedbackTone};
pub use heading::{Heading, HeadingLevel};
pub use list_row::ListRow;
pub use muted_text::MutedText;
pub use page_header::PageHeader;
pub use workspace::Workspace;

mod button;
mod card_button;
mod empty_state;
mod icon;
mod pill;
mod poster;
mod spinner;
mod text_field;

pub mod theme;
pub use button::{Button, ButtonSize, ButtonVariant};
pub use card_button::CardButton;
pub use empty_state::EmptyState;
pub use icon::Icon;
pub use pill::{Pill, PillTone};
pub use poster::PosterTile;
pub use spinner::{Spinner, SpinnerSize};
pub use text_field::TextField;
pub use theme::{ActiveTheme, Appearance, GuyuTheme, StatusColors};

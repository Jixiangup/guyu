//! 工作台视觉令牌。
//!
//! 工作台的表面层级、状态色和尺寸集中定义在这里，视图只读这些令牌，不散写颜色。
//! 颜色按主题模式切换：深色对应已确认原型，浅色沿用同一层级关系并提高对比度。
//! 尺寸使用逻辑像素，与 GPUI 的布局单位一致，不换算 Retina 物理像素。

use gpui_kit::{
    App, Hsla, Pixels,
    component::{ActiveTheme as _, ThemeMode, h_flex, v_flex},
    div, px,
};
use guyu_api::RunStatus;

/// 标题栏高度。原型是 38；`TitleBar` 组件固定 34，这里用内容高度补齐。
pub const TITLEBAR_HEIGHT: Pixels = px(38.);
/// 左侧面板头部（任务／扩展切换 + 刷新 + 新建）。
#[allow(dead_code)]
pub const DOCK_HEAD_HEIGHT: Pixels = px(32.);
/// 标签条高度。
#[allow(dead_code)]
pub const TABBAR_HEIGHT: Pixels = px(33.);
/// 面包屑高度。
#[allow(dead_code)]
pub const BREADCRUMB_HEIGHT: Pixels = px(26.);
/// 底部面板工具区高度。
#[allow(dead_code)]
pub const PANEL_HEAD_HEIGHT: Pixels = px(30.);
/// 底部面板默认内容高度。
pub const PANEL_DEFAULT_HEIGHT: Pixels = px(176.);
/// 状态栏高度。
pub const STATUSBAR_HEIGHT: Pixels = px(24.);
/// 左侧面板默认、最小、最大宽度。
pub const DOCK_DEFAULT_WIDTH: Pixels = px(264.);
pub const DOCK_MIN_WIDTH: Pixels = px(220.);
pub const DOCK_MAX_WIDTH: Pixels = px(360.);
/// 文档内容左右内边距与上下内边距。
pub const DOC_PADDING_X: Pixels = px(26.);
pub const DOC_PADDING_TOP: Pixels = px(18.);
pub const DOC_PADDING_BOTTOM: Pixels = px(40.);
/// 文档正文的舒适行宽。
pub const DOC_MEASURE: Pixels = px(760.);
/// 列表行、缩略图与复选框尺寸。
pub const ROW_THUMB_WIDTH: Pixels = px(34.);
pub const ROW_THUMB_HEIGHT: Pixels = px(44.);
#[allow(dead_code)]
pub const CHECKBOX_SIZE: Pixels = px(15.);
/// 底部日志列宽：时间、级别、间距。
pub const LOG_TIME_WIDTH: Pixels = px(58.);
pub const LOG_LEVEL_WIDTH: Pixels = px(42.);
/// 关键字号（逻辑像素）。
pub const FONT_TITLE: Pixels = px(17.);
pub const FONT_ROW_TITLE: Pixels = px(12.5);
pub const FONT_BODY: Pixels = px(12.);
pub const FONT_META: Pixels = px(11.5);
pub const FONT_SMALL: Pixels = px(10.5);
pub const FONT_TINY: Pixels = px(10.);

/// 工作台使用的颜色令牌。
#[derive(Clone, Copy, Debug)]
pub struct WorkbenchTheme {
    /// 窗口最外层背景。
    pub bg: Hsla,
    /// 文档区表面。
    pub surface: Hsla,
    /// 次级表面（摘要块、候选卡片）。
    pub surface_2: Hsla,
    /// 三级表面（文件标签、进度条槽）。
    pub surface_3: Hsla,
    /// 标题栏、标签条、状态栏的窗口 chrome。
    pub chrome: Hsla,
    /// 左侧面板与底部面板的背景。
    pub panel: Hsla,
    pub border: Hsla,
    pub border_soft: Hsla,
    pub border_strong: Hsla,
    pub fg: Hsla,
    pub fg_2: Hsla,
    pub muted: Hsla,
    pub muted_2: Hsla,
    pub primary: Hsla,
    pub primary_soft: Hsla,
    pub primary_border: Hsla,
    pub hover: Hsla,
    #[allow(dead_code)]
    pub hover_strong: Hsla,
    pub selected: Hsla,
    pub running: Hsla,
    pub running_soft: Hsla,
    pub parked: Hsla,
    pub parked_soft: Hsla,
    pub failed: Hsla,
    pub failed_soft: Hsla,
    pub failed_border: Hsla,
    pub done: Hsla,
    pub done_soft: Hsla,
    pub queued: Hsla,
    pub queued_soft: Hsla,
}

impl WorkbenchTheme {
    /// 按当前主题模式取工作台调色板。
    pub fn get(cx: &App) -> Self {
        if cx.theme().mode.is_dark() {
            Self::dark()
        } else {
            Self::light()
        }
    }

    /// 是否深色主题。
    pub fn is_dark(&self) -> bool {
        self.bg.l < 0.5
    }

    fn dark() -> Self {
        Self {
            bg: hsla(0x1b1b1f),
            surface: hsla(0x202024),
            surface_2: hsla(0x26262b),
            surface_3: hsla(0x2c2c32),
            chrome: hsla(0x17171a),
            panel: hsla(0x202024),
            border: hsla(0x2e2e35),
            border_soft: hsla(0x26262c),
            border_strong: hsla(0x3d3d46),
            fg: hsla(0xe7e7ea),
            fg_2: hsla(0xc8c8cf),
            muted: hsla(0x8f8f9a),
            muted_2: hsla(0x6b6b76),
            primary: hsla(0x6a9cff),
            primary_soft: hsla(0x4f7fff).opacity(0.12),
            primary_border: hsla(0x3b5fa8),
            hover: hsla(0xffffff).opacity(0.05),
            hover_strong: hsla(0xffffff).opacity(0.09),
            selected: hsla(0x4f7fff).opacity(0.12),
            running: hsla(0x7aa2ff),
            running_soft: hsla(0x4f7fff).opacity(0.10),
            parked: hsla(0xe0b354),
            parked_soft: hsla(0xb8872a).opacity(0.12),
            failed: hsla(0xf0716f),
            failed_soft: hsla(0xc0392b).opacity(0.12),
            failed_border: hsla(0x7d2a2a).opacity(0.4),
            done: hsla(0x5ec269),
            done_soft: hsla(0x2f8a3c).opacity(0.12),
            queued: hsla(0x9a9aa5),
            queued_soft: hsla(0x2a2a31),
        }
    }

    fn light() -> Self {
        Self {
            bg: hsla(0xf7f7f8),
            surface: hsla(0xffffff),
            surface_2: hsla(0xf2f2f4),
            surface_3: hsla(0xe9e9ec),
            chrome: hsla(0xededf0),
            panel: hsla(0xf6f6f8),
            border: hsla(0xe0e0e5),
            border_soft: hsla(0xebebef),
            border_strong: hsla(0xcfcfd6),
            fg: hsla(0x1b1b1f),
            fg_2: hsla(0x3c3c44),
            muted: hsla(0x6e6e78),
            muted_2: hsla(0x9a9aa4),
            primary: hsla(0x2563eb),
            primary_soft: hsla(0x2563eb).opacity(0.08),
            primary_border: hsla(0xbfdbfe),
            hover: hsla(0x000000).opacity(0.04),
            hover_strong: hsla(0x000000).opacity(0.08),
            selected: hsla(0x2563eb).opacity(0.08),
            running: hsla(0x1d4ed8),
            running_soft: hsla(0x2563eb).opacity(0.08),
            parked: hsla(0xb45309),
            parked_soft: hsla(0xb45309).opacity(0.08),
            failed: hsla(0xb91c1c),
            failed_soft: hsla(0xb91c1c).opacity(0.06),
            failed_border: hsla(0xfecaca),
            done: hsla(0x15803d),
            done_soft: hsla(0x15803d).opacity(0.07),
            queued: hsla(0x52525b),
            queued_soft: hsla(0xf4f4f5),
        }
    }

    /// 状态对应的文字色与浅底。
    pub fn status(&self, status: RunStatus) -> (Hsla, Hsla) {
        match status {
            RunStatus::Draft => (self.queued, self.queued_soft),
            RunStatus::Queued => (self.queued, self.queued_soft),
            RunStatus::Running => (self.running, self.running_soft),
            RunStatus::Parked => (self.parked, self.parked_soft),
            RunStatus::Partial => (self.parked, self.parked_soft),
            RunStatus::Done => (self.done, self.done_soft),
            RunStatus::Failed => (self.failed, self.failed_soft),
            RunStatus::Cancelled => (self.queued, self.queued_soft),
        }
    }
}

/// 主题模式切换后的目标模式。
pub fn toggled_mode(cx: &App) -> ThemeMode {
    if cx.theme().mode.is_dark() {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    }
}

fn hsla(rgb: u32) -> Hsla {
    gpui_kit::rgb(rgb).into()
}

/// 文档区的页面标题与元信息块，保证扩展、商店、设置与任务详情同一套层级。
pub fn page_heading(
    theme: &WorkbenchTheme,
    title: impl Into<gpui_kit::SharedString>,
    meta: Option<String>,
) -> gpui_kit::AnyElement {
    use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _, component::StyledExt as _};
    v_flex()
        .w_full()
        .min_w_0()
        .gap(px(6.))
        .child(
            div()
                .text_size(FONT_TITLE)
                .font_semibold()
                .text_color(theme.fg)
                .child(title.into()),
        )
        .children(meta.map(|meta| {
            div()
                .text_size(FONT_META)
                .text_color(theme.muted)
                .child(meta)
        }))
        .into_any_element()
}

/// 文档区的分区标题，可带说明文字。
pub fn section_heading(
    theme: &WorkbenchTheme,
    title: impl Into<gpui_kit::SharedString>,
    note: Option<String>,
) -> gpui_kit::AnyElement {
    use gpui_kit::{IntoElement as _, ParentElement as _, Styled as _, component::StyledExt as _};
    h_flex()
        .w_full()
        .min_w_0()
        .items_baseline()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(12.5))
                .font_semibold()
                .text_color(theme.fg)
                .child(title.into()),
        )
        .children(note.map(|note| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .text_color(theme.muted)
                .child(note)
        }))
        .into_any_element()
}

/// 文档区的提示块：失败、警告与信息共用同一几何结构。
pub fn notice_block(
    theme: &WorkbenchTheme,
    kind: NoticeKind,
    title: &'static str,
    message: String,
) -> gpui_kit::AnyElement {
    use gpui_kit::{
        IntoElement as _, ParentElement as _, Styled as _,
        component::StyledExt as _,
        component::{Icon, IconName},
    };
    let (color, soft, border) = match kind {
        NoticeKind::Failed => (theme.failed, theme.failed_soft, theme.failed_border),
        NoticeKind::Warning => (theme.parked, theme.parked_soft, theme.border),
        NoticeKind::Info => (theme.primary, theme.primary_soft, theme.primary_border),
    };
    h_flex()
        .w_full()
        .items_start()
        .gap(px(9.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(7.))
        .border_1()
        .border_color(border)
        .bg(soft)
        .child(
            Icon::new(IconName::CircleAlert)
                .size(px(14.))
                .text_color(color),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(FONT_BODY)
                        .font_semibold()
                        .text_color(theme.fg)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.fg_2)
                        .child(message),
                ),
        )
        .into_any_element()
}

/// 提示块语义。
#[derive(Clone, Copy, Debug)]
pub enum NoticeKind {
    /// 操作或加载失败。
    #[allow(dead_code)]
    Failed,
    /// 需要注意但不阻断。
    Warning,
    /// 中性信息。
    #[allow(dead_code)]
    Info,
}

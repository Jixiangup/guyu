//! 状态胶囊：短状态、计数或分类，靠文字与语义色一起表达，不只靠颜色。

use gpui_kit::{
    App, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};

use crate::theme::ActiveTheme as _;

/// 胶囊的语义语气。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PillTone {
    /// 中性：计数、分类等不承载状态的信息。
    #[default]
    Neutral,
    /// 正在推进。
    Running,
    /// 等待用户决策。
    Parked,
    /// 已完成或已入库。
    Success,
    /// 失败或错误。
    Danger,
}

/// 状态胶囊。
#[derive(IntoElement)]
pub struct Pill {
    label: SharedString,
    tone: PillTone,
    dot: bool,
}

impl Pill {
    /// 创建中性胶囊。
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            tone: PillTone::Neutral,
            dot: true,
        }
    }

    /// 切换语气。
    pub fn tone(mut self, tone: PillTone) -> Self {
        self.tone = tone;
        self
    }

    /// 是否显示前置圆点。只有一个词的状态（如「空闲」）可以关掉。
    pub fn dot(mut self, dot: bool) -> Self {
        self.dot = dot;
        self
    }

    /// 当前语气，供调用方断言或二次包装。
    pub fn tone_value(&self) -> PillTone {
        self.tone
    }
}

impl RenderOnce for Pill {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let status = theme.status;
        let (foreground, background) = match self.tone {
            PillTone::Neutral => (
                theme.tokens.colors.muted_foreground,
                theme.tokens.colors.secondary,
            ),
            PillTone::Running => (status.running, status.running_soft),
            PillTone::Parked => (status.parked, status.parked_soft),
            PillTone::Success => (status.success, status.success_soft),
            PillTone::Danger => (status.danger, status.danger_soft),
        };

        div()
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(20.))
            .px(px(8.))
            .rounded_full()
            .bg(background)
            .text_color(foreground)
            .text_size(px(10.5))
            .when(self.dot, |pill| {
                pill.child(div().size(px(5.)).rounded_full().bg(foreground))
            })
            .child(self.label)
    }
}

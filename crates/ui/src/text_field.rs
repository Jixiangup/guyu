//! 单行文本输入：base 的编辑引擎 + 谷雨的输入框外观。
//!
//! 编辑、选区、IME、撤销与键盘绑定来自 [`gpui_kit::base::input::Input`]，
//! 本模块只提供外壳：高度、圆角、边框、聚焦环与不可用态。

use gpui_kit::{
    App, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    base::input::{Input, InputState},
    px,
};

use crate::theme::ActiveTheme as _;

/// 谷雨风格的文本输入框。
///
/// 调用方持有 [`InputState`]：`let state = cx.new(|cx| InputState::new(window, cx));`
/// 并在需要时用 `state.read(cx).value()` 读取当前文本。
#[derive(IntoElement)]
pub struct TextField {
    id: ElementId,
    state: Entity<InputState>,
    invalid: bool,
    disabled: bool,
    height: f32,
    aria_label: Option<SharedString>,
}

impl TextField {
    /// 绑定一个输入状态。
    pub fn new(id: impl Into<ElementId>, state: &Entity<InputState>) -> Self {
        Self {
            id: id.into(),
            state: state.clone(),
            invalid: false,
            disabled: false,
            height: 36.,
            aria_label: None,
        }
    }

    /// 标记为校验失败，使用危险色边框。
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// 设为不可用。
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// 设置可访问名。
    ///
    /// 输入框必须有一个名字：读屏只念「文本输入框」时，用户无法判断该填什么。
    /// 可见标签存在时用同一个文案，不要另编一个。
    pub fn aria_label(mut self, label: impl Into<SharedString>) -> Self {
        self.aria_label = Some(label.into());
        self
    }

    /// 覆盖高度，默认 36。
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }
}

impl RenderOnce for TextField {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let colors = theme.tokens.colors;
        let status = theme.status;
        let border = if self.invalid {
            status.danger
        } else {
            colors.border
        };
        let background = if self.disabled {
            colors.secondary
        } else {
            colors.surface
        };

        let mut field = gpui_kit::div().id(self.id);
        if let Some(label) = self.aria_label.clone() {
            field = field.aria_label(label);
        }

        field
            .h(px(self.height))
            .w_full()
            .min_w_0()
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(theme.tokens.radius.sm)
            .border_1()
            .border_color(border)
            .bg(background)
            .text_size(px(12.5))
            .text_color(if self.disabled {
                colors.muted_foreground
            } else {
                colors.foreground
            })
            .child(Input::new(&self.state))
    }
}

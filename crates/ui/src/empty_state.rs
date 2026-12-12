//! 空状态：解释为什么空，并给出下一步动作。

use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};

use crate::theme::ActiveTheme as _;

/// 空状态：一句标题、一句说明、一个可选的下一步。
#[derive(IntoElement)]
pub struct EmptyState {
    id: ElementId,
    title: SharedString,
    description: Option<SharedString>,
    action: Option<AnyElement>,
}

impl EmptyState {
    /// 用稳定身份与标题创建空状态。
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            description: None,
            action: None,
        }
    }

    /// 补充一句说明：为什么空、接下来做什么。
    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// 提供下一步动作，通常是主按钮或搜索入口。
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.action = Some(action.into_any_element());
        self
    }
}

impl RenderOnce for EmptyState {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let colors = theme.tokens.colors;

        div()
            .id(self.id)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.))
            .py(px(72.))
            .px(px(24.))
            .child(
                div()
                    .text_size(px(15.))
                    .text_color(colors.foreground)
                    .child(self.title),
            )
            .when_some(self.description, |empty, description| {
                empty.child(
                    div()
                        .max_w(px(400.))
                        .text_center()
                        .text_size(px(12.))
                        .text_color(colors.muted_foreground)
                        .child(description),
                )
            })
            .when_some(self.action, |empty, action| empty.child(action))
    }
}

use gpui_kit::{
    AnyElement, App, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    Styled as _, Window,
    component::{scroll::ScrollableElement as _, v_flex},
    div,
};

#[derive(IntoElement)]
pub(super) struct Workspace {
    header: AnyElement,
    content: AnyElement,
}

impl Workspace {
    pub(super) fn new(header: impl IntoElement, content: impl IntoElement) -> Self {
        Self {
            header: header.into_any_element(),
            content: content.into_any_element(),
        }
    }
}

impl RenderOnce for Workspace {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.header)
            .child(
                div()
                    .id("console-workspace")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().px_5().py_4().child(self.content)),
            )
    }
}

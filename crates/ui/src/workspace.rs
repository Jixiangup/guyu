use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Styled as _, Window,
    component::{scroll::ScrollableElement as _, v_flex},
    div,
    prelude::FluentBuilder as _,
};

/// 页面外壳：固定头部与唯一的纵向滚动内容区。
///
/// 每个窗口页面只应用一个 [`Workspace`] 作为滚动所有者；页面内部不要再嵌套
/// 滚动容器。`id` 派生滚动区身份，需在同一窗口内稳定且唯一。
#[derive(IntoElement)]
pub struct Workspace {
    id: ElementId,
    header: Option<AnyElement>,
    content: AnyElement,
}

impl Workspace {
    /// 创建页面外壳。内容固定使用页面级内边距，由调用方在头部放入标题栏或工具栏。
    pub fn new(id: impl Into<ElementId>, content: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            header: None,
            content: content.into_any_element(),
        }
    }

    /// 设置固定头部；重复调用会替换之前的头部。
    pub fn header(mut self, header: impl IntoElement) -> Self {
        self.header = Some(header.into_any_element());
        self
    }

    /// 页面身份，需在同一窗口内稳定且唯一。
    pub fn id(&self) -> &ElementId {
        &self.id
    }

    /// 是否已设置固定头部。
    pub fn has_header(&self) -> bool {
        self.header.is_some()
    }
}

impl RenderOnce for Workspace {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let scroll_id = ElementId::from((self.id, "scroll"));

        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when_some(self.header, |workspace, header| workspace.child(header))
            .child(
                div()
                    .id(scroll_id)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(div().w_full().px_5().py_4().child(self.content)),
            )
    }
}

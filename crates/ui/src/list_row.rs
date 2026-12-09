use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement, RenderOnce,
    Styled as _, Window,
    component::{ActiveTheme as _, v_flex},
};

/// 列表中的重复条目容器：顶部细线、统一纵向内边距与内容间距。
///
/// 条目内容由调用方组装；需要点击行为的条目应在内部使用语义组件
/// （如 `gpui_kit::component::button::Button`），不要给本容器挂点击回调。
#[derive(IntoElement)]
pub struct ListRow {
    id: ElementId,
    children: Vec<AnyElement>,
}

impl ListRow {
    /// 用条目业务身份创建列表行。
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            children: Vec::new(),
        }
    }

    /// 列表行身份，需在同一列表内稳定且唯一。
    pub fn id(&self) -> &ElementId {
        &self.id
    }

    /// 是否还没有内容。
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }
}

impl ParentElement for ListRow {
    fn extend(&mut self, elements: impl IntoIterator<Item = AnyElement>) {
        self.children.extend(elements);
    }
}

impl RenderOnce for ListRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        v_flex()
            .id(self.id)
            .w_full()
            .min_w_0()
            .gap_2()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .children(self.children)
    }
}

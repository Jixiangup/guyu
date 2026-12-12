use gpui_kit::base::h_flex;
use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, SharedString, Styled as _, Window,
};

use crate::heading::Heading;

/// 页面标题栏：左侧标题、右侧页面级操作。
///
/// 操作按调用顺序排列，通常是刷新等页面范围的命令；业务状态与回调由调用方
/// 持有，标题栏只负责布局和标题语义。
#[derive(IntoElement)]
pub struct PageHeader {
    id: ElementId,
    title: SharedString,
    actions: Vec<AnyElement>,
}

impl PageHeader {
    /// 用给定的稳定身份和标题创建页面标题栏。
    pub fn new(id: impl Into<ElementId>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            actions: Vec::new(),
        }
    }

    /// 追加一个右侧操作，重复调用按顺序追加。
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// 标题栏身份，需在同一窗口内稳定且唯一。
    pub fn id(&self) -> &ElementId {
        &self.id
    }

    /// 当前标题文本。
    pub fn title(&self) -> &SharedString {
        &self.title
    }

    /// 是否已追加右侧操作。
    pub fn has_actions(&self) -> bool {
        !self.actions.is_empty()
    }
}

impl RenderOnce for PageHeader {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let title_id = ElementId::from((self.id.clone(), "title"));

        h_flex()
            .id(self.id)
            .w_full()
            .min_w_0()
            .justify_between()
            .gap_3()
            .child(Heading::page(title_id, self.title))
            .child(
                h_flex()
                    .flex_shrink_0()
                    .flex_wrap()
                    .gap_2()
                    .children(self.actions),
            )
    }
}

use gpui_kit::{
    App, ElementId, IntoElement, RenderOnce, SharedString, Styled as _, Window,
    component::{ActiveTheme as _, label::Label},
};

/// 次要说明文本：空状态、加载提示、字段帮助和列表元数据。
///
/// 只负责展示与 `Label` 的可访问名称，不产生 Live Region 播报；需要播报的
/// 动态状态使用 [`crate::Feedback`]。
#[derive(IntoElement)]
pub struct MutedText {
    id: ElementId,
    text: SharedString,
}

impl MutedText {
    /// 用给定的稳定身份和文本创建次要说明。
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            text: text.into(),
        }
    }

    /// 文本身份，需在同一窗口内稳定且唯一。
    pub fn id(&self) -> &ElementId {
        &self.id
    }

    /// 当前文本。
    pub fn text(&self) -> &SharedString {
        &self.text
    }
}

impl RenderOnce for MutedText {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        Label::new(self.text)
            .id(self.id)
            .text_sm()
            .text_color(cx.theme().muted_foreground)
    }
}

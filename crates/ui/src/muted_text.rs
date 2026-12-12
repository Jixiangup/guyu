use gpui_kit::div;
use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};

use crate::theme::ActiveTheme as _;

/// 次要说明文本：空状态、加载提示、字段帮助和列表元数据。
///
/// 只负责展示与可访问名称，不产生状态播报；需要播报的动态状态使用
/// [`crate::Feedback`]。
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
        div()
            .id(self.id)
            .aria_label(self.text.clone())
            .text_sm()
            .text_color(cx.guyu_theme().tokens.colors.muted_foreground)
            .child(self.text)
    }
}

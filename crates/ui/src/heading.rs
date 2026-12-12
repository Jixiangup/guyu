use gpui_kit::div;
use gpui_kit::{
    App, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};

use crate::theme::ActiveTheme as _;

/// 标题在页面结构中的层级。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeadingLevel {
    /// 页面、窗口或详情页的标题。
    #[default]
    Page,
    /// 页面内部的分区标题。
    Section,
}

/// 语义标题文本，向辅助技术暴露 `Heading` 角色。
///
/// 标题只负责层级与文本，不拥有状态；调用方负责提供稳定且唯一的 `id`。
#[derive(IntoElement)]
pub struct Heading {
    id: ElementId,
    level: HeadingLevel,
    text: SharedString,
}

impl Heading {
    /// 用给定身份、层级和文本创建标题。
    pub fn new(
        id: impl Into<ElementId>,
        level: HeadingLevel,
        text: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            level,
            text: text.into(),
        }
    }

    /// 创建页面级标题。
    pub fn page(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::new(id, HeadingLevel::Page, text)
    }

    /// 创建页面内分区标题。
    pub fn section(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::new(id, HeadingLevel::Section, text)
    }

    /// 标题身份，需在同一窗口内稳定且唯一。
    pub fn id(&self) -> &ElementId {
        &self.id
    }

    /// 当前标题层级。
    pub fn level(&self) -> HeadingLevel {
        self.level
    }

    /// 当前标题文本。
    pub fn text(&self) -> &SharedString {
        &self.text
    }
}

impl RenderOnce for Heading {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let element = div()
            .id(self.id)
            .role(Role::Heading)
            .aria_label(self.text.clone())
            .text_color(theme.tokens.colors.foreground)
            .font_weight(FontWeight::SEMIBOLD);

        match self.level {
            HeadingLevel::Page => element.text_lg(),
            HeadingLevel::Section => element.text_base(),
        }
        .child(self.text)
    }
}

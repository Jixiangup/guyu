use gpui_kit::div;
use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, RenderOnce, Role,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};

use crate::theme::ActiveTheme as _;

/// 反馈文本的语气，决定语义颜色与朗读场景。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeedbackTone {
    /// 中性状态，例如加载进度、订阅状态或普通说明。
    #[default]
    Muted,
    /// 操作成功的结果，例如配置已保存。
    Success,
    /// 失败或校验错误，例如请求失败、格式不正确。
    Error,
}

/// 动态状态或错误反馈行，交给辅助技术按状态播报。
///
/// 内容随状态变化时应由调用方保留 [`Feedback`]，并用稳定的 `id` 重新渲染。
/// 空白文本不产生播报。
#[derive(IntoElement)]
pub struct Feedback {
    id: ElementId,
    tone: FeedbackTone,
    text: SharedString,
}

impl Feedback {
    /// 用给定的稳定身份和文本创建中性反馈行。
    pub fn new(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            tone: FeedbackTone::Muted,
            text: text.into(),
        }
    }

    /// 创建成功反馈行，使用主题的成功色。
    pub fn success(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::new(id, text).with_tone(FeedbackTone::Success)
    }

    /// 创建错误反馈行，使用主题的危险色。
    pub fn error(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Self {
        Self::new(id, text).with_tone(FeedbackTone::Error)
    }

    /// 替换反馈语气，文本与身份保持不变。
    pub fn with_tone(mut self, tone: FeedbackTone) -> Self {
        self.tone = tone;
        self
    }

    /// 反馈行身份，需在同一窗口内稳定且唯一。
    pub fn id(&self) -> &ElementId {
        &self.id
    }

    /// 当前反馈语气。
    pub fn tone(&self) -> FeedbackTone {
        self.tone
    }

    /// 当前反馈文本。
    pub fn text(&self) -> &SharedString {
        &self.text
    }
}

impl RenderOnce for Feedback {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let color = match self.tone {
            FeedbackTone::Muted => theme.tokens.colors.muted_foreground,
            FeedbackTone::Success => theme.status.success,
            FeedbackTone::Error => theme.status.danger,
        };

        div()
            .id(self.id)
            .role(Role::Status)
            .aria_label(self.text.clone())
            .text_sm()
            .text_color(color)
            .child(self.text)
    }
}

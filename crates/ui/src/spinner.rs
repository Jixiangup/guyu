//! 加载指示器：表示「正在进行，请稍候」。
//!
//! 只用于真实的等待：已经拿到数据的切换不要套 spinner。旋转由 GPUI 的
//! `TimedTransformation` 在场景层完成，不触发视图重渲染，也不占布局。

use std::time::Duration;

use gpui_kit::{
    App, ElementId, IntoElement, RenderOnce, SharedString, Styled as _, TimedTransformation,
    Transformation, Window, px, svg,
};

use crate::theme::ActiveTheme as _;

/// 加载指示器的尺寸。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpinnerSize {
    /// 14px，用于按钮内联。
    Small,
    /// 18px，默认。
    #[default]
    Medium,
}

impl SpinnerSize {
    fn pixels(self) -> f32 {
        match self {
            Self::Small => 14.,
            Self::Medium => 18.,
        }
    }
}

/// 一圈留缺口，旋转时才看得出在动。
const RING_SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none">
  <circle cx="8" cy="8" r="6.2" stroke="currentColor" stroke-width="2" opacity="0.25"/>
  <path d="M8 1.8a6.2 6.2 0 0 1 6.2 6.2" stroke="currentColor" stroke-width="2" stroke-linecap="round"/>
</svg>"#;

/// 环形加载指示器。
///
/// # Examples
///
/// ```rust
/// use guyu_ui::{Spinner, SpinnerSize};
///
/// let spinner = Spinner::new("loading").size(SpinnerSize::Small);
/// ```
#[derive(IntoElement)]
pub struct Spinner {
    id: ElementId,
    size: SpinnerSize,
}

impl Spinner {
    /// 用稳定身份创建指示器。
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            size: SpinnerSize::default(),
        }
    }

    /// 切换尺寸。
    pub fn size(mut self, size: SpinnerSize) -> Self {
        self.size = size;
        self
    }

    /// 当前尺寸的像素值，供测试断言。
    pub fn pixel_size(&self) -> f32 {
        self.size.pixels()
    }
}

impl RenderOnce for Spinner {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let size = self.size.pixels();

        svg()
            .path(SharedString::from(format!("spinner-{}", self.id)))
            .data(RING_SVG)
            .size(px(size))
            .text_color(theme.status.accent)
            .with_timed_transformation(TimedTransformation::rotation(
                Duration::from_millis(800),
                Transformation::default(),
            ))
    }
}

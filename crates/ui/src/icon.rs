//! 图标：把内嵌的 SVG 渲染成与文字同色的方块。
//!
//! `gpui-kit` 的 `IconName` 只覆盖它内嵌的默认集合；控制台还需要少量语义更贴切的
//! 图标（例如「扩展」用 `blocks`），因此本 crate 自带一份 `assets/icons/` 并通过
//! [`Icon::new`] 按路径取用。图标用 `currentColor` 描边，颜色随 `text_color`。

use gpui_kit::{App, IntoElement, RenderOnce, SharedString, Styled as _, Window, px, svg};

use crate::theme::ActiveTheme as _;

/// 图标默认边长，与 13px 文字的行高相匹配。
const DEFAULT_SIZE: f32 = 16.;

/// 一个矢量图标。
///
/// # Examples
///
/// ```rust
/// use guyu_ui::Icon;
///
/// let icon = Icon::new("blocks").size(16.);
/// ```
#[derive(IntoElement)]
pub struct Icon {
    path: SharedString,
    size: f32,
}

impl Icon {
    /// 按 `assets/icons/` 下的文件名创建图标，`name` 不带 `.svg`。
    pub fn new(name: impl Into<SharedString>) -> Self {
        let name: SharedString = name.into();
        Self {
            path: SharedString::from(format!("icons/{name}.svg")),
            size: DEFAULT_SIZE,
        }
    }

    /// 覆盖边长。
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Icon {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        svg()
            .path(self.path)
            .size(px(self.size))
            .flex_shrink_0()
            .text_color(theme.tokens.colors.foreground)
    }
}

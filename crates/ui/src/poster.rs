//! 海报占位块：媒体没有真实海报时，用标题取色的渐变块占位。
//!
//! 这里不引用任何外部图片地址：原型与首版实现都只画占位块，等媒体实体带上
//! `poster_url` 之后再补图片加载与失败回退。

use gpui_kit::{
    App, Hsla, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _, Window, div,
    hsla, linear_color_stop, linear_gradient, px,
};

use crate::theme::ActiveTheme as _;

/// 按标题取一个稳定的色相，让每部片子的占位色固定下来。
fn hue_of(seed: &str) -> f32 {
    let mut hash: u32 = 0;
    for character in seed.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(character as u32);
    }
    (hash % 360) as f32
}

/// 海报占位块。
#[derive(IntoElement)]
pub struct PosterTile {
    title: SharedString,
    width: f32,
    radius: f32,
    progress: Option<f32>,
    badge: Option<SharedString>,
}

impl PosterTile {
    /// 用标题创建占位海报。宽高比固定 2:3。
    pub fn new(title: impl Into<SharedString>, width: f32) -> Self {
        Self {
            title: title.into(),
            width,
            radius: 12.,
            progress: None,
            badge: None,
        }
    }

    /// 设置圆角。
    pub fn radius(mut self, radius: f32) -> Self {
        self.radius = radius;
        self
    }

    /// 在底部画一条入库进度条，取值 0–1。
    pub fn progress(mut self, progress: f32) -> Self {
        self.progress = Some(progress.clamp(0., 1.));
        self
    }

    /// 左上角的状态文字，例如「已入库」「连载中」。
    pub fn badge(mut self, badge: impl Into<SharedString>) -> Self {
        self.badge = Some(badge.into());
        self
    }
}

impl RenderOnce for PosterTile {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.guyu_theme();
        let hue = hue_of(&self.title);
        let (top, bottom, ink) = if theme.is_dark() {
            (
                hsla(hue / 360., 0.42, 0.30, 1.),
                hsla(((hue + 40.) % 360.) / 360., 0.40, 0.16, 1.),
                gpui_kit::white(),
            )
        } else {
            (
                hsla(hue / 360., 0.55, 0.82, 1.),
                hsla(((hue + 40.) % 360.) / 360., 0.45, 0.92, 1.),
                gpui_kit::black(),
            )
        };

        let initial = self
            .title
            .chars()
            .next()
            .map(|character| character.to_string())
            .unwrap_or_default();

        let mut tile = div()
            .relative()
            .w(px(self.width))
            .h(px(self.width * 1.5))
            .rounded(px(self.radius))
            .overflow_hidden()
            .bg(linear_gradient(
                160.,
                linear_color_stop(top, 0.),
                linear_color_stop(bottom, 1.),
            ))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(self.width * 0.34))
            .text_color(ink)
            .child(initial);

        if let Some(badge) = self.badge {
            tile = tile.child(
                div()
                    .absolute()
                    .left(px(8.))
                    .top(px(8.))
                    .px(px(7.))
                    .h(px(19.))
                    .rounded_full()
                    .bg(Hsla::from(gpui_kit::rgba(0x0c0c10b8)))
                    .text_size(px(9.5))
                    .text_color(gpui_kit::white())
                    .child(badge),
            );
        }

        if let Some(progress) = self.progress {
            tile = tile.child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(px(2.))
                    .bg(Hsla::from(gpui_kit::rgba(0xffffff28)))
                    .child(
                        div()
                            .h_full()
                            .w(gpui_kit::relative(progress))
                            .bg(theme.status.accent),
                    ),
            );
        }

        tile
    }
}

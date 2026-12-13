//! 海报块：有 `poster_url` 时显示真实海报，否则用标题取色的渐变块占位。
//!
//! 图片由宿主层（控制台）安装的图片客户端下载；加载中或失败时占位色块仍然
//! 可见，不会出现空白格子。

use gpui_kit::{
    App, BoxShadow, Hsla, IntoElement, ParentElement as _, RenderOnce, SharedString, Styled as _,
    StyledImage as _, Window, div, hsla, linear_color_stop, linear_gradient, px,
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

/// 海报块。
#[derive(IntoElement)]
pub struct PosterTile {
    title: SharedString,
    width: f32,
    radius: f32,
    progress: Option<f32>,
    badge: Option<SharedString>,
    poster_url: Option<SharedString>,
    hover_progress: f32,
}

impl PosterTile {
    /// 用标题创建海报块。宽高比固定 2:3。
    pub fn new(title: impl Into<SharedString>, width: f32) -> Self {
        Self {
            title: title.into(),
            width,
            radius: 12.,
            progress: None,
            badge: None,
            poster_url: None,
            hover_progress: 0.,
        }
    }

    /// 设置真实海报地址；没有时继续用渐变占位。
    pub fn poster(mut self, url: impl Into<SharedString>) -> Self {
        self.poster_url = Some(url.into());
        self
    }

    /// 有地址时才设置真实海报，`None` 时保持占位。
    pub fn poster_opt(mut self, url: Option<impl Into<SharedString>>) -> Self {
        if let Some(url) = url {
            self.poster_url = Some(url.into());
        }
        self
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

    /// 指针悬停进度 0–1：抬升海报、加投影并显示「查看」提示。
    pub fn hover_progress(mut self, progress: f32) -> Self {
        self.hover_progress = progress.clamp(0., 1.);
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

        if let Some(url) = self.poster_url {
            tile = tile.child(
                // 绝对定位的图片要显式给满尺寸，否则会按原始像素布局再被裁掉一角。
                gpui_kit::img(url)
                    .absolute()
                    .inset_0()
                    .w_full()
                    .h_full()
                    .object_fit(gpui_kit::ObjectFit::Cover),
            );
        }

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

        if self.hover_progress > 0.001 {
            tile = tile.child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .h(px(20.))
                    .px(px(7.))
                    .rounded_full()
                    .bg(Hsla::from(gpui_kit::rgba(0x0c0c10c4)))
                    .text_size(px(9.5))
                    .text_color(gpui_kit::white())
                    .opacity(self.hover_progress)
                    .child("查看"),
            );
        }

        let lift = 4. * self.hover_progress;
        let mut frame = div().relative().top(px(-lift)).rounded(px(self.radius));
        if self.hover_progress > 0.001 {
            frame.style().box_shadow = Some(vec![
                BoxShadow::new(
                    px(0.),
                    px(10. * self.hover_progress),
                    hsla(0., 0., 0., 0.24 * self.hover_progress),
                )
                .blur_radius(px(24. * self.hover_progress))
                .spread_radius(px(0.)),
            ]);
        }
        frame.child(tile)
    }
}

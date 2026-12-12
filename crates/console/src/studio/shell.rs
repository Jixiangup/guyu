//! 应用外壳：顶栏、内容区与浮层容器。
//!
//! 四端共用这一套结构；差异只有窗口尺寸、窗口控件位置与登录界面形态，
//! 全部由 [`Platform`] 在运行时决定。

use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, Button, ButtonSize, ButtonVariant, Pill, PillTone};

use super::{
    platform::Platform,
    screens,
    state::{Overlay, Route, StudioApp},
};

/// 渲染已连接状态下的应用外壳。
pub fn render(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let platform = Platform::current();

    let body = match &app.route {
        Route::Theater => screens::theater::render(app, cx).into_any_element(),
        Route::Library => screens::library::render(app, cx).into_any_element(),
        Route::Detail { .. } => screens::detail::render(app, cx).into_any_element(),
        Route::Runs => screens::runs::render(app, cx).into_any_element(),
    };

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .bg(colors.background)
        .text_color(colors.foreground)
        .child(chrome(app, platform, cx))
        .child(div().flex_1().min_h_0().overflow_hidden().child(body))
        .children(overlay_layer(app, cx))
}

fn chrome(app: &StudioApp, platform: Platform, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let attention = app.attention_runs().len();
    let left_inset = match platform.window_controls() {
        super::platform::WindowControls::TrafficLightsLeft => 84.,
        _ => 20.,
    };

    div()
        .flex()
        .items_center()
        .gap(px(18.))
        .h(px(60.))
        .flex_shrink_0()
        .pl(px(left_inset))
        .pr(px(20.))
        .border_b_1()
        .border_color(colors.border)
        .bg(colors.background)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(9.))
                .text_size(px(15.))
                .child(div().text_size(px(15.)).child("谷雨")),
        )
        .child(mode_switch(app, cx))
        .child(div().flex_1())
        .when(attention > 0, |bar| {
            bar.child(
                Button::new("chrome-attention")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::XSmall)
                    .label(format!("{attention} 件事需要处理"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.route = Route::Runs;
                        cx.notify();
                    })),
            )
        })
        .child(
            Button::new("chrome-search")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .label("搜索")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_search(window, cx);
                })),
        )
        .child(
            Button::new("chrome-theme")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::Small)
                .label(if theme.is_dark() { "纸" } else { "夜" })
                .on_click(cx.listener(|this, _, _, cx| {
                    this.toggle_theme(cx);
                })),
        )
}

fn mode_switch(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let current = matches!(&app.route, Route::Runs);

    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .rounded_full()
        .bg(colors.secondary)
        .child(
            Button::new("mode-theater")
                .variant(if current {
                    ButtonVariant::Ghost
                } else {
                    ButtonVariant::Default
                })
                .size(ButtonSize::XSmall)
                .selected(!current)
                .label("剧场")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.route = Route::Theater;
                    this.overlay = Overlay::None;
                    cx.notify();
                })),
        )
        .child(
            Button::new("mode-runs")
                .variant(if current {
                    ButtonVariant::Default
                } else {
                    ButtonVariant::Ghost
                })
                .size(ButtonSize::XSmall)
                .selected(current)
                .label("运行")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.route = Route::Runs;
                    this.overlay = Overlay::None;
                    cx.notify();
                })),
        )
}

fn overlay_layer(app: &StudioApp, cx: &mut Context<StudioApp>) -> Option<impl IntoElement> {
    match &app.overlay {
        Overlay::None => None,
        other => Some(screens::overlays::render(app, other, cx)),
    }
}

/// 状态胶囊：把运行状态映射到色调。
pub fn run_pill(status: super::model::RunStatus) -> impl IntoElement {
    use super::model::RunStatus;
    let tone = match status {
        RunStatus::Queued => PillTone::Neutral,
        RunStatus::Running => PillTone::Running,
        RunStatus::Parked => PillTone::Parked,
        RunStatus::Done => PillTone::Success,
        RunStatus::Partial => PillTone::Parked,
        RunStatus::Failed => PillTone::Danger,
    };
    Pill::new(status.label()).tone(tone)
}

/// 内容区左右内边距与最大宽度。
pub const CONTENT_PADDING: f32 = 40.;
/// 内容区最大宽度。
pub const CONTENT_MAX_WIDTH: f32 = 1480.;

//! 应用外壳：顶栏、内容区与浮层容器。
//!
//! 四端共用这一套结构；差异只有窗口尺寸、窗口控件位置与登录界面形态，
//! 全部由 [`Platform`] 在运行时决定。

use gpui_kit::{
    Animation, AnimationExt as _, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, Button, ButtonSize, ButtonVariant, Pill, PillTone};

use super::{
    platform::Platform,
    screens,
    state::{Overlay, Route, StudioApp},
};

/// 渲染已连接状态下的应用外壳。
pub fn render(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let platform = Platform::current();

    let body = match &app.route {
        Route::Theater => screens::theater::render(app, window, cx).into_any_element(),
        Route::Library => screens::library::render(app, window, cx).into_any_element(),
        Route::Detail { .. } => screens::detail::render(app, window, cx).into_any_element(),
        Route::Runs => screens::runs::render(app, window, cx).into_any_element(),
        Route::Profiles => screens::profiles::render(app, window, cx).into_any_element(),
        Route::Extensions => screens::extensions::render(app, cx).into_any_element(),
        Route::Settings => screens::settings::render(app, cx).into_any_element(),
    };

    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .bg(colors.background)
        .text_color(colors.foreground)
        .child(chrome(app, platform, cx))
        // 提示条：操作结果与错误必须看得见，否则用户会以为「点了没反应」。
        .children(notice_bar(app, cx))
        // 内容区是唯一的滚动所有层：页面自己不滚动，避免嵌套滚动。
        .child(
            div()
                .id("studio-scroll")
                .flex_1()
                .min_h_0()
                .track_scroll(&app.studio_scroll)
                .overflow_y_scroll()
                // 宽屏时内容居中并限宽，避免版面被拉散。
                .child(div().w_full().max_w(px(1440.)).mx_auto().child(body)),
        )
        .children(overlay_layer(app, window, cx))
}

/// 顶部提示条：显示最近一次操作结果或错误，可手动关闭。
fn notice_bar(app: &StudioApp, cx: &mut Context<StudioApp>) -> Option<impl IntoElement> {
    let (message, closing) = match (&app.notice, &app.closing_notice) {
        (Some(message), _) => (message.clone(), false),
        (None, Some(message)) => (message.clone(), true),
        (None, None) => return None,
    };
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    let bar = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .flex_shrink_0()
        .px(px(20.))
        .py(px(10.))
        .border_b_1()
        .border_color(colors.border)
        .bg(colors.surface)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(12.))
                .text_color(theme.status.accent)
                .child(message),
        )
        .child(
            Button::new("notice-dismiss")
                .variant(ButtonVariant::Ghost)
                .size(ButtonSize::XSmall)
                .label("知道了")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.focus_handle.focus(window, cx);
                    this.dismiss_notice(cx);
                })),
        );

    if closing {
        Some(
            bar.with_animation(
                "notice-out",
                Animation::new(std::time::Duration::from_millis(120))
                    .with_easing(gpui_kit::base::animation::ease_out_cubic),
                |bar, progress| bar.opacity(1. - progress).mt(px(4. * progress)),
            ),
        )
    } else {
        Some(
            bar.with_animation(
                "notice-in",
                Animation::new(std::time::Duration::from_millis(120))
                    .with_easing(gpui_kit::base::animation::ease_out_cubic),
                |bar, progress| bar.opacity(progress).mt(px(-4. * (1. - progress))),
            ),
        )
    }
}

/// 标题栏：桌面端把品牌、导航、操作与窗口控件放在同一条 52px 横条上。
///
/// macOS 的窗口控件由系统绘制在左侧，内容从红绿灯之后开始；Windows 与 Linux
/// 使用我们自己的最小化 / 最大化 / 关闭按钮，贴右上角并与内容同高。
fn chrome(app: &StudioApp, platform: Platform, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let attention = app.attention_runs().len();
    let controls = platform.window_controls();
    let has_trailing_controls = matches!(
        controls,
        super::platform::WindowControls::ButtonsRight | super::platform::WindowControls::RoundRight
    );

    div()
        .flex()
        .items_center()
        .gap(px(16.))
        .h(px(platform.titlebar_height()))
        .flex_shrink_0()
        .pl(px(platform.titlebar_leading_inset()))
        .pr(px(if has_trailing_controls {
            0.
        } else {
            platform.titlebar_trailing_inset()
        }))
        .border_b_1()
        .border_color(colors.border)
        .bg(colors.background)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.))
                        .text_size(px(15.))
                        .child("谷雨"),
                )
                .child(mode_switch(app, cx))
                .child(drag_region(cx))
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
                .child(icon_button(
                    "chrome-search",
                    "search",
                    "搜索（⌘K）",
                    false,
                    cx.listener(|this, _, window, cx| {
                        this.open_search(window, cx);
                    }),
                ))
                .child(icon_button(
                    "chrome-theme",
                    if theme.is_dark() { "sun" } else { "moon" },
                    if theme.is_dark() {
                        "切换到纸主题"
                    } else {
                        "切换到夜主题"
                    },
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.toggle_theme(cx);
                    }),
                ))
                .child(icon_button(
                    "chrome-extensions",
                    "blocks",
                    "扩展",
                    matches!(app.route, Route::Extensions),
                    cx.listener(|this, _, _, cx| {
                        this.open_extensions(cx);
                    }),
                ))
                .child(icon_button(
                    "chrome-settings",
                    "settings-2",
                    "设置",
                    matches!(app.route, Route::Settings),
                    cx.listener(|this, _, _, cx| {
                        this.open_settings(cx);
                    }),
                )),
        )
        .when(
            matches!(controls, super::platform::WindowControls::ButtonsRight),
            |bar| bar.child(window_buttons(cx)),
        )
        .when(
            matches!(controls, super::platform::WindowControls::RoundRight),
            |bar| bar.child(round_window_buttons(cx)),
        )
}

/// 标题栏的图标按钮：只画图标，悬停显示说明。
///
/// 图标按钮必须带 tooltip 与可访问名：没有文字时，光看图形无法判断功能，
/// 读屏也拿不到标签。
fn icon_button(
    id: &'static str,
    icon: &'static str,
    tooltip: &'static str,
    selected: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    Button::new(id)
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::Small)
        .icon(icon)
        .selected(selected)
        .tooltip(tooltip)
        .on_click(on_click)
}

/// 标题栏空白区：按下即拖动窗口。
///
/// 只有这一块响应拖动，导航与操作按钮保持各自的命中区，点击不会被窗口拖动吞掉。
fn drag_region(cx: &mut Context<StudioApp>) -> impl IntoElement {
    div()
        .id("titlebar-drag-region")
        .flex_1()
        .h_full()
        .min_w(px(24.))
        .on_mouse_down(
            gpui_kit::MouseButton::Left,
            cx.listener(|_, _, window, _| window.start_window_move()),
        )
}

/// Windows 风格：右上角三个等宽按钮，高度撑满标题栏。
fn window_buttons(cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    div()
        .flex()
        .items_center()
        .h_full()
        .child(caption_button(
            "win-min",
            "—",
            colors.muted_foreground,
            colors.secondary,
            cx,
        ))
        .child(caption_button(
            "win-max",
            "□",
            colors.muted_foreground,
            colors.secondary,
            cx,
        ))
        .child(caption_button(
            "win-close",
            "✕",
            colors.muted_foreground,
            theme.status.danger,
            cx,
        ))
}

fn caption_button(
    id: &'static str,
    glyph: &'static str,
    foreground: gpui_kit::Hsla,
    hover: gpui_kit::Hsla,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(46.))
        .h_full()
        .text_size(px(12.))
        .text_color(foreground)
        .hover(move |style| style.bg(hover))
        .child(glyph)
        .on_click(cx.listener(move |_, _, window, _| match id {
            "win-min" => window.minimize_window(),
            "win-max" => window.zoom_window(),
            "win-close" => window.remove_window(),
            _ => {}
        }))
}

/// Linux 风格：圆形按钮，靠右排列。
fn round_window_buttons(cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .pr(px(12.))
        .child(round_button(
            "linux-min",
            "—",
            colors.muted_foreground,
            colors.secondary,
            cx,
        ))
        .child(round_button(
            "linux-max",
            "□",
            colors.muted_foreground,
            colors.secondary,
            cx,
        ))
        .child(round_button(
            "linux-close",
            "✕",
            colors.muted_foreground,
            theme.status.danger,
            cx,
        ))
}

fn round_button(
    id: &'static str,
    glyph: &'static str,
    foreground: gpui_kit::Hsla,
    hover: gpui_kit::Hsla,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded_full()
        .bg(if id == "linux-close" {
            hover
        } else {
            foreground.alpha(0.0)
        })
        .text_size(px(11.))
        .text_color(if id == "linux-close" {
            gpui_kit::white()
        } else {
            foreground
        })
        .hover(move |style| style.bg(hover))
        .child(glyph)
        .on_click(cx.listener(move |_, _, window, _| match id {
            "linux-min" => window.minimize_window(),
            "linux-max" => window.zoom_window(),
            "linux-close" => window.remove_window(),
            _ => {}
        }))
}

fn mode_switch(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let current = matches!(&app.route, Route::Runs | Route::Profiles);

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
                .accessibility_label("剧场")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.route = Route::Theater;
                    this.close_overlay(cx);
                    // 剧场只读本地媒体快照：切回来时重新读一次，别让新建的点播缺席。
                    this.refresh_media(cx);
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
                .accessibility_label("运行")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.route = Route::Runs;
                    this.close_overlay(cx);
                    cx.notify();
                })),
        )
}

fn overlay_layer(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> Option<impl IntoElement> {
    // 退场期间把焦点拉回根视图，避免键盘继续停在正在消失的浮层里。
    if app.closing_overlay.is_some() {
        app.focus_handle.focus(window, cx);
    }
    match &app.overlay {
        Overlay::None => app
            .closing_overlay
            .as_ref()
            .map(|closing| screens::overlays::render(app, closing, true, cx)),
        other => Some(screens::overlays::render(app, other, false, cx)),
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

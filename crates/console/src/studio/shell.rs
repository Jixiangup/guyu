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
        Route::Search => screens::search::render(app, window, cx).into_any_element(),
        Route::Library => screens::library::render(app, window, cx).into_any_element(),
        Route::Detail { .. } => screens::detail::render(app, window, cx).into_any_element(),
        Route::Runs => screens::runs::render(app, window, cx).into_any_element(),
        Route::Profiles => screens::profiles::render(app, window, cx).into_any_element(),
        Route::Extensions => screens::extensions::render(app, cx).into_any_element(),
        Route::Settings => screens::settings::render(app, cx).into_any_element(),
    };

    // 页面切换用一次 140ms 的淡入 + 轻微上移：说明「换页了」，又不至于让大图页面闪。
    // 动画 id 跟随页面，同一个页面重绘不会重播；换到别的页面才重新开始。
    let page = div().size_full().child(body).with_animation(
        format!("page-{}", route_key(&app.route)),
        Animation::new(std::time::Duration::from_millis(140))
            .with_easing(gpui_kit::base::animation::ease_out_cubic),
        |page, progress| page.opacity(progress).mt(px(6. * (1. - progress))),
    );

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
                .child(div().w_full().max_w(px(1440.)).mx_auto().child(page)),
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
                        .gap(px(2.))
                        // 三个导航按钮代替品牌文字：窗口里最缺的是「怎么回去」，
                        // 品牌在关于页和欢迎页已经出现过。
                        .child(nav_button(
                            "chrome-back",
                            "arrow-left",
                            "后退",
                            app.can_go_back(),
                            cx,
                            cx.listener(|this, _, _, cx| this.go_back(cx)),
                        ))
                        .child(nav_button(
                            "chrome-forward",
                            "arrow-right",
                            "前进",
                            app.can_go_forward(),
                            cx,
                            cx.listener(|this, _, _, cx| this.go_forward(cx)),
                        ))
                        .child(nav_button(
                            "chrome-refresh",
                            "refresh-cw",
                            "刷新当前页面",
                            true,
                            cx,
                            cx.listener(|this, _, _, cx| this.refresh_current(cx)),
                        )),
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
                                this.navigate(Route::Runs, cx);
                            })),
                    )
                })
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

/// 页面标识：决定切换动画在什么时候重新开始。
fn route_key(route: &Route) -> String {
    match route {
        Route::Theater => "theater".to_owned(),
        Route::Search => "search".to_owned(),
        Route::Library => "library".to_owned(),
        Route::Runs => "runs".to_owned(),
        Route::Profiles => "profiles".to_owned(),
        Route::Extensions => "extensions".to_owned(),
        Route::Settings => "settings".to_owned(),
        Route::Detail { media_id, .. } => format!("detail-{media_id}"),
    }
}

/// 标题栏的导航按钮：可后退 / 前进 / 刷新。
///
/// 不可用时用禁用态而不是隐藏：按钮位置固定，用户能预期它在哪，也能看出「到头了」。
fn nav_button(
    id: &'static str,
    icon: &'static str,
    tooltip: &'static str,
    enabled: bool,
    cx: &mut Context<StudioApp>,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static,
) -> impl IntoElement {
    let colors = cx.guyu_theme().tokens.colors;
    // 参考编辑器状态栏的做法：悬停底色贴着图标，不铺成一个大方块。
    // 24px 高 + 6px 横padding 让高亮块比图标略宽一点，视觉上是「图标被点亮」。
    let button = Button::new(id)
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::XSmall)
        .icon(icon)
        .tooltip(tooltip)
        .border_0()
        .px(px(5.))
        .rounded(px(6.))
        .disabled(!enabled)
        .on_click(on_click);

    // 禁用态要一眼看出不能点：颜色压到接近背景灰，且不再有悬停反馈。
    // 只靠 `disabled()` 的默认压暗在深色主题里几乎看不出来。
    if enabled {
        button
    } else {
        button.text_color(colors.muted_foreground.alpha(0.3))
    }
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
    // 与前进/后退/刷新同一套几何：图标裸放，悬停块贴着一圈呼吸。
    // 标题栏里所有图标按钮必须等宽等高，否则视觉上会一高一低、一宽一窄。
    Button::new(id)
        .variant(ButtonVariant::Ghost)
        .size(ButtonSize::XSmall)
        .icon(icon)
        .rounded(px(6.))
        .px(px(5.))
        .selected(selected)
        .tooltip(tooltip)
        .on_click(on_click)
}

/// 标题栏空白区：按下即拖动窗口。
///
/// 只有这一块响应拖动，导航与操作按钮保持各自的命中区，点击不会被窗口拖动吞掉。
/// Windows 的 `start_window_move` 是空实现，窗口移动由系统按命中测试结果接管，
/// 所以这里还要声明成窗口拖动区；否则标题栏看起来可拖，实际按下只会命中普通客户区。
fn drag_region(cx: &mut Context<StudioApp>) -> impl IntoElement {
    div()
        .id("titlebar-drag-region")
        .flex_1()
        .h_full()
        .min_w(px(24.))
        .window_control_area(gpui_kit::WindowControlArea::Drag)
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

    // 主理念上的四个去处并排放在一个容器里：剧场与运行是工作区，搜索是发现，
    // 扩展是管理。放在同一行比散落成一排图标更好找，也让右侧只剩状态与设置。
    let destinations: [(&'static str, &'static str, Route); 4] = [
        ("mode-theater", "剧场", Route::Theater),
        ("mode-runs", "运行", Route::Runs),
        ("mode-search", "搜索", Route::Search),
        ("mode-extensions", "扩展", Route::Extensions),
    ];

    div()
        .flex()
        .items_center()
        .gap(px(2.))
        .p(px(3.))
        .rounded_full()
        .bg(colors.secondary)
        .children(destinations.into_iter().map(|(id, label, route)| {
            let current = app.route == route;
            let target = route.clone();
            Button::new(id)
                .variant(if current {
                    ButtonVariant::Default
                } else {
                    ButtonVariant::Ghost
                })
                .size(ButtonSize::XSmall)
                .selected(current)
                // 选中态靠底色与文字对比表达，再加边框只会让胶囊里套一层框。
                .border_0()
                .label(label)
                .accessibility_label(if current {
                    format!("{label}，当前页面")
                } else {
                    label.to_owned()
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_overlay(cx);
                    match target.clone() {
                        Route::Theater => {
                            this.navigate(Route::Theater, cx);
                            // 剧场只读本地媒体快照：切回来时重新读一次，别让新建的点播缺席。
                            this.refresh_media(cx);
                        }
                        Route::Search => this.open_search_page(window, cx),
                        Route::Extensions => this.open_extensions(cx),
                        other => this.navigate(other, cx),
                    }
                    cx.notify();
                }))
        }))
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

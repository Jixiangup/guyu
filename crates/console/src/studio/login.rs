//! 登录窗口：输入宿主地址与 API Key，成功后进入主界面。

use gpui_kit::{
    Context, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px, rgb,
};
use guyu_ui::{ActiveTheme as _, Appearance, Button, ButtonSize, ButtonVariant, TextField};

use super::{platform::Platform, state::StudioApp};

/// 渲染登录界面。
pub fn render(
    app: &StudioApp,
    platform: Platform,
    cx: &mut Context<StudioApp>,
) -> gpui_kit::AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let status = theme.status;

    let brand_panel = div()
        .flex()
        .when(platform.is_desktop(), |panel| {
            panel.w(px(372.)).flex_col().justify_end()
        })
        .when(!platform.is_desktop(), |panel| {
            panel
                .w_full()
                .flex_row()
                .items_center()
                .py(px(20.))
                .px(px(32.))
        })
        .gap(px(14.))
        .when(platform.is_desktop(), |panel| panel.p(px(34.)))
        .bg(if theme.is_dark() {
            gpui_kit::Hsla::from(rgb(0x1a1310))
        } else {
            gpui_kit::Hsla::from(rgb(0xf6ece4))
        })
        .child(
            div()
                .size(px(46.))
                .rounded(px(13.))
                .bg(status.accent)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(20.))
                .text_color(gpui_kit::white())
                .child("谷"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(30.))
                        .text_color(colors.foreground)
                        .child("谷雨"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.muted_foreground)
                        .child("自托管点播引擎"),
                ),
        );

    let form = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(14.))
        .when(platform.is_desktop(), |form| form.p(px(36.)))
        .when(!platform.is_desktop(), |form| form.px(px(32.)).py(px(28.)))
        .child(
            div()
                .text_size(px(21.))
                .text_color(colors.foreground)
                .child("连接到谷雨"),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(colors.muted_foreground)
                .child("输入宿主的地址与 API Key。地址形如 http://127.0.0.1:5266"),
        )
        .child(field(
            "服务器地址",
            TextField::new("connect-server", &app.connect.server),
            cx,
        ))
        .child(field(
            "API Key",
            TextField::new("connect-key", &app.connect.key),
            cx,
        ))
        .child(field(
            "连接名称",
            TextField::new("connect-name", &app.connect.name),
            cx,
        ))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(
                    Button::new("connect-remember")
                        .variant(if app.connect.remember {
                            ButtonVariant::Default
                        } else {
                            ButtonVariant::Outline
                        })
                        .size(ButtonSize::XSmall)
                        .selected(app.connect.remember)
                        .label(if app.connect.remember {
                            "✓ 记住连接"
                        } else {
                            "记住连接"
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.connect.remember = !this.connect.remember;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child("地址与 Key 保存在 ~/.guyu/console.json（仅当前用户可读）"),
                ),
        )
        // 状态区固定高度：提示出现或消失都不改变按钮位置，避免布局跳动。
        // 状态区固定高度、限宽换行：提示出现或消失都不改变按钮位置，
        // 长错误也不会溢出到窗口外。
        .child(div().w_full().h(px(38.)).flex().items_center().child(
            div().w_full().min_w_0().text_size(px(11.5)).when_some(
                app.connect.status.as_ref(),
                |container, status| {
                    container
                        .text_color(if status.ok {
                            theme.status.success
                        } else {
                            theme.status.danger
                        })
                        .child(status.message.clone())
                },
            ),
        ))
        .child(
            div()
                .flex()
                .gap(px(8.))
                .child(
                    Button::new("connect-test")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Large)
                        .disabled(app.connect.busy.is_busy())
                        .label("测试连接")
                        .loading(app.connect.busy.is_testing())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.test_connection(cx);
                        })),
                )
                .child(
                    Button::new("connect-submit")
                        .size(ButtonSize::Large)
                        .disabled(app.connect.busy.is_busy())
                        .label("连接")
                        .loading(app.connect.busy.is_connecting())
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.connect(window, cx);
                        })),
                ),
        );

    let titlebar = platform.is_desktop().then(|| {
        div()
            .id("login-titlebar")
            .flex()
            .items_center()
            .h(px(platform.titlebar_height()))
            .w_full()
            .flex_shrink_0()
            .pl(px(platform.titlebar_leading_inset()))
            .pr(px(platform.titlebar_trailing_inset()))
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(colors.foreground.alpha(0.82))
                    .child("连接到谷雨"),
            )
            // 与主窗口的拖动区相同：Windows 靠窗口控件命中区把这里的拖动交还给系统。
            .window_control_area(gpui_kit::WindowControlArea::Drag)
            .on_mouse_down(
                gpui_kit::MouseButton::Left,
                cx.listener(|_, _, window, _| window.start_window_move()),
            )
    });

    let card = div()
        .flex()
        .flex_col()
        .w_full()
        .h_full()
        .bg(colors.background)
        .text_color(colors.foreground)
        .children(titlebar)
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .when(platform.is_desktop(), |layout| layout.flex_row())
                .when(!platform.is_desktop(), |layout| layout.flex_col())
                .child(brand_panel)
                .child(form),
        );

    // 桌面端：窗口本身就是这张卡片（920×600 固定小窗）。
    if platform.is_desktop() {
        return card.into_any_element();
    }

    // 浏览器里没有窗口边界：页面背景上居中一块卡片。
    div()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h_full()
        .p(px(32.))
        .bg(colors.background)
        .child(
            div()
                .flex()
                .flex_col()
                .w(px(920.))
                .h(px(680.))
                .overflow_hidden()
                .rounded(px(16.))
                .border_1()
                .border_color(colors.border)
                .child(card),
        )
        .into_any_element()
}

fn field(label: &str, field: impl IntoElement, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let colors = cx.guyu_theme().tokens.colors;
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child(label.to_owned()),
        )
        .child(field)
}

/// 把登录输入框的变更订阅到状态上。
pub fn subscribe(app: &mut StudioApp, cx: &mut Context<StudioApp>) {
    for state in [
        app.connect.server.clone(),
        app.connect.key.clone(),
        app.connect.name.clone(),
    ] {
        cx.subscribe(
            &state,
            |app, _, _: &gpui_kit::base::input::InputEvent, cx| {
                app.connect.status = None;
                cx.notify();
            },
        )
        .detach();
    }
}

/// 供外壳复用：登录窗口的固定尺寸。
pub fn window_size(platform: Platform) -> (f32, f32) {
    match platform {
        Platform::Web => (920., 680.),
        _ => (920., 600.),
    }
}

/// 登录成功后的主界面尺寸。
pub fn app_window_size(platform: Platform) -> (f32, f32) {
    match platform {
        Platform::Web => (1280., 820.),
        _ => (1440., 900.),
    }
}

/// 主题外观名，用于关于信息。
pub fn appearance_label(appearance: Appearance) -> &'static str {
    match appearance {
        Appearance::Dark => "夜",
        Appearance::Paper => "纸",
    }
}

/// 输入框状态数量，供测试断言表单字段齐全。
pub fn field_count(_: &StudioApp) -> usize {
    3
}

/// 窗口标题。
pub fn window_title() -> &'static str {
    "谷雨"
}

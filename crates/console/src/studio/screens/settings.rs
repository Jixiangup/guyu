//! 设置页：宿主连接、外观与宿主配置。

use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, Button, ButtonSize, ButtonVariant};

use super::super::state::StudioApp;

/// 渲染设置页。
pub fn render(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let view = &app.settings;

    let connection = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .children(app.connection.as_ref().map(|(name, server)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(12.5)).child(name.clone()))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(colors.muted_foreground)
                        .child(server.clone()),
                )
        }))
        .child(
            div()
                .text_size(px(11.))
                .text_color(colors.muted_foreground)
                .child(format!(
                    "实时事件流：{}",
                    if app.events_live {
                        "已连接"
                    } else {
                        "未连接"
                    }
                )),
        );

    let appearance = div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(div().text_size(px(12.5)).child(match theme.appearance {
            guyu_ui::Appearance::Dark => "夜",
            guyu_ui::Appearance::Paper => "纸",
        }))
        .child(
            Button::new("settings-theme")
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::Small)
                .label("切换主题")
                .on_click(cx.listener(|this, _, _, cx| this.toggle_theme(cx))),
        );

    let config = div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .when_some(view.error.clone(), |list, error| {
            list.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.status.danger)
                    .child(error),
            )
        })
        .when_some(view.config.as_ref(), |list, config| {
            let rows = config
                .defaults
                .keys()
                .chain(config.stored.keys())
                .chain(config.env_overrides.keys())
                .cloned()
                .collect::<std::collections::BTreeSet<_>>();

            list.children(rows.into_iter().map(|key| {
                // 环境变量覆盖的值优先展示，并标出来源，避免用户以为改数据库能生效。
                let (value, source) = if let Some(value) = config.env_overrides.get(&key) {
                    (value.clone(), "环境变量")
                } else if let Some(value) = config.stored.get(&key) {
                    (value.clone(), "数据库")
                } else {
                    (
                        config.defaults.get(&key).cloned().unwrap_or_default(),
                        "默认值",
                    )
                };
                let masked = key.contains("KEY") || key.contains("SECRET");
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(220.))
                            .text_size(px(11.))
                            .text_color(colors.muted_foreground)
                            .child(key),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(11.5))
                            .child(if masked {
                                "••••••".to_owned()
                            } else if value.is_empty() {
                                "（未设置）".to_owned()
                            } else {
                                value
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(colors.muted_foreground)
                            .child(source),
                    )
            }))
        })
        .when(view.config.is_none() && view.error.is_none(), |list| {
            list.child(
                div()
                    .text_size(px(11.5))
                    .text_color(colors.muted_foreground)
                    .child(if view.loading {
                        "正在读取宿主配置…"
                    } else {
                        "还没有读取宿主配置"
                    }),
            )
        });

    div()
        .flex()
        .flex_col()
        .gap(px(24.))
        .px(px(40.))
        .py(px(32.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(div().text_size(px(32.)).child("设置"))
                .child(div().flex_1())
                .child(
                    Button::new("settings-reload")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .loading(view.loading)
                        .disabled(view.loading)
                        .label("重新读取")
                        .on_click(cx.listener(|this, _, _, cx| this.reload_settings(cx))),
                ),
        )
        .child(section("连接", connection))
        .child(section("外观", appearance))
        .child(section("宿主配置", config))
        .child(section(
            "关于",
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("控制台 {}", env!("CARGO_PKG_VERSION"))),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child("本机设置：~/.guyu/console.json（主题与上次连接）"),
                ),
        ))
}

fn section(title: &str, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().text_size(px(14.)).child(title.to_owned()))
        .child(content)
}

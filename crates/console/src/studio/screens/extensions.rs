//! 扩展页：已安装列表、官方目录安装与离线压缩包安装。

use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, Button, ButtonSize, ButtonVariant, EmptyState, Pill, PillTone};

use super::super::{platform::Platform, state::StudioApp};

/// 渲染扩展页。
pub fn render(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let view = &app.extensions;

    let installed = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(view.installed.is_empty(), |list| {
            list.child(
                div()
                    .text_size(px(11.5))
                    .text_color(colors.muted_foreground)
                    .child("还没有安装任何扩展"),
            )
        })
        .children(view.installed.iter().map(|extension| {
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(12.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.5)).child(extension.label.clone()))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(colors.muted_foreground)
                                .child(format!("{} · abi {}", extension.name, extension.abi)),
                        ),
                )
                .child(Pill::new("已安装").tone(PillTone::Success))
        }));

    let store = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .children(view.store.iter().map(|extension| {
            let name = extension.name.clone();
            let version = extension
                .versions
                .first()
                .map(|version| version.version.clone())
                .unwrap_or_default();
            let installing = view.installing.as_deref() == Some(extension.name.as_str());
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(12.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(12.5)).child(extension.label.clone()))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(colors.muted_foreground)
                                .child(format!("{} · 最新 {}", extension.name, version)),
                        ),
                )
                .child(if extension.installed {
                    Pill::new("已安装")
                        .tone(PillTone::Success)
                        .into_any_element()
                } else {
                    let install_name = name.clone();
                    let install_version = version.clone();
                    Button::new(format!("install-{name}"))
                        .variant(ButtonVariant::Primary)
                        .size(ButtonSize::Small)
                        .disabled(view.installing.is_some())
                        .loading(installing)
                        .label("安装")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.install_store_extension(
                                install_name.clone(),
                                install_version.clone(),
                                cx,
                            );
                        }))
                        .into_any_element()
                })
        }));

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
                .child(div().text_size(px(32.)).child("扩展"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!(
                            "已安装 {} 个 · 目录 {} 个",
                            view.installed.len(),
                            view.store.len()
                        )),
                )
                .child(div().flex_1())
                .child(
                    Button::new("extensions-reload")
                        .variant(ButtonVariant::Outline)
                        .size(ButtonSize::Small)
                        .disabled(view.loading)
                        .loading(view.loading)
                        .label("刷新")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reload_extensions(cx);
                        })),
                ),
        )
        .when_some(view.error.clone(), |page, error| {
            page.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.status.danger)
                    .child(error),
            )
        })
        .child(section("已安装", installed))
        .child(section("官方目录", store))
        .child(platform_block(app, cx))
}

/// 离线安装：桌面端可以选择本地压缩包，浏览器端没有文件系统。
fn platform_block(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let desktop = Platform::current().is_desktop();

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(14.)).child("离线安装"))
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child("压缩包含 manifest.yaml 与一个 .wasm；解压与校验都在宿主完成"),
                ),
        )
        .child(
            div().flex().items_center().gap(px(10.)).child(
                Button::new("install-package")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Small)
                    .disabled(!desktop || app.extensions.installing.is_some())
                    .label(if desktop {
                        "选择压缩包…"
                    } else {
                        "浏览器版不支持离线安装"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_package(window, cx);
                    })),
            ),
        )
}

fn section(title: &str, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().text_size(px(14.)).child(title.to_owned()))
        .child(content)
}

/// 浏览器端的空状态说明，避免整页只有一句禁用按钮。
#[allow(dead_code)]
fn browser_note() -> impl IntoElement {
    EmptyState::new("extensions-browser", "浏览器版没有本地文件系统")
        .description("离线安装需要在桌面端进行；在线安装两端都可用。")
}

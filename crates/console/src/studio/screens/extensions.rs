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
            let name = extension.name.clone();
            let configurable = !extension.config.is_empty();
            let config_hint = if configurable {
                format!(" · {} 项配置", extension.config.len())
            } else {
                String::new()
            };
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
                                .child(format!(
                                    "{} · abi {}{}",
                                    extension.name, extension.abi, config_hint
                                )),
                        ),
                )
                .when(configurable, |row| {
                    let config_name = name.clone();
                    row.child(
                        Button::new(format!("cfg-open-{name}"))
                            .variant(ButtonVariant::Outline)
                            .size(ButtonSize::XSmall)
                            .label("配置")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_extension_config(config_name.clone(), window, cx);
                            })),
                    )
                })
                .when(!extension.capabilities.is_empty(), |row| {
                    // 需要授权的扩展始终给出入口：已批准时用来复核或撤销。
                    let grant_name = name.clone();
                    let authorized = app.is_extension_authorized(&name);
                    row.child(
                        Button::new(format!("grants-open-{name}"))
                            .variant(ButtonVariant::Ghost)
                            .size(ButtonSize::XSmall)
                            .label(if authorized { "权限" } else { "需授权" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_grants_dialog(&grant_name, cx);
                            })),
                    )
                })
                .children(extension.actions.iter().map(|action| {
                    // 扩展声明的独立动作（如夸克的开始/完成授权），结果里带链接
                    // 时控制台会自动打开浏览器。
                    let action_extension = name.clone();
                    let action_id = action.id.clone();
                    let label = action.label.clone();
                    let running = matches!(
                        &view.running_action,
                        Some((extension_name, running_action))
                            if extension_name == &action_extension && running_action == &action_id
                    );
                    Button::new(format!("ext-action-{name}-{}", action.id))
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::XSmall)
                        .disabled(view.running_action.is_some())
                        .loading(running)
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_extension_action(&action_extension, &action_id, cx);
                        }))
                }))
                .child(Pill::new("已安装").tone(PillTone::Success))
        }));

    let store = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(
            view.store.is_empty() && view.store_error.is_none(),
            |list| {
                list.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child("官方目录暂时没有可安装的扩展"),
                )
            },
        )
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
        .when_some(view.pipeline_error.clone(), |page, error| {
            page.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.status.parked)
                    .child(format!(
                        "读取默认方案失败，建任务前的授权预检会跳过：{error}"
                    )),
            )
        })
        .child(section_with_error(
            "已安装",
            view.installed_error.clone(),
            installed,
            &theme,
        ))
        .when_some(view.action_result.clone(), |page, result| {
            let label = app
                .extensions
                .installed
                .iter()
                .find(|item| item.name == result.extension)
                .map(|item| item.label.clone())
                .unwrap_or_else(|| result.extension.clone());
            page.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .p(px(12.))
                    .rounded(theme.tokens.radius.md)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.surface)
                    .child(
                        div()
                            .text_size(px(12.))
                            .child(format!("{label} · {}", result.action_label)),
                    )
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(colors.muted_foreground)
                            .child(result.text.clone()),
                    )
                    .when_some(result.url.clone(), |block, url| {
                        block.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    Button::new("action-open")
                                        .variant(ButtonVariant::Outline)
                                        .size(ButtonSize::XSmall)
                                        .label("在浏览器打开")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.open_url(&url);
                                        })),
                                )
                                .child(
                                    Button::new("action-copy")
                                        .variant(ButtonVariant::Ghost)
                                        .size(ButtonSize::XSmall)
                                        .label("复制链接")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.copy_action_link(cx);
                                        })),
                                ),
                        )
                    }),
            )
        })
        .child(section_with_error(
            "官方目录",
            view.store_error.clone(),
            store,
            &theme,
        ))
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

/// 带错误说明的分区。
///
/// 官方目录与已安装列表是两条独立的数据线：一条失败只影响自己那一块，
/// 不能因为镜像不可用就让「已安装」也显示成空的。
fn section_with_error(
    title: &str,
    error: Option<String>,
    content: impl IntoElement,
    theme: &guyu_ui::GuyuTheme,
) -> impl IntoElement {
    let colors = theme.tokens.colors;

    div()
        .flex()
        .flex_col()
        .gap(px(10.))
        .child(div().text_size(px(14.)).child(title.to_owned()))
        .when_some(error, |section, error| {
            section.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.status.danger)
                    .child(error),
            )
        })
        .child(content)
        .when(title == "官方目录", |section| {
            section.child(
                div()
                    .text_size(px(10.5))
                    .text_color(colors.muted_foreground)
                    .child("目录为空时可用下面的离线安装"),
            )
        })
}

/// 浏览器端的空状态说明，避免整页只有一句禁用按钮。
#[allow(dead_code)]
fn browser_note() -> impl IntoElement {
    EmptyState::new("extensions-browser", "浏览器版没有本地文件系统")
        .description("离线安装需要在桌面端进行；在线安装两端都可用。")
}

//! 方案编排：宿主当前只支持一个默认方案的步骤顺序。
//!
//! 原型里的多方案、连接实例和步骤参数还没有宿主 API，这一页只做能真实保存的部分。

use gpui_kit::{
    AppContext as _, Context, ElementId, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    Window, div, point, prelude::FluentBuilder as _, px,
};
use guyu_ui::{ActiveTheme as _, Button, ButtonSize, ButtonVariant, EmptyState, TextField};

use super::super::state::{Route, StudioApp};

/// 拖拽中的方案步骤。
#[derive(Clone, Copy)]
struct StepDrag(usize);

/// 拖拽时跟随指针的小预览。
struct StepDragPreview;

impl Render for StepDragPreview {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.guyu_theme();
        div()
            .px(px(10.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.tokens.colors.border)
            .bg(theme.tokens.colors.surface)
            .text_size(px(11.5))
            .text_color(theme.tokens.colors.foreground)
            .child("移动方案步骤")
    }
}

/// 运行 / 方案子导航。
pub fn subnav(app: &StudioApp, cx: &mut Context<StudioApp>) -> impl IntoElement {
    let profiles = matches!(app.route, Route::Profiles);
    div()
        .flex()
        .gap(px(4.))
        .mb(px(18.))
        .child(
            Button::new("subnav-runs")
                .variant(if profiles {
                    ButtonVariant::Ghost
                } else {
                    ButtonVariant::Default
                })
                .size(ButtonSize::Small)
                .selected(!profiles)
                .label("运行记录")
                .accessibility_label("运行记录")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.navigate(Route::Runs, cx);
                    cx.notify();
                })),
        )
        .child(
            Button::new("subnav-profiles")
                .variant(if profiles {
                    ButtonVariant::Default
                } else {
                    ButtonVariant::Ghost
                })
                .size(ButtonSize::Small)
                .selected(profiles)
                .label("方案编排")
                .accessibility_label("方案编排")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.navigate(Route::Profiles, cx);
                    cx.notify();
                })),
        )
}

/// 渲染方案页。
pub fn render(
    app: &StudioApp,
    window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    if let Some(name) = app.profile.as_ref().map(|profile| profile.name.clone()) {
        let current = app.profile_name_input.read(cx).value().to_string();
        if current.is_empty() && !name.is_empty() {
            app.profile_name_input
                .update(cx, |state, cx| state.set_value(name, window, cx));
        }
    }

    let Some(profile) = app.profile.as_ref() else {
        return div()
            .flex()
            .flex_col()
            .w_full()
            .gap(px(18.))
            .px(px(40.))
            .py(px(32.))
            .child(subnav(app, cx))
            .child(
                EmptyState::new("profile-empty", "还没有读到宿主方案")
                    .description(
                        app.profile_error
                            .clone()
                            .unwrap_or_else(|| "连接宿主后，默认方案会出现在这里。".to_owned()),
                    )
                    .action(
                        Button::new("profile-reload")
                            .label("重新读取")
                            .accessibility_label("重新读取宿主方案")
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reload_extensions(cx);
                            })),
                    ),
            )
            .into_any_element();
    };

    let installed: Vec<(String, String)> = app
        .extensions
        .installed
        .iter()
        .map(|extension| (extension.name.clone(), extension.label.clone()))
        .collect();
    let label_of = |name: &str| {
        installed
            .iter()
            .find(|(extension, _)| extension == name)
            .map(|(_, label)| label.clone())
            .unwrap_or_else(|| name.to_owned())
    };

    let steps = profile
        .steps
        .iter()
        .enumerate()
        .map(|(index, step)| {
            let app_entity = cx.entity();
            let move_entity = cx.entity();
            let row = div()
                .id(ElementId::Name(format!("profile-step-{index}").into()))
                .role(gpui_kit::Role::Group)
                .aria_label(format!("方案第 {} 步", index + 1))
                .test_support()
                .on_drop::<StepDrag>(move |drag, _, cx| {
                    let from = drag.0;
                    app_entity.update(cx, |this, cx| {
                        this.move_profile_step_to(from, index);
                        this.profile_drop_target = None;
                        cx.notify();
                    });
                })
                .on_drag_move::<StepDrag>(move |event, window, cx| {
                    let pointer_y = event.event.position.y;
                    let viewport_height = window.viewport_size().height;
                    move_entity.update(cx, |this, cx| {
                        let offset = this.studio_scroll.offset();
                        let max = this.studio_scroll.max_offset();
                        let step = px(18.);
                        let next_y = if pointer_y < px(170.) && offset.y > px(0.) {
                            Some((offset.y - step).max(px(0.)))
                        } else if pointer_y > viewport_height - px(170.) && offset.y < max.y {
                            Some((offset.y + step).min(max.y))
                        } else {
                            None
                        };
                        if let Some(next_y) = next_y {
                            this.studio_scroll.set_offset(point(offset.x, next_y));
                            cx.notify();
                        }
                        if this.profile_drop_target != Some(index) {
                            this.profile_drop_target = Some(index);
                            cx.notify();
                        }
                    });
                })
                .flex()
                .w_full()
                .items_center()
                .gap(px(10.))
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(if app.profile_drop_target == Some(index) {
                    colors.foreground.opacity(0.24)
                } else {
                    colors.border
                })
                .bg(if app.profile_drop_target == Some(index) {
                    colors.secondary
                } else {
                    colors.surface
                })
                .px(px(12.))
                .py(px(10.))
                .child({
                    let drag_entity = cx.entity();
                    div()
                        .id(ElementId::Name(format!("profile-drag-{index}").into()))
                        .role(gpui_kit::Role::Group)
                        .aria_label(format!("拖动第 {} 步", index + 1))
                        .test_support()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(24.))
                        .h(px(32.))
                        .rounded(px(6.))
                        .hover(|style| style.bg(colors.secondary))
                        .cursor_grab()
                        .on_drag(StepDrag(index), move |_, _, _, cx| {
                            drag_entity.update(cx, |this, cx| {
                                this.profile_drop_target = None;
                                cx.notify();
                            });
                            cx.new(|_| StepDragPreview)
                        })
                        .text_size(px(12.))
                        .text_color(colors.muted_foreground)
                        .child("⋮⋮")
                })
                .child(
                    div()
                        .w(px(22.))
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{}", index + 1)),
                );

            let (title, detail) = match step {
                guyu_api::ProfileStep::Extension(name) => {
                    (label_of(name), format!("扩展 · {name}"))
                }
                guyu_api::ProfileStep::Merge { merge } => {
                    ("合并".to_owned(), format!("扩展 · {}", merge.join(" + ")))
                }
            };

            let is_merge = matches!(step, guyu_api::ProfileStep::Merge { .. });
            let last = index + 1 == profile.steps.len();

            row.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w(px(0.))
                    .child(div().text_size(px(12.5)).child(title))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(colors.muted_foreground)
                            .child(detail),
                    ),
            )
            .child(
                Button::new(format!("profile-up-{index}"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::XSmall)
                    .label("上移")
                    .accessibility_label(format!("上移第 {} 步", index + 1))
                    .disabled(index == 0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.move_profile_step(index, -1);
                        cx.notify();
                    })),
            )
            .child(
                Button::new(format!("profile-down-{index}"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::XSmall)
                    .label("下移")
                    .accessibility_label(format!("下移第 {} 步", index + 1))
                    .disabled(last)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.move_profile_step(index, 1);
                        cx.notify();
                    })),
            )
            .child(
                Button::new(format!("profile-remove-{index}"))
                    .variant(ButtonVariant::Ghost)
                    .size(ButtonSize::XSmall)
                    .label("移除")
                    .accessibility_label(format!("移除第 {} 步", index + 1))
                    .disabled(is_merge)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.remove_profile_step(index);
                        cx.notify();
                    })),
            )
            .into_any_element()
        })
        .collect::<Vec<_>>();

    let add_buttons = installed
        .iter()
        .filter(|(name, _)| {
            !profile.steps.iter().any(|step| {
                matches!(step, guyu_api::ProfileStep::Extension(existing) if existing == name)
            })
        })
        .map(|(name, label)| {
            let name = name.clone();
            Button::new(format!("profile-add-{name}"))
                .variant(ButtonVariant::Outline)
                .size(ButtonSize::XSmall)
                .label(format!("添加 {label}"))
                .accessibility_label(format!("添加步骤 {label}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.add_profile_step(name.clone());
                    cx.notify();
                }))
                .into_any_element()
        })
        .collect::<Vec<_>>();

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(18.))
        .px(px(40.))
        .py(px(32.))
        .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
            if this.profile_drop_target.take().is_some() {
                cx.notify();
            }
        }))
        .child(subnav(app, cx))
        .child(
            div()
                .flex()
                .w_full()
                .items_center()
                .gap(px(12.))
                .child(div().text_size(px(32.)).child("方案"))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child("宿主默认方案"),
                )
                .child(div().flex_1())
                .child(
                    Button::new("profile-save")
                        .variant(ButtonVariant::Default)
                        .size(ButtonSize::Small)
                        .label(if app.profile_saving {
                            "保存中…"
                        } else {
                            "保存方案"
                        })
                        .accessibility_label(if app.profile_saving {
                            "正在保存方案"
                        } else {
                            "保存方案"
                        })
                        .disabled(app.profile_saving)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.save_profile(cx);
                        })),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .w(px(320.))
                        .child(TextField::new("profile-name", &app.profile_name_input).aria_label("方案名")),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(colors.muted_foreground)
                        .child("宿主目前只支持单个默认方案。多方案、连接实例、步骤参数和拖拽排序还没有 API；顺序用上移/下移。"),
                ),
        )
        .when_some(app.profile_error.clone(), |page, error| {
            page.child(
                div()
                    .rounded(theme.tokens.radius.sm)
                    .border_1()
                    .border_color(colors.border)
                    .bg(colors.muted)
                    .px(px(12.))
                    .py(px(9.))
                    .text_size(px(11.5))
                    .text_color(theme.status.danger)
                    .child(error),
            )
        })
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(8.))
                .children(steps)
                .when(profile.steps.is_empty(), |list| {
                    list.child(
                        div()
                            .text_size(px(11.5))
                            .text_color(colors.muted_foreground)
                            .child("还没有步骤。从下面添加一个扩展。"),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(8.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child("添加步骤"),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap(px(6.))
                        .when(add_buttons.is_empty(), |row| {
                            row.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(colors.muted_foreground)
                                    .child("没有可添加的已安装扩展。"),
                            )
                        })
                        .children(add_buttons),
                ),
        )
        .into_any_element()
}

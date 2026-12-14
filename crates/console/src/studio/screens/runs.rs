//! 运行页：按状态分组的运行清单。点一行打开运行抽屉。
//!
//! 流水线阶段不再铺成一排泳道：大多数时候只有一两条运行在跑，泳道会留下大片
//! 空框，反而看不出「现在该处理什么」。这里按「需要处理 / 进行中 / 最近完成」
//! 分组，每一行都能一眼读到作品、集数、覆盖缺口和最近更新时间。

use gpui_kit::{
    AnyElement, Context, IntoElement, ParentElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use guyu_ui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, CardButton, EmptyState, Pill, PillTone,
    PosterTile,
};

use super::super::{
    model::{Run, RunStatus},
    state::StudioApp,
};
use super::profiles::subnav;

/// 渲染运行页。
pub fn render(
    app: &StudioApp,
    _window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let now = super::super::model::now_ms();

    let attention: Vec<&Run> = app
        .runs
        .iter()
        .filter(|run| {
            matches!(
                run.status,
                RunStatus::Parked | RunStatus::Failed | RunStatus::Partial
            )
        })
        .collect();
    let active: Vec<&Run> = app
        .runs
        .iter()
        .filter(|run| matches!(run.status, RunStatus::Queued | RunStatus::Running))
        .collect();
    let finished: Vec<&Run> = app
        .runs
        .iter()
        .filter(|run| matches!(run.status, RunStatus::Done))
        .collect();
    let total = app.runs.len();

    let mut sections: Vec<AnyElement> = Vec::new();
    if !attention.is_empty() {
        sections.push(section("需要处理", &attention, app, now, cx));
    }
    if !active.is_empty() {
        sections.push(section("进行中", &active, app, now, cx));
    }
    if !finished.is_empty() {
        sections.push(section("最近完成", &finished, app, now, cx));
    }

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(22.))
        .px(px(40.))
        .py(px(32.))
        .child(subnav(app, cx))
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(12.))
                .child(div().text_size(px(28.)).child("运行"))
                .child(
                    div()
                        .pb(px(4.))
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!(
                            "共 {total} 条 · {} 条进行中 · {} 条需要处理",
                            active.len(),
                            attention.len()
                        )),
                )
                .child(div().flex_1())
                .child(
                    Button::new("runs-refresh")
                        .variant(ButtonVariant::Ghost)
                        .size(ButtonSize::Small)
                        .label("刷新")
                        .accessibility_label("刷新运行记录")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.refresh_tasks(cx);
                        })),
                ),
        )
        .when(total == 0, |page| {
            page.child(
                EmptyState::new("runs-empty", "还没有运行记录")
                    .description("在媒体详情页选集点播后，这里会显示搜索、转存和入库进度。"),
            )
        })
        .children(sections)
}

/// 一个状态分组：标题、数量和行。
fn section(
    title: &'static str,
    runs: &[&Run],
    app: &StudioApp,
    now: i64,
    cx: &mut Context<StudioApp>,
) -> AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(12.5)).child(title))
                .child(
                    Pill::new(runs.len().to_string())
                        .tone(PillTone::Neutral)
                        .dot(false),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .rounded(theme.tokens.radius.md)
                .border_1()
                .border_color(colors.border)
                .bg(colors.surface)
                .overflow_hidden()
                .children(runs.iter().map(|run| run_row(run, app, now, cx))),
        )
        .into_any_element()
}

/// 一条运行。整行是按钮，键盘、指针和读屏走同一条激活路径。
fn run_row(run: &Run, app: &StudioApp, now: i64, cx: &mut Context<StudioApp>) -> AnyElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let run_id = run.id.clone();
    let title = app
        .media(&run.media_id)
        .map(|media| media.title.clone())
        .unwrap_or_else(|| run.title.clone());
    let detail = run.short_message();
    let coverage = if run.items.is_empty() {
        if run.candidates.is_empty() {
            "—".to_owned()
        } else {
            format!("{} 个候选", run.candidates.len())
        }
    } else {
        format!("{}/{} 集", run.done_episodes().len(), run.items.len())
    };
    let missing = run.missing_episodes();
    let missing_label = if missing.is_empty() {
        None
    } else {
        Some(format!("缺{}", run.season_episodes_label(&missing)))
    };
    let updated = run.updated_label(now);
    let progress = run.progress.min(100);
    let interrupted = matches!(run.status, RunStatus::Failed | RunStatus::Parked);
    let secondary = format!("{} · {}", run.season_label(), run.episode_label());
    let accessible = format!(
        "查看运行 {title} · {secondary} · {} · {}",
        run.status.label(),
        run.coverage_label()
    );
    let label = if detail.is_empty() {
        secondary.clone()
    } else {
        format!("{secondary} · {detail}")
    };

    CardButton::new(format!("run-row-{}", run.id), accessible)
        .description(label)
        .hover_background(colors.secondary)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.overlay = super::super::state::Overlay::RunDrawer(run_id.clone());
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(16.))
                .w_full()
                .px(px(16.))
                .py(px(12.))
                .child(
                    div().flex_none().child(
                        PosterTile::new(title.clone(), 32.).radius(6.).poster_opt(
                            app.media(&run.media_id)
                                .and_then(|media| media.poster_url.clone()),
                        ),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().text_size(px(13.5)).text_ellipsis().child(title))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .min_w(px(0.))
                                .text_size(px(10.5))
                                .text_color(colors.muted_foreground)
                                .child(secondary)
                                .when(!detail.is_empty(), |line| {
                                    line.child(div().flex_none().child("·")).child(
                                        div().flex_1().min_w(px(0.)).text_ellipsis().child(detail),
                                    )
                                }),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .w(px(82.))
                        .child(super::super::shell::run_pill(run.status)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .items_end()
                        .gap(px(2.))
                        .w(px(132.))
                        .child(div().text_size(px(11.5)).child(coverage))
                        .when_some(missing_label, |cell, text| {
                            cell.child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(theme.status.danger)
                                    .child(text),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .flex_none()
                        .w(px(132.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .text_size(px(10.))
                                .text_color(colors.muted_foreground)
                                .child(if run.step_label.is_empty() {
                                    run.status.label().to_owned()
                                } else {
                                    run.step_label.clone()
                                })
                                .child(if interrupted {
                                    "未完成".to_owned()
                                } else {
                                    format!("{progress}%")
                                }),
                        )
                        .when(!interrupted, |column| {
                            column.child(
                                div()
                                    .h(px(3.))
                                    .w_full()
                                    .rounded_full()
                                    .bg(colors.secondary)
                                    .child(
                                        div()
                                            .h_full()
                                            .w(gpui_kit::relative(progress as f32 / 100.))
                                            .rounded_full()
                                            .bg(status_color(&theme, run.status)),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_none()
                        .w(px(76.))
                        .text_size(px(10.5))
                        .text_color(colors.muted_foreground)
                        .text_ellipsis()
                        .child(updated),
                ),
        )
        .into_any_element()
}

fn status_color(theme: &guyu_ui::GuyuTheme, status: RunStatus) -> gpui_kit::Hsla {
    match status {
        RunStatus::Queued => theme.status.queued,
        RunStatus::Running => theme.status.running,
        RunStatus::Parked => theme.status.parked,
        RunStatus::Done => theme.status.success,
        RunStatus::Partial => theme.status.parked,
        RunStatus::Failed => theme.status.danger,
    }
}

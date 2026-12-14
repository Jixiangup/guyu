//! 搜索页：数据源命中结果的完整列表，按作品结构类型分组。

use gpui_kit::{
    AnyElement, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use guyu_ui::{
    ActiveTheme as _, Button, ButtonSize, ButtonVariant, CardButton, EmptyState, Heading, Pill,
    PillTone, PosterTile, Spinner, SpinnerSize, TextField,
};

use super::super::{
    model::LibraryFilter,
    state::{SearchGroup, SearchItem, SearchState, StudioApp},
};

/// 渲染搜索页。
pub fn render(
    app: &StudioApp,
    _window: &mut Window,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;
    let groups = app.search_groups();
    let result_count: usize = groups.iter().map(SearchGroup::count).sum();
    let query_empty = app.query.trim().is_empty();

    let header = div()
        .flex()
        .items_center()
        .gap(px(12.))
        .child(
            div()
                .id("search-title")
                .role(gpui_kit::Role::Heading)
                .aria_label("搜索")
                .test_support()
                .text_size(px(32.))
                .child("搜索"),
        )
        .when(
            !query_empty && matches!(app.search, SearchState::Ready(_)),
            |row| {
                row.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{result_count} 个结果")),
                )
            },
        );

    let filters =
        div()
            .flex()
            .flex_wrap()
            .gap(px(6.))
            .children(LibraryFilter::ALL.into_iter().map(|filter| {
                let selected = app.search_filter == filter;
                let label = filter.label();
                // 选中态除底色外还要有语义：基础按钮的 selected 只改样式，不暴露
                // aria_selected，因此把「已选中」写进可访问名，读屏才听得出当前筛选。
                let accessible_label = if selected {
                    format!("{label}，已选中")
                } else {
                    label.to_owned()
                };
                Button::new(format!("search-filter-{}", filter.id()))
                    .variant(if selected {
                        ButtonVariant::Default
                    } else {
                        ButtonVariant::Ghost
                    })
                    .size(ButtonSize::Small)
                    .selected(selected)
                    .label(label)
                    .accessibility_label(accessible_label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_search_filter(filter, cx);
                    }))
            }));

    // 输入区限宽：搜索框横贯整屏时，输入的字离焦点太远，扫读也难。
    let controls = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .max_w(px(760.))
        .child(
            div()
                .text_size(px(11.5))
                .text_color(colors.muted_foreground)
                .child("搜索数据源"),
        )
        .child(
            TextField::new("search-page-field", &app.search_input)
                .height(48.)
                .aria_label("搜索数据源"),
        )
        .child(filters)
        .children(search_status(app, &groups, cx));

    let mut children: Vec<AnyElement> = Vec::new();
    let mut start_index = 0;
    let selected_index = app
        .search_index
        .min(app.search_page_items().len().saturating_sub(1));
    for group in &groups {
        children.push(group_section(
            group,
            start_index,
            selected_index,
            &theme,
            cx,
        ));
        start_index += group.count();
    }
    let sections = div().flex().flex_col().gap(px(24.)).children(children);

    let body: AnyElement = if query_empty {
        EmptyState::new("search-page-idle", "输入片名开始搜索")
            .description(
                "搜索会先查片库，再查数据源；结果按剧集与电影分组，动画与综艺标注在作品信息里。",
            )
            .into_any_element()
    } else {
        sections.into_any_element()
    };

    div()
        .flex()
        .flex_col()
        .gap(px(24.))
        .px(px(40.))
        .py(px(34.))
        .child(header)
        .child(controls)
        .child(body)
        .child(
            div()
                .text_size(px(11.))
                .text_color(colors.muted_foreground)
                .child("↑↓ 选择 · Enter 打开或加入媒体库 · Esc 回剧场"),
        )
}

/// 查询状态与下一步：加载中、空结果、失败都要在搜索控件旁边说清楚。
fn search_status(
    app: &StudioApp,
    groups: &[SearchGroup],
    cx: &mut Context<StudioApp>,
) -> Option<AnyElement> {
    let theme = cx.guyu_theme();
    let colors = theme.tokens.colors;

    let content: AnyElement = match &app.search {
        // 输入框空着时页面主体已经给了开始提示，不再叠一条状态。
        SearchState::Idle if app.query.trim().is_empty() => return None,
        SearchState::Idle => status_line(
            "还不能搜索：先连接宿主，再输入片名。",
            colors.muted_foreground,
        ),
        SearchState::Loading => div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(Spinner::new("search-page-spinner").size(SpinnerSize::Small))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(colors.muted_foreground)
                    // 说明结果会以什么形状出现，等待期间用户就知道该看哪里。
                    .child("正在查询数据源…，完成后会按剧集和电影分组"),
            )
            .into_any_element(),
        SearchState::Failed(message) => div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(theme.status.danger)
                    .child(format!("数据源查询失败：{message}")),
            )
            .child(
                Button::new("search-page-retry")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Small)
                    .label("重试")
                    .accessibility_label("重试搜索")
                    .on_click(cx.listener(|this, _, _, cx| this.schedule_search(cx))),
            )
            .into_any_element(),
        // 数据源没有新结果时，片库命中已经作为结果行显示在下面，别再让人以为页面是空的。
        SearchState::Ready(items) if items.is_empty() => status_line(
            if groups.is_empty() {
                "数据源没有匹配到作品，换个关键词再试一次。"
            } else {
                "数据源没有匹配到新作品；片库里已有的结果显示在下面。"
            },
            colors.muted_foreground,
        ),
        // 数据源有结果，但当前类型筛选把它们都排除了：给出回到「全部」的下一步。
        SearchState::Ready(_) if groups.is_empty() => div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(12.))
                    .text_color(colors.muted_foreground)
                    .child(format!(
                        "当前筛选（{}）下没有结果。",
                        app.search_filter.label()
                    )),
            )
            .child(
                Button::new("search-page-show-all")
                    .variant(ButtonVariant::Outline)
                    .size(ButtonSize::Small)
                    .label("查看全部")
                    .accessibility_label("查看全部类型的结果")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.set_search_filter(LibraryFilter::All, cx);
                    })),
            )
            .into_any_element(),
        SearchState::Ready(_) => return None,
    };

    Some(
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(24.))
            .child(content)
            .into_any_element(),
    )
}

/// 一行状态文字。
fn status_line(text: impl Into<gpui_kit::SharedString>, color: gpui_kit::Hsla) -> AnyElement {
    div()
        .text_size(px(12.))
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

/// 一个结构类型分组：组标题带数量，列表有可访问名。
fn group_section(
    group: &SearchGroup,
    start_index: usize,
    selected_index: usize,
    theme: &guyu_ui::GuyuTheme,
    cx: &mut Context<StudioApp>,
) -> AnyElement {
    let colors = theme.tokens.colors;
    let heading_id = format!("search-group-{}-title", group.id());
    let rows: Vec<AnyElement> = group
        .items
        .iter()
        .enumerate()
        .map(|(offset, item)| {
            let index = start_index + offset;
            result_row(item, index, index == selected_index, theme, cx).into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(Heading::section(heading_id, group.label()))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(colors.muted_foreground)
                        .child(format!("{} 部", group.count())),
                ),
        )
        .child(
            div()
                .id(format!("search-group-{}", group.id()))
                // 分组语义用列表名表达：读屏进入这一组时能听到「剧集结果」。
                .role(gpui_kit::Role::List)
                .aria_label(format!("{}结果", group.label()))
                .test_support()
                .flex()
                .flex_col()
                .gap(px(4.))
                .children(rows),
        )
        .into_any_element()
}

/// 一部作品的结果行：海报、标题、副标题、一行简介与入库状态。
fn result_row(
    item: &SearchItem,
    index: usize,
    selected: bool,
    theme: &guyu_ui::GuyuTheme,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let colors = theme.tokens.colors;
    let title = item.title().to_owned();
    let subtitle = item.subtitle().to_owned();
    let overview = item
        .overview()
        .map(|text| clip_overview(text.trim(), 90))
        .filter(|text| !text.is_empty());
    let (badge, tone) = match item {
        // 片库条目已经是剧场里的作品，和数据源里还没入库的作品要在同一行里分开。
        SearchItem::Open { .. } => ("在剧场", PillTone::Success),
        SearchItem::Found { .. } => ("未加入", PillTone::Neutral),
    };
    let poster_url = item.poster_url().map(str::to_owned);

    // 用真按钮承载整行：指针点击、Tab 与 Enter 激活走同一条路径。
    CardButton::new(item.element_id(), item.accessible_label())
        .selected(selected)
        .on_click(cx.listener(move |this, _, window, cx| {
            this.activate_search_item(index, window, cx);
        }))
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .w_full()
                .px(px(12.))
                .py(px(8.))
                .rounded(theme.tokens.radius.md)
                // 选中态用背景 + 左侧竖条两路表达，不只靠颜色。
                .bg(if selected {
                    colors.secondary
                } else {
                    colors.background.alpha(0.)
                })
                .border_l_2()
                .border_color(if selected {
                    theme.status.accent
                } else {
                    theme.status.accent.alpha(0.)
                })
                .child(
                    PosterTile::new(title.clone(), 40.)
                        .radius(6.)
                        .poster_opt(poster_url),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(3.))
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(13.)).child(title))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(colors.muted_foreground)
                                .child(subtitle),
                        )
                        .when_some(overview, |column, text| {
                            column.child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(colors.muted_foreground)
                                    .child(text),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .pt(px(1.))
                        .child(Pill::new(badge).tone(tone)),
                ),
        )
}

/// 简介截断成一行：长简介会把行高撑开，列表就不再是等高的可扫描列表。
fn clip_overview(text: &str, max_chars: usize) -> String {
    let mut clipped: String = text.chars().take(max_chars).collect();
    if text.chars().count() > max_chars {
        clipped.push('…');
    }
    clipped
}

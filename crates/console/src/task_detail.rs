//! 单个任务的详情视图，供工作台标签页使用。
//!
//! 视图只读取宿主已经提供的 [`TaskRow`]：任务内容、分集与候选都来自真实接口，
//! 客户端拿不到的字段（如任务方案名、产物路径）不在这里伪造。标签页刷新时调用
//! [`TaskDetail::refresh`]，外部事件则通过 [`TaskDetail::apply_row`] 合入。

use std::rc::Rc;

use crate::workbench::{
    state::parse_episodes_input,
    theme::{FONT_BODY, FONT_META, FONT_SMALL, FONT_TINY, WorkbenchTheme},
    transfer::transfer_strip,
};
use gpui_kit::{
    AnyElement, AppContext as _, AsyncApp, ClipboardItem, Context, Entity, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, StyledImage as _, Task, Window,
    assets::IconName as AssetIconName,
    component::{
        ActiveTheme as _, Disableable as _, Icon, IconName, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        input::{Input, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use guyu_api::{
    Candidate, ItemStatus, MediaKind, MetadataStatus, RunStatus, TaskRow, TransferInfo,
    UpdateTaskRequest,
};
use guyu_client::Client;
use time::{OffsetDateTime, UtcOffset};

#[derive(Clone, PartialEq, Eq)]
enum DetailCommand {
    Cancel,
    Retry,
    Confirm(String),
    Start,
    Unqueue,
    RevertToDraft,
    Copy,
    RefreshMetadata,
}

/// 草稿编辑面板的表单状态。
struct DraftEditor {
    title: Entity<InputState>,
    season: Entity<InputState>,
    episodes: Entity<InputState>,
    share_url: Entity<InputState>,
    profile: Entity<InputState>,
    kind: MediaKind,
    saving: bool,
    error: Option<String>,
}

/// 一个任务标签页的详情视图。
#[allow(
    clippy::type_complexity,
    reason = "显示活动的回调类型由工作台外壳约定，本模块不能收窄"
)]
pub(crate) struct TaskDetail {
    client: Client,
    task_id: String,
    row: Option<TaskRow>,
    /// 最近一条属于本任务的传输采样；任务结束后清空，进度条只在传输时出现。
    transfer: Option<TransferInfo>,
    loading: bool,
    load_error: Option<String>,
    action_error: Option<String>,
    pending: Option<DetailCommand>,
    confirming_cancel: bool,
    copied: bool,
    draft_editor: Option<DraftEditor>,
    confirming_delete: bool,
    notice: Option<String>,
    refresh_task: Option<Task<()>>,
    operation: Option<Task<()>>,
    on_show_activity: Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>,
}

impl TaskDetail {
    #[allow(
        clippy::type_complexity,
        reason = "显示活动的回调类型由工作台外壳约定，本模块不能收窄"
    )]
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        client: Client,
        task_id: String,
        on_show_activity: Rc<dyn Fn(&mut Window, &mut gpui_kit::App)>,
    ) -> Self {
        let mut detail = Self {
            client,
            task_id,
            row: None,
            transfer: None,
            loading: false,
            load_error: None,
            action_error: None,
            pending: None,
            confirming_cancel: false,
            copied: false,
            draft_editor: None,
            confirming_delete: false,
            notice: None,
            refresh_task: None,
            operation: None,
            on_show_activity,
        };
        detail.refresh(window, cx);
        detail
    }

    #[allow(dead_code)]
    pub(crate) fn task_id(&self) -> &str {
        &self.task_id
    }

    pub(crate) fn apply_row(&mut self, row: TaskRow, cx: &mut Context<Self>) {
        if row.id != self.task_id {
            return;
        }
        if let Some(current) = &self.row
            && row.updated_at <= current.updated_at
        {
            return;
        }

        self.loading = false;
        self.load_error = None;
        if row.status.is_terminal() {
            self.confirming_cancel = false;
            self.transfer = None;
        }
        if !row.actions.edit {
            self.draft_editor = None;
        }
        self.row = Some(row);
        cx.notify();
    }

    /// 合入本任务最近一次传输采样；`None` 表示任务当前不在传输。
    ///
    /// 采样只用于详情页实时进度条，不写入任务行，也不改任务状态。
    pub(crate) fn apply_transfer(
        &mut self,
        transfer: Option<TransferInfo>,
        cx: &mut Context<Self>,
    ) {
        if self.transfer == transfer {
            return;
        }
        self.transfer = transfer;
        cx.notify();
    }

    #[allow(dead_code)]
    pub(crate) fn row(&self) -> Option<&TaskRow> {
        self.row.as_ref()
    }

    pub(crate) fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let task_id = self.task_id.clone();
        self.loading = true;
        self.load_error = None;
        cx.notify();

        self.refresh_task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client.get_task(&task_id).await;
            if let Err(error) = view.update_in(cx, |view, _window, cx| match result {
                Ok(row) => view.apply_row(row, cx),
                Err(error) => {
                    view.loading = false;
                    view.load_error = Some(error.to_string());
                    cx.notify();
                }
            }) {
                tracing::debug!(%error, "任务详情读取结果到达时视图已关闭");
            }
        }));
    }

    fn run_command(&mut self, command: DetailCommand, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }

        let client = self.client.clone();
        let task_id = self.task_id.clone();
        self.pending = Some(command.clone());
        self.action_error = None;
        cx.notify();

        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let copied = matches!(command, DetailCommand::Copy);
            let result = match &command {
                DetailCommand::Cancel => client.cancel_task(&task_id).await,
                DetailCommand::Retry => client.retry_task(&task_id).await,
                DetailCommand::Confirm(candidate_id) => {
                    client.confirm_candidate(&task_id, candidate_id).await
                }
                DetailCommand::Start => client.start_task(&task_id).await,
                DetailCommand::Unqueue => client.unqueue_task(&task_id).await,
                DetailCommand::RevertToDraft => client.revert_to_draft(&task_id).await,
                DetailCommand::RefreshMetadata => client.refresh_metadata(&task_id).await,
                DetailCommand::Copy => client.copy_task(&task_id).await,
            };
            if let Err(error) = view.update(cx, |view, cx| {
                match result {
                    // 复制得到的是另一条任务：只提示新草稿 ID，不覆盖当前页面。
                    Ok(row) if copied => {
                        view.notice = Some(format!("已复制为草稿，新任务 {}", row.id));
                        view.action_error = None;
                    }
                    Ok(row) => {
                        view.notice = None;
                        view.apply_row(row, cx);
                    }
                    Err(error) => view.action_error = Some(error.to_string()),
                }
                view.pending = None;
                cx.notify();
            }) {
                tracing::debug!(%error, "任务操作结果到达时详情视图已关闭");
            }
        }));
    }

    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.row.as_ref() else {
            return;
        };
        let episodes = format_episodes(&row.episodes);
        let editor = DraftEditor {
            title: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(row.title.clone())
                    .placeholder("片名")
            }),
            episodes: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(episodes)
                    .placeholder("选填，如 203 或 1-5,7")
            }),
            season: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(
                        row.season
                            .map(|season| season.to_string())
                            .unwrap_or_default(),
                    )
                    .placeholder("选填，如 7")
            }),
            share_url: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(row.share_url.clone().unwrap_or_default())
                    .placeholder("选填，跳过搜索")
            }),
            profile: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(row.profile.clone())
                    .placeholder("方案名，留空保持当前方案")
            }),
            kind: row.kind,
            saving: false,
            error: None,
        };
        self.draft_editor = Some(editor);
        self.action_error = None;
        self.notice = None;
        cx.notify();
    }

    fn submit_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.draft_editor.as_mut() else {
            return;
        };
        if editor.saving {
            return;
        }
        let title = editor.title.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().count() > 200 {
            editor.error = Some("请输入 1 到 200 个字符的片名。".to_owned());
            cx.notify();
            return;
        }
        let episodes = match parse_episodes_input(&editor.episodes.read(cx).value()) {
            Ok(episodes) => episodes,
            Err(error) => {
                editor.error = Some(error);
                cx.notify();
                return;
            }
        };
        let season =
            match crate::workbench::state::parse_season_input(&editor.season.read(cx).value()) {
                Ok(season) => season,
                Err(error) => {
                    editor.error = Some(error);
                    cx.notify();
                    return;
                }
            };
        let share_url = editor.share_url.read(cx).value().trim().to_owned();
        let profile = editor.profile.read(cx).value().trim().to_owned();
        let kind = editor.kind;
        let patch = UpdateTaskRequest {
            title: Some(title),
            kind: Some(kind),
            episodes: Some(episodes.clone()),
            season: Some(season),
            profile: (!profile.is_empty()).then_some(profile),
            decision_strategy: None,
            share_url: Some(share_url),
            decision_params: None,
            force: None,
        };
        editor.saving = true;
        editor.error = None;

        let client = self.client.clone();
        let task_id = self.task_id.clone();
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.update_task(&task_id, &patch).await;
            if let Err(error) = view.update(cx, |view, cx| {
                match result {
                    Ok(row) => {
                        view.draft_editor = None;
                        view.notice = Some("草稿已保存。".to_owned());
                        view.apply_row(row, cx);
                    }
                    Err(error) => {
                        if let Some(editor) = view.draft_editor.as_mut() {
                            editor.saving = false;
                            editor.error = Some(error.to_string());
                        }
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "草稿保存结果到达时视图已关闭");
            }
        }));
        cx.notify();
    }

    fn delete_draft(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        let client = self.client.clone();
        let task_id = self.task_id.clone();
        self.pending = Some(DetailCommand::Cancel);
        self.action_error = None;
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.delete_task(&task_id).await;
            if let Err(error) = view.update(cx, |view, cx| {
                match result {
                    Ok(()) => {
                        view.row = None;
                        view.draft_editor = None;
                        view.confirming_delete = false;
                        view.loading = false;
                        view.load_error = Some("任务已删除".to_owned());
                    }
                    Err(error) => view.action_error = Some(error.to_string()),
                }
                view.pending = None;
                cx.notify();
            }) {
                tracing::debug!(%error, "删除任务结果到达时详情视图已关闭");
            }
        }));
        cx.notify();
    }

    fn render_delete_confirmation(&self, theme: WorkbenchTheme, cx: &Context<Self>) -> AnyElement {
        let busy = self.pending.is_some();
        v_flex()
            .w_full()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.failed_border)
            .bg(theme.failed_soft)
            .child(
                div()
                    .text_size(FONT_BODY)
                    .font_semibold()
                    .text_color(theme.fg)
                    .child("删除这条草稿？"),
            )
            .child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.fg_2)
                    .child("只删除任务记录，已经下载或发布的文件不会被删除。"),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        Button::new("task-detail-delete-cancel")
                            .ghost()
                            .xsmall()
                            .label("取消")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.confirming_delete = false;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("task-detail-delete-confirm")
                            .danger()
                            .xsmall()
                            .label("删除草稿")
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| view.delete_draft(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_editor(&self, theme: WorkbenchTheme, cx: &Context<Self>) -> AnyElement {
        let Some(editor) = self.draft_editor.as_ref() else {
            return div().into_any_element();
        };
        let busy = editor.saving;
        let kinds = [
            MediaKind::Tv,
            MediaKind::Movie,
            MediaKind::Anime,
            MediaKind::Variety,
        ];
        let mut kind_buttons = Vec::new();
        for kind in kinds {
            let selected = editor.kind == kind;
            let mut button = Button::new(SharedString::from(format!(
                "draft-kind-{}",
                media_kind_label(kind)
            )))
            .xsmall()
            .label(media_kind_label(kind));
            button = if selected {
                button.primary()
            } else {
                button.outline()
            };
            kind_buttons.push(button.on_click(cx.listener(move |view, _, _, cx| {
                if let Some(editor) = view.draft_editor.as_mut() {
                    editor.kind = kind;
                }
                cx.notify();
            })));
        }
        v_flex()
            .w_full()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.surface_2)
            .child(section_head(
                theme,
                "编辑草稿",
                Some("只有草稿能改执行参数".to_owned()),
            ))
            .child(Input::new(&editor.title).id("draft-title").small())
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(FONT_TINY)
                            .text_color(theme.muted)
                            .child("媒体类型"),
                    )
                    .child(h_flex().gap(px(6.)).children(kind_buttons)),
            )
            .child(Input::new(&editor.season).id("draft-season").small())
            .child(Input::new(&editor.episodes).id("draft-episodes").small())
            .child(Input::new(&editor.share_url).id("draft-share").small())
            .child(Input::new(&editor.profile).id("draft-profile").small())
            .children(editor.error.clone().map(|error| {
                div()
                    .text_size(FONT_META)
                    .text_color(theme.failed)
                    .child(error)
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(6.))
                    .child(
                        Button::new("draft-cancel")
                            .ghost()
                            .xsmall()
                            .label("收起")
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.draft_editor = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("draft-save")
                            .primary()
                            .xsmall()
                            .label(if busy { "保存中…" } else { "保存草稿" })
                            .disabled(busy)
                            .on_click(cx.listener(|view, _, _, cx| view.submit_editor(cx))),
                    ),
            )
            .into_any_element()
    }

    fn render_metadata(
        &self,
        row: &TaskRow,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> AnyElement {
        let busy = self.pending.is_some();
        let status = row.metadata.as_ref().map(|metadata| metadata.status);
        let (status_text, status_color) = match status {
            None | Some(MetadataStatus::Idle) => ("尚未查询元数据".to_string(), theme.muted),
            Some(MetadataStatus::Loading) => ("正在查询真实元数据…".to_string(), theme.primary),
            Some(MetadataStatus::Matched) => ("已匹配".to_string(), theme.done),
            Some(MetadataStatus::NoMatch) => ("没有匹配到结果".to_string(), theme.parked),
            Some(MetadataStatus::NoExtension) => (
                "未安装可用的元数据扩展（安装 metadata-tmdb 后重新查询）".to_string(),
                theme.parked,
            ),
            Some(MetadataStatus::Failed) => ("查询失败".to_string(), theme.failed),
        };
        let mut body = v_flex()
            .w_full()
            .gap(px(8.))
            .pt(px(12.))
            .border_t_1()
            .border_color(theme.border_soft);
        body = body.child(section_head(theme, "媒体元数据", Some(status_text.clone())));
        if let Some(metadata) = row.metadata.as_ref() {
            if let Some(error) = metadata.error.clone() {
                body = body.child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.failed)
                        .child(error),
                );
            }
            if metadata.is_matched() {
                let mut details = Vec::new();
                if !metadata.matched_title.is_empty() && metadata.matched_title != row.title {
                    details.push(("匹配标题", metadata.matched_title.clone()));
                }
                if let Some(year) = metadata.year {
                    details.push(("年份", year.to_string()));
                }
                if !metadata.source.is_empty() {
                    details.push(("来源", format!("{} {}", metadata.source, metadata.media_id)));
                }
                let overview = metadata.overview.clone();
                body = body.child(
                    h_flex()
                        .items_start()
                        .gap(px(12.))
                        .when_some(metadata.poster_url.clone(), |el, poster| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(92.))
                                    .h(px(132.))
                                    .rounded(px(6.))
                                    .overflow_hidden()
                                    .bg(theme.surface_3)
                                    .child(
                                        gpui_kit::img(poster)
                                            .object_fit(gpui_kit::ObjectFit::Cover)
                                            .w_full()
                                            .h_full()
                                            .with_fallback(|| {
                                                Icon::new(AssetIconName::Film)
                                                    .size(px(20.))
                                                    .into_any_element()
                                            }),
                                    ),
                            )
                        })
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap(px(5.))
                                .text_size(FONT_META)
                                .text_color(theme.muted)
                                .children(details.into_iter().map(|(label, value)| {
                                    h_flex()
                                        .gap(px(6.))
                                        .child(div().text_color(theme.muted_2).child(label))
                                        .child(div().min_w_0().child(value))
                                        .into_any_element()
                                }))
                                .children(overview.filter(|text| !text.is_empty()).map(|text| {
                                    div()
                                        .mt(px(2.))
                                        .text_size(FONT_SMALL)
                                        .text_color(theme.fg_2)
                                        .child(text)
                                })),
                        ),
                );
            }
        }
        body = body.child(
            h_flex().gap(px(6.)).child(
                Button::new("task-detail-metadata-refresh")
                    .outline()
                    .xsmall()
                    .label(if status == Some(MetadataStatus::Loading) {
                        "查询中…"
                    } else {
                        "重新查询元数据"
                    })
                    .disabled(busy || status == Some(MetadataStatus::Loading))
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.run_command(DetailCommand::RefreshMetadata, cx)
                    })),
            ),
        );
        let _ = status_color;
        body.into_any_element()
    }

    fn render_loaded(&self, cx: &Context<Self>) -> AnyElement {
        let Some(row) = self.row.as_ref() else {
            return self.render_unavailable(cx);
        };
        let theme = WorkbenchTheme::get(cx);
        let transfer = self
            .transfer
            .as_ref()
            .filter(|_| !row.status.is_terminal())
            .map(|info| {
                div().w_full().min_w_0().pt(px(12.)).child(
                    div()
                        .w_full()
                        .min_w_0()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(theme.border)
                        .overflow_hidden()
                        .child(transfer_strip(
                            info,
                            theme,
                            mono_font(cx),
                            "task-detail-transfer",
                        )),
                )
            });
        let mut content = v_flex()
            .w_full()
            .min_w_0()
            .child(self.render_header(row, theme, cx))
            .children(transfer)
            .children(self.render_status(theme))
            .child(self.render_summary(row, theme, cx))
            .children(self.notice.clone().map(|notice| {
                div()
                    .text_size(FONT_META)
                    .text_color(theme.done)
                    .child(notice)
            }))
            .child(self.render_metadata(row, theme, cx))
            .child(self.render_editor(theme, cx))
            .children(self.render_failure(row, theme, cx))
            .children(self.render_candidates(row, theme, cx))
            .child(self.render_items(row, theme))
            .child(self.render_activity(row, theme, cx));
        if self.confirming_cancel {
            content = content.child(self.render_cancel_confirmation(theme, cx));
        }
        if self.confirming_delete {
            content = content.child(self.render_delete_confirmation(theme, cx));
        }
        content.into_any_element()
    }

    fn render_unavailable(&self, cx: &Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let mut content = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(10.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_semibold()
                    .text_color(theme.fg)
                    .child("任务详情"),
            )
            .child(
                div()
                    .text_size(FONT_SMALL)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_color(theme.muted)
                    .child(format!("任务 ID：{}", self.task_id)),
            );
        if self.loading {
            content = content.child(section_note(theme, "正在读取任务…"));
        }
        if let Some(error) = &self.load_error {
            content = content.child(error_alert(theme, "无法读取任务", error.clone(), ""));
        }
        if !self.loading && self.load_error.is_none() {
            content = content.child(section_note(theme, "没有可显示的任务内容。"));
        }
        content
            .child(
                h_flex().gap(px(6.)).child(
                    Button::new("task-detail-reload")
                        .outline()
                        .xsmall()
                        .label("重新读取")
                        .on_click(cx.listener(|view, _, window, cx| view.refresh(window, cx))),
                ),
            )
            .into_any_element()
    }

    fn render_status(&self, theme: WorkbenchTheme) -> Vec<AnyElement> {
        let mut status = Vec::new();
        if self.loading {
            status.push(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_size(FONT_SMALL)
                    .text_color(theme.muted)
                    .child(Icon::new(IconName::LoaderCircle).size(px(12.)))
                    .child("正在刷新任务…")
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.load_error {
            status.push(
                error_alert(theme, "无法刷新任务，当前内容可能已过期", error.clone(), "")
                    .into_any_element(),
            );
        }
        if let Some(error) = &self.action_error {
            status.push(error_alert(theme, "操作未完成", error.clone(), "").into_any_element());
        }
        status
    }

    fn render_header(
        &self,
        row: &TaskRow,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let busy = self.pending.is_some();
        let task_id = &self.task_id;
        h_flex()
            .w_full()
            .min_w_0()
            .items_start()
            .gap(px(8.))
            .pb(px(14.))
            .border_b_1()
            .border_color(theme.border_soft)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(7.))
                    .child(
                        h_flex()
                            .min_w_0()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(17.))
                                    .font_semibold()
                                    .text_color(theme.fg)
                                    .child(row.title.clone()),
                            )
                            .child(div().flex_1()),
                    )
                    .child(self.render_meta(row, theme)),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .items_center()
                    .gap(px(5.))
                    .child(
                        Button::new(SharedString::from(format!("task-detail-copy/{task_id}")))
                            .ghost()
                            .xsmall()
                            .label("复制任务 ID")
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(
                                    view.task_id.clone(),
                                ));
                                view.copied = true;
                                cx.notify();
                            })),
                    )
                    .when(row.actions.start, |this| {
                        this.child(
                            Button::new(SharedString::from(format!("task-detail-start/{task_id}")))
                                .primary()
                                .xsmall()
                                .label("开始任务")
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    view.run_command(DetailCommand::Start, cx)
                                })),
                        )
                    })
                    .when(row.actions.edit, |this| {
                        let open = self.draft_editor.is_some();
                        this.child(
                            Button::new(SharedString::from(format!("task-detail-edit/{task_id}")))
                                .outline()
                                .xsmall()
                                .label(if open { "收起编辑" } else { "编辑草稿" })
                                .disabled(busy)
                                .on_click(cx.listener(|view, _, window, cx| {
                                    if view.draft_editor.is_some() {
                                        view.draft_editor = None;
                                        cx.notify();
                                    } else {
                                        view.open_editor(window, cx);
                                    }
                                })),
                        )
                    })
                    .when(row.actions.unqueue, |this| {
                        this.child(
                            Button::new(SharedString::from(format!(
                                "task-detail-unqueue/{task_id}"
                            )))
                            .outline()
                            .xsmall()
                            .label("取消排队")
                            .disabled(busy)
                            .on_click(cx.listener(
                                |view, _, _, cx| view.run_command(DetailCommand::Unqueue, cx),
                            )),
                        )
                    })
                    .when(row.actions.revert_to_draft, |this| {
                        this.child(
                            Button::new(SharedString::from(format!(
                                "task-detail-revert/{task_id}"
                            )))
                            .outline()
                            .xsmall()
                            .label("转回草稿")
                            .disabled(busy)
                            .on_click(cx.listener(
                                |view, _, _, cx| view.run_command(DetailCommand::RevertToDraft, cx),
                            )),
                        )
                    })
                    .when(row.actions.copy, |this| {
                        this.child(
                            Button::new(SharedString::from(format!(
                                "task-detail-copy-draft/{task_id}"
                            )))
                            .ghost()
                            .xsmall()
                            .label("复制为草稿")
                            .disabled(busy)
                            .on_click(cx.listener(
                                |view, _, _, cx| view.run_command(DetailCommand::Copy, cx),
                            )),
                        )
                    })
                    .when(row.actions.edit && !self.confirming_delete, |this| {
                        this.child(
                            Button::new(SharedString::from(format!(
                                "task-detail-delete/{task_id}"
                            )))
                            .ghost()
                            .xsmall()
                            .label("删除草稿")
                            .disabled(busy)
                            .on_click(cx.listener(
                                |view, _, _, cx| {
                                    view.confirming_delete = true;
                                    cx.notify();
                                },
                            )),
                        )
                    })
                    .when(
                        matches!(row.status, RunStatus::Running | RunStatus::Parked)
                            && !self.confirming_cancel,
                        |this| {
                            this.child(
                                Button::new(SharedString::from(format!(
                                    "task-detail-cancel/{task_id}"
                                )))
                                .ghost()
                                .xsmall()
                                .label("取消任务")
                                .disabled(busy)
                                .on_click(cx.listener(
                                    |view, _, _, cx| {
                                        view.confirming_cancel = true;
                                        cx.notify();
                                    },
                                )),
                            )
                        },
                    )
                    .when(self.copied, |this| {
                        this.child(
                            div()
                                .text_size(FONT_SMALL)
                                .text_color(theme.done)
                                .child("已复制"),
                        )
                    }),
            )
    }

    fn render_meta(&self, row: &TaskRow, theme: WorkbenchTheme) -> impl IntoElement {
        let mut parts: Vec<AnyElement> = Vec::new();
        parts.push(div().child(media_kind_label(row.kind)).into_any_element());
        if let Some(season) = row.season {
            parts.push(meta_sep(theme).into_any_element());
            parts.push(div().child(format!("第 {season} 季")).into_any_element());
        }
        if !row.episodes.is_empty() {
            parts.push(meta_sep(theme).into_any_element());
            parts.push(
                div()
                    .child(format_episodes(&row.episodes))
                    .into_any_element(),
            );
        }
        parts.push(meta_sep(theme).into_any_element());
        parts.push(
            div()
                .child(format!("创建于 {}", format_timestamp(row.created_at)))
                .into_any_element(),
        );
        parts.push(meta_sep(theme).into_any_element());
        parts.push(
            div()
                .child(format!("更新于 {}", format_timestamp(row.updated_at)))
                .into_any_element(),
        );
        h_flex()
            .flex_wrap()
            .items_center()
            .gap(px(5.))
            .text_size(FONT_META)
            .text_color(theme.muted)
            .children(parts)
    }

    fn render_summary(
        &self,
        row: &TaskRow,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let (status_color, status_soft) = theme.status(row.status);
        let pct = if row.status == RunStatus::Done {
            100
        } else {
            row.progress
        };
        let ratio = (pct.min(100) as f32) / 100.0;
        let step_text = row
            .step_label
            .clone()
            .or_else(|| row.step.clone())
            .unwrap_or_else(|| "任务还没有步骤信息".to_owned());
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(9.))
            .mt(px(12.))
            .px(px(14.))
            .py(px(12.))
            .rounded(px(7.))
            .bg(theme.surface_2)
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(status_pill(
                        status_label(row.status),
                        status_color,
                        status_soft,
                    ))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(FONT_BODY)
                            .font_medium()
                            .text_color(theme.fg)
                            .child(step_text),
                    )
                    .when_some(row.step.clone(), |this, step| {
                        this.child(
                            div()
                                .flex_shrink_0()
                                .font_family(mono_font(cx))
                                .text_size(FONT_TINY)
                                .text_color(theme.muted)
                                .child(step),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .flex_shrink_0()
                            .font_family(mono_font(cx))
                            .text_size(FONT_SMALL)
                            .text_color(theme.muted)
                            .child(format!("{pct}%")),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(3.))
                    .rounded_full()
                    .bg(theme.surface_3)
                    .child(
                        div()
                            .h_full()
                            .w(gpui_kit::relative(ratio))
                            .rounded_full()
                            .bg(status_color),
                    ),
            )
            .when_some(row.message.clone(), |this, message| {
                this.child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.muted)
                        .child(message),
                )
            })
    }

    fn render_failure(
        &self,
        row: &TaskRow,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let failed = matches!(row.status, RunStatus::Failed | RunStatus::Partial);
        if !failed && row.error.is_none() {
            return None;
        }
        let pending = self.pending.as_ref() == Some(&DetailCommand::Retry);
        let mut alert = h_flex()
            .w_full()
            .items_start()
            .gap(px(9.))
            .mt(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.failed_border)
            .bg(theme.failed_soft)
            .child(
                Icon::new(IconName::CircleAlert)
                    .size(px(14.))
                    .text_color(theme.failed),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(FONT_BODY)
                            .font_semibold()
                            .text_color(theme.fg)
                            .child("执行失败"),
                    )
                    .child(
                        div().text_size(FONT_META).text_color(theme.fg_2).child(
                            row.error
                                .clone()
                                .unwrap_or_else(|| "宿主没有给出失败原因。".to_owned()),
                        ),
                    )
                    .child(
                        div()
                            .text_size(FONT_SMALL)
                            .text_color(theme.muted)
                            .child("修复宿主配置后可以重试；已完成的集不会重复处理。"),
                    ),
            );
        if failed {
            alert = alert.child(
                Button::new("task-detail-retry")
                    .outline()
                    .xsmall()
                    .label("重试任务")
                    .loading(pending)
                    .disabled(self.pending.is_some())
                    .on_click(
                        cx.listener(|view, _, _, cx| view.run_command(DetailCommand::Retry, cx)),
                    ),
            );
        }
        Some(alert.into_any_element())
    }

    fn render_candidates(
        &self,
        row: &TaskRow,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if row.candidates.is_empty() && row.status != RunStatus::Parked {
            return None;
        }
        let mut section = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(7.))
            .py(px(15.))
            .border_b_1()
            .border_color(theme.border_soft)
            .child(section_head(
                theme,
                "候选资源",
                Some(format!(
                    "共 {} 个 · 确认一个后任务继续推进",
                    row.candidates.len()
                )),
            ));
        if row.candidates.is_empty() {
            section = section.child(section_note(
                theme,
                "宿主尚未提供候选资源，请等待任务继续推进。",
            ));
            return Some(section.into_any_element());
        }
        section = section.children(
            row.candidates
                .iter()
                .map(|candidate| self.render_candidate(row, candidate, theme, cx)),
        );
        Some(section.into_any_element())
    }

    fn render_candidate(
        &self,
        row: &TaskRow,
        candidate: &Candidate,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let command = DetailCommand::Confirm(candidate.id.clone());
        let pending = self.pending.as_ref() == Some(&command);
        let chosen = row.chosen.as_deref() == Some(candidate.id.as_str());
        let button_command = command.clone();
        let task_id = &row.id;
        let candidate_id = &candidate.id;
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(12.))
            .px(px(12.))
            .py(px(10.))
            .rounded(px(7.))
            .border_1()
            .border_color(if chosen {
                theme.primary_border
            } else {
                theme.border
            })
            .bg(if chosen {
                theme.primary_soft
            } else {
                theme.surface_2
            })
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(FONT_BODY)
                                    .font_medium()
                                    .text_color(theme.fg)
                                    .child(candidate.title.clone()),
                            )
                            .when(chosen, |this| {
                                this.child(status_pill("已确认", theme.primary, theme.primary_soft))
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.))
                            .text_size(px(11.))
                            .text_color(theme.muted)
                            .child(candidate.source.clone())
                            .child(meta_sep(theme))
                            .child(
                                candidate
                                    .size
                                    .map(format_size)
                                    .unwrap_or_else(|| "大小未知".to_owned()),
                            )
                            .when(!candidate.meta.trim().is_empty(), |this| {
                                this.child(meta_sep(theme)).child(candidate.meta.clone())
                            }),
                    )
                    .child(
                        h_flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .children(candidate.files.iter().take(4).map(|file| {
                                div()
                                    .px(px(5.))
                                    .py(px(1.))
                                    .rounded(px(3.))
                                    .bg(theme.surface_3)
                                    .font_family(mono_font(cx))
                                    .text_size(FONT_TINY)
                                    .text_color(theme.fg_2)
                                    .child(file.clone())
                            }))
                            .when(candidate.files.len() > 4, |this| {
                                this.child(
                                    div()
                                        .text_size(FONT_TINY)
                                        .text_color(theme.muted)
                                        .child(format!("等 {} 个文件", candidate.files.len())),
                                )
                            }),
                    ),
            )
            .child(
                Button::new(SharedString::from(format!(
                    "task-detail-candidate-confirm/{task_id}/{candidate_id}"
                )))
                .outline()
                .xsmall()
                .label("使用此资源")
                .loading(pending)
                .disabled(self.pending.is_some() || chosen)
                .on_click(
                    cx.listener(move |view, _, _, cx| view.run_command(button_command.clone(), cx)),
                ),
            )
    }

    fn render_items(&self, row: &TaskRow, theme: WorkbenchTheme) -> impl IntoElement {
        let mut section = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .py(px(15.))
            .border_b_1()
            .border_color(theme.border_soft)
            .child(section_head(
                theme,
                "分集",
                Some(format!("共 {} 集", row.items.len())),
            ));
        if row.items.is_empty() {
            return section.child(section_note(theme, "这个任务还没有分集状态。"));
        }
        section = section.child(
            h_flex()
                .w_full()
                .gap(px(8.))
                .pb(px(5.))
                .border_b_1()
                .border_color(theme.border)
                .text_size(FONT_TINY)
                .text_color(theme.muted)
                .child(div().w(px(64.)).flex_shrink_0().child("集号"))
                .child(div().w(px(64.)).flex_shrink_0().child("状态"))
                .child(div().flex_1().min_w_0().child("错误")),
        );
        section.children(row.items.iter().map(|item| {
            let (label, color) = match item.status {
                ItemStatus::Pending => ("等待中", theme.queued),
                ItemStatus::Running => ("运行中", theme.running),
                ItemStatus::Done => ("已完成", theme.done),
                ItemStatus::Failed => ("失败", theme.failed),
            };
            h_flex()
                .w_full()
                .items_center()
                .gap(px(8.))
                .py(px(6.))
                .border_b_1()
                .border_color(theme.border_soft)
                .child(
                    div()
                        .w(px(64.))
                        .flex_shrink_0()
                        .text_size(FONT_BODY)
                        .text_color(theme.fg_2)
                        .child(format!("第 {} 集", item.episode)),
                )
                .child(
                    div()
                        .w(px(64.))
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(color)
                        .child(label),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(11.))
                        .text_color(theme.muted)
                        .child(item.error.clone().unwrap_or_else(|| "—".to_owned())),
                )
        }))
    }

    fn render_activity(
        &self,
        row: &TaskRow,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let on_show_activity = self.on_show_activity.clone();
        let task_id = &row.id;
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(6.))
            .py(px(15.))
            .child(
                h_flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(section_head(theme, "最近活动", None))
                    .child(div().flex_1())
                    .child(
                        Button::new(SharedString::from(format!(
                            "task-detail-show-activity/{task_id}"
                        )))
                        .ghost()
                        .xsmall()
                        .label("在底部面板查看活动")
                        .on_click(
                            cx.listener(move |_, _, window, cx| on_show_activity(window, cx)),
                        ),
                    ),
            )
            .child(
                div()
                    .text_size(FONT_META)
                    .text_color(theme.fg_2)
                    .child(latest_activity(row)),
            )
    }

    fn render_cancel_confirmation(
        &self,
        theme: WorkbenchTheme,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let pending = self.pending.as_ref() == Some(&DetailCommand::Cancel);
        h_flex()
            .w_full()
            .items_center()
            .gap(px(8.))
            .mt(px(12.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(7.))
            .border_1()
            .border_color(theme.failed_border)
            .bg(theme.failed_soft)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(FONT_META)
                    .text_color(theme.fg_2)
                    .child("取消后任务会停止推进，已完成的集保留；这个操作不能撤销。"),
            )
            .child(
                Button::new("task-detail-cancel-confirm")
                    .danger()
                    .xsmall()
                    .label("确认取消")
                    .loading(pending)
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.confirming_cancel = false;
                        view.run_command(DetailCommand::Cancel, cx);
                    })),
            )
            .child(
                Button::new("task-detail-cancel-dismiss")
                    .ghost()
                    .xsmall()
                    .label("返回")
                    .on_click(cx.listener(|view, _, _, cx| {
                        view.confirming_cancel = false;
                        cx.notify();
                    })),
            )
    }
}

impl Render for TaskDetail {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.row.as_ref() {
            Some(_) => self.render_loaded(cx),
            None => self.render_unavailable(cx),
        };
        v_flex().w_full().min_w_0().gap(px(4.)).child(content)
    }
}

fn mono_font(cx: &Context<TaskDetail>) -> SharedString {
    cx.theme().mono_font_family.clone()
}

fn section_head(theme: WorkbenchTheme, title: &'static str, note: Option<String>) -> AnyElement {
    h_flex()
        .w_full()
        .items_baseline()
        .gap(px(8.))
        .child(
            div()
                .text_size(FONT_BODY)
                .font_semibold()
                .text_color(theme.fg)
                .child(title),
        )
        .children(note.map(|note| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(11.))
                .text_color(theme.muted)
                .child(note)
        }))
        .into_any_element()
}

fn section_note(theme: WorkbenchTheme, text: &'static str) -> AnyElement {
    div()
        .text_size(FONT_META)
        .text_color(theme.muted)
        .child(text)
        .into_any_element()
}

fn meta_sep(theme: WorkbenchTheme) -> impl IntoElement {
    div().text_color(theme.muted_2).child("·")
}

fn error_alert(
    theme: WorkbenchTheme,
    title: &'static str,
    message: String,
    _note: &'static str,
) -> AnyElement {
    h_flex()
        .w_full()
        .items_start()
        .gap(px(9.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(7.))
        .border_1()
        .border_color(theme.failed_border)
        .bg(theme.failed_soft)
        .child(
            Icon::new(IconName::CircleAlert)
                .size(px(14.))
                .text_color(theme.failed),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(FONT_BODY)
                        .font_semibold()
                        .text_color(theme.fg)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.fg_2)
                        .child(message),
                ),
        )
        .into_any_element()
}

fn status_label(status: RunStatus) -> &'static str {
    match status {
        RunStatus::Draft => "草稿",
        RunStatus::Queued => "排队中",
        RunStatus::Running => "运行中",
        RunStatus::Parked => "等待选择",
        RunStatus::Partial => "部分完成",
        RunStatus::Done => "已完成",
        RunStatus::Failed => "失败",
        RunStatus::Cancelled => "已取消",
    }
}

fn media_kind_label(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Tv => "剧集",
        MediaKind::Movie => "电影",
        MediaKind::Anime => "动画",
        MediaKind::Variety => "综艺",
    }
}

fn status_pill(label: &'static str, color: gpui_kit::Hsla, soft: gpui_kit::Hsla) -> AnyElement {
    h_flex()
        .flex_shrink_0()
        .h(px(18.))
        .px(px(7.))
        .rounded_full()
        .gap(px(5.))
        .text_size(FONT_TINY)
        .font_medium()
        .text_color(color)
        .bg(soft)
        .child(div().size(px(5.)).rounded_full().bg(color))
        .child(label)
        .into_any_element()
}

fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn format_episodes(episodes: &[u32]) -> String {
    let shown: Vec<String> = episodes.iter().take(5).map(u32::to_string).collect();
    if episodes.len() > shown.len() {
        format!("第 {} 集等 {} 集", shown.join("、"), episodes.len())
    } else {
        format!("第 {} 集", shown.join("、"))
    }
}

fn latest_activity(row: &TaskRow) -> String {
    if let Some(error) = &row.error {
        return test_format("失败：", error);
    }
    if let Some(message) = &row.message {
        return message.clone();
    }
    if let Some(step) = &row.step_label {
        return test_format("当前步骤：", step);
    }
    if row.status == RunStatus::Cancelled {
        return "任务已取消".to_owned();
    }
    format!("{} · {}%", status_label(row.status), row.progress)
}

fn test_format(prefix: &str, value: &str) -> String {
    format!("{prefix}{value}")
}

fn format_timestamp(epoch_ms: i64) -> String {
    let seconds = epoch_ms.div_euclid(1000);
    let Ok(utc) = OffsetDateTime::from_unix_timestamp(seconds) else {
        return "—".to_owned();
    };
    let local = UtcOffset::current_local_offset()
        .map(|offset| utc.to_offset(offset))
        .unwrap_or(utc);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}{}",
        local.year(),
        u8::from(local.month()),
        local.day(),
        local.hour(),
        local.minute(),
        local.second(),
        if UtcOffset::current_local_offset().is_ok() {
            ""
        } else {
            " UTC"
        }
    )
}

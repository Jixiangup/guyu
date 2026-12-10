use std::time::Duration;

use gpui_kit::{
    AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, Task, Window,
    component::{
        Disableable as _,
        button::{Button, ButtonVariants as _},
        form::{Field, Form},
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use guyu_api::{MediaKind, RunStatus, TaskRow};
use guyu_client::Client;
use guyu_ui::{Feedback, Heading, ListRow, MutedText};
use uuid::Uuid;

const TASK_LIMIT: usize = 20;

enum Feed {
    Connecting,
    Live,
    Reconnecting(String),
}

#[derive(PartialEq, Eq)]
struct Draft {
    title: String,
    episode: Option<u32>,
}

enum TaskCommand {
    Cancel,
    Retry,
    Confirm(String),
    Start,
    Unqueue,
    RevertToDraft,
    Copy,
}

pub(crate) struct Tasks {
    client: Client,
    title: Entity<InputState>,
    episode: Entity<InputState>,
    feed: Feed,
    rows: Vec<TaskRow>,
    create_error: Option<String>,
    creating: bool,
    pending_task: Option<String>,
    task_error: Option<(String, String)>,
    retry_request: Option<(Draft, String)>,
    operation: Option<Task<()>>,
    _events: Task<()>,
    _submit_inputs: Vec<Subscription>,
}

impl Tasks {
    pub(crate) fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        client: Client,
        rows: Vec<TaskRow>,
    ) -> Self {
        let title = cx.new(|cx| InputState::new(window, cx));
        let episode = cx.new(|cx| InputState::new(window, cx));
        let submit_inputs = [&title, &episode]
            .into_iter()
            .map(|input| {
                cx.subscribe_in(input, window, |view, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        view.create_task(window, cx);
                    }
                })
            })
            .collect();
        let events = Self::subscribe(client.clone(), cx);

        Self {
            client,
            title,
            episode,
            feed: Feed::Connecting,
            rows,
            create_error: None,
            creating: false,
            pending_task: None,
            task_error: None,
            retry_request: None,
            operation: None,
            _events: events,
            _submit_inputs: submit_inputs,
        }
    }

    fn create_task(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.creating || self.pending_task.is_some() {
            return;
        }
        let draft = match self.read_draft(cx) {
            Ok(draft) => draft,
            Err(error) => {
                self.create_error = Some(error.to_string());
                cx.notify();
                return;
            }
        };
        let key = match self.retry_request.as_ref() {
            Some((previous, key)) if previous == &draft => key.clone(),
            _ => Uuid::new_v4().to_string(),
        };
        let title = draft.title.clone();
        let episode = draft.episode;
        self.retry_request = Some((draft, key.clone()));
        self.create_error = None;
        self.creating = true;
        cx.notify();

        let client = self.client.clone();
        self.operation = Some(cx.spawn_in(window, async move |view, cx| {
            let request = guyu_api::CreateTaskRequest {
                title,
                episode,
                ..guyu_api::CreateTaskRequest::default()
            };
            let result = client.create_task(&request, Some(&key)).await;
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                match result {
                    Ok(row) => {
                        view.upsert(row);
                        view.retry_request = None;
                        view.title
                            .update(cx, |input, cx| input.set_value("", window, cx));
                        view.episode
                            .update(cx, |input, cx| input.set_value("", window, cx));
                    }
                    Err(error) => view.create_error = Some(error.to_string()),
                }
                view.creating = false;
                cx.notify();
            }) {
                tracing::debug!(%error, "提交结果到达时控制台已关闭");
            }
        }));
    }

    fn command(&mut self, id: String, command: TaskCommand, cx: &mut Context<Self>) {
        if self.creating || self.pending_task.is_some() {
            return;
        }

        self.pending_task = Some(id.clone());
        self.task_error = None;
        cx.notify();
        let client = self.client.clone();
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = match command {
                TaskCommand::Cancel => client.cancel_task(&id).await,
                TaskCommand::Retry => client.retry_task(&id).await,
                TaskCommand::Start => client.start_task(&id).await,
                TaskCommand::Unqueue => client.unqueue_task(&id).await,
                TaskCommand::RevertToDraft => client.revert_to_draft(&id).await,
                TaskCommand::Copy => client.copy_task(&id).await,
                TaskCommand::Confirm(candidate_id) => {
                    client.confirm_candidate(&id, &candidate_id).await
                }
            };
            if let Err(error) = view.update(cx, |view, cx| {
                match result {
                    Ok(row) => view.upsert(row),
                    Err(error) => view.task_error = Some((id, error.to_string())),
                }
                view.pending_task = None;
                cx.notify();
            }) {
                tracing::debug!(%error, "任务操作结果到达时控制台已关闭");
            }
        }));
    }

    fn read_draft(&self, cx: &Context<Self>) -> Result<Draft, &'static str> {
        let title = self.title.read(cx).value().trim().to_owned();
        if title.is_empty() || title.chars().count() > 200 {
            return Err("请输入 1 到 200 个字符的片名。");
        }
        let raw_episode = self.episode.read(cx).value();
        let episode = if raw_episode.trim().is_empty() {
            None
        } else {
            Some(
                raw_episode
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|value| (1..=9999).contains(value))
                    .ok_or("集号应为 1 到 9999 的整数。")?,
            )
        };
        Ok(Draft { title, episode })
    }

    fn subscribe(client: Client, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |view, cx: &mut AsyncApp| {
            let mut retry_delay = Duration::from_secs(1);
            loop {
                let failure = match client.subscribe_tasks().await {
                    Ok(mut subscription) => {
                        if view
                            .update(cx, |view, cx| {
                                view.feed = Feed::Live;
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                        loop {
                            let event = match subscription.next().await {
                                Ok(event) => event,
                                Err(error) => break error,
                            };
                            retry_delay = Duration::from_secs(1);
                            let needs_details = view.update(cx, |view, cx| {
                                if let Some(row) =
                                    view.rows.iter_mut().find(|row| row.id == event.task_id)
                                {
                                    if row.apply_event(&event) {
                                        cx.notify();
                                    }
                                    return false;
                                }
                                event.status == RunStatus::Queued
                                    && view
                                        .rows
                                        .last()
                                        .is_none_or(|row| event.at >= row.created_at)
                            });
                            match needs_details {
                                Ok(true) => match client.get_task(&event.task_id).await {
                                    Ok(row) => {
                                        if view
                                            .update(cx, |view, cx| {
                                                view.upsert(row);
                                                cx.notify();
                                            })
                                            .is_err()
                                        {
                                            return;
                                        }
                                    }
                                    Err(error) => tracing::debug!(%error, "未能读取新任务"),
                                },
                                Ok(false) => {}
                                Err(_) => return,
                            }
                        }
                    }
                    Err(error) => error,
                };
                if view
                    .update(cx, |view, cx| {
                        view.feed = Feed::Reconnecting(failure.to_string());
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(retry_delay).await;
                retry_delay = (retry_delay * 2).min(Duration::from_secs(30));
                match client.list_tasks().await {
                    Ok(rows) => {
                        if view
                            .update(cx, |view, cx| {
                                for row in rows {
                                    view.upsert(row);
                                }
                                cx.notify();
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(error) => tracing::debug!(%error, "重连前未能刷新任务列表"),
                }
            }
        })
    }

    fn upsert(&mut self, row: TaskRow) {
        if let Some(existing) = self.rows.iter_mut().find(|existing| existing.id == row.id) {
            if row.updated_at >= existing.updated_at {
                *existing = row;
            }
        } else {
            self.rows.push(row);
        }
        self.rows.sort_unstable_by(|left, right| {
            right
                .created_at
                .cmp(&left.created_at)
                .then_with(|| right.id.cmp(&left.id))
        });
        self.rows.truncate(TASK_LIMIT);
    }

    fn render_tasks(&self, cx: &Context<Self>) -> impl IntoElement {
        let feed_text = match &self.feed {
            Feed::Connecting => SharedString::from("正在订阅任务事件"),
            Feed::Live => SharedString::from("实时更新"),
            Feed::Reconnecting(error) => SharedString::from(format!("正在重连。{error}")),
        };
        let busy = self.creating || self.pending_task.is_some();
        let rows = v_flex().w_full().children(self.rows.iter().map(|row| {
            let status = format!("{} · {}%", status_label(row.status), row.progress);
            let kind = match row.kind {
                MediaKind::Tv => "剧集",
                MediaKind::Movie => "电影",
                MediaKind::Anime => "动画",
            };
            let episode = row
                .episode
                .map(|episode| format!("{kind} · 第 {episode} 集"))
                .unwrap_or_else(|| kind.to_owned());
            let detail = row
                .error
                .as_ref()
                .or(row.message.as_ref())
                .or(row.step_label.as_ref());
            ListRow::new(SharedString::from(format!("task/{}", row.id)))
                .child(
                    h_flex()
                        .justify_between()
                        .gap_3()
                        .child(div().min_w_0().child(row.title.clone()))
                        .child(div().flex_shrink_0().text_sm().child(status)),
                )
                .child(MutedText::new(
                    SharedString::from(format!("task-meta/{}", row.id)),
                    episode,
                ))
                .children(detail.map(|text| {
                    MutedText::new(
                        SharedString::from(format!("task-detail/{}", row.id)),
                        text.clone(),
                    )
                }))
                .children(
                    self.task_error
                        .as_ref()
                        .filter(|(id, _)| id == &row.id)
                        .map(|(_, error)| {
                            Feedback::error(
                                SharedString::from(format!("task-error/{}", row.id)),
                                error.clone(),
                            )
                        }),
                )
                .when(row.actions.start, |item| {
                    let id = row.id.clone();
                    item.child(
                        Button::new(SharedString::from(format!("start/{id}")))
                            .label("开始任务")
                            .primary()
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.command(id.clone(), TaskCommand::Start, cx)
                            })),
                    )
                })
                .when(row.actions.unqueue, |item| {
                    let id = row.id.clone();
                    item.child(
                        Button::new(SharedString::from(format!("unqueue/{id}")))
                            .label("取消排队")
                            .outline()
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.command(id.clone(), TaskCommand::Unqueue, cx)
                            })),
                    )
                })
                .when(row.actions.revert_to_draft, |item| {
                    let id = row.id.clone();
                    item.child(
                        Button::new(SharedString::from(format!("revert/{id}")))
                            .label("转回草稿")
                            .outline()
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.command(id.clone(), TaskCommand::RevertToDraft, cx)
                            })),
                    )
                })
                .when(row.actions.copy, |item| {
                    let id = row.id.clone();
                    item.child(
                        Button::new(SharedString::from(format!("copy-draft/{id}")))
                            .label("复制为草稿")
                            .ghost()
                            .disabled(busy)
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.command(id.clone(), TaskCommand::Copy, cx)
                            })),
                    )
                })
                .when(
                    matches!(row.status, RunStatus::Running | RunStatus::Parked),
                    |item| {
                        let id = row.id.clone();
                        item.child(
                            Button::new(SharedString::from(format!("cancel/{id}")))
                                .label("取消任务")
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.command(id.clone(), TaskCommand::Cancel, cx)
                                })),
                        )
                    },
                )
                .when(
                    matches!(row.status, RunStatus::Failed | RunStatus::Partial),
                    |item| {
                        let id = row.id.clone();
                        item.child(
                            Button::new(SharedString::from(format!("retry/{id}")))
                                .label("重试")
                                .ghost()
                                .disabled(busy)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    view.command(id.clone(), TaskCommand::Retry, cx)
                                })),
                        )
                    },
                )
                .when(row.status == RunStatus::Parked, |item| {
                    item.children(row.candidates.iter().map(|candidate| {
                        let id = row.id.clone();
                        let candidate_id = candidate.id.clone();
                        let scope = SharedString::from(format!("confirm/{id}/{candidate_id}"));
                        h_flex()
                            .gap_3()
                            .justify_between()
                            .child(v_flex().min_w_0().child(candidate.title.clone()).child(
                                MutedText::new(
                                    SharedString::from(format!(
                                        "confirm-source/{id}/{candidate_id}"
                                    )),
                                    candidate.source.clone(),
                                ),
                            ))
                            .child(
                                Button::new(scope)
                                    .label("使用此资源")
                                    .outline()
                                    .disabled(busy)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.command(
                                            id.clone(),
                                            TaskCommand::Confirm(candidate_id.clone()),
                                            cx,
                                        );
                                    })),
                            )
                    }))
                })
        }));

        v_flex()
            .gap_5()
            .w_full()
            .child(Feedback::new("task-feed-status", feed_text))
            .child(
                v_flex()
                    .gap_3()
                    .max_w_96()
                    .child(Heading::section(
                        "task-create-heading",
                        "新建任务（保存为草稿，确认元数据后再开始）",
                    ))
                    .child(
                        Form::new()
                            .child(
                                Field::new().label("片名").child(
                                    Input::new(&self.title)
                                        .id("task-title")
                                        .aria_label("片名")
                                        .disabled(self.creating),
                                ),
                            )
                            .child(
                                Field::new().label("集号（选填）").child(
                                    Input::new(&self.episode)
                                        .id("task-episode")
                                        .aria_label("集号（选填）")
                                        .disabled(self.creating),
                                ),
                            )
                            .footer(
                                Button::new("create")
                                    .primary()
                                    .label("保存草稿")
                                    .loading(self.creating)
                                    .disabled(busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.create_task(window, cx)
                                    })),
                            ),
                    )
                    .children(
                        self.create_error
                            .as_ref()
                            .map(|error| Feedback::error("task-create-error", error.clone())),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .w_full()
                    .child(Heading::section("task-recent-heading", "最近任务"))
                    .children(
                        self.rows.is_empty().then(|| {
                            MutedText::new("tasks-empty", "暂无任务。填写片名即可创建任务。")
                        }),
                    )
                    .child(rows),
            )
    }
}

impl Render for Tasks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_tasks(cx)
    }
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

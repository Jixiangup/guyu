use gpui_kit::{
    AsyncApp, Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task,
    Window,
    component::{ActiveTheme as _, Disableable as _, button::Button, h_flex, v_flex},
    div,
};
use guyu_core::StoreExtension;

use crate::client::{Client, ClientError};

#[derive(Default)]
enum Catalog {
    #[default]
    Loading,
    Loaded(Vec<StoreExtension>),
    Failed(String),
}

pub(crate) struct Store {
    client: Client,
    catalog: Catalog,
    pending: Option<(String, String)>,
    feedback: Option<(String, bool)>,
    operation: Option<Task<()>>,
}

impl Store {
    pub(crate) fn new(cx: &mut Context<Self>, client: Client) -> Self {
        let mut view = Self {
            client,
            catalog: Catalog::Loading,
            pending: None,
            feedback: None,
            operation: None,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.pending.is_some() {
            return;
        }
        self.catalog = Catalog::Loading;
        self.feedback = None;
        let client = self.client.clone();
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let catalog = load_catalog(&client).await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.catalog = match catalog {
                    Ok(entries) => Catalog::Loaded(entries),
                    Err(error) => Catalog::Failed(error.to_string()),
                };
                cx.notify();
            }) {
                tracing::debug!(%error, "目录读取结果到达时控制台已关闭");
            }
        }));
        cx.notify();
    }

    fn install(&mut self, name: String, version: String, cx: &mut Context<Self>) {
        if self.pending.is_some() || !matches!(self.catalog, Catalog::Loaded(_)) {
            return;
        }
        self.pending = Some((name.clone(), version.clone()));
        self.feedback = None;
        let client = self.client.clone();
        self.operation = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.install_store_extension(&name, &version).await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.pending = None;
                view.feedback = Some(match result {
                    Ok(installed) => {
                        if let Catalog::Loaded(entries) = &mut view.catalog
                            && let Some(entry) = entries
                                .iter_mut()
                                .find(|entry| entry.name == installed.name)
                        {
                            entry.installed = true;
                        }
                        let message = if installed.restart_required {
                            format!(
                                "{} {} 已安装。重启 Guyu 后可在扩展页配置和授权。",
                                installed.name, installed.version
                            )
                        } else {
                            format!("{} {} 已安装。", installed.name, installed.version)
                        };
                        (message, false)
                    }
                    Err(error) => (error.to_string(), true),
                });
                cx.notify();
            }) {
                tracing::debug!(%error, "安装结果到达时控制台已关闭");
            }
        }));
        cx.notify();
    }
}

async fn load_catalog(client: &Client) -> Result<Vec<StoreExtension>, ClientError> {
    let mut entries = Vec::new();
    let mut cursor = None;
    for _ in 0..20 {
        let page = client.list_store_extensions(100, cursor.as_deref()).await?;
        entries.extend(page.items);
        if page.next_cursor.is_none() {
            return Ok(entries);
        }
        if page.next_cursor == cursor {
            break;
        }
        cursor = page.next_cursor;
    }
    Err(ClientError::InvalidResponse(
        "扩展商店分页未完成".to_owned(),
    ))
}

impl Render for Store {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.catalog {
            Catalog::Loading => div().child("正在读取官方扩展目录…").into_any_element(),
            Catalog::Failed(error) => div()
                .text_color(cx.theme().danger)
                .child(error.clone())
                .into_any_element(),
            Catalog::Loaded(entries) if entries.is_empty() => {
                div().child("目录暂时没有可用扩展。").into_any_element()
            }
            Catalog::Loaded(entries) => v_flex()
                .gap_3()
                .children(entries.iter().map(|entry| {
                    let installed = entry.installed;
                    v_flex()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .py_3()
                        .gap_2()
                        .child(div().child(format!("{} ({})", entry.label, entry.name)))
                        .children(entry.versions.iter().map(|release| {
                            let name = entry.name.clone();
                            let version = release.version.clone();
                            let busy = self
                                .pending
                                .as_ref()
                                .is_some_and(|pending| pending.0 == name && pending.1 == version);
                            h_flex()
                                .justify_between()
                                .gap_3()
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(format!("{} · {}", version, release.abi)),
                                )
                                .child(
                                    Button::new(SharedString::from(format!(
                                        "install/{name}/{version}"
                                    )))
                                    .label(if installed {
                                        "已安装"
                                    } else if release.compatible {
                                        "安装"
                                    } else {
                                        "ABI 不兼容"
                                    })
                                    .loading(busy)
                                    .disabled(
                                        installed || !release.compatible || self.pending.is_some(),
                                    )
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        view.install(name.clone(), version.clone(), cx)
                                    })),
                                )
                        }))
                }))
                .into_any_element(),
        };
        v_flex()
            .gap_4()
            .w_full()
            .child(
                h_flex()
                    .justify_between()
                    .gap_3()
                    .child(div().text_lg().child("扩展商店"))
                    .child(
                        Button::new("refresh-store")
                            .label("刷新目录")
                            .outline()
                            .disabled(
                                self.pending.is_some() || matches!(self.catalog, Catalog::Loading),
                            )
                            .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                    ),
            )
            .children(self.feedback.as_ref().map(|(message, failed)| {
                div()
                    .text_color(if *failed {
                        cx.theme().danger
                    } else {
                        cx.theme().foreground
                    })
                    .child(message.clone())
            }))
            .child(content)
    }
}

use gpui_kit::{
    AsyncApp, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Task, Window,
    component::{Disableable as _, button::Button, h_flex, v_flex},
    div,
};
use guyu_api::StoreExtension;
use guyu_ui::{Feedback, ListRow, MutedText, PageHeader};

use guyu_client::{Client, ClientError};

use crate::extensions::Extensions;

#[derive(Default)]
enum Catalog {
    #[default]
    Loading,
    Loaded(Vec<StoreExtension>),
    Failed(String),
}

pub(crate) struct Store {
    client: Client,
    extensions: Entity<Extensions>,
    catalog: Catalog,
    pending: Option<(String, String)>,
    feedback: Option<(String, bool)>,
    operation: Option<Task<()>>,
}

impl Store {
    /// `extensions` 用于安装成功后立即刷新扩展页，另一条同步路径是目录 SSE 事件。
    pub(crate) fn new(
        cx: &mut Context<Self>,
        client: Client,
        extensions: Entity<Extensions>,
    ) -> Self {
        let mut view = Self {
            client,
            extensions,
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
                if let Ok(installed) = &result {
                    if let Catalog::Loaded(entries) = &mut view.catalog
                        && let Some(entry) = entries
                            .iter_mut()
                            .find(|entry| entry.name == installed.name)
                    {
                        entry.installed = true;
                    }
                    // 宿主已在响应前完成激活；立即刷新，另一条同步路径是目录 SSE。
                    view.extensions.update(cx, |extensions, cx| extensions.refresh(cx));
                }
                view.feedback = Some(match result {
                    Ok(installed) => match installed.activation_error {
                        Some(reason) => (
                            format!(
                                "{} {} 已写入磁盘，但激活失败：{reason}。修复后可重启 Guyu 或重新加载扩展再试。",
                                installed.name, installed.version
                            ),
                            true,
                        ),
                        None if installed.restart_required => (
                            format!(
                                "{} {} 已安装。重启 Guyu 后可在扩展页配置和授权。",
                                installed.name, installed.version
                            ),
                            false,
                        ),
                        None => (
                            format!(
                                "{} {} 已安装并已生效，可在扩展页配置和授权。",
                                installed.name, installed.version
                            ),
                            false,
                        ),
                    },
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
        let content =
            match &self.catalog {
                Catalog::Loading => {
                    MutedText::new("store-loading", "正在读取官方扩展目录…").into_any_element()
                }
                Catalog::Failed(error) => {
                    Feedback::error("store-catalog-error", error.clone()).into_any_element()
                }
                Catalog::Loaded(entries) if entries.is_empty() => {
                    MutedText::new("store-empty", "目录暂时没有可用扩展。").into_any_element()
                }
                Catalog::Loaded(entries) => v_flex()
                    .gap_3()
                    .children(entries.iter().map(|entry| {
                        let installed = entry.installed;
                        ListRow::new(SharedString::from(format!(
                            "store-extension/{}",
                            entry.name
                        )))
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
                                .child(MutedText::new(
                                    SharedString::from(format!("store-release/{name}/{version}")),
                                    format!("{} · {}", version, release.abi),
                                ))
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
        let feedback = self.feedback.as_ref().map(|(message, failed)| {
            if *failed {
                Feedback::error("store-feedback", message.clone())
            } else {
                Feedback::success("store-feedback", message.clone())
            }
        });

        v_flex()
            .gap_4()
            .w_full()
            .child(
                PageHeader::new("store-header", "扩展商店").action(
                    Button::new("refresh-store")
                        .label("刷新目录")
                        .outline()
                        .disabled(
                            self.pending.is_some() || matches!(self.catalog, Catalog::Loading),
                        )
                        .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                ),
            )
            .children(feedback)
            .child(content)
    }
}

use crate::workbench::theme::{FONT_META, WorkbenchTheme};
use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Div, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Task, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        h_flex,
        tag::Tag,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use guyu_api::{StoreArtifact, StoreExtension, StoreVersion};
use guyu_ui::{Feedback, ListRow, MutedText};

use guyu_client::{Client, ClientError};

use crate::{extensions::Extensions, workbench::state::format_bytes};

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
    selection: Option<String>,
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
            selection: None,
            pending: None,
            feedback: None,
            operation: None,
        };
        view.refresh(cx);
        view
    }

    /// 选中扩展并显示详情。目录仍在加载或暂时没有该条目时只记录选中，页面在目录
    /// 就绪后自动进入详情；目录里始终找不到时继续显示卡片列表。
    pub(crate) fn select(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.selection.as_deref() == Some(name) {
            return;
        }
        self.selection = Some(name.to_owned());
        cx.notify();
    }

    /// 清除选中并回到商店列表；没有选中项时也安全。
    pub(crate) fn clear_selection(&mut self, cx: &mut Context<Self>) {
        if self.selection.take().is_some() {
            cx.notify();
        }
    }

    /// 当前选中的扩展 ID。目录尚未加载出对应条目时也可能返回 `Some`。
    pub(crate) fn selected(&self) -> Option<&str> {
        self.selection.as_deref()
    }

    /// 重新读取官方扩展目录，供工作台标签刷新使用。
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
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
                    Ok(entries) => {
                        let selection_exists = view
                            .selection
                            .as_deref()
                            .is_some_and(|selected| selected_entry(&entries, selected).is_some());
                        if view.selection.is_some() && !selection_exists {
                            view.selection = None;
                        }
                        Catalog::Loaded(entries)
                    }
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
            let result = client.install_store_extension(&name, &version, None).await;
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
                    // 宿主已在响应前完成激活；立即刷新扩展页，另一条同步路径是目录快照。
                    view.extensions
                        .update(cx, |extensions, cx| extensions.refresh(cx));
                }
                view.feedback = Some(match result {
                    Ok(installed) => (
                        format!("{} {} 已安装并生效。", installed.name, installed.version),
                        false,
                    ),
                    Err(error) => (error.to_string(), true),
                });
                cx.notify();
            }) {
                tracing::debug!(%error, "安装结果到达时控制台已关闭");
            }
        }));
        cx.notify();
    }

    fn selected_entry(&self) -> Option<&StoreExtension> {
        selected_entry(self.catalog_entries()?, self.selected()?)
    }

    fn catalog_entries(&self) -> Option<&[StoreExtension]> {
        match &self.catalog {
            Catalog::Loaded(entries) => Some(entries),
            Catalog::Loading | Catalog::Failed(_) => None,
        }
    }

    fn is_pending(&self, name: &str, version: &str) -> bool {
        self.pending
            .as_ref()
            .is_some_and(|(pending, pending_version)| pending == name && pending_version == version)
    }

    fn feedback_element(&self) -> Option<Feedback> {
        self.feedback.as_ref().map(|(message, failed)| {
            if *failed {
                Feedback::error("store-feedback", message.clone())
            } else {
                Feedback::success("store-feedback", message.clone())
            }
        })
    }

    /// 版本安装按钮：只有与当前宿主兼容且扩展未安装时可用。安装过程中显示加载，
    /// 其余版本按钮暂时禁用，避免并发安装。
    fn install_button(
        &self,
        name: &str,
        release: &StoreVersion,
        installed: bool,
        cx: &Context<Self>,
    ) -> Button {
        let label = if installed {
            SharedString::from("已安装")
        } else if release.compatible {
            SharedString::from(format!("安装 {}", release.version))
        } else {
            SharedString::from("ABI 不兼容")
        };
        let extension = name.to_owned();
        let version = release.version.clone();
        Button::new(SharedString::from(format!(
            "store-install/{name}/{}",
            release.version
        )))
        .label(label)
        .loading(self.is_pending(name, &release.version))
        .disabled(installed || !release.compatible || self.pending.is_some())
        .on_click(
            cx.listener(move |view, _, _, cx| view.install(extension.clone(), version.clone(), cx)),
        )
    }

    /// 卡片上的安装入口安装目录里的第一个兼容版本；扩展已安装或没有兼容版本时
    /// 禁用并说明原因，不提供契约之外的升级动作。
    fn card_install_button(&self, entry: &StoreExtension, cx: &Context<Self>) -> Button {
        if entry.installed {
            return Button::new(SharedString::from(format!(
                "store-install/{}/installed",
                entry.name
            )))
            .label("已安装")
            .disabled(true);
        }

        match entry.versions.iter().find(|release| release.compatible) {
            Some(release) => self.install_button(&entry.name, release, false, cx),
            None => Button::new(SharedString::from(format!(
                "store-install/{}/unavailable",
                entry.name
            )))
            .label(if entry.versions.is_empty() {
                "无可用版本"
            } else {
                "无兼容版本"
            })
            .disabled(true),
        }
    }

    fn render_card(&self, entry: &StoreExtension, cx: &Context<Self>) -> AnyElement {
        let name = entry.name.clone();
        let body = v_flex()
            .gap_2()
            .w_full()
            .min_w_0()
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .min_w_0()
                    .child(extension_mark(&entry.label, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap_1()
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_base()
                                    .font_semibold()
                                    .text_color(cx.theme().foreground)
                                    .child(SharedString::from(entry.label.clone())),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_xs()
                                    .font_family(cx.theme().mono_font_family.clone())
                                    .text_color(cx.theme().muted_foreground)
                                    .child(SharedString::from(entry.name.clone())),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(installed_tag(entry.installed)),
            )
            .child(MutedText::new(
                SharedString::from(format!("store-card-summary/{}", entry.name)),
                version_summary(entry),
            ));

        v_flex()
            .w_80()
            .min_w_0()
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius_lg)
            .bg(cx.theme().group_box)
            .child(
                Button::new(SharedString::from(format!("store-open/{}", entry.name)))
                    .ghost()
                    .h_auto()
                    .w_full()
                    .min_w_0()
                    .rounded(cx.theme().radius_lg)
                    .p_3()
                    .accessibility_label(SharedString::from(format!("查看 {} 详情", entry.label)))
                    .on_click(cx.listener(move |view, _, _, cx| view.select(name.as_str(), cx)))
                    .child(body),
            )
            .child(
                h_flex()
                    .px_3()
                    .pb_3()
                    .justify_end()
                    .child(self.card_install_button(entry, cx)),
            )
            .into_any_element()
    }

    fn render_artifact(&self, version: &str, kind: &str, artifact: &StoreArtifact) -> AnyElement {
        MutedText::new(
            SharedString::from(format!("store-artifact/{version}/{kind}")),
            format!(
                "{kind} · {} · sha256 {}",
                format_bytes(artifact.size),
                truncated_sha256(&artifact.sha256)
            ),
        )
        .into_any_element()
    }

    fn render_version(
        &self,
        entry: &StoreExtension,
        release: &StoreVersion,
        cx: &Context<Self>,
    ) -> AnyElement {
        let compatibility = if release.compatible {
            Tag::success().small().child("兼容")
        } else {
            Tag::warning().small().child("ABI 不兼容")
        };
        ListRow::new(SharedString::from(format!(
            "store-version/{}/{}",
            entry.name, release.version
        )))
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap_3()
                .child(
                    v_flex()
                        .min_w_0()
                        .gap_1()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .text_base()
                                        .font_semibold()
                                        .text_color(cx.theme().foreground)
                                        .child(SharedString::from(release.version.clone())),
                                )
                                .child(compatibility),
                        )
                        .child(MutedText::new(
                            SharedString::from(format!(
                                "store-version-abi/{}/{}",
                                entry.name, release.version
                            )),
                            format!("ABI {}", release.abi),
                        )),
                )
                .child(self.install_button(&entry.name, release, entry.installed, cx)),
        )
        .child(self.render_artifact(&release.version, "清单产物", &release.manifest))
        .child(self.render_artifact(&release.version, "组件产物", &release.wasm))
        .into_any_element()
    }

    fn render_detail(&self, entry: &StoreExtension, cx: &Context<Self>) -> AnyElement {
        let theme = WorkbenchTheme::get(cx);
        let versions = v_flex().w_full().gap(px(6.)).children(
            entry
                .versions
                .iter()
                .map(|release| self.render_version(entry, release, cx)),
        );

        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(12.))
            .child(
                h_flex().child(
                    Button::new("store-back")
                        .ghost()
                        .xsmall()
                        .label("返回商店")
                        .on_click(cx.listener(|view, _, _, cx| view.clear_selection(cx))),
                ),
            )
            .child(
                h_flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(9.))
                    .pb(px(13.))
                    .border_b_1()
                    .border_color(theme.border_soft)
                    .child(extension_mark(&entry.label, cx))
                    .child(
                        v_flex()
                            .min_w_0()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_semibold()
                                    .text_color(theme.fg)
                                    .child(entry.label.clone()),
                            )
                            .child(div().text_size(FONT_META).text_color(theme.muted).child(
                                format!(
                                    "扩展 ID {} · 目录提供 {} 个版本",
                                    entry.name,
                                    entry.versions.len()
                                ),
                            )),
                    )
                    .child(installed_tag(entry.installed)),
            )
            .children(self.feedback_element())
            .child(crate::workbench::theme::section_heading(
                &theme,
                "版本",
                Some(format!("共 {} 个发布版本", entry.versions.len())),
            ))
            .when(entry.versions.is_empty(), |content| {
                content.child(MutedText::new(
                    "store-detail-versions-empty",
                    "目录暂时没有发布版本。",
                ))
            })
            .when(!entry.versions.is_empty(), |content| {
                content.child(versions)
            })
            .into_any_element()
    }

    fn render_list(&self, cx: &Context<Self>) -> AnyElement {
        let content = match &self.catalog {
            Catalog::Loading => {
                MutedText::new("store-loading", "正在读取官方扩展目录…").into_any_element()
            }
            Catalog::Failed(error) => {
                Feedback::error("store-catalog-error", error.clone()).into_any_element()
            }
            Catalog::Loaded(entries) if entries.is_empty() => {
                MutedText::new("store-empty", "目录暂时没有可用扩展。").into_any_element()
            }
            Catalog::Loaded(entries) => {
                let installed = entries.iter().filter(|entry| entry.installed).count();
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(MutedText::new(
                        "store-count",
                        format!("共 {} 个扩展，{installed} 个已安装。", entries.len()),
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .items_start()
                            .flex_wrap()
                            .gap_3()
                            .children(entries.iter().map(|entry| self.render_card(entry, cx))),
                    )
                    .into_any_element()
            }
        };

        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(12.))
            .child(
                h_flex()
                    .justify_between()
                    .items_start()
                    .gap(px(12.))
                    .pb(px(13.))
                    .border_b_1()
                    .border_color(theme.border_soft)
                    .child(crate::workbench::theme::page_heading(
                        &theme,
                        "扩展商店",
                        Some("从官方目录安装扩展；安装会写入当前连接的宿主。".to_owned()),
                    ))
                    .child(
                        Button::new("refresh-store")
                            .label("刷新目录")
                            .outline()
                            .xsmall()
                            .disabled(
                                self.pending.is_some() || matches!(self.catalog, Catalog::Loading),
                            )
                            .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                    ),
            )
            .children(self.feedback_element())
            .child(content)
            .into_any_element()
    }
}

fn selected_entry<'a>(entries: &'a [StoreExtension], name: &str) -> Option<&'a StoreExtension> {
    entries.iter().find(|entry| entry.name == name)
}

/// 扩展契约没有图标字段：用显示名的第一个字符作为身份回退，不冒充扩展提供的图标。
fn extension_mark(label: &str, cx: &App) -> Div {
    let initial = label
        .chars()
        .next()
        .map_or_else(|| "?".to_owned(), |initial| initial.to_string());

    h_flex()
        .size_8()
        .flex_shrink_0()
        .justify_center()
        .rounded(cx.theme().radius)
        .bg(cx.theme().secondary)
        .text_color(cx.theme().secondary_foreground)
        .text_sm()
        .font_semibold()
        .child(initial)
}

/// 安装状态只有扩展级的布尔值，契约没有“已安装版本”和升级信息。
fn installed_tag(installed: bool) -> Tag {
    if installed {
        Tag::success().small().child("已安装")
    } else {
        Tag::secondary().small().child("未安装")
    }
}

fn version_summary(entry: &StoreExtension) -> String {
    let Some(first) = entry.versions.first() else {
        return "目录暂时没有可用版本。".to_owned();
    };
    let listed = entry
        .versions
        .iter()
        .take(2)
        .map(|release| release.version.as_str())
        .collect::<Vec<_>>()
        .join("、");
    let mut summary = if entry.versions.len() <= 2 {
        format!("版本 {listed}")
    } else {
        format!("版本 {listed} 等 {} 个", entry.versions.len())
    };
    summary.push_str(&format!(" · ABI {}", first.abi));
    summary
}

/// sha256 是 64 位十六进制；卡片和详情只在需要完整校验时由调用方另行读取原值。
fn truncated_sha256(sha256: &str) -> String {
    const VISIBLE: usize = 12;

    match sha256.get(..VISIBLE) {
        Some(prefix) if sha256.len() > VISIBLE => format!("{prefix}…"),
        _ => sha256.to_owned(),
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
        match self.selected_entry() {
            Some(entry) => self.render_detail(entry, cx),
            None => self.render_list(cx),
        }
    }
}

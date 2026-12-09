use std::collections::{BTreeMap, BTreeSet};

use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, Context, Entity, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Subscription, Task, Window,
    component::{
        Disableable as _, IndexPath, Sizable as _,
        button::{Button, ButtonVariants as _},
        checkbox::Checkbox,
        form::{Field, Form},
        h_flex,
        input::{Input, InputContentType, InputEvent, InputState, Textarea, TextareaState},
        select::{Select, SelectItem, SelectState},
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};
use guyu_api::{
    CAP_HTTP_FETCH, CapabilityRequest, ConfigField, ConfigValueType, ExtensionDeclaration, Grant,
    validate_grant,
};
use serde_json::{Map, Number, Value};

use guyu_client::{Client, ClientError, ExtensionConfigStatus, ExtensionGrants};
use guyu_ui::{Feedback, Heading, MutedText, PageHeader};

const PAGE_SIZE: usize = 20;

struct ExtensionSummary {
    name: String,
    label: String,
    page: bool,
}

enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

struct Selection {
    extension_id: String,
    detail: Load<Box<ExtensionDetail>>,
}

#[derive(PartialEq, Eq)]
enum Operation {
    SaveConfig,
    SaveGrants,
    RunAction(String),
}

#[derive(Default)]
struct OperationFeedback {
    message: Option<String>,
    error: Option<String>,
}

struct ExtensionDetail {
    declaration: ExtensionDeclaration,
    config: ExtensionConfigStatus,
    fields: Vec<Setting>,
    grants: Load<GrantDraft>,
    config_feedback: OperationFeedback,
    grant_feedback: OperationFeedback,
    action_feedback: OperationFeedback,
    _subscriptions: Vec<Subscription>,
}

struct GrantDraft {
    saved: ExtensionGrants,
    edited: ExtensionGrants,
}

#[derive(Clone)]
struct Choice {
    label: SharedString,
    value: Value,
}

impl SelectItem for Choice {
    type Value = Value;

    fn title(&self) -> SharedString {
        self.label.clone()
    }

    fn value(&self) -> &Value {
        &self.value
    }
}

enum SettingControl {
    Input(Entity<InputState>),
    Textarea(Entity<TextareaState>),
    Select(Entity<SelectState<Vec<Choice>>>),
}

struct Setting {
    declaration: ConfigField,
    control: SettingControl,
    reset: bool,
    error: Option<String>,
}

pub(crate) struct Extensions {
    client: Client,
    list: Load<Vec<ExtensionSummary>>,
    list_page: usize,
    selection: Option<Selection>,
    operation: Option<Operation>,
    request: Option<Task<()>>,
    list_request: Option<Task<()>>,
}

impl Extensions {
    /// 打开当前服务器的扩展列表，离开控制台后会取消未完成的读取。
    pub(crate) fn new(cx: &mut Context<Self>, client: Client) -> Self {
        let mut view = Self {
            client,
            list: Load::Loading,
            list_page: 0,
            selection: None,
            operation: None,
            request: None,
            list_request: None,
        };
        view.refresh(cx);
        view
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.list = Load::Loading;
        self.list_page = 0;
        let client = self.client.clone();
        self.list_request = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = load_extensions(&client).await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.list = match result {
                    Ok(list) => Load::Ready(list),
                    Err(error) => Load::Failed(format!("无法读取扩展列表。{error}")),
                };
                cx.notify();
            }) {
                tracing::debug!(%error, "扩展列表返回时页面已关闭");
            }
        }));
        cx.notify();
    }

    pub(crate) fn pages(&self) -> impl Iterator<Item = (&str, &str)> {
        let list = match &self.list {
            Load::Ready(list) => list.as_slice(),
            _ => &[],
        };
        list.iter()
            .filter(|entry| entry.page)
            .map(|entry| (entry.name.as_str(), entry.label.as_str()))
    }

    pub(crate) fn selected_extension(&self) -> Option<&str> {
        self.selection
            .as_ref()
            .map(|selection| selection.extension_id.as_str())
    }

    pub(crate) fn select(
        &mut self,
        extension_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.operation.is_some() {
            return self.selected_extension() == Some(extension_id.as_str());
        }
        if self.selection.as_ref().is_some_and(|selection| {
            selection.extension_id == extension_id && !matches!(selection.detail, Load::Failed(_))
        }) {
            return true;
        }
        self.selection = Some(Selection {
            extension_id: extension_id.clone(),
            detail: Load::Loading,
        });
        let client = self.client.clone();
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let (declaration, config, grants) = futures_util::join!(
                client.get_extension(&extension_id),
                client.get_extension_config(&extension_id),
                client.get_extension_grants(&extension_id),
            );
            let result =
                declaration.and_then(|declaration| config.map(|config| (declaration, config)));
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                let Some(selection) = view.selection.as_mut() else {
                    return;
                };
                if selection.extension_id != extension_id {
                    return;
                }
                selection.detail = match result {
                    Ok((declaration, config)) => Load::Ready(Box::new(ExtensionDetail::new(
                        declaration,
                        config,
                        grant_result(grants),
                        window,
                        cx,
                    ))),
                    Err(error) => Load::Failed(format!("无法读取扩展详情。{error}")),
                };
                cx.notify();
            }) {
                tracing::debug!(%error, "扩展详情返回时页面已关闭");
            }
        }));
        cx.notify();
        true
    }

    fn detail_mut(&mut self) -> Option<&mut ExtensionDetail> {
        match &mut self.selection.as_mut()?.detail {
            Load::Ready(detail) => Some(detail),
            Load::Loading | Load::Failed(_) => None,
        }
    }

    pub(crate) fn close_detail(&mut self, cx: &mut Context<Self>) -> bool {
        if self.operation.is_some() {
            return false;
        }
        self.request = None;
        self.selection = None;
        cx.notify();
        true
    }

    fn save_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(detail) = self.detail_mut() else {
            return;
        };
        detail.config_feedback = OperationFeedback::default();
        let Some(patch) = detail.config_patch(cx) else {
            cx.notify();
            return;
        };
        if patch.is_empty() {
            return;
        }

        let extension_id = detail.declaration.name.clone();
        let client = self.client.clone();
        self.operation = Some(Operation::SaveConfig);
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client.patch_extension_config(&extension_id, &patch).await;
            let capabilities = if result.is_ok() {
                Some(client.get_extension(&extension_id).await)
            } else {
                None
            };
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.operation = None;
                if let Some(detail) = view.detail_mut() {
                    match result {
                        Ok(config) => {
                            detail.replace_config(config, window, cx);
                            detail.config_feedback.message = Some("配置已保存".into());
                            match capabilities {
                                Some(Ok(declaration)) => {
                                    detail.declaration.capabilities = declaration.capabilities;
                                }
                                Some(Err(error)) => {
                                    detail.grants = Load::Failed(format!(
                                        "配置已保存，但无法刷新授权范围。{error}"
                                    ));
                                }
                                None => {}
                            }
                        }
                        Err(error) => {
                            detail.config_feedback.error = Some(format!("无法保存配置。{error}"));
                        }
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "配置保存结果返回时页面已关闭");
            }
        }));
        cx.notify();
    }

    fn save_grants(&mut self, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(detail) = self.detail_mut() else {
            return;
        };
        let Load::Ready(grants) = &detail.grants else {
            return;
        };
        if grants.saved == grants.edited {
            return;
        }
        let extension_id = detail.declaration.name.clone();
        let grants = grants.edited.clone();
        detail.grant_feedback = OperationFeedback::default();
        let client = self.client.clone();
        self.operation = Some(Operation::SaveGrants);
        self.request = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.put_extension_grants(&extension_id, &grants).await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.operation = None;
                if let Some(detail) = view.detail_mut() {
                    match result {
                        Ok(saved) => {
                            detail.grants = Load::Ready(GrantDraft::new(saved));
                            detail.grant_feedback.message = Some("授权已保存".into());
                        }
                        Err(error) => {
                            detail.grant_feedback.error = Some(format!("无法保存授权。{error}"));
                        }
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "授权保存结果返回时页面已关闭");
            }
        }));
        cx.notify();
    }

    fn run_action(&mut self, action_id: String, label: String, cx: &mut Context<Self>) {
        if self.operation.is_some() {
            return;
        }
        let Some(detail) = self.detail_mut() else {
            return;
        };
        detail.action_feedback = OperationFeedback::default();
        let extension_id = detail.declaration.name.clone();
        let client = self.client.clone();
        self.operation = Some(Operation::RunAction(action_id.clone()));
        self.request = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.run_extension_action(&extension_id, &action_id).await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.operation = None;
                if let Some(detail) = view.detail_mut() {
                    match result {
                        Ok(result) if result.is_empty() => {
                            detail.action_feedback.message = Some(format!("{label}已完成"));
                        }
                        Ok(result) => {
                            detail.action_feedback.message = Some(format!("{label}结果\n{result}"));
                        }
                        Err(error) => {
                            detail.action_feedback.error =
                                Some(format!("无法执行「{label}」。{error}"));
                        }
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "扩展操作结果返回时页面已关闭");
            }
        }));
        cx.notify();
    }

    fn edit_grant(
        &mut self,
        capability_id: &str,
        host: Option<&str>,
        checked: bool,
        cx: &mut Context<Self>,
    ) {
        if self.operation.is_some() {
            return;
        }
        let Some(detail) = self.detail_mut() else {
            return;
        };
        let Load::Ready(grants) = &mut detail.grants else {
            return;
        };
        match host {
            Some(host) => {
                let grant = grants
                    .edited
                    .entry(capability_id.to_owned())
                    .or_insert_with(|| Grant {
                        granted: true,
                        hosts: Vec::new(),
                    });
                if checked {
                    if !grant.granted {
                        grant.hosts.clear();
                        grant.granted = true;
                    }
                    if !grant.hosts.iter().any(|entry| entry == host) {
                        grant.hosts.push(host.to_owned());
                    }
                } else {
                    grant.hosts.retain(|entry| entry != host);
                    if grant.hosts.is_empty() {
                        grants.edited.remove(capability_id);
                    }
                }
            }
            None if checked => {
                grants.edited.insert(
                    capability_id.to_owned(),
                    Grant {
                        granted: true,
                        hosts: Vec::new(),
                    },
                );
            }
            None => {
                grants.edited.remove(capability_id);
            }
        }
        detail.grant_feedback = OperationFeedback::default();
        cx.notify();
    }

    fn toggle_reset(&mut self, key: &str, cx: &mut Context<Self>) {
        if let Some(detail) = self.detail_mut()
            && let Some(setting) = detail
                .fields
                .iter_mut()
                .find(|field| field.declaration.key == key)
        {
            setting.reset = !setting.reset;
            setting.error = None;
            detail.config_feedback = OperationFeedback::default();
            cx.notify();
        }
    }

    fn render_list(&self, cx: &Context<Self>) -> AnyElement {
        match &self.list {
            Load::Loading => {
                MutedText::new("extensions-loading", "正在读取已加载的扩展").into_any_element()
            }
            Load::Failed(error) => {
                Feedback::error("extensions-list-error", error.clone()).into_any_element()
            }
            Load::Ready(list) if list.is_empty() => {
                MutedText::new("extensions-empty", "这台服务器没有已加载的扩展。")
                    .into_any_element()
            }
            Load::Ready(list) => {
                let start = self.list_page * PAGE_SIZE;
                let end = (start + PAGE_SIZE).min(list.len());
                v_flex()
                    .gap_2()
                    .children(list.iter().skip(start).take(PAGE_SIZE).map(|extension| {
                        let id = extension.name.clone();
                        Button::new(SharedString::from(format!("extension-{}", extension.name)))
                            .outline()
                            .label(format!("{} · {}", extension.label, extension.name))
                            .on_click(cx.listener(move |view, _, window, cx| {
                                view.select(id.clone(), window, cx);
                            }))
                    }))
                    .when(list.len() > PAGE_SIZE, |list_view| {
                        list_view.child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new("extensions-previous-page")
                                        .ghost()
                                        .label("上一页")
                                        .disabled(start == 0)
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.list_page = view.list_page.saturating_sub(1);
                                            cx.notify();
                                        })),
                                )
                                .child(MutedText::new(
                                    "extensions-page-range",
                                    format!("第 {}–{} 项，共 {} 项", start + 1, end, list.len()),
                                ))
                                .child(
                                    Button::new("extensions-next-page")
                                        .ghost()
                                        .label("下一页")
                                        .disabled(end == list.len())
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.list_page += 1;
                                            cx.notify();
                                        })),
                                ),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    fn render_detail(&self, selection: &Selection, cx: &Context<Self>) -> AnyElement {
        let busy = self.operation.is_some();
        let edited = matches!(&selection.detail, Load::Ready(detail) if detail.has_changes(cx));
        v_flex()
            .gap_4()
            .child(
                h_flex().child(
                    Button::new("extensions-back")
                        .ghost()
                        .label(if edited {
                            "放弃更改并返回"
                        } else {
                            "返回扩展"
                        })
                        .disabled(busy)
                        .on_click(cx.listener(|view, _, _, cx| {
                            view.close_detail(cx);
                        })),
                ),
            )
            .child(match &selection.detail {
                Load::Loading => MutedText::new("extension-detail-loading", "正在读取扩展详情")
                    .into_any_element(),
                Load::Failed(error) => {
                    let id = selection.extension_id.clone();
                    v_flex()
                        .gap_2()
                        .child(Feedback::error("extension-detail-error", error.clone()))
                        .child(
                            h_flex().child(
                                Button::new("extension-retry").label("重新读取").on_click(
                                    cx.listener(move |view, _, window, cx| {
                                        view.select(id.clone(), window, cx);
                                    }),
                                ),
                            ),
                        )
                        .into_any_element()
                }
                Load::Ready(detail) => v_flex()
                    .gap_6()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(Heading::page(
                                "extension-detail-heading",
                                detail.declaration.label.clone(),
                            ))
                            .child(MutedText::new(
                                "extension-detail-meta",
                                format!(
                                    "{} · ABI {} · {} → {}",
                                    detail.declaration.name,
                                    detail.declaration.abi,
                                    detail.declaration.input.as_str(),
                                    detail.declaration.output.as_str()
                                ),
                            )),
                    )
                    .child(self.render_config(detail, cx))
                    .when(!detail.declaration.capabilities.is_empty(), |content| {
                        content.child(self.render_grants(detail, cx))
                    })
                    .when(!detail.declaration.actions.is_empty(), |content| {
                        content.child(self.render_actions(detail, cx))
                    })
                    .into_any_element(),
            })
            .into_any_element()
    }

    fn render_config(&self, detail: &ExtensionDetail, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.operation.is_some();
        let saving = self.operation == Some(Operation::SaveConfig);
        let mut previous_group = None;

        v_flex()
            .gap_3()
            .child(Heading::section("extension-config-heading", "配置"))
            .when(detail.fields.is_empty(), |content| {
                content.child(MutedText::new(
                    "extension-config-empty",
                    "这个扩展没有配置项。",
                ))
            })
            .children(detail.fields.iter().map(|field| {
                let group = field.declaration.group.as_deref();
                let show_group = group != previous_group;
                previous_group = group;
                v_flex()
                    .gap_2()
                    .when_some(group.filter(|_| show_group), |row, group| {
                        row.child(Heading::section(
                            SharedString::from(format!(
                                "extension-group-{}-{}",
                                group, field.declaration.key
                            )),
                            group.to_owned(),
                        ))
                    })
                    .child(Form::new().child(self.render_field(field, &detail.config, busy, cx)))
            }))
            .when(!detail.fields.is_empty(), |content| {
                content.child(
                    h_flex().child(
                        Button::new("extension-save-config")
                            .primary()
                            .label("保存配置")
                            .loading(saving)
                            .disabled(busy || !detail.config_has_changes(cx))
                            .on_click(
                                cx.listener(|view, _, window, cx| view.save_config(window, cx)),
                            ),
                    ),
                )
            })
            .child(detail.config_feedback.render("extension-config-feedback"))
    }

    fn render_field(
        &self,
        setting: &Setting,
        config: &ExtensionConfigStatus,
        busy: bool,
        cx: &Context<Self>,
    ) -> Field {
        let key = &setting.declaration.key;
        let secret = setting.declaration.value_type == ConfigValueType::Secret;
        let configured = config
            .configured_secrets
            .get(key)
            .copied()
            .unwrap_or_default();
        let has_value = configured || config.values.contains_key(key);
        let id = key.clone();
        let disabled = busy || setting.reset;
        let label = setting.declaration.label.clone();
        let control = match &setting.control {
            SettingControl::Input(input) => Input::new(input)
                .aria_label(label.clone())
                .disabled(disabled)
                .when(secret, |input| {
                    input.content_type(InputContentType::Password)
                })
                .into_any_element(),
            SettingControl::Textarea(input) => Textarea::new(input)
                .aria_label(label.clone())
                .disabled(disabled)
                .into_any_element(),
            SettingControl::Select(select) => Select::new(select)
                .accessibility_label(label.clone())
                .placeholder("请选择")
                .disabled(disabled)
                .into_any_element(),
        };
        Field::new()
            .label(label.clone())
            .required(setting.declaration.required)
            .when_some(
                setting.declaration.description.clone(),
                |field, description| field.description(description),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(control)
                    .when_some(setting.error.clone(), |content, error| {
                        content.child(Feedback::error(
                            SharedString::from(format!("extension-field-error-{key}")),
                            error,
                        ))
                    })
                    .when(secret || has_value || setting.reset, |content| {
                        content.child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .when(secret, |row| {
                                    row.child(MutedText::new(
                                        SharedString::from(format!("extension-secret-state-{key}")),
                                        if configured {
                                            "已设置，留空保留"
                                        } else {
                                            "未设置"
                                        },
                                    ))
                                })
                                .when(has_value || setting.reset, |row| {
                                    row.child(
                                        Button::new(SharedString::from(format!(
                                            "extension-reset-{key}"
                                        )))
                                        .ghost()
                                        .small()
                                        .label(if setting.reset {
                                            "撤销清除"
                                        } else {
                                            "清除覆盖"
                                        })
                                        .accessibility_label(if setting.reset {
                                            format!("撤销清除{label}")
                                        } else {
                                            format!("清除{label}的覆盖值")
                                        })
                                        .disabled(busy)
                                        .on_click(
                                            cx.listener(move |view, _, _, cx| {
                                                view.toggle_reset(&id, cx)
                                            }),
                                        ),
                                    )
                                }),
                        )
                    })
                    .when(setting.reset, |content| {
                        content.child(MutedText::new(
                            SharedString::from(format!("extension-reset-hint-{key}")),
                            "保存时移除此处的覆盖值。服务器可能继续使用默认值或其他配置来源。",
                        ))
                    }),
            )
    }

    fn render_grants(&self, detail: &ExtensionDetail, cx: &Context<Self>) -> impl IntoElement {
        let busy = self.operation.is_some();
        let saving = self.operation == Some(Operation::SaveGrants);
        v_flex()
            .gap_3()
            .child(Heading::section("extension-grant-heading", "授权"))
            .child(match &detail.grants {
                Load::Loading => {
                    MutedText::new("extension-grants-loading", "正在读取授权").into_any_element()
                }
                Load::Failed(error) => {
                    Feedback::error("extension-grants-error", error.clone()).into_any_element()
                }
                Load::Ready(grants) => v_flex()
                    .gap_3()
                    .children(
                        detail
                            .declaration
                            .capabilities
                            .iter()
                            .map(|request| self.render_grant(request, grants, busy, cx)),
                    )
                    .child(
                        h_flex().child(
                            Button::new("extension-save-grants")
                                .label("保存授权")
                                .loading(saving)
                                .disabled(busy || grants.saved == grants.edited)
                                .on_click(cx.listener(|view, _, _, cx| view.save_grants(cx))),
                        ),
                    )
                    .child(detail.grant_feedback.render("extension-grant-feedback"))
                    .into_any_element(),
            })
    }

    fn render_grant(
        &self,
        request: &CapabilityRequest,
        grants: &GrantDraft,
        busy: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = request.id.clone();
        let grant = grants.edited.get(&id);
        if request.id != CAP_HTTP_FETCH {
            return Checkbox::new(SharedString::from(format!("extension-grant-{id}")))
                .label(id.clone())
                .checked(grant.is_some_and(|grant| grant.granted))
                .disabled(busy)
                .on_change(
                    cx.listener(move |view, checked, _, cx| {
                        view.edit_grant(&id, None, *checked, cx)
                    }),
                )
                .into_any_element();
        }
        let hosts: BTreeSet<_> = request
            .hosts
            .iter()
            .chain(grant.into_iter().flat_map(|grant| &grant.hosts))
            .collect();
        v_flex()
            .gap_2()
            .child(div().child(request.id.clone()))
            .child(MutedText::new(
                SharedString::from(format!("extension-grant-hint-{id}")),
                "选中允许访问的主机及其子域名。",
            ))
            .when(hosts.is_empty(), |column| {
                column.child(MutedText::new(
                    SharedString::from(format!("extension-grant-empty-{id}")),
                    "先配置服务地址，再选择允许访问的主机。",
                ))
            })
            .children(hosts.into_iter().map(|host| {
                let id = id.clone();
                let host = host.clone();
                let checked =
                    grant.is_some_and(|grant| grant.granted && grant.hosts.contains(&host));
                let valid = validate_grant(
                    request,
                    &Grant {
                        granted: true,
                        hosts: vec![host.clone()],
                    },
                )
                .is_ok();
                Checkbox::new(SharedString::from(format!("extension-grant-{id}-{host}")))
                    .label(if valid {
                        host.clone()
                    } else {
                        format!("{host}（已超出当前范围）")
                    })
                    .checked(checked)
                    .disabled(busy || (!valid && !checked))
                    .on_change(cx.listener(move |view, checked, _, cx| {
                        view.edit_grant(&id, Some(&host), *checked, cx)
                    }))
            }))
            .into_any_element()
    }

    fn render_actions(&self, detail: &ExtensionDetail, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(Heading::section("extension-actions-heading", "操作"))
            .child(h_flex().flex_wrap().gap_2().children(detail.declaration.actions.iter().map(|action| {
                let id = action.id.clone();
                let label = action.label.clone();
                Button::new(SharedString::from(format!("extension-action-{id}"))).outline().label(label.clone())
                    .loading(matches!(&self.operation, Some(Operation::RunAction(running)) if running == &id))
                    .disabled(self.operation.is_some())
                    .on_click(cx.listener(move |view, _, _, cx| view.run_action(id.clone(), label.clone(), cx)))
            })))
            .child(detail.action_feedback.render("extension-action-feedback"))
    }
}

impl Render for Extensions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.selection {
            Some(selection) => self.render_detail(selection, cx),
            None => v_flex()
                .gap_4()
                .child(
                    PageHeader::new("extensions-header", "扩展").action(
                        Button::new("extensions-refresh")
                            .ghost()
                            .label("刷新")
                            .disabled(matches!(self.list, Load::Loading))
                            .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                    ),
                )
                .child(self.render_list(cx))
                .into_any_element(),
        }
    }
}

impl ExtensionDetail {
    fn new(
        declaration: ExtensionDeclaration,
        config: ExtensionConfigStatus,
        grants: Load<GrantDraft>,
        window: &mut Window,
        cx: &mut Context<Extensions>,
    ) -> Self {
        let mut detail = Self {
            declaration,
            config: ExtensionConfigStatus {
                values: Map::new(),
                configured_secrets: BTreeMap::new(),
            },
            fields: Vec::new(),
            grants,
            config_feedback: OperationFeedback::default(),
            grant_feedback: OperationFeedback::default(),
            action_feedback: OperationFeedback::default(),
            _subscriptions: Vec::new(),
        };
        detail.replace_config(config, window, cx);
        detail
    }

    fn replace_config(
        &mut self,
        config: ExtensionConfigStatus,
        window: &mut Window,
        cx: &mut Context<Extensions>,
    ) {
        self._subscriptions.clear();
        self.fields = self
            .declaration
            .config
            .iter()
            .map(|field| {
                let control = SettingControl::new(field, config.values.get(&field.key), window, cx);
                control.observe(&mut self._subscriptions, window, cx);
                Setting {
                    declaration: field.clone(),
                    control,
                    reset: false,
                    error: None,
                }
            })
            .collect();
        self.config = config;
    }

    fn config_has_changes(&self, cx: &App) -> bool {
        self.fields
            .iter()
            .any(|field| field.has_change(self.config.values.get(&field.declaration.key), cx))
    }

    fn has_changes(&self, cx: &App) -> bool {
        self.config_has_changes(cx)
            || matches!(&self.grants, Load::Ready(grants) if grants.saved != grants.edited)
    }

    fn config_patch(&mut self, cx: &App) -> Option<Map<String, Value>> {
        let mut patch = Map::new();
        let mut invalid = false;
        for field in &mut self.fields {
            let key = &field.declaration.key;
            field.error = None;
            if field.has_change(self.config.values.get(key), cx) {
                match field.patch_value(cx) {
                    Ok(Some(value)) => {
                        patch.insert(key.clone(), value);
                    }
                    Ok(None) => {}
                    Err(error) => {
                        invalid = true;
                        field.error = Some(error);
                    }
                }
            }
        }
        (!invalid).then_some(patch)
    }
}

impl Setting {
    fn has_change(&self, baseline: Option<&Value>, cx: &App) -> bool {
        if self.reset {
            return true;
        }
        match &self.control {
            SettingControl::Input(input) => self.text_changed(&input.read(cx).value(), baseline),
            SettingControl::Textarea(input) => self.text_changed(&input.read(cx).value(), baseline),
            SettingControl::Select(select) => select
                .read(cx)
                .selected_value()
                .is_some_and(|value| Some(value) != baseline),
        }
    }

    fn text_changed(&self, text: &str, baseline: Option<&Value>) -> bool {
        if self.declaration.value_type == ConfigValueType::Secret {
            !text.is_empty()
        } else {
            text != display_value(baseline)
        }
    }

    fn patch_value(&self, cx: &App) -> Result<Option<Value>, String> {
        if self.reset {
            return Ok(Some(Value::Null));
        }
        let value = match &self.control {
            SettingControl::Input(input) => self.parse_text(&input.read(cx).value())?,
            SettingControl::Textarea(input) => self.parse_text(&input.read(cx).value())?,
            SettingControl::Select(select) => select.read(cx).selected_value().cloned(),
        };
        if let Some(value) = &value {
            self.declaration
                .matches(value)
                .map_err(|error| error.to_string())?;
        }
        Ok(value)
    }

    fn parse_text(&self, text: &str) -> Result<Option<Value>, String> {
        if text.is_empty() {
            return Ok(None);
        }
        if self.declaration.value_type == ConfigValueType::Number {
            return text
                .trim()
                .parse::<Number>()
                .map(Value::Number)
                .map(Some)
                .map_err(|_| format!("请输入有效数字，当前值为「{text}」。"));
        }
        Ok(Some(Value::String(text.to_owned())))
    }
}

impl SettingControl {
    fn new(
        field: &ConfigField,
        baseline: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Extensions>,
    ) -> Self {
        let placeholder = field.placeholder.clone().unwrap_or_default();
        match field.value_type {
            ConfigValueType::Bool => Self::select(
                vec![
                    Choice {
                        label: "是".into(),
                        value: Value::Bool(true),
                    },
                    Choice {
                        label: "否".into(),
                        value: Value::Bool(false),
                    },
                ],
                baseline,
                window,
                cx,
            ),
            ConfigValueType::Enum => Self::select(
                field
                    .options
                    .iter()
                    .map(|option| Choice {
                        label: option.label.clone().into(),
                        value: Value::String(option.value.clone()),
                    })
                    .collect(),
                baseline,
                window,
                cx,
            ),
            ConfigValueType::String
            | ConfigValueType::Secret
            | ConfigValueType::Number
            | ConfigValueType::Url => {
                let secret = field.value_type == ConfigValueType::Secret;
                let text = if secret {
                    String::new()
                } else {
                    display_value(baseline)
                };
                // TextareaState does not support masking in GPUI Kit 0.13.
                if field.multiline && !secret {
                    Self::Textarea(cx.new(|cx| {
                        TextareaState::new(window, cx)
                            .placeholder(placeholder)
                            .default_value(text)
                    }))
                } else {
                    Self::Input(cx.new(|cx| {
                        InputState::new(window, cx)
                            .masked(secret)
                            .placeholder(placeholder)
                            .default_value(text)
                    }))
                }
            }
        }
    }

    fn select(
        choices: Vec<Choice>,
        baseline: Option<&Value>,
        window: &mut Window,
        cx: &mut Context<Extensions>,
    ) -> Self {
        let selected = baseline
            .and_then(|value| choices.iter().position(|choice| &choice.value == value))
            .map(IndexPath::new);
        Self::Select(cx.new(|cx| SelectState::new(choices, selected, window, cx)))
    }

    fn observe(
        &self,
        subscriptions: &mut Vec<Subscription>,
        window: &mut Window,
        cx: &mut Context<Extensions>,
    ) {
        match self {
            Self::Input(input) => {
                subscriptions.push(
                    cx.subscribe_in(input, window, |view, _, event, window, cx| match event {
                        InputEvent::Change => cx.notify(),
                        InputEvent::PressEnter { .. } => view.save_config(window, cx),
                        _ => {}
                    }),
                );
            }
            Self::Textarea(input) => subscriptions.push(cx.observe(input, |_, _, cx| cx.notify())),
            Self::Select(select) => subscriptions.push(cx.observe(select, |_, _, cx| cx.notify())),
        }
    }
}

impl OperationFeedback {
    fn render(&self, id: &'static str) -> impl IntoElement {
        v_flex()
            .gap_1()
            .children(
                self.error
                    .clone()
                    .map(|error| Feedback::error(SharedString::from(format!("{id}-error")), error)),
            )
            .children(self.message.clone().map(|message| {
                Feedback::success(SharedString::from(format!("{id}-message")), message)
            }))
    }
}

impl GrantDraft {
    fn new(saved: ExtensionGrants) -> Self {
        Self {
            edited: saved.clone(),
            saved,
        }
    }
}

async fn load_extensions(client: &Client) -> Result<Vec<ExtensionSummary>, ClientError> {
    let mut list = Vec::new();
    let mut cursor = None;
    let mut seen_cursors = BTreeSet::new();
    let mut seen_extensions = BTreeSet::new();
    loop {
        let page = client.list_extensions(100, cursor.as_deref()).await?;
        list.extend(page.items.into_iter().filter_map(|declaration| {
            seen_extensions
                .insert(declaration.name.clone())
                .then_some(ExtensionSummary {
                    name: declaration.name,
                    label: declaration.label,
                    page: declaration.console.page,
                })
        }));
        let Some(next) = page.next_cursor else {
            return Ok(list);
        };
        if !seen_cursors.insert(next.clone()) {
            return Err(ClientError::InvalidResponse(
                "扩展列表返回了重复游标".into(),
            ));
        }
        cursor = Some(next);
    }
}

fn grant_result(result: Result<ExtensionGrants, ClientError>) -> Load<GrantDraft> {
    match result {
        Ok(grants) => Load::Ready(GrantDraft::new(grants)),
        Err(error) => Load::Failed(format!("无法读取授权。{error}")),
    }
}

fn display_value(value: Option<&Value>) -> String {
    match value {
        None => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
    }
}

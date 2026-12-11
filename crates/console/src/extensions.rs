use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncApp, ClipboardItem, Context, Entity, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, Window,
    component::{
        ActiveTheme as _, Disableable as _, IndexPath, Sizable as _, StyledExt as _,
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
    px,
};
use guyu_api::{
    CAP_HTTP_FETCH, CapabilityRequest, ConfigField, ConfigValueType, ErrorCode,
    ExtensionDeclaration, Grant, validate_grant,
};
use serde_json::{Map, Number, Value};

use crate::workbench::theme::{FONT_META, FONT_SMALL, WorkbenchTheme, section_heading};
use guyu_client::{
    CatalogVersion, Client, ClientError, ExtensionCatalogSnapshot, ExtensionConfigStatus,
    ExtensionGrants, ExtensionSummary,
};
use guyu_ui::{Feedback, Heading, MutedText, PageHeader};

const PAGE_SIZE: usize = 20;
const LIST_ATTEMPTS: u8 = 4;
const DETAIL_ATTEMPTS: u8 = 4;
const RETRY_DELAY: Duration = Duration::from_millis(150);

/// 扩展目录的同步方式。`Connecting` 表示订阅尚未建立或断开后正在重连；`Live` 表示
/// 正在接收宿主推送的完整目录快照。
#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogMode {
    Connecting,
    Live,
}

enum Load<T> {
    Loading,
    Ready(T),
    Failed(String),
}

struct Selection {
    extension_id: String,
    detail: Load<Box<ExtensionDetail>>,
    version: Option<CatalogVersion>,
    stale: bool,
    discard_draft: bool,
}

enum DetailOutcome {
    Applied,
    Retry,
    Abandoned,
}

enum ListOutcome {
    Applied,
    Retry,
    Abandoned,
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
    /// 动作结果里可以直接打开的 URL（如「开始授权」返回的授权页）。
    url: Option<String>,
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
    mode: CatalogMode,
    version: Option<CatalogVersion>,
    list: Load<Vec<ExtensionSummary>>,
    list_page: usize,
    list_error: Option<String>,
    catalog_error: Option<String>,
    refreshing: bool,
    reloading: bool,
    reload_feedback: OperationFeedback,
    document_mode: bool,
    selection: Option<Selection>,
    operation: Option<Operation>,
    request: Option<Task<()>>,
    list_request: Option<Task<()>>,
    reload_request: Option<Task<()>>,
}

impl Extensions {
    /// 打开当前服务器的扩展列表。目录订阅建立前保持加载状态，由会话在快照到达时通过
    /// [`Self::apply_catalog_snapshot`] 推进，订阅断开时通过
    /// [`Self::catalog_reconnecting`] 标记重连状态。
    pub(crate) fn new(client: Client) -> Self {
        Self {
            client,
            mode: CatalogMode::Connecting,
            version: None,
            list: Load::Loading,
            list_page: 0,
            list_error: None,
            catalog_error: None,
            refreshing: false,
            reloading: false,
            reload_feedback: OperationFeedback::default(),
            document_mode: false,
            selection: None,
            operation: None,
            request: None,
            list_request: None,
            reload_request: None,
        }
    }

    /// 用一份完整目录快照替换列表与版本，并刷新当前页数据、核对选中项。
    ///
    /// 快照已经包含完整列表，因此这里不再额外请求声明接口；详情属于旧版本时按新版本
    /// 重读，存在未保存草稿时只标记过期。
    pub(crate) fn apply_catalog_snapshot(
        &mut self,
        snapshot: ExtensionCatalogSnapshot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.mode = CatalogMode::Live;
        self.version = Some(snapshot.version());
        self.list = Load::Ready(snapshot.extensions);
        self.list_error = None;
        self.catalog_error = None;
        self.list_page = 0;
        self.reconcile_selection(window, cx);
    }

    /// SSE 订阅断开或握手失败：保留旧列表，但标记为正在重连，快照到达后再恢复实时状态。
    pub(crate) fn catalog_reconnecting(&mut self, error: &ClientError, cx: &mut Context<Self>) {
        self.mode = CatalogMode::Connecting;
        self.refreshing = false;
        self.catalog_error = Some(format!("无法订阅扩展目录，正在自动重连。{error}"));
        cx.notify();
    }

    #[allow(dead_code)]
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
            version: None,
            stale: false,
            discard_draft: false,
        });
        self.start_detail_load(extension_id, window, cx);
        cx.notify();
        true
    }

    /// 目录变化后重新读取选中扩展。存在未保存草稿时只标记过期，不覆盖控件。
    fn reload_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.as_ref() else {
            return;
        };
        let extension_id = selection.extension_id.clone();
        if matches!(&selection.detail, Load::Ready(detail) if detail.has_changes(cx)) {
            if let Some(selection) = self.selection.as_mut() {
                selection.stale = true;
            }
            cx.notify();
            return;
        }
        if matches!(selection.detail, Load::Loading) {
            return;
        }
        self.start_detail_load(extension_id, window, cx);
    }

    /// 用户确认丢弃草稿后强制重取详情。
    fn force_reload_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = self.selection.as_mut() else {
            return;
        };
        let extension_id = selection.extension_id.clone();
        selection.stale = false;
        selection.discard_draft = true;
        selection.detail = Load::Loading;
        self.start_detail_load(extension_id, window, cx);
        cx.notify();
    }

    /// 快照到达后核对选中项是否仍在目录里，以及详情是否属于当前目录版本。
    fn reconcile_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(selection) = &self.selection else {
            cx.notify();
            return;
        };
        let extension_id = selection.extension_id.clone();
        let present = match &self.list {
            Load::Ready(list) => list.iter().any(|extension| extension.name == extension_id),
            _ => true,
        };
        if !present {
            self.selection = None;
            self.request = None;
            cx.notify();
            return;
        }
        if selection.version.as_ref() != self.version.as_ref() {
            self.reload_selected(window, cx);
        }
        cx.notify();
    }

    fn start_detail_load(
        &mut self,
        extension_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let mut attempts = 0u8;
            loop {
                let Ok(version) = view.update(cx, |view, _| view.version.clone()) else {
                    return;
                };
                let Some(version) = version else {
                    if let Err(error) = view.update_in(cx, |view, _, cx| {
                        if let Some(selection) = view.selection.as_mut()
                            && selection.extension_id == extension_id
                        {
                            selection.detail =
                                Load::Failed("扩展目录尚未就绪，无法读取详情。".to_owned());
                            selection.stale = false;
                            selection.discard_draft = false;
                            cx.notify();
                        }
                    }) {
                        tracing::debug!(%error, "扩展详情结果到达时页面已关闭");
                    }
                    return;
                };
                let result = fetch_detail(&client, &extension_id, &version).await;
                let outcome = view.update_in(cx, |view, window, cx| {
                    let Some(selection) = view.selection.as_mut() else {
                        return DetailOutcome::Abandoned;
                    };
                    if selection.extension_id != extension_id {
                        return DetailOutcome::Abandoned;
                    }
                    match result {
                        Err(error) => {
                            if is_catalog_changed(&error) {
                                return DetailOutcome::Retry;
                            }
                            selection.detail = Load::Failed(format!("无法读取扩展详情。{error}"));
                            selection.stale = false;
                            selection.discard_draft = false;
                            cx.notify();
                            DetailOutcome::Applied
                        }
                        Ok(response) => {
                            let version_stale = view.version.as_ref() != Some(&response.version);
                            let has_draft = !selection.discard_draft
                                && matches!(&selection.detail, Load::Ready(detail) if detail.has_changes(cx));
                            if has_draft {
                                selection.stale = true;
                                cx.notify();
                                return DetailOutcome::Applied;
                            }
                            if version_stale {
                                return DetailOutcome::Retry;
                            }
                            selection.detail = Load::Ready(Box::new(ExtensionDetail::new(
                                response.declaration,
                                response.config,
                                grant_result(response.grants),
                                window,
                                cx,
                            )));
                            selection.version = Some(response.version);
                            selection.stale = false;
                            selection.discard_draft = false;
                            cx.notify();
                            DetailOutcome::Applied
                        }
                    }
                });
                match outcome {
                    Ok(DetailOutcome::Retry) if attempts < DETAIL_ATTEMPTS => {
                        attempts += 1;
                        cx.background_executor().timer(RETRY_DELAY).await;
                    }
                    Ok(DetailOutcome::Retry) => {
                        if let Err(error) = view.update_in(cx, |view, _, cx| {
                            if let Some(selection) = view.selection.as_mut()
                                && selection.extension_id == extension_id
                            {
                                let has_draft = matches!(&selection.detail, Load::Ready(detail) if detail.has_changes(cx));
                                if has_draft {
                                    selection.stale = true;
                                } else {
                                    selection.detail = Load::Failed(
                                        "扩展目录持续变化，无法读取一致的详情。请重新载入。"
                                            .to_owned(),
                                    );
                                }
                                cx.notify();
                            }
                        }) {
                            tracing::debug!(%error, "扩展详情重试结果到达时页面已关闭");
                        }
                        return;
                    }
                    Ok(DetailOutcome::Applied) | Ok(DetailOutcome::Abandoned) => return,
                    Err(error) => {
                        tracing::debug!(%error, "扩展详情结果到达时页面已关闭");
                        return;
                    }
                }
            }
        }));
        cx.notify();
    }

    /// 按当前目录版本重新读取扩展列表。实时目录尚未就绪或正在重连时不做请求。
    pub(crate) fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing || self.mode != CatalogMode::Live {
            return;
        }
        if self.version.is_none() {
            return;
        }
        self.refreshing = true;
        self.list_error = None;
        let client = self.client.clone();
        self.list_request = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let mut attempts = 0u8;
            loop {
                let Ok(current) = view.update(cx, |view, _| (view.mode, view.version.clone()))
                else {
                    return;
                };
                if current.0 != CatalogMode::Live {
                    if let Err(error) = view.update(cx, |view, cx| {
                        view.refreshing = false;
                        cx.notify();
                    }) {
                        tracing::debug!(%error, "扩展列表返回时页面已关闭");
                    }
                    return;
                }
                let Some(current_version) = current.1 else {
                    if let Err(error) = view.update(cx, |view, cx| {
                        view.refreshing = false;
                        cx.notify();
                    }) {
                        tracing::debug!(%error, "扩展列表返回时页面已关闭");
                    }
                    return;
                };
                let result = load_catalog_extensions(&client, &current_version).await;
                let outcome = view.update(cx, |view, cx| {
                    if view.mode != CatalogMode::Live {
                        view.refreshing = false;
                        cx.notify();
                        return ListOutcome::Abandoned;
                    }
                    if view.version.as_ref() != Some(&current_version) {
                        return ListOutcome::Retry;
                    }
                    match result {
                        Ok(list) => {
                            view.refreshing = false;
                            view.apply_list(list);
                            view.list_error = None;
                            cx.notify();
                            ListOutcome::Applied
                        }
                        // 快照尚未到达时按旧版本重读会被拒绝；等快照更新版本后再重试。
                        Err(error) if is_catalog_changed(&error) => ListOutcome::Retry,
                        Err(error) => {
                            view.refreshing = false;
                            view.list_error = Some(format!("无法刷新扩展列表。{error}"));
                            if !matches!(view.list, Load::Ready(_)) {
                                view.list = Load::Failed(format!("无法读取扩展列表。{error}"));
                            }
                            cx.notify();
                            ListOutcome::Applied
                        }
                    }
                });
                match outcome {
                    Ok(ListOutcome::Retry) if attempts < LIST_ATTEMPTS => {
                        attempts += 1;
                        cx.background_executor().timer(RETRY_DELAY).await;
                    }
                    Ok(ListOutcome::Retry) => {
                        if let Err(error) = view.update(cx, |view, cx| {
                            view.refreshing = false;
                            view.list_error = Some("扩展目录持续变化，请稍后重试。".to_owned());
                            cx.notify();
                        }) {
                            tracing::debug!(%error, "扩展列表重试结果到达时页面已关闭");
                        }
                        return;
                    }
                    Ok(_) => return,
                    Err(error) => {
                        tracing::debug!(%error, "扩展列表结果到达时页面已关闭");
                        return;
                    }
                }
            }
        }));
        cx.notify();
    }

    /// 当前目录快照里的扩展摘要，供工作台左侧列表使用。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn items(&self) -> &[ExtensionSummary] {
        match &self.list {
            Load::Ready(list) => list,
            _ => &[],
        }
    }

    /// 当前目录快照的版本；订阅建立前为 `None`。
    #[allow(dead_code)]
    pub(crate) fn catalog_version(&self) -> Option<&CatalogVersion> {
        self.version.as_ref()
    }

    /// 目录订阅失败或正在重连时的提示。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn catalog_error(&self) -> Option<&str> {
        self.catalog_error.as_deref()
    }

    /// 是否正在接收宿主推送的完整目录快照。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_live(&self) -> bool {
        self.mode == CatalogMode::Live
    }

    /// 列表是否正在刷新。
    #[allow(dead_code)]
    pub(crate) fn refreshing(&self) -> bool {
        self.refreshing
    }

    /// 是否正在请求宿主重新加载扩展。
    #[allow(dead_code)]
    pub(crate) fn reloading(&self) -> bool {
        self.reloading
    }

    /// 重新加载操作的成功/错误反馈。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reload_outcome(&self) -> (Option<&str>, Option<&str>) {
        (
            self.reload_feedback.message.as_deref(),
            self.reload_feedback.error.as_deref(),
        )
    }

    /// 当前选中的扩展是否存在未保存的配置草稿。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_unsaved_changes(&self, cx: &App) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|selection| match &selection.detail {
                Load::Ready(detail) => detail.has_changes(cx),
                _ => false,
            })
    }

    /// 工作台嵌入时只显示详情；没有选中项时显示空态而不是整页列表。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set_document_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.document_mode != enabled {
            self.document_mode = enabled;
            cx.notify();
        }
    }

    /// 只渲染详情文档，供工作台标签页嵌入；列表由工作台左侧面板负责。
    #[allow(dead_code)]
    pub(crate) fn render_document(&self, cx: &Context<Self>) -> AnyElement {
        match &self.selection {
            Some(selection) => self.render_detail(selection, cx),
            None => v_flex()
                .gap_2()
                .p_5()
                .child(MutedText::new(
                    "workbench-extension-empty",
                    "在左侧扩展列表里选择一个扩展。",
                ))
                .into_any_element(),
        }
    }

    /// 让宿主重新扫描安装目录并激活磁盘版本。成功后按新版本刷新列表；失败或目录已
    /// 变化时给出反馈，不改变已有草稿。
    pub(crate) fn reload_extensions(&mut self, cx: &mut Context<Self>) {
        if self.reloading || self.operation.is_some() {
            return;
        }
        self.reloading = true;
        self.reload_feedback = OperationFeedback::default();
        let client = self.client.clone();
        let version = self.version.clone();
        self.reload_request = Some(cx.spawn(async move |view, cx: &mut AsyncApp| {
            let result = client.reload_extensions(version.as_ref()).await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.reloading = false;
                match result {
                    Ok(reloaded) => {
                        view.version = Some(reloaded.version());
                        view.reload_feedback.message = Some(if reloaded.extensions.is_empty() {
                            "已重新加载扩展，目录没有变化。".to_owned()
                        } else {
                            format!("已重新加载 {} 个扩展。", reloaded.extensions.len())
                        });
                        view.refresh(cx);
                    }
                    Err(error) if is_catalog_changed(&error) => {
                        view.reload_feedback.error =
                            Some("扩展目录已更新，本次重新加载未生效。请稍后重试。".to_owned());
                        view.refresh(cx);
                    }
                    Err(error) => {
                        view.reload_feedback.error = Some(format!("无法重新加载扩展。{error}"));
                    }
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "扩展重载结果返回时页面已关闭");
            }
        }));
        cx.notify();
    }

    fn is_refreshing(&self) -> bool {
        self.refreshing
    }

    /// 用最新列表替换旧数据，并把选中项与分页收敛到新集合。
    fn apply_list(&mut self, list: Vec<ExtensionSummary>) {
        let last_page = list.len().saturating_sub(1) / PAGE_SIZE;
        self.list_page = self.list_page.min(last_page);
        if let Some(selection) = &self.selection
            && !list
                .iter()
                .any(|extension| extension.name == selection.extension_id)
        {
            self.selection = None;
            self.request = None;
        }
        self.list = Load::Ready(list);
    }

    fn edits_blocked(&self) -> bool {
        self.operation.is_some()
            || self
                .selection
                .as_ref()
                .is_some_and(|selection| selection.stale)
    }

    /// 目录在提交期间发生变化：保留草稿，但暂停保存并提示重新载入。
    fn mark_stale(&mut self) {
        if let Some(selection) = self.selection.as_mut() {
            selection.stale = true;
        }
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
        if self.edits_blocked() {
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
        let Some(version) = self.version.clone() else {
            return;
        };
        let client = self.client.clone();
        self.operation = Some(Operation::SaveConfig);
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client
                .patch_extension_config_at(&extension_id, &patch, &version)
                .await;
            let catalog_changed = is_catalog_changed_result(&result);
            let capabilities = if result.is_ok() {
                Some(client.get_extension_at(&extension_id, Some(&version)).await)
            } else {
                None
            };
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.operation = None;
                if catalog_changed {
                    view.mark_stale();
                    view.refresh(cx);
                    view.reload_selected(window, cx);
                }
                if let Some(detail) = view.detail_mut() {
                    match result {
                        Ok(config) => {
                            detail.replace_config(config, window, cx);
                            detail.config_feedback.message = Some("配置已保存".into());
                            match capabilities {
                                Some(Ok((declaration, _))) => {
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
                        Err(_) if catalog_changed => {
                            detail.config_feedback.error = Some(
                                "扩展目录已更新，本次保存未生效。请重新载入扩展详情后再试。"
                                    .to_owned(),
                            );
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

    fn save_grants(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edits_blocked() {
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
        let Some(version) = self.version.clone() else {
            return;
        };
        let client = self.client.clone();
        self.operation = Some(Operation::SaveGrants);
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client
                .put_extension_grants_at(&extension_id, &grants, &version)
                .await;
            let catalog_changed = is_catalog_changed_result(&result);
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.operation = None;
                if catalog_changed {
                    view.mark_stale();
                    view.refresh(cx);
                    view.reload_selected(window, cx);
                }
                if let Some(detail) = view.detail_mut() {
                    match result {
                        Ok(saved) => {
                            detail.grants = Load::Ready(GrantDraft::new(saved));
                            detail.grant_feedback.message = Some("授权已保存".into());
                        }
                        Err(_) if catalog_changed => {
                            detail.grant_feedback.error = Some(
                                "扩展目录已更新，本次保存未生效。请重新载入扩展详情后再试。"
                                    .to_owned(),
                            );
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

    fn run_action(
        &mut self,
        action_id: String,
        label: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.edits_blocked() {
            return;
        }
        let Some(detail) = self.detail_mut() else {
            return;
        };
        detail.action_feedback = OperationFeedback::default();
        let extension_id = detail.declaration.name.clone();
        let Some(version) = self.version.clone() else {
            return;
        };
        let client = self.client.clone();
        self.operation = Some(Operation::RunAction(action_id.clone()));
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client
                .run_extension_action_at(&extension_id, &action_id, &version)
                .await;
            let catalog_changed = is_catalog_changed_result(&result);
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.operation = None;
                if catalog_changed {
                    view.mark_stale();
                    view.refresh(cx);
                    view.reload_selected(window, cx);
                }
                if let Some(detail) = view.detail_mut() {
                    match result {
                        Ok(result) if result.is_empty() => {
                            detail.action_feedback.message = Some(format!("{label}已完成"));
                        }
                        Ok(result) => {
                            detail.action_feedback.url = first_url(&result);
                            detail.action_feedback.message = Some(format!("{label}结果\n{result}"));
                            if let Some(url) = detail.action_feedback.url.clone() {
                                // 授权页这类结果必须能点到：直接交给系统浏览器，
                                // 界面上同时保留「复制链接」，避免自动打开失败时无路可走。
                                cx.open_url(&url);
                            }
                        }
                        Err(_) if catalog_changed => {
                            detail.action_feedback.error = Some(format!(
                                "扩展目录已更新，没有执行「{label}」。请重新载入扩展详情后再试。"
                            ));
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
        if self.edits_blocked() {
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
        if self.edits_blocked() {
            return;
        }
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
                MutedText::new("extensions-loading", "正在连接宿主扩展目录…").into_any_element()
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
        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .w_full()
            .min_w_0()
            .gap(px(12.))
            .child(
                h_flex().child(
                    Button::new("extensions-back")
                        .ghost()
                        .xsmall()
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
            .when(selection.stale, |content| {
                content.child(
                    v_flex()
                        .w_full()
                        .gap(px(8.))
                        .child(crate::workbench::theme::notice_block(
                            &theme,
                            crate::workbench::theme::NoticeKind::Warning,
                            "扩展目录已更新",
                            "当前内容可能已过期；保存已暂停，重新载入会丢弃未保存的修改。"
                                .to_owned(),
                        ))
                        .child(
                            h_flex().child(
                                Button::new("extension-detail-reload")
                                    .outline()
                                    .xsmall()
                                    .label("重新载入（丢弃草稿）")
                                    .disabled(busy)
                                    .on_click(cx.listener(|view, _, window, cx| {
                                        view.force_reload_selected(window, cx);
                                    })),
                            ),
                        ),
                )
            })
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
                    .w_full()
                    .min_w_0()
                    .gap(px(14.))
                    .child(
                        v_flex()
                            .w_full()
                            .min_w_0()
                            .gap(px(7.))
                            .pb(px(13.))
                            .border_b_1()
                            .border_color(theme.border_soft)
                            .child(
                                div()
                                    .text_size(px(17.))
                                    .font_semibold()
                                    .text_color(theme.fg)
                                    .child(detail.declaration.label.clone()),
                            )
                            .child(
                                h_flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(FONT_META)
                                    .text_color(theme.muted)
                                    .child(
                                        div()
                                            .font_family(cx.theme().mono_font_family.clone())
                                            .text_size(FONT_SMALL)
                                            .child(detail.declaration.name.clone()),
                                    )
                                    .child(div().text_color(theme.muted_2).child("·"))
                                    .child(format!("ABI {}", detail.declaration.abi))
                                    .child(div().text_color(theme.muted_2).child("·"))
                                    .child(format!(
                                        "{} → {}",
                                        detail.declaration.input.as_str(),
                                        detail.declaration.output.as_str()
                                    )),
                            ),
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
        let busy = self.edits_blocked();
        let saving = self.operation == Some(Operation::SaveConfig);
        let mut previous_group = None;

        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(section_heading(&theme, "配置", None))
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
                            .xsmall()
                            .label("保存配置")
                            .loading(saving)
                            .disabled(busy || !detail.config_has_changes(cx))
                            .on_click(
                                cx.listener(|view, _, window, cx| view.save_config(window, cx)),
                            ),
                    ),
                )
            })
            .child(
                detail
                    .config_feedback
                    .render("extension-config-feedback", cx),
            )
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
        let busy = self.edits_blocked();
        let saving = self.operation == Some(Operation::SaveGrants);
        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(section_heading(&theme, "授权", None))
            .child(match &detail.grants {
                Load::Loading => {
                    MutedText::new("extension-grants-loading", "正在读取授权").into_any_element()
                }
                Load::Failed(error) => {
                    Feedback::error("extension-grants-error", error.clone()).into_any_element()
                }
                Load::Ready(grants) => v_flex()
                    .w_full()
                    .gap(px(8.))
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
                                .xsmall()
                                .label("保存授权")
                                .loading(saving)
                                .disabled(busy || grants.saved == grants.edited)
                                .on_click(
                                    cx.listener(|view, _, window, cx| view.save_grants(window, cx)),
                                ),
                        ),
                    )
                    .child(detail.grant_feedback.render("extension-grant-feedback", cx))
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
        let busy = self.edits_blocked();
        let theme = WorkbenchTheme::get(cx);
        v_flex()
            .w_full()
            .gap(px(10.))
            .child(section_heading(&theme, "操作", None))
            .child(h_flex().flex_wrap().gap(px(6.)).children(detail.declaration.actions.iter().map(|action| {
                let id = action.id.clone();
                let label = action.label.clone();
                Button::new(SharedString::from(format!("extension-action-{id}"))).outline().xsmall().label(label.clone())
                    .loading(matches!(&self.operation, Some(Operation::RunAction(running)) if running == &id))
                    .disabled(busy)
                    .on_click(cx.listener(move |view, _, window, cx| {
                        view.run_action(id.clone(), label.clone(), window, cx)
                    }))
            })))
            .child(detail.action_feedback.render("extension-action-feedback", cx))
    }
}

impl Render for Extensions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.document_mode && self.selection.is_none() {
            return v_flex()
                .gap_2()
                .p_5()
                .child(MutedText::new(
                    "workbench-extension-missing",
                    "扩展已不在当前目录，或还没有选择扩展。",
                ))
                .into_any_element();
        }
        match &self.selection {
            Some(selection) => self.render_detail(selection, cx),
            None => {
                let busy = self.reloading || self.is_refreshing();
                v_flex()
                    .gap_4()
                    .child(
                        PageHeader::new("extensions-header", "扩展")
                            .action(
                                Button::new("extensions-reload")
                                    .outline()
                                    .label("重新加载扩展")
                                    .loading(self.reloading)
                                    .disabled(
                                        busy || self.operation.is_some() || self.version.is_none(),
                                    )
                                    .on_click(
                                        cx.listener(|view, _, _, cx| view.reload_extensions(cx)),
                                    ),
                            )
                            .action(
                                Button::new("extensions-refresh")
                                    .ghost()
                                    .label("刷新列表")
                                    .loading(self.is_refreshing())
                                    .disabled(busy || self.version.is_none())
                                    .on_click(cx.listener(|view, _, _, cx| view.refresh(cx))),
                            ),
                    )
                    .when_some(self.catalog_error.clone(), |content, error| {
                        content.child(Feedback::error("extensions-catalog-error", error))
                    })
                    .when(self.mode == CatalogMode::Live, |content| {
                        content.children(self.version.as_ref().map(|version| {
                            MutedText::new(
                                "extensions-catalog-live",
                                format!("实时目录 · 修订 {}", version.revision),
                            )
                        }))
                    })
                    .child(
                        self.reload_feedback
                            .render("extensions-reload-feedback", cx),
                    )
                    .children(
                        self.list_error
                            .clone()
                            .map(|error| Feedback::error("extensions-refresh-error", error)),
                    )
                    .child(self.render_list(cx))
                    .into_any_element()
            }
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
    fn render(&self, id: &'static str, cx: &Context<Extensions>) -> impl IntoElement {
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
            .when_some(self.url.clone(), |content, url| {
                content.child(
                    h_flex()
                        .gap_1()
                        .child(
                            Button::new(SharedString::from(format!("{id}-open")))
                                .xsmall()
                                .outline()
                                .label("在浏览器打开")
                                .on_click(cx.listener({
                                    let url = url.clone();
                                    move |_, _, _, cx| cx.open_url(&url)
                                })),
                        )
                        .child(
                            Button::new(SharedString::from(format!("{id}-copy")))
                                .xsmall()
                                .outline()
                                .label("复制链接")
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                })),
                        ),
                )
            })
    }
}

/// 从动作结果里取出第一个 http(s) URL，供「在浏览器打开」和「复制链接」使用。
fn first_url(text: &str) -> Option<String> {
    text.split_whitespace()
        .find(|part| part.starts_with("https://") || part.starts_with("http://"))
        .map(|url| {
            url.trim_end_matches([',', '。', '，', ')', '）', ']'])
                .to_string()
        })
}

impl GrantDraft {
    fn new(saved: ExtensionGrants) -> Self {
        Self {
            edited: saved.clone(),
            saved,
        }
    }
}

/// 按指定目录版本翻页读取完整声明，翻页期间宿主必须返回同一版本，否则返回 409。
async fn load_catalog_extensions(
    client: &Client,
    version: &CatalogVersion,
) -> Result<Vec<ExtensionSummary>, ClientError> {
    let mut list = Vec::new();
    let mut cursor = None;
    let mut seen_cursors = BTreeSet::new();
    let mut seen_extensions = BTreeSet::new();
    loop {
        let page = client
            .list_catalog_extensions(100, cursor.as_deref(), Some(version))
            .await?;
        list.extend(page.items.into_iter().filter_map(|declaration| {
            seen_extensions
                .insert(declaration.name.clone())
                .then_some(summary_from_declaration(declaration))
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

fn summary_from_declaration(declaration: ExtensionDeclaration) -> ExtensionSummary {
    ExtensionSummary {
        name: declaration.name,
        label: declaration.label,
        page: declaration.console.page,
        version: None,
    }
}

struct DetailResponse {
    declaration: ExtensionDeclaration,
    version: CatalogVersion,
    config: ExtensionConfigStatus,
    grants: Result<ExtensionGrants, ClientError>,
}

/// 读取选中扩展的声明、配置与授权。声明必须属于请求的目录版本，否则宿主返回 409。
async fn fetch_detail(
    client: &Client,
    extension_id: &str,
    version: &CatalogVersion,
) -> Result<DetailResponse, ClientError> {
    let (declaration, config, grants) = futures_util::join!(
        client.get_extension_at(extension_id, Some(version)),
        client.get_extension_config(extension_id),
        client.get_extension_grants(extension_id),
    );
    let (declaration, version) = declaration?;
    Ok(DetailResponse {
        declaration,
        version,
        config: config?,
        grants,
    })
}

/// 宿主的目录版本前置检查拒绝了请求。
fn is_catalog_changed(error: &ClientError) -> bool {
    matches!(
        error,
        ClientError::Http {
            status: 409,
            error: Some(body),
            ..
        } if body.code == ErrorCode::ExtensionCatalogChanged
    )
}

fn is_catalog_changed_result<T>(result: &Result<T, ClientError>) -> bool {
    result.as_ref().err().is_some_and(is_catalog_changed)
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

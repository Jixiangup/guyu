use std::collections::BTreeMap;

use crate::workbench::theme::{FONT_META, WorkbenchTheme};
use gpui_kit::{
    AppContext as _, AsyncWindowContext, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Task, Window,
    component::{
        Disableable as _, StyledExt as _,
        button::{Button, ButtonVariants as _},
        form::{Field, Form},
        input::{Input, InputContentType, InputState, Textarea, TextareaState},
        v_flex,
    },
    div, px,
};
use guyu_api::Profile;
use guyu_ui::Feedback;

use guyu_client::{Client, ConfigView};

struct Setting {
    key: &'static str,
    label: &'static str,
    secret: bool,
    input: Entity<InputState>,
}

pub(crate) struct Settings {
    client: Client,
    /// 嵌入设置窗口时只渲染表单，不重复页面标题与桌面版本分组。
    #[cfg(not(target_arch = "wasm32"))]
    panel_mode: bool,
    fields: Vec<Setting>,
    profile: Entity<TextareaState>,
    config: Option<ConfigView>,
    error: Option<String>,
    message: Option<&'static str>,
    busy: bool,
    request: Option<Task<()>>,
    #[cfg(not(target_arch = "wasm32"))]
    update: UpdateCheck,
    #[cfg(not(target_arch = "wasm32"))]
    update_request: Option<Task<()>>,
}

#[cfg(not(target_arch = "wasm32"))]
enum UpdateCheck {
    Idle,
    Checking,
    Current,
    Available(String),
    Failed(String),
}

impl Settings {
    pub(crate) fn new(window: &mut Window, cx: &mut Context<Self>, client: Client) -> Self {
        let fields = [
            ("GUYU_COMPLETE_LIMIT", "补全任务的最大集数", false),
            ("ANIME_TITLES", "动画片名（逗号分隔）", false),
            ("GUYU_WEBHOOK_URL", "Webhook 地址", false),
            ("GUYU_WEBHOOK_SECRET", "Webhook 密钥", true),
            ("GUYU_API_KEY", "API Key", true),
        ]
        .into_iter()
        .map(|(key, label, secret)| Setting {
            key,
            label,
            secret,
            input: cx.new(|cx| InputState::new(window, cx).masked(secret)),
        })
        .collect();
        let profile = cx.new(|cx| TextareaState::new(window, cx));
        let mut settings = Self {
            client,
            #[cfg(not(target_arch = "wasm32"))]
            panel_mode: false,
            fields,
            profile,
            config: None,
            error: None,
            message: None,
            busy: false,
            request: None,
            #[cfg(not(target_arch = "wasm32"))]
            update: UpdateCheck::Idle,
            #[cfg(not(target_arch = "wasm32"))]
            update_request: None,
        };
        settings.load(window, cx);
        settings
    }

    /// 嵌入设置窗口时隐藏页面标题，只保留宿主设置表单。
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn set_panel_mode(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.panel_mode != enabled {
            self.panel_mode = enabled;
            cx.notify();
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.message = None;
        let client = self.client.clone();
        self.request = Some(
            cx.spawn_in(window, async move |view, cx: &mut AsyncWindowContext| {
                let (config, profile) =
                    futures_util::join!(client.get_config(), client.get_profile());
                if let Err(error) = view.update_in(cx, |view, window, cx| {
                    view.busy = false;
                    match config {
                        Ok(config) => view.apply_config(config, window, cx),
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    match profile {
                        Ok(profile) => view.apply_profile(&profile, window, cx),
                        Err(error) => view.error = Some(error.to_string()),
                    }
                    cx.notify();
                }) {
                    tracing::debug!(%error, "设置读取结果到达时窗口已关闭");
                }
            }),
        );
        cx.notify();
    }

    fn apply_config(&mut self, config: ConfigView, window: &mut Window, cx: &mut Context<Self>) {
        for field in &self.fields {
            let value = if field.secret {
                ""
            } else {
                config
                    .env_overrides
                    .get(field.key)
                    .or(config.stored.get(field.key))
                    .map(String::as_str)
                    .unwrap_or_default()
            };
            field
                .input
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
        self.config = Some(config);
    }

    fn save_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(config) = &self.config else { return };
        if self.busy {
            return;
        }
        let values = self
            .fields
            .iter()
            .filter_map(|field| {
                if config.env_overrides.contains_key(field.key) {
                    return None;
                }
                let value = field.input.read(cx).value().to_string();
                let changed = if field.secret {
                    !value.is_empty()
                } else {
                    config
                        .stored
                        .get(field.key)
                        .map(String::as_str)
                        .unwrap_or_default()
                        != value
                };
                changed.then(|| (field.key.to_string(), value))
            })
            .collect::<BTreeMap<_, _>>();
        if values.is_empty() {
            self.message = Some("没有待保存的设置");
            cx.notify();
            return;
        }
        let key_changed = values.contains_key("GUYU_API_KEY");
        let client = self.client.clone();
        self.busy = true;
        self.error = None;
        self.message = None;
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client.patch_config(&values).await;
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.busy = false;
                match result {
                    Ok(config) => {
                        view.apply_config(config, window, cx);
                        view.message = Some(if key_changed {
                            "使用新 API Key 重新连接 Guyu"
                        } else {
                            "设置已保存"
                        });
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "设置保存结果到达时窗口已关闭");
            }
        }));
        cx.notify();
    }

    fn apply_profile(&mut self, profile: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        match serde_json::to_string_pretty(profile) {
            Ok(value) => self
                .profile
                .update(cx, |input, cx| input.set_value(value, window, cx)),
            Err(error) => self.error = Some(format!("无法显示默认方案。{error}")),
        }
    }

    fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.error = None;
        self.message = None;
        let profile = match serde_json::from_str(self.profile.read(cx).value().as_ref()) {
            Ok(profile) => profile,
            Err(error) => {
                self.error = Some(format!("默认方案 JSON 格式不正确。{error}"));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        let client = self.client.clone();
        self.request = Some(cx.spawn_in(window, async move |view, cx| {
            let result = client.put_profile(&profile).await;
            if let Err(error) = view.update_in(cx, |view, window, cx| {
                view.busy = false;
                match result {
                    Ok(profile) => {
                        view.apply_profile(&profile, window, cx);
                        view.message = Some("默认方案已保存");
                    }
                    Err(error) => view.error = Some(error.to_string()),
                }
                cx.notify();
            }) {
                tracing::debug!(%error, "方案保存结果到达时窗口已关闭");
            }
        }));
        cx.notify();
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Settings {
    fn check_update(&mut self, cx: &mut Context<Self>) {
        self.update = UpdateCheck::Checking;
        self.update_request = Some(cx.spawn(async |view, cx| {
            let result = crate::desktop_update::newer_desktop_release().await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.update = match result {
                    Ok(Some(version)) => UpdateCheck::Available(version),
                    Ok(None) => UpdateCheck::Current,
                    Err(error) => UpdateCheck::Failed(error.to_string()),
                };
                cx.notify();
            }) {
                tracing::debug!(%error, "版本检查结果到达时窗口已关闭");
            }
        }));
        cx.notify();
    }

    fn update_section(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let status = match &self.update {
            UpdateCheck::Idle | UpdateCheck::Checking => None,
            UpdateCheck::Current => {
                Some(Feedback::new("settings-update-status", "当前已是最新版。"))
            }
            UpdateCheck::Available(version) => Some(Feedback::new(
                "settings-update-status",
                format!("新版 {version} 已发布。"),
            )),
            UpdateCheck::Failed(error) => Some(Feedback::error(
                "settings-update-status",
                format!("无法检查新版。{error}"),
            )),
        };
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_size(px(12.5))
                    .font_semibold()
                    .text_color(theme.fg)
                    .child("桌面版本"),
            )
            .child(div().child(env!("CARGO_PKG_VERSION")))
            .child(
                Button::new("check-update")
                    .outline()
                    .label("检查更新")
                    .loading(matches!(self.update, UpdateCheck::Checking))
                    .on_click(cx.listener(|view, _, _, cx| view.check_update(cx))),
            )
            .children(status)
            .child(
                gpui_kit::component::link::Link::new("desktop-releases")
                    .child("打开发布页")
                    .href("https://github.com/Jixiangup/guyu/releases"),
            )
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = self.fields.iter().fold(Form::new(), |form, field| {
            let overrides = self
                .config
                .as_ref()
                .is_some_and(|config| config.env_overrides.contains_key(field.key));
            let mut input = Input::new(&field.input)
                .id(field.key)
                .aria_label(field.label)
                .disabled(self.busy || overrides || self.config.is_none());
            if field.secret {
                input = input.content_type(InputContentType::Password);
            }
            let description = if overrides {
                "由环境变量配置"
            } else if field.secret {
                "留空保留原值"
            } else {
                ""
            };
            form.child(
                Field::new()
                    .label(field.label)
                    .description(description)
                    .child(input),
            )
        });
        let theme = WorkbenchTheme::get(cx);
        #[cfg(not(target_arch = "wasm32"))]
        let panel_mode = self.panel_mode;
        #[cfg(target_arch = "wasm32")]
        let panel_mode = false;
        #[cfg(not(target_arch = "wasm32"))]
        let desktop = (!panel_mode).then(|| self.update_section(cx));
        #[cfg(target_arch = "wasm32")]
        let desktop = None::<gpui_kit::Div>;
        let mut content = v_flex()
            .w_full()
            .min_w_0()
            .gap(px(14.))
            .max_w(px(760.))
            .children(desktop);
        if !panel_mode {
            content = content.child(
                v_flex()
                    .w_full()
                    .gap(px(6.))
                    .pb(px(13.))
                    .border_b_1()
                    .border_color(theme.border_soft)
                    .child(
                        div()
                            .text_size(px(17.))
                            .font_semibold()
                            .text_color(theme.fg)
                            .child("设置"),
                    )
                    .child(
                        div()
                            .text_size(FONT_META)
                            .text_color(theme.muted)
                            .child("这里的配置会写入当前连接的宿主，凭据只显示留空状态。"),
                    ),
            );
        }
        content
            .children(
                self.error
                    .as_ref()
                    .map(|error| Feedback::error("settings-error", error.clone())),
            )
            .children(
                self.message
                    .map(|message| Feedback::success("settings-status", message)),
            )
            .child(
                form.footer(
                    Button::new("save-settings")
                        .label("保存设置")
                        .primary()
                        .loading(self.busy)
                        .disabled(self.config.is_none())
                        .on_click(cx.listener(|view, _, window, cx| view.save_config(window, cx))),
                ),
            )
            .child(
                Form::new()
                    .child(
                        Field::new().label("默认方案（JSON）").child(
                            Textarea::new(&self.profile)
                                .aria_label("默认方案（JSON）")
                                .h_48()
                                .disabled(self.busy),
                        ),
                    )
                    .footer(
                        Button::new("save-profile")
                            .label("保存方案")
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|view, _, window, cx| view.save_profile(window, cx)),
                            ),
                    ),
            )
    }
}

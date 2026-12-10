//! 独立设置窗口。
//!
//! 设置不再占用工作台文档标签：由标题栏按钮、命令面板和平台快捷键共同打开同一个
//! 窗口；重复打开只激活已有窗口，关闭只关闭设置本身。窗口包含两类设置：
//! 本机控制台偏好（外观）与当前宿主的设置（运行配置与默认方案）。

use gpui_kit::{
    AnyWindowHandle, App, AppContext as _, Context, Entity, FocusHandle, Global,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    Subscription, WeakEntity, Window,
    component::{
        ActiveTheme as _, Disableable as _, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        setting::{SettingField, SettingGroup, SettingItem, SettingPage, Settings},
        v_flex,
    },
    div, px,
};
use guyu_client::Client;

use crate::{
    settings::Settings as HostSettings,
    workbench::{
        app::WorkbenchApp,
        preferences::{self, AppearancePreference, preferences},
        theme::{FONT_BODY, FONT_META, WorkbenchTheme},
    },
};

/// 已打开的设置窗口句柄与视图，用于保证单实例。
#[derive(Default)]
pub struct SettingsWindows {
    handle: Option<AnyWindowHandle>,
    view: Option<WeakEntity<SettingsWindow>>,
}

impl Global for SettingsWindows {}

/// 当前连接快照：设置窗口据此展示目标服务器并在连接变化时重建表单。
#[derive(Clone)]
pub struct HostSnapshot {
    /// 连接代次，用于识别连接已切换。
    pub generation: u64,
    /// 连接显示名称。
    pub name: String,
    /// 服务器地址。
    pub origin: String,
    /// 指向当前宿主的客户端。
    pub client: Client,
}

/// 设置窗口根视图。
pub struct SettingsWindow {
    focus_handle: FocusHandle,
    main: WeakEntity<WorkbenchApp>,
    host: Option<HostSnapshot>,
    host_generation: Option<u64>,
    host_form: Option<Entity<HostSettings>>,
    update: UpdateState,
    update_task: Option<gpui_kit::Task<()>>,
    _main_subscription: Option<Subscription>,
}

/// 关于页里的版本检查状态。
#[derive(Clone, Debug, Default)]
enum UpdateState {
    #[default]
    Idle,
    Checking,
    Current,
    Available(String),
    Failed(String),
}

impl SettingsWindow {
    fn new(
        window: &mut Window,
        cx: &mut Context<Self>,
        main: WeakEntity<WorkbenchApp>,
        host: Option<HostSnapshot>,
    ) -> Self {
        let host_form = host.as_ref().map(|host| {
            let form = cx.new(|cx| HostSettings::new(window, cx, host.client.clone()));
            form.update(cx, |form, cx| form.set_panel_mode(true, cx));
            form
        });
        let host_generation = host.as_ref().map(|host| host.generation);
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let subscription = main.upgrade().map(|main| {
            cx.observe(&main, move |view, _main, cx| {
                view.reconcile_host(cx);
                cx.notify();
            })
        });
        Self {
            focus_handle,
            main,
            host,
            host_generation,
            host_form,
            update: UpdateState::Idle,
            update_task: None,
            _main_subscription: subscription,
        }
    }

    /// 连接变化后用新宿主重建宿主设置表单，避免把旧草稿写进新宿主。
    fn reconcile_host(&mut self, cx: &mut Context<Self>) {
        let snapshot = self
            .main
            .upgrade()
            .and_then(|main| main.read(cx).host_snapshot());
        let generation = snapshot.as_ref().map(|host| host.generation);
        if generation == self.host_generation {
            return;
        }
        self.host = snapshot;
        self.host_generation = generation;
        self.host_form = None;
        cx.notify();
    }

    fn render_appearance(&self, cx: &Context<Self>) -> SettingPage {
        let theme = WorkbenchTheme::get(cx);
        let theme_for_note = theme;
        let options = [
            AppearancePreference::System,
            AppearancePreference::Light,
            AppearancePreference::Dark,
        ]
        .iter()
        .map(|preference| {
            (
                SharedString::from(preference.id()),
                SharedString::from(preference.label()),
            )
        })
        .collect();
        let item = SettingItem::new(
            "配色",
            SettingField::dropdown(
                options,
                move |cx| SharedString::from(preferences(cx).appearance.id()),
                move |value: SharedString, cx: &mut App| {
                    let appearance = AppearancePreference::from_id(&value);
                    preferences::set_appearance(appearance, None, cx);
                },
            ),
        )
        .description("控制台这次运行使用深色还是浅色界面；跟随系统时会随系统外观切换。");
        let note = SettingItem::render(move |_, _, _| {
            div()
                .text_size(FONT_META)
                .text_color(theme_for_note.muted)
                .child("外观偏好只保存在本机的控制台配置里，不写入宿主，也不按服务器区分。")
        });
        SettingPage::new("外观")
            .icon(gpui_kit::assets::IconName::Moon)
            .default_open(true)
            .description("本机控制台的显示偏好")
            .group(SettingGroup::new().title("界面").item(item).item(note))
    }

    fn render_notifications(&self, cx: &Context<Self>) -> SettingPage {
        let theme = WorkbenchTheme::get(cx);
        let theme_for_note = theme;
        let item = SettingItem::new(
            "系统通知",
            SettingField::switch(
                |cx| preferences(cx).system_notifications,
                |enabled: bool, cx: &mut App| {
                    preferences::set_system_notifications(enabled, cx);
                },
            ),
        )
        .description(
            "开启后，控制台在后台时任务完成、失败或等待选择会投递到系统通知中心；             首次同步、重连回放与下载进度不会触发。默认关闭。",
        );
        let note = SettingItem::render(move |_, _, _| {
            div()
                .text_size(FONT_META)
                .text_color(theme_for_note.muted)
                .child("系统通知需要从打包的 .app 运行并授权；不可用时任务结果仍可在控制台查看。")
        });
        SettingPage::new("通知")
            .icon(gpui_kit::assets::IconName::Bell)
            .default_open(true)
            .description("本机控制台的通知偏好")
            .group(SettingGroup::new().title("任务通知").item(item).item(note))
    }

    fn render_host(&self, cx: &Context<Self>) -> SettingPage {
        let theme = WorkbenchTheme::get(cx);
        let mut page = SettingPage::new("宿主")
            .icon(gpui_kit::assets::IconName::Server)
            .description("当前连接的服务器设置");
        let Some(host) = self.host.clone() else {
            let empty =
                SettingItem::render(move |_, _, _| {
                    v_flex()
                        .gap(px(6.))
                        .child(
                            div()
                                .text_size(FONT_BODY)
                                .font_medium()
                                .text_color(theme.fg_2)
                                .child("未连接宿主"),
                        )
                        .child(div().text_size(FONT_META).text_color(theme.muted).child(
                            "连接宿主后才能读取或保存宿主设置；宿主设置不会写到其它服务器。",
                        ))
                });
            return page.group(SettingGroup::new().title("目标服务器").item(empty));
        };
        let mono = cx.theme().mono_font_family.clone();
        let target = SettingItem::render({
            let host = host.clone();
            let theme = WorkbenchTheme::get(cx);
            let mono = mono.clone();
            move |_, _, _| {
                v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(FONT_BODY)
                            .font_medium()
                            .text_color(theme.fg)
                            .child(host.name.clone()),
                    )
                    .child(
                        div()
                            .font_family(mono.clone())
                            .text_size(FONT_META)
                            .text_color(theme.muted)
                            .child(host.origin.clone()),
                    )
                    .child(
                        div()
                            .text_size(FONT_META)
                            .text_color(theme.muted)
                            .child("这里的保存动作写入这台服务器，不会改动其它连接。"),
                    )
            }
        });
        page = page.group(SettingGroup::new().title("目标服务器").item(target));
        if let Some(form) = &self.host_form {
            let form = form.clone();
            page = page.group(
                SettingGroup::new()
                    .title("运行配置")
                    .item(SettingItem::render(move |_, _, _cx| {
                        form.clone().into_any_element()
                    })),
            );
        }
        page
    }

    fn check_update(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateState::Checking) {
            return;
        }
        self.update = UpdateState::Checking;
        cx.notify();
        self.update_task = Some(cx.spawn(async |view, cx| {
            let result = crate::desktop_update::newer_desktop_release().await;
            if let Err(error) = view.update(cx, |view, cx| {
                view.update = match result {
                    Ok(Some(version)) => UpdateState::Available(version),
                    Ok(None) => UpdateState::Current,
                    Err(error) => UpdateState::Failed(error.to_string()),
                };
                cx.notify();
            }) {
                tracing::debug!(%error, "版本检查结果到达时设置窗口已关闭");
            }
        }));
    }

    fn render_about(&self, cx: &Context<Self>) -> SettingPage {
        let theme = WorkbenchTheme::get(cx);
        let status: Option<(String, gpui_kit::Hsla)> = match &self.update {
            UpdateState::Idle => None,
            UpdateState::Checking => Some(("正在检查更新…".to_owned(), theme.muted)),
            UpdateState::Current => Some(("当前已是最新版。".to_owned(), theme.done)),
            UpdateState::Available(version) => {
                Some((format!("新版 {version} 已发布。"), theme.primary))
            }
            UpdateState::Failed(error) => Some((format!("无法检查新版。{error}"), theme.failed)),
        };
        let checking = matches!(self.update, UpdateState::Checking);
        let version = SettingItem::render(move |_, _, _| {
            v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(FONT_BODY)
                        .font_medium()
                        .text_color(theme.fg)
                        .child(env!("CARGO_PKG_VERSION")),
                )
                .child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.muted)
                        .child("桌面控制台版本"),
                )
        });
        let this = cx.entity().downgrade();
        let actions = SettingItem::render(move |_, _, _| {
            let this = this.clone();
            let status = status.clone();
            let theme = theme;
            v_flex()
                .gap(px(8.))
                .child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            Button::new("settings-check-update")
                                .outline()
                                .xsmall()
                                .label(if checking {
                                    "检查中…"
                                } else {
                                    "检查更新"
                                })
                                .disabled(checking)
                                .on_click(move |_, _, cx| {
                                    if let Some(entity) = this.upgrade() {
                                        entity.update(cx, |view, cx| view.check_update(cx));
                                    }
                                }),
                        )
                        .child(
                            gpui_kit::component::link::Link::new("settings-releases")
                                .child("打开发布页")
                                .href("https://github.com/Jixiangup/guyu/releases"),
                        ),
                )
                .children(status.map(|(text, color)| {
                    div()
                        .text_size(FONT_META)
                        .text_color(color)
                        .child(SharedString::from(text))
                }))
                .child(
                    div()
                        .text_size(FONT_META)
                        .text_color(theme.muted)
                        .child("版本检查只读取发行页，不改动宿主配置。"),
                )
        });
        SettingPage::new("关于")
            .icon(gpui_kit::assets::IconName::Info)
            .description("控制台版本与发行页")
            .group(
                SettingGroup::new()
                    .title("桌面版本")
                    .item(version)
                    .item(actions),
            )
    }

    fn render_title(&self, theme: WorkbenchTheme) -> impl IntoElement {
        h_flex()
            .h_full()
            .w_full()
            .gap(px(8.))
            .pl(px(8.))
            .child(
                div()
                    .text_size(FONT_BODY)
                    .font_semibold()
                    .text_color(theme.fg)
                    .child("设置"),
            )
            .child(div().flex_1())
            .child(
                Button::new("settings-close")
                    .ghost()
                    .small()
                    .icon(gpui_kit::assets::IconName::X)
                    .tooltip("关闭设置")
                    .on_click(|_, window: &mut Window, _| window.remove_window()),
            )
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = WorkbenchTheme::get(cx);
        let appearance = self.render_appearance(cx);
        let host = self.render_host(cx);
        let pages = vec![
            appearance,
            self.render_notifications(cx),
            host,
            self.render_about(cx),
        ];
        v_flex()
            .id("settings-window")
            .size_full()
            .bg(theme.bg)
            .text_color(theme.fg)
            .text_size(FONT_BODY)
            .track_focus(&self.focus_handle)
            .on_key_down(|event: &gpui_kit::KeyDownEvent, window, _cx| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(TitleBar::new().child(self.render_title(theme)))
            .child(
                div()
                    .flex_1()
                    .w_full()
                    .min_h_0()
                    .min_w_0()
                    .child(Settings::new("console-settings").pages(pages)),
            )
    }
}

/// 设置窗口的最小尺寸：能同时容纳侧栏、字段和底部按钮。
fn settings_window_min_size() -> gpui_kit::Size<gpui_kit::Pixels> {
    gpui_kit::size(px(720.), px(520.))
}

fn existing_handle(cx: &App) -> Option<AnyWindowHandle> {
    cx.has_global::<SettingsWindows>()
        .then(|| cx.global::<SettingsWindows>().handle)
        .flatten()
}

fn existing_window(cx: &App) -> Option<(AnyWindowHandle, WeakEntity<SettingsWindow>)> {
    if !cx.has_global::<SettingsWindows>() {
        return None;
    }
    let state = cx.global::<SettingsWindows>();
    Some((state.handle?, state.view.clone()?))
}

/// 打开设置窗口；已打开时只激活，不重复创建。
pub fn open(main_weak: WeakEntity<WorkbenchApp>, host: Option<HostSnapshot>, cx: &mut App) {
    if let Some(handle) = existing_handle(cx)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let mut options = TitleBar::window_options();
    options.window_min_size = Some(settings_window_min_size());
    let bounds = gpui_kit::Bounds::centered(None, gpui_kit::size(px(760.), px(620.)), cx);
    options.window_bounds = Some(gpui_kit::WindowBounds::Windowed(bounds));
    let main_for_view = main_weak.clone();
    let task = gpui_kit::open_window(options, cx, move |window, cx| {
        let host = host.clone();
        let view = cx.new(|cx| SettingsWindow::new(window, cx, main_for_view.clone(), host));
        let handle = window.window_handle();
        cx.set_global(SettingsWindows {
            handle: Some(handle),
            view: Some(view.downgrade()),
        });
        view
    });
    task.detach();
}

/// 连接变化后，让已打开的设置窗口同步目标服务器。
pub fn sync_open(cx: &mut App) {
    let Some((handle, view)) = existing_window(cx) else {
        return;
    };
    // 在连接更新的回调里调用时，延后到本次更新结束再触碰另一个窗口。
    cx.defer(move |cx| {
        let Some(view) = view.upgrade() else {
            return;
        };
        if handle
            .update(cx, |_, window, cx| {
                window.defer(cx, move |_, cx| {
                    view.update(cx, |view, cx| {
                        view.reconcile_host(cx);
                        cx.notify();
                    })
                })
            })
            .is_err()
        {
            tracing::debug!("设置窗口已关闭，跳过宿主同步");
        }
    });
}

/// 打开设置窗口所需的宿主快照，由工作台提供。
pub(crate) fn host_snapshot(
    generation: u64,
    name: String,
    origin: String,
    client: Client,
) -> HostSnapshot {
    HostSnapshot {
        generation,
        name,
        origin,
        client,
    }
}

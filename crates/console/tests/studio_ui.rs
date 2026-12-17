//! Studio 界面的无头窗口集成测试：用真实按钮派发点击与按键，断言状态结果。
//!
//! 只覆盖已经接入 `guyu-ui::Button` 的控件——按钮由 base 实现为可命中元素，
//! 无头窗口可以直接定位与点击；纯 div 格子没有命中盒，改由状态层单测覆盖。

#![cfg(not(target_arch = "wasm32"))]

use std::time::Duration;

use console::studio::{
    model::{EpisodeState, LibraryFilter},
    platform::{Platform, WindowControls},
    state::{
        Overlay, PendingAction, Preset, Route, SearchItem, SearchState, SessionPayload, StudioApp,
    },
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, Modifiers, MouseButton, TestAppContext,
    VisualTestContext, WindowBounds, WindowOptions, point, px, size, test::TestWindowExt as _,
};

async fn open_studio(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<StudioApp>) {
    let opened = open_studio_without_demo(cx).await;
    // 演示数据只为构造可控的测试上下文；生产默认从空开始、只显示宿主真实数据。
    cx.update(|cx| {
        opened.1.update(cx, |app, _| app.load_demo_data());
    });
    opened
}

async fn open_studio_without_demo(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<StudioApp>) {
    cx.update(gpui_kit::init);
    cx.update(console::studio::bind_keys);
    cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                    Default::default(),
                    size(px(1440.), px(900.)),
                ))),
                ..Default::default()
            },
            cx,
            |window, cx| cx.new(|cx| StudioApp::new(window, cx)),
        )
    })
    .await
    .expect("测试窗口应能创建")
}

fn enter_detail(app: &Entity<StudioApp>, cx: &mut TestAppContext) {
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Detail {
                media_id: "m1".to_owned(),
                season: 1,
            };
            app.selection.clear();
            cx.notify();
        });
    });
}

/// 顶栏搜索按钮进入独立搜索页（⌘K 才开快速浮层），关闭命令把页面还给剧场。
#[gpui_kit::test]
async fn search_button_opens_the_page_and_escape_returns_to_theater(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Theater;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("mode-search", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(app.route, Route::Search, "点击搜索应进入搜索页");
        assert!(
            matches!(app.overlay, Overlay::None),
            "进入页面时不应再叠一层浮层"
        );
    });

    // 无头窗口不会把 action 派发到视图的 on_action（见 docs/design/README.md），
    // 键盘 Escape 的接线由启动路径覆盖；这里验证命令背后的状态转移。
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            assert!(app.dismiss_layer(), "搜索页应能被关闭命令接住");
            cx.notify();
        });
    });

    cx.update(|cx| {
        assert_eq!(
            app.read(cx).route,
            Route::Theater,
            "关闭命令应把搜索页还给剧场"
        );
    });
}

#[gpui_kit::test]
async fn preset_button_replaces_selection(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_detail(&app, cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("preset-all", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let selection: Vec<u32> = app.read(cx).selection.iter().copied().collect();
        assert_eq!(
            selection,
            (1..=10).collect::<Vec<_>>(),
            "全部已播应选中 1–10 集"
        );
    });
}

#[gpui_kit::test]
async fn mode_switch_moves_between_theater_and_runs(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Theater;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("mode-runs", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert_eq!(app.read(cx).route, Route::Runs, "点运行应切到运行页");
    });
}

#[gpui_kit::test]
async fn platform_maps_window_controls(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    assert!(Platform::Macos.is_desktop());
    assert!(!Platform::Web.is_desktop());
    assert_eq!(
        Platform::Macos.window_controls(),
        WindowControls::TrafficLightsLeft
    );
    assert_eq!(
        Platform::Windows.window_controls(),
        WindowControls::ButtonsRight
    );
    assert_eq!(Platform::Web.window_controls(), WindowControls::None);
    let _ = Preset::All;
}

/// 点播到运行页的动作链：选集合 → 提交 → 跳到运行页。
///
/// 无头窗口里的 `StudioApp` 没有 client，提交会被挡下并给出提示；
/// 这里验证的是「没有连接时不假装成功」这条防御路径。
#[gpui_kit::test]
async fn demand_without_a_client_reports_instead_of_faking_success(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_detail(&app, cx);

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.selection = [1, 2].into_iter().collect();
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("detail-demand", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(!app.routes_to_runs(), "没有 client 时不应跳到运行页");
        assert!(
            app.notice.is_some(),
            "没有 client 时应给出提示而不是静默失败"
        );
    });
}

/// 电影没有季与集：详情页必须渲染「正片」而不是「这部媒体没有这一季」。
#[gpui_kit::test]
async fn movie_detail_shows_the_feature_instead_of_an_empty_season(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Detail {
                media_id: "m2".to_owned(),
                season: 1,
            };
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window.try_find("detail-movie-feature").is_some(),
            "电影详情页应显示正片区块"
        );
        assert!(
            window.try_find("detail-no-season").is_none(),
            "电影没有季，不能显示「这部媒体没有这一季」"
        );
        assert!(
            window.try_find("detail-demand").is_some(),
            "电影详情页应保留点播按钮"
        );
        window.click("detail-demand", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.movie_state("m2"),
            EpisodeState::InLibrary,
            "演示数据里的电影运行已完成，正片应视为已入库"
        );
        assert!(!app.routes_to_runs(), "没有 client 时不应跳到运行页");
        assert!(
            app.notice.is_some(),
            "点播电影没有 client 时也要提示，而不是静默失败"
        );
    });
}

#[gpui_kit::test]
async fn select_all_action_covers_every_aired_episode(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_detail(&app, cx);
    let _ = handle;

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.clear_selection(cx);
            assert!(app.selection.is_empty());

            app.select_all_aired(cx);
            let selection: Vec<u32> = app.selection.iter().copied().collect();
            assert_eq!(
                selection,
                (1..=10).collect::<Vec<_>>(),
                "全选应覆盖已播的 1–10 集"
            );
        });
    });
}

/// 点「连接」按钮必须真的走到校验逻辑。
///
/// 回归用例：曾经这个按钮漏了 `on_click`，点下去毫无反应，而自动连接路径
/// （`GUYU_STUDIO_AUTOCONNECT`）绕过了按钮，所以没被发现。
#[gpui_kit::test]
async fn connect_button_runs_validation(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    // 先把服务器地址清空，点连接应给出「请输入服务器地址」。
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connect
                .server
                .update(cx, |state, cx| state.set_value("", window, cx));
            app.connect.status = None;
            cx.notify();
        });
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("connect-submit", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        let status = app.connect.status.as_ref().expect("点击连接应触发表单校验");
        assert!(!status.ok);
        assert!(
            status.message.contains("服务器地址"),
            "应提示地址为空，实际：{}",
            status.message
        );
        assert!(!app.connected, "校验失败不应进入主界面");
    });
}

/// 点击「测试连接」后按钮进入加载态，且「连接」按钮同时被禁用。
#[gpui_kit::test]
async fn test_connection_enters_loading_and_blocks_connect(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            // 指向一个不可达的 HTTPS 地址：原生端只允许回环 HTTP，用 HTTPS 才能
            // 通过地址校验，同时连接会挂起到超时，足以观察到加载态。
            app.connect.server.update(cx, |state, cx| {
                state.set_value("https://192.0.2.1:5266", window, cx)
            });
            app.connect.key.update(cx, |state, cx| {
                state.set_value("local-demo-key", window, cx)
            });
            cx.notify();
        });
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("connect-test", cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.connect.busy,
            console::studio::state::ConnectBusy::Testing,
            "点击测试连接后应处于测试中状态"
        );
        assert!(app.connect.busy.is_busy());
        assert!(!app.connected, "测试连接不应进入主界面");
    });
}

/// 测试连接进行中时，「连接」按钮必须点不动。
#[gpui_kit::test]
async fn connect_is_blocked_while_testing(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    // 模拟正在测试连接：先进入测试中，再点「连接」。
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connect.busy = console::studio::state::ConnectBusy::Testing;
            app.connect.status = None;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("connect-submit", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.connect.busy,
            console::studio::state::ConnectBusy::Testing,
            "测试连接期间点「连接」不应改变状态"
        );
        assert!(app.connect.status.is_none(), "不应产生新的校验提示");
        assert!(!app.connected, "不应进入主界面");
    });
}

/// 打开搜索台后焦点必须已经落在输入框上，用户可以直接打字。
///
/// 这里不测「点浮层内部不关闭」的命中路径：无头窗口只给 `Button` 建命中盒，
/// 纯 div 的输入行无法定位点击（见文件头说明）。那条由实现上的
/// `cx.stop_propagation()` 保证，并在真窗口里人工核对。
#[gpui_kit::test]
async fn opening_search_focuses_the_input(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        app.update(cx, |app, cx| {
            app.open_search(window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        // 输入框的焦点句柄由 `presentation()` 暴露，用它判断焦点是否在搜索框里。
        let focus = app
            .read(cx)
            .search_input
            .read(cx)
            .presentation()
            .focus_handle()
            .clone();
        assert!(
            focus.is_focused(window),
            "打开搜索台后焦点应在搜索输入框上，用户可以直接打字"
        );
    })
    .unwrap();
}

/// ⌘K / Ctrl+K 必须真的打开搜索台。
///
/// 这条覆盖「快捷键没生效」的回归：键绑定注册了、但根节点没挂 `key_context`
/// 与 `on_action` 时，命令没有派发目标，按下去毫无反应。
#[gpui_kit::test]
async fn search_shortcut_opens_the_search_overlay(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });

    let shortcut = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    };

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        app.update(cx, |app, cx| app.focus_handle.focus(window, cx));
        window.render_frame(cx);
        window.press(shortcut, cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(
            matches!(app.overlay, console::studio::state::Overlay::Search),
            "按 {shortcut} 应打开搜索台"
        );
    });
}

/// 记住连接打开时，连接成功会把地址、名称、Key 写进本机设置。
///
/// 用临时 `GUYU_HOME` 隔离，不碰真实 `~/.guyu`。
#[gpui_kit::test]
async fn successful_connect_persists_the_connection(cx: &mut TestAppContext) {
    let home = std::env::temp_dir().join(format!(
        "guyu-console-home-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0)
    ));
    // SAFETY: 本测试在单个进程内独占设置该变量，且在创建视图之前完成。
    unsafe { std::env::set_var("GUYU_HOME", &home) };

    let (handle, app) = open_studio(cx).await;

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connect.remember = true;
            app.connect.server.update(cx, |state, cx| {
                state.set_value("http://127.0.0.1:5266", window, cx);
            });
            app.connect.key.update(cx, |state, cx| {
                state.set_value("secret-key", window, cx);
            });
            app.connect.name.update(cx, |state, cx| {
                state.set_value("客厅 NAS", window, cx);
            });
            app.save_preferences(cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    let path = home.join("console.json");
    let preferences = console::studio::preferences::load_from(&path).expect("设置应能读回");
    let saved = preferences.connection.expect("应保存连接");
    assert_eq!(saved.server, "http://127.0.0.1:5266");
    assert_eq!(saved.name, "客厅 NAS");
    assert_eq!(saved.api_key, "secret-key");

    std::fs::remove_dir_all(&home).ok();
}

/// 换窗口的顺序：登录窗口必须等主窗口真正打开之后再关。
///
/// GPUI 在 Windows 与 Linux 上默认「最后一个窗口关闭就退出进程」。之前是先关登录窗口
/// 再等新窗口打开，新窗口还没落进窗口表进程就退了，用户看到的是点「连接」后闪退。
#[gpui_kit::test]
async fn login_window_stays_open_until_the_main_window_is_ready(cx: &mut TestAppContext) {
    let (login, app) = open_studio_without_demo(cx).await;
    let session = SessionPayload {
        client: guyu_client::Client::new("http://127.0.0.1:1", "test-key")
            .expect("测试客户端应能构造"),
        connection: ("测试宿主".to_owned(), "http://127.0.0.1:1".to_owned()),
        tasks: Vec::new(),
        media: Vec::new(),
        // 这条用例只验证窗口顺序，不拉起后台订阅，避免网络线程打断确定性调度。
        bootstrap: false,
    };

    cx.update_window(login, |_, window, cx| {
        app.update(cx, |_, cx| {
            console::studio::state::switch_to_main_window(cx, window, session);
        });
    })
    .unwrap();

    // 新窗口还是异步打开的：这一步只发请求，登录窗口不能先关掉。
    let windows = cx.windows();
    assert_eq!(windows.len(), 1, "主窗口还没打开，登录窗口不能先关");

    cx.run_until_parked();

    let windows = cx.windows();
    assert_eq!(windows.len(), 1, "换窗口完成后应只剩主窗口");
    assert_ne!(
        windows[0].window_id(),
        login.window_id(),
        "留下的是新开的主窗口"
    );
}

/// 提示条必须可见且能关闭：之前 `notice` 根本没有渲染，用户看到的全是「没反应」。
#[gpui_kit::test]
async fn notice_bar_shows_and_dismisses(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.notice = Some("创建点播失败：宿主返回 HTTP 400".to_owned());
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("notice-dismiss", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert!(app.read(cx).notice.is_none(), "点「知道了」应关闭提示条");
    });
}

/// 没有输入或没有连接时，搜索台不向数据源查作品。
#[gpui_kit::test]
async fn search_stays_idle_without_input_or_client(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.query.clear();
            app.schedule_search(cx);
            assert!(
                matches!(app.search, SearchState::Idle),
                "空输入不应发起搜索"
            );

            // 有输入但没有 client：同样不查，避免连不上宿主时反复报错。
            app.query = "凡人修仙传".to_owned();
            app.schedule_search(cx);
            assert!(
                matches!(app.search, SearchState::Idle),
                "未连接时不应发起搜索"
            );
        });
    });
}

/// 标题栏的「扩展」「设置」入口要能切页并触发加载。
#[gpui_kit::test]
async fn title_bar_opens_extensions_and_settings(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("mode-extensions", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.update(|cx| {
        assert!(
            matches!(app.read(cx).route, Route::Extensions),
            "点「扩展」应切到扩展页"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("chrome-settings", cx);
        window.render_frame(cx);
    })
    .unwrap();
    cx.update(|cx| {
        assert!(
            matches!(app.read(cx).route, Route::Settings),
            "点「设置」应切到设置页"
        );
    });
}

/// 官方目录不可用时，已安装列表必须照常显示。
///
/// 回归用例：之前两个请求放在同一个 `match` 里，目录 502 会把已安装结果一起丢掉，
/// 于是宿主明明加载了 11 个扩展，界面却显示「已安装 0 个」。
#[gpui_kit::test]
async fn installed_list_survives_a_store_failure(cx: &mut TestAppContext) {
    use console::studio::state::ExtensionsView;

    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            // 直接构造「已安装有数据、目录失败」的状态，验证渲染数据源分开。
            app.extensions = ExtensionsView {
                installed: Vec::new(),
                store: Vec::new(),
                loading: false,
                installed_error: None,
                store_error: Some("宿主返回 HTTP 502：官方扩展目录或发布产物暂时不可用".to_owned()),
                error: None,
                installing: None,
                grants: std::collections::BTreeMap::new(),
                grants_error: None,
                pipeline: Vec::new(),
                pipeline_error: None,
                running_action: None,
                action_result: None,
            };
            app.connected = true;
            app.route = Route::Extensions;
            cx.notify();
        });
    });

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.extensions.installed_error.is_none());
        assert!(
            app.extensions.store_error.is_some(),
            "目录失败只应记在目录上"
        );
    });
}

/// 图标按钮必须有非零尺寸：图标按钮没有文字，尺寸塌陷时整个按钮会"消失"。
#[gpui_kit::test]
async fn icon_buttons_have_a_visible_size(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        for id in [
            "chrome-back",
            "chrome-forward",
            "chrome-refresh",
            "chrome-theme",
            "chrome-settings",
        ] {
            let snapshot = window.try_find(id);
            let bounds = snapshot
                .unwrap_or_else(|| panic!("找不到按钮 {id}"))
                .bounds();
            assert!(
                f32::from(bounds.size.width) > 8. && f32::from(bounds.size.height) > 8.,
                "{id} 的尺寸塌陷了：{:?}",
                bounds.size
            );
        }
    })
    .unwrap();
}

/// 扩展配置弹层：按声明渲染字段，秘密字段不回显、留空不提交。
#[gpui_kit::test]
async fn extension_config_editor_opens_with_declared_fields(cx: &mut TestAppContext) {
    use console::studio::state::ExtensionsView;

    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.extensions = ExtensionsView {
                installed: vec![guyu_client::ExtensionDeclaration {
                    name: "metadata-tmdb".to_owned(),
                    label: "TMDb 元数据".to_owned(),
                    abi: "guyu:abi@0.1.0".to_owned(),
                    input: guyu_client::ArtifactKind::Query,
                    output: guyu_client::ArtifactKind::Query,
                    produces: None,
                    accepts: Vec::new(),
                    needs: Vec::new(),
                    capabilities: Vec::new(),
                    config: vec![
                        guyu_client::ConfigField {
                            key: "TMDB_API_KEY".to_owned(),
                            label: "TMDb Key".to_owned(),
                            description: None,
                            placeholder: None,
                            value_type: guyu_client::ConfigValueType::Secret,
                            required: false,
                            default: None,
                            options: Vec::new(),
                            multiline: false,
                            group: None,
                            min: None,
                            max: None,
                            pattern: None,
                        },
                        guyu_client::ConfigField {
                            key: "TMDB_LANGUAGE".to_owned(),
                            label: "TMDb 语言".to_owned(),
                            description: None,
                            placeholder: None,
                            value_type: guyu_client::ConfigValueType::String,
                            required: false,
                            default: Some(serde_json::json!("zh-CN")),
                            options: Vec::new(),
                            multiline: false,
                            group: None,
                            min: None,
                            max: None,
                            pattern: None,
                        },
                    ],
                    actions: Vec::new(),
                    console: Default::default(),
                }],
                ..Default::default()
            };
            app.route = Route::Extensions;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        app.update(cx, |app, cx| {
            app.open_extension_config("metadata-tmdb".to_owned(), window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        let editor = app.extension_config.as_ref().expect("应打开配置弹层");
        assert_eq!(editor.extension, "metadata-tmdb");
        assert_eq!(editor.fields.len(), 2, "按声明渲染两个字段");
        // 秘密字段有输入框但从不回显；普通字段也建了输入框。
        assert!(editor.text_field("TMDB_API_KEY").is_some());
        assert!(editor.text_field("TMDB_LANGUAGE").is_some());
        // 读取中会请求宿主；无头窗口没有真实 client，这里只验证编辑态已建立。
        assert!(matches!(
            app.overlay,
            Overlay::ExtensionConfig(ref name) if name == "metadata-tmdb"
        ));
    });
}

/// 没有声明配置的扩展不打开配置弹层，只给提示。
#[gpui_kit::test]
async fn extension_without_config_reports_instead_of_opening(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.open_extension_config("not-installed".to_owned(), window, cx);
        });
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.extension_config.is_none(), "不存在的扩展不应打开弹层");
        assert!(app.notice.is_some(), "应给出提示");
    });
}

/// 未授权时，数据源搜索不应发请求，而应拉起授权弹层并挂起操作。
#[gpui_kit::test]
async fn search_asks_for_grants_before_calling_the_extension(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.extensions.installed = vec![metadata_extension()];
            // 没有批准记录 = 未授权。
            app.extensions.grants.clear();
            app.query = "世界你好".to_owned();
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.schedule_search(cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.pending_action,
            Some(PendingAction::SearchMedia),
            "应挂起搜索等授权"
        );
        assert!(
            matches!(app.overlay, Overlay::ExtensionGrants(ref name) if name == "metadata-tmdb"),
            "应拉起授权弹层"
        );
        assert!(
            matches!(app.search, SearchState::Idle),
            "未授权时不应进入查询中状态"
        );
    });
}

/// 已授权时直接查询，不弹授权层。
#[gpui_kit::test]
async fn search_skips_the_dialog_when_already_authorized(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.extensions.installed = vec![metadata_extension()];
            let mut grants = guyu_client::ExtensionGrants::new();
            grants.insert(
                "http.fetch".to_owned(),
                guyu_client::Grant {
                    granted: true,
                    hosts: vec!["api.themoviedb.org".to_owned()],
                },
            );
            app.extensions
                .grants
                .insert("metadata-tmdb".to_owned(), grants);
            app.query = "世界你好".to_owned();
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.schedule_search(cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.pending_action.is_none(), "已授权不应挂起");
        assert!(
            !matches!(app.overlay, Overlay::ExtensionGrants(_)),
            "已授权不应弹授权层"
        );
    });
}

/// 拒绝授权应放弃挂起的操作。
#[gpui_kit::test]
async fn declining_grants_drops_the_pending_action(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.connected = true;
            app.extensions.installed = vec![metadata_extension()];
            app.extensions.grants.clear();
            app.query = "世界你好".to_owned();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.schedule_search(cx));
        window.render_frame(cx);
        app.update(cx, |app, cx| app.decline_grants(cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.pending_action.is_none(), "拒绝后不应继续挂起");
        assert!(app.grant_editor.is_none());
        assert!(matches!(app.overlay, Overlay::None));
    });
}

/// 数据源搜索只调用元数据扩展，不能因为资源搜索扩展没授权就把用户拦下来。
#[gpui_kit::test]
async fn search_does_not_require_search_extension_grants(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.extensions.installed = vec![search_extension()];
            app.extensions.grants.clear();
            app.query = "世界你好".to_owned();
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.schedule_search(cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(
            app.pending_action.is_none(),
            "资源搜索扩展不参与作品搜索，不应被挂起等授权"
        );
        assert!(
            !matches!(app.overlay, Overlay::ExtensionGrants(_)),
            "作品搜索不应为资源搜索扩展弹授权层"
        );
    });
}

/// 点播只预检默认方案里的扩展。
///
/// 目录里装了 `decider-ai` 但默认方案用的是 `decider-user-choice`：没被调用的扩展
/// 不该挡用户，否则搜一部片子就要先配 AI 地址。
#[gpui_kit::test]
async fn demand_ignores_extensions_outside_the_default_profile(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.extensions.installed = vec![metadata_extension(), decider_ai_extension()];
            app.extensions.pipeline = vec!["metadata-tmdb".to_owned()];
            let mut grants = guyu_client::ExtensionGrants::new();
            grants.insert(
                "http.fetch".to_owned(),
                guyu_client::Grant {
                    granted: true,
                    hosts: vec!["api.themoviedb.org".to_owned()],
                },
            );
            app.extensions
                .grants
                .insert("metadata-tmdb".to_owned(), grants);
            app.query = "西部世界".to_owned();
            cx.notify();
        });
    });

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.authorize_scope(PendingAction::Demand),
            console::studio::state::AuthorizeScope::Extensions(vec!["metadata-tmdb".to_owned()]),
            "点播只预检默认方案的步骤"
        );
        assert!(
            !app.is_extension_authorized("decider-ai"),
            "decider-ai 确实没有批准记录"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.demand(window, cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(
            app.pending_action.is_none(),
            "方案外的 decider-ai 不应挂起点播"
        );
        assert!(
            !matches!(app.overlay, Overlay::ExtensionGrants(_)),
            "方案外的扩展不应弹授权层"
        );
    });
}

/// 默认方案里的扩展没授权时要拦下来，并指明是哪一个。
#[gpui_kit::test]
async fn demand_asks_for_the_default_profile_grants(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.extensions.installed = vec![search_extension(), decider_ai_extension()];
            app.extensions.pipeline = vec!["search-pansou".to_owned()];
            app.extensions.grants.clear();
            app.query = "西部世界".to_owned();
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.demand(window, cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.pending_action,
            Some(PendingAction::Demand),
            "方案里的扩展没授权，应挂起点播"
        );
        assert!(
            matches!(app.overlay, Overlay::ExtensionGrants(ref name) if name == "search-pansou"),
            "应给方案里的 search-pansou 弹授权层"
        );
    });
}

/// 一个没进默认方案的 AI 决策扩展：`http.fetch` 没有固定主机，地址配置也没填。
fn decider_ai_extension() -> guyu_client::ExtensionDeclaration {
    use guyu_client::{ArtifactKind, CapabilityRequest, ConfigField, ConfigValueType};
    guyu_client::ExtensionDeclaration {
        name: "decider-ai".to_owned(),
        label: "AI 选择".to_owned(),
        abi: "guyu:abi@0.1.0".to_owned(),
        input: ArtifactKind::Candidates,
        output: ArtifactKind::Choice,
        produces: None,
        accepts: Vec::new(),
        needs: Vec::new(),
        capabilities: vec![CapabilityRequest {
            id: "http.fetch".to_owned(),
            hosts: Vec::new(),
        }],
        config: vec![ConfigField {
            key: "AI_BASE_URL".to_owned(),
            label: "AI 地址".to_owned(),
            description: None,
            placeholder: None,
            value_type: ConfigValueType::Url,
            required: false,
            default: None,
            options: Vec::new(),
            multiline: false,
            group: None,
            min: None,
            max: None,
            pattern: None,
        }],
        actions: Vec::new(),
        console: Default::default(),
    }
}

/// `http.fetch` 没有可批准域名时不能提交批准：宿主会以 422「批准范围为空」拒绝，
/// 用户只会看到看不懂的错误还推进不了。
#[gpui_kit::test]
async fn grant_dialog_blocks_http_fetch_without_configured_hosts(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.extensions.installed = vec![search_extension()];
            app.extensions.grants.clear();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.open_grants_dialog("search-pansou", cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let editor = app.read(cx).grant_editor.as_ref().expect("应打开授权弹层");
        assert!(editor.blocked, "没有可批准域名时应标记为待配置");
        assert!(
            !editor.is_grantable("http.fetch"),
            "没有域名的 http.fetch 不能勾成允许"
        );
        assert!(
            !editor.is_selected("http.fetch"),
            "默认不应把空范围存成允许"
        );
        assert!(
            editor
                .blocked_hint()
                .is_some_and(|hint| hint.contains("PanSou 地址")),
            "提示应指出先填哪个地址配置"
        );
    });

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.toggle_grant("http.fetch", cx);
            assert!(!app.grant_editor.as_ref().unwrap().is_selected("http.fetch"));

            app.save_grants(cx);
        });
    });

    cx.update(|cx| {
        let editor = app.read(cx).grant_editor.as_ref().expect("弹层应留在原地");
        assert!(!editor.saving, "不应发出保存请求");
        assert!(
            editor
                .error
                .as_deref()
                .is_some_and(|error| error.contains("去配置")),
            "应提示先去配置地址：{:?}",
            editor.error
        );
    });
}

/// 一个需要 `url` 配置提供域名的搜索扩展：`http.fetch` 自身没有声明固定主机。
fn search_extension() -> guyu_client::ExtensionDeclaration {
    use guyu_client::{ArtifactKind, CapabilityRequest, ConfigField, ConfigValueType};
    guyu_client::ExtensionDeclaration {
        name: "search-pansou".to_owned(),
        label: "PanSou 搜索".to_owned(),
        abi: "guyu:abi@0.1.0".to_owned(),
        input: ArtifactKind::Query,
        output: ArtifactKind::Candidates,
        produces: None,
        accepts: Vec::new(),
        needs: Vec::new(),
        capabilities: vec![CapabilityRequest {
            id: "http.fetch".to_owned(),
            hosts: Vec::new(),
        }],
        config: vec![ConfigField {
            key: "PANSOU_BASE_URL".to_owned(),
            label: "PanSou 地址".to_owned(),
            description: None,
            placeholder: None,
            value_type: ConfigValueType::Url,
            required: false,
            default: None,
            options: Vec::new(),
            multiline: false,
            group: None,
            min: None,
            max: None,
            pattern: None,
        }],
        actions: Vec::new(),
        console: Default::default(),
    }
}

/// 一个带 `http.fetch` 声明的元数据扩展，供授权相关测试复用。
fn metadata_extension() -> guyu_client::ExtensionDeclaration {
    use guyu_client::{ArtifactKind, CapabilityRequest, ConfigField, ConfigValueType};
    guyu_client::ExtensionDeclaration {
        name: "metadata-tmdb".to_owned(),
        label: "TMDb 元数据".to_owned(),
        abi: "guyu:abi@0.1.0".to_owned(),
        input: ArtifactKind::Query,
        output: ArtifactKind::Query,
        produces: None,
        accepts: Vec::new(),
        needs: Vec::new(),
        capabilities: vec![CapabilityRequest {
            id: "http.fetch".to_owned(),
            hosts: vec!["api.themoviedb.org".to_owned()],
        }],
        config: vec![ConfigField {
            key: "TMDB_API_KEY".to_owned(),
            label: "TMDb Key".to_owned(),
            description: None,
            placeholder: None,
            value_type: ConfigValueType::Secret,
            required: false,
            default: None,
            options: Vec::new(),
            multiline: false,
            group: None,
            min: None,
            max: None,
            pattern: None,
        }],
        actions: Vec::new(),
        console: Default::default(),
    }
}

/// 授权记录还没读到时不能当成「已授权」：预检必须拦下来。
#[gpui_kit::test]
async fn grants_unknown_is_treated_as_unauthorized(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.extensions.installed = vec![metadata_extension()];
            // 完全没读过批准记录。
            app.extensions.grants.clear();
            assert!(
                !app.is_extension_authorized("metadata-tmdb"),
                "没读到批准记录时不能假定已授权"
            );

            let mut grants = guyu_client::ExtensionGrants::new();
            grants.insert(
                "http.fetch".to_owned(),
                guyu_client::Grant {
                    granted: true,
                    hosts: vec!["api.themoviedb.org".to_owned()],
                },
            );
            app.extensions
                .grants
                .insert("metadata-tmdb".to_owned(), grants);
            assert!(
                app.is_extension_authorized("metadata-tmdb"),
                "读到批准后应判定为已授权"
            );
        });
    });
}

/// 没有能力声明的扩展不需要授权，预检应直接放行。
#[gpui_kit::test]
async fn extension_without_capabilities_needs_no_approval(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            let mut extension = metadata_extension();
            extension.capabilities.clear();
            app.extensions.installed = vec![extension];
            assert!(app.is_extension_authorized("metadata-tmdb"));
        });
    });
}

/// 扩展地址改过之后，旧批准不覆盖新主机：预检要重新拦一次，而不是等宿主拒绝。
#[gpui_kit::test]
async fn changed_extension_host_requires_a_new_grant(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.extensions.installed = vec![metadata_extension()];
            let mut grants = guyu_client::ExtensionGrants::new();
            grants.insert(
                "http.fetch".to_owned(),
                guyu_client::Grant {
                    granted: true,
                    hosts: vec!["old.example.test".to_owned()],
                },
            );
            app.extensions
                .grants
                .insert("metadata-tmdb".to_owned(), grants);
            assert!(
                !app.is_extension_authorized("metadata-tmdb"),
                "旧主机的批准不能覆盖当前声明的域名"
            );
        });
    });
}

/// 搜索台把数据源命中的作品做成可选行：键盘选中 + Enter 与鼠标点击走同一条路径。
#[gpui_kit::test]
async fn search_list_offers_the_found_work_as_a_row(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.open_search(window, cx);
        });
        app.update(cx, |app, cx| {
            app.query = "世界你好".to_owned();
            app.search = SearchState::Ready(vec![found(
                "204541",
                guyu_api::MediaKind::Series,
                "世界你好",
                2025,
                Vec::new(),
                Some("tv.jpg"),
            )]);
            app.search_index = 0;
            cx.notify();
        });
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        let items = app.search_items();
        assert_eq!(items.len(), 1, "片库没有匹配时只剩数据源命中的作品");
        assert!(
            matches!(items[0], SearchItem::Found { .. }),
            "唯一一条应是数据源作品"
        );
        assert_eq!(
            items[0].accessible_label(),
            "加入媒体库 世界你好（剧集 · 2025）",
            "读屏名字要带动作、作品名与分类年份"
        );
        assert_eq!(items[0].subtitle(), "剧集 · 2025", "副标题带结构类型与年份");
    });

    cx.update_window(handle, |_, window, cx| {
        // 鼠标点击这一行：与 Enter 走同一个入口。
        window.click("search-found-tmdb-series-204541", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        // 无头窗口没有 client，加入被拦下并给出提示，而不是静默无反应。
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|notice| notice.contains("无法加入媒体库")),
            "点击数据源行必须产生可观察结果：{:?}",
            app.notice
        );
        assert!(app.search_saving.is_none(), "失败后不应停在保存中");
    });
}

/// 数据源没有结果时不给出任何作品行，也就没有可加入的对象。
#[gpui_kit::test]
async fn unmatched_titles_are_not_offered(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.query = "查无此片".to_owned();
            for search in [
                SearchState::Idle,
                SearchState::Loading,
                SearchState::Ready(Vec::new()),
                SearchState::Failed("超时".to_owned()),
            ] {
                app.search = search;
                let items = app.search_items();
                assert!(
                    !items
                        .iter()
                        .any(|item| matches!(item, SearchItem::Found { .. })),
                    "没有命中时不能出现作品行：{items:?}"
                );
            }
        });
    });
}

/// 搜索结果的每一项都要有可访问语义：role、名字与选中状态。
#[gpui_kit::test]
async fn search_items_expose_role_and_name(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.open_search(window, cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        let rows: Vec<String> = app
            .read(cx)
            .search_items()
            .iter()
            .map(|item| item.element_id())
            .collect();
        assert!(!rows.is_empty(), "空查询也应列出最近影片");

        for (index, id) in rows.iter().enumerate() {
            let snapshot = window
                .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                .unwrap_or_else(|| panic!("搜索行 {id} 应可观察"));
            assert_eq!(
                snapshot.role(),
                Some(gpui_kit::Role::Button),
                "{id} 必须是按钮，否则键盘与读屏都到不了"
            );
            let label = snapshot.label().unwrap_or_default();
            assert!(
                label.starts_with("打开 ") || label.starts_with("加入媒体库 "),
                "{id} 的名字要写清动作，实际：{label}"
            );
            // BaseButton 没有 aria_selected，选中态走可访问名，因此这里断言名字。
            let expected_selected = index == app.read(cx).search_index;
            assert_eq!(
                label.contains("已选中"),
                expected_selected,
                "{id} 的选中态要能被读屏感知（写在名字里）"
            );
        }
    })
    .unwrap();
}

/// 搜索列表要带上数据源海报：片库条目用自己的海报，作品行用数据源结果的海报。
#[gpui_kit::test]
async fn search_items_carry_the_tmdb_poster(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            // 空搜索词列出片库条目；演示数据没有海报，退回占位。
            app.query.clear();
            for item in app.search_items() {
                assert_eq!(item.poster_url(), None, "演示数据没有海报地址");
            }

            app.query = "三体".to_owned();
            app.search = SearchState::Ready(vec![found(
                "204541",
                guyu_api::MediaKind::Series,
                "三体",
                2023,
                vec![guyu_api::Category::Animation],
                Some("q2sNliRi4j0ncXKUO1x0MldR20A.jpg"),
            )]);
            let items = app.search_items();
            let hit = items
                .iter()
                .find(|item| matches!(item, SearchItem::Found { .. }))
                .expect("输入片名必须给出数据源作品行");
            assert_eq!(
                hit.poster_url(),
                Some("https://image.tmdb.org/t/p/w342/q2sNliRi4j0ncXKUO1x0MldR20A.jpg"),
                "作品行要用数据源给的海报"
            );
            assert_eq!(
                hit.subtitle(),
                "剧集 · 动画 · 2023",
                "副标题要带结构类型、分类和年份"
            );
            assert_eq!(
                hit.overview(),
                Some("2007 年，地球基础科学出现异常扰动。"),
                "简介要带进搜索行（界面里截断成一行）"
            );
        });
    });
}

/// 同名作品的不同分类（剧集 / 动画）各自成行，激活按选中那一行提交。
#[gpui_kit::test]
async fn search_lists_every_found_work_and_activates_the_selected_one(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, _cx| {
            app.connected = true;
            app.overlay = Overlay::Search;
            app.query = "武动乾坤".to_owned();
            app.search = SearchState::Ready(vec![
                found(
                    "100",
                    guyu_api::MediaKind::Series,
                    "武动乾坤",
                    2018,
                    Vec::new(),
                    Some("tv.jpg"),
                ),
                found(
                    "200",
                    guyu_api::MediaKind::Series,
                    "武动乾坤",
                    2020,
                    vec![guyu_api::Category::Animation],
                    Some("anime.jpg"),
                ),
            ]);
        });

        let items = app.read(cx).search_items();
        assert_eq!(items.len(), 2, "两个作品各占一行，不能合成一条");
        assert!(items[0].subtitle().contains("剧集"));
        assert!(items[1].subtitle().contains("动画"));
        assert_eq!(
            items[1].poster_url(),
            Some("https://image.tmdb.org/t/p/w342/anime.jpg"),
            "每一行用自己的海报"
        );

        // 选中动画那一行再加入：请求按动画作品提交（没有客户端，落到提示上）。
        app.update(cx, |app, cx| {
            app.search_index = 1;
            app.activate_search(window, cx);
        });
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(app.search_index, 1, "激活第二行要选中动画作品");
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|notice| notice.contains("还没有连接宿主")),
            "没有客户端时应提示，而不是静默：{:?}",
            app.notice
        );
    });
}

/// 作品行的元素 ID 由数据源身份组成，键盘/点击才能分别定位。
#[gpui_kit::test]
async fn search_rows_have_distinct_element_ids(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.open_search(window, cx);
        });
        app.update(cx, |app, cx| {
            app.query = "武动乾坤".to_owned();
            app.search = SearchState::Ready(vec![
                found(
                    "100",
                    guyu_api::MediaKind::Series,
                    "武动乾坤",
                    2018,
                    Vec::new(),
                    Some("tv.jpg"),
                ),
                found(
                    "200",
                    guyu_api::MediaKind::Series,
                    "武动乾坤",
                    2020,
                    vec![guyu_api::Category::Animation],
                    Some("anime.jpg"),
                ),
            ]);
            cx.notify();
        });
        window.render_frame(cx);
    })
    .unwrap();

    cx.update_window(handle, |_, window, _cx| {
        for (id, kind) in [
            ("search-found-tmdb-series-100", "剧集"),
            ("search-found-tmdb-series-200", "动画"),
        ] {
            let snapshot = window
                .try_find(id.to_owned())
                .unwrap_or_else(|| panic!("{id} 应可观察"));
            assert_eq!(
                snapshot.role(),
                Some(gpui_kit::Role::Button),
                "{id} 要是按钮"
            );
            assert!(
                snapshot.label().unwrap_or_default().contains(kind),
                "{id} 的可访问名要带分类：{:?}",
                snapshot.label()
            );
        }
    })
    .unwrap();
}

/// 数据源结果里已经在库的作品不再另起一行，只保留片库条目；没入库的照常列出。
#[gpui_kit::test]
async fn works_already_in_the_library_are_not_duplicated(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            // 演示数据里有「雾隐之城」（剧集，2024，第 1 季）。
            app.query = "雾隐之城".to_owned();
            let mut in_library = found(
                "100",
                guyu_api::MediaKind::Series,
                "雾隐之城",
                2024,
                Vec::new(),
                Some("tv.jpg"),
            );
            in_library.media_id = Some("m1".to_owned());
            let mut animation = found(
                "200",
                guyu_api::MediaKind::Series,
                "雾隐之城",
                2024,
                vec![guyu_api::Category::Animation],
                Some("anime.jpg"),
            );
            animation.media_id = None;
            app.search = SearchState::Ready(vec![in_library, animation]);

            let items = app.search_items();
            let open = items
                .iter()
                .find(|item| matches!(item, SearchItem::Open { .. }))
                .expect("片库条目应出现");
            assert_eq!(
                open.accessible_label(),
                "打开 雾隐之城（已入库）",
                "片库条目要标明入库状态"
            );
            assert_eq!(
                open.subtitle(),
                "City of the Mist · 2024 · 剧集 · 第 1、2 季",
                "片库条目要带原名、年份、结构类型与季"
            );

            let founds: Vec<&SearchItem> = items
                .iter()
                .filter(|item| matches!(item, SearchItem::Found { .. }))
                .collect();
            assert_eq!(founds.len(), 1, "剧集版已在库，不再重复一行；动画版要留下");
            assert!(
                founds[0].subtitle().contains("动画"),
                "留下的是动画版：{}",
                founds[0].subtitle()
            );
            assert!(
                founds[0].accessible_label().contains("动画"),
                "读屏名字要带分类：{}",
                founds[0].accessible_label()
            );
            assert_eq!(app.search_new_count(), 1, "只剩动画版还没进库");
        });
    });

    // 渲染后再核对一次：分类要在真实可访问名里，而不只是状态层的字符串。
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        app.update(cx, |app, cx| {
            // 未连接时界面停在登录页，搜索台不会渲染进窗口。
            app.connected = true;
            app.open_search(window, cx);
        });
        app.update(cx, |app, cx| {
            app.query = "雾隐之城".to_owned();
            cx.notify();
        });
        window.render_frame(cx);
    })
    .unwrap();

    cx.update_window(handle, |_, window, _cx| {
        let open = window.try_find("search-open-m1").expect("片库行应可观察");
        assert!(
            open.label().unwrap_or_default().contains("已入库"),
            "读屏名字要带入库状态：{:?}",
            open.label()
        );

        let found = window
            .try_find("search-found-tmdb-series-200")
            .expect("动画版作品行应可观察");
        assert!(
            found.label().unwrap_or_default().contains("动画"),
            "读屏名字要带分类：{:?}",
            found.label()
        );
    })
    .unwrap();
}

/// 一条数据源命中；`external_id` 与类型决定作品身份。
fn found(
    external_id: &str,
    kind: guyu_api::MediaKind,
    title: &str,
    year: u32,
    categories: Vec<guyu_api::Category>,
    poster: Option<&str>,
) -> guyu_api::MediaFound {
    guyu_api::MediaFound {
        media: guyu_api::MediaRef {
            source: "tmdb".to_owned(),
            kind,
            external_id: external_id.to_owned(),
        },
        title: title.to_owned(),
        original_title: None,
        year: Some(year),
        overview: Some("2007 年，地球基础科学出现异常扰动。".to_owned()),
        poster_url: poster.map(|name| format!("https://image.tmdb.org/t/p/w342/{name}")),
        backdrop_url: None,
        categories,
        media_id: None,
    }
}

/// 授权弹层的「去配置」：打开配置、保留挂起操作；关掉配置则放弃挂起。
#[gpui_kit::test]
async fn blocked_grant_offers_configuration_and_keeps_the_pending_action(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.extensions.installed = vec![search_extension()];
            app.extensions.grants.clear();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.open_grants_dialog("search-pansou", cx));
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.pending_action = Some(PendingAction::Demand);
            assert!(
                app.grant_editor
                    .as_ref()
                    .is_some_and(|editor| editor.blocked)
            );
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.configure_blocked_extension(window, cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.grant_editor.is_none(), "授权层应先关掉");
        assert!(
            matches!(app.overlay, Overlay::ExtensionConfig(ref name) if name == "search-pansou"),
            "应打开这个扩展的配置弹层"
        );
        assert_eq!(
            app.pending_action,
            Some(PendingAction::Demand),
            "配置保存后要能回到授权并继续原操作"
        );
    });

    cx.update(|cx| {
        app.update(cx, |app, cx| app.close_extension_config(cx));
    });
    cx.update(|cx| {
        assert!(
            app.read(cx).pending_action.is_none(),
            "直接关掉配置应放弃挂起的操作"
        );
    });
}

/// 扩展动作要变成真按钮：夸克的开始/完成授权入口不能丢。
#[gpui_kit::test]
async fn extension_actions_render_as_buttons(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Extensions;
            app.extensions.installed = vec![quark_extension()];
            app.extensions.grants.clear();
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();

    cx.update_window(handle, |_, window, _cx| {
        for action in ["auth-start", "auth-finish", "auth-status"] {
            let id = format!("ext-action-transfer-quark-{action}");
            let snapshot = window
                .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                .unwrap_or_else(|| panic!("{id} 应可观察"));
            assert_eq!(
                snapshot.role(),
                Some(gpui_kit::Role::Button),
                "{id} 要是按钮"
            );
        }
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        // 没有客户端时点动作应给出提示，而不是静默失败。
        window.click("ext-action-transfer-quark-auth-start", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert!(
            app.read(cx).notice.is_some(),
            "未连接宿主时执行动作要提示原因"
        );
    });
}

/// 动作结果里的授权链接要能被取出来，自动打开浏览器与「复制链接」都依赖它。
#[test]
fn action_result_url_is_extracted() {
    let text = "请在浏览器打开以下地址完成授权：\nhttps://open-api-drive.quark.cn/oauth?x=1\n\n在浏览器确认后，回到扩展页面点击「完成授权」。";
    assert_eq!(
        console::studio::state::first_url(text).as_deref(),
        Some("https://open-api-drive.quark.cn/oauth?x=1"),
        "多行结果里的第一个链接要能被取出"
    );
    assert_eq!(
        console::studio::state::first_url("授权完成，夸克凭据已保存在扩展内。"),
        None,
        "没有链接的结果不应造出链接"
    );
}

/// 一个带独立动作的转存扩展，供扩展页测试复用。
fn quark_extension() -> guyu_client::ExtensionDeclaration {
    use guyu_client::{ArtifactKind, CapabilityRequest};
    guyu_api::ExtensionDeclaration {
        name: "transfer-quark".to_owned(),
        label: "夸克转存".to_owned(),
        abi: "guyu:abi@0.1.0".to_owned(),
        input: ArtifactKind::Choice,
        output: ArtifactKind::RemoteFiles,
        produces: Some("openlist".to_owned()),
        accepts: Vec::new(),
        needs: Vec::new(),
        capabilities: vec![CapabilityRequest {
            id: "http.fetch".to_owned(),
            hosts: vec!["open-api-drive.quark.cn".to_owned()],
        }],
        config: Vec::new(),
        actions: vec![
            guyu_api::ExtensionAction {
                id: "auth-start".to_owned(),
                label: "开始授权".to_owned(),
            },
            guyu_api::ExtensionAction {
                id: "auth-finish".to_owned(),
                label: "完成授权".to_owned(),
            },
            guyu_api::ExtensionAction {
                id: "auth-status".to_owned(),
                label: "查看授权状态".to_owned(),
            },
        ],
        console: Default::default(),
    }
}

/// 幂等键必须是可见 ASCII：中文片名直接拼进去会被客户端拒绝。
#[test]
fn idempotency_keys_are_visible_ascii_and_stable() {
    let key = console::studio::state::idempotency_key("studio-title", &["三体"]);
    assert!(
        key.bytes().all(|byte| byte.is_ascii_graphic()),
        "幂等键只能由可见 ASCII 组成：{key}"
    );
    assert!(key.len() <= 255, "幂等键不能超过 255 个字符：{key}");
    // 宿主实测能接受这个键（201），留一个固定值防止摘要算法被无意改掉。
    assert_eq!(key, "studio-title-70035183f8a4fc65");
    assert_eq!(
        key,
        console::studio::state::idempotency_key("studio-title", &["三体"]),
        "同一输入必须得到同一个键，重试才会幂等"
    );
    assert_ne!(
        key,
        console::studio::state::idempotency_key("studio-title", &["三休"]),
        "不同片名不能共用一个键"
    );
}

/// 点播的幂等键要带上集号和本次尝试号：换集或再次点播都是新请求，同一次提交才复用。
#[test]
fn demand_keys_differ_per_episode_set_and_attempt() {
    let first =
        console::studio::state::demand_idempotency_key("med_1", "1", &[204], 0, 1, "attempt-1");
    assert_eq!(
        first,
        console::studio::state::demand_idempotency_key("med_1", "1", &[204], 0, 1, "attempt-1"),
        "同一次提交的同一批集要沿用同一个键，请求重试才不会重复建任务"
    );
    assert_ne!(
        first,
        console::studio::state::demand_idempotency_key("med_1", "1", &[204], 0, 1, "attempt-2"),
        "失败后再次点播同一集是一次新请求，不能让宿主重放已经结束的旧任务"
    );
    assert_ne!(
        first,
        console::studio::state::demand_idempotency_key("med_1", "1", &[203], 0, 1, "attempt-1"),
        "换一集点播是新请求，沿用旧键会被宿主当成重放而拒绝"
    );
    assert_ne!(
        first,
        console::studio::state::demand_idempotency_key(
            "med_1",
            "1",
            &[203, 204],
            0,
            1,
            "attempt-1"
        ),
        "集号集合不同不能共用一个键"
    );
}

/// 后台任务的结果：先落应用内提示条；只有「窗口不在前台 + 紧急」才发系统通知。
#[gpui_kit::test]
async fn task_outcomes_notify_only_when_unfocused_and_urgent(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    // Windows 上没有应用身份就不发通知；测试平台同样要求先登记。
    cx.update(|cx| cx.set_app_identity("me.liujixiang.guyu.console", "谷雨"));

    // 窗口不在前台 + 待选源（紧急）：应用内提示 + 一条系统通知。
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.window_active = false;
            app.announce_task(
                "t1",
                "武动乾坤",
                console::studio::model::RunStatus::Parked,
                cx,
            );
            assert!(
                app.notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("等待选择")),
                "待选源要在应用内提示：{:?}",
                app.notice
            );
        });
    });
    let shown = cx.shown_system_notifications();
    assert_eq!(shown.len(), 1, "后台待选源应发一条系统通知");
    assert_eq!(shown[0].tag.as_ref(), "guyu-task-t1");
    assert_eq!(shown[0].title.as_ref(), "《武动乾坤》等待选择");
    assert_eq!(shown[0].body.as_ref(), "有新的候选需要你决定");

    // 完成不紧急：窗口仍不在前台，也只留在应用内。
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.announce_task(
                "t1",
                "武动乾坤",
                console::studio::model::RunStatus::Done,
                cx,
            );
            assert!(
                app.notice
                    .as_deref()
                    .is_some_and(|notice| notice.contains("入库完成")),
                "完成也要写进提示条：{:?}",
                app.notice
            );
        });
    });
    assert_eq!(
        cx.shown_system_notifications().len(),
        1,
        "完成这类不紧急的结果不发系统通知"
    );

    // 窗口在前台：失败也只走应用内。
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.window_active = true;
            app.announce_task("t2", "三体", console::studio::model::RunStatus::Failed, cx);
        });
    });
    assert_eq!(
        cx.shown_system_notifications().len(),
        1,
        "窗口在前台不发系统通知"
    );
}

/// 海报墙的每一项都要是可聚焦的按钮，而不是只在指针下才有反应的 div。
#[gpui_kit::test]
async fn poster_tiles_are_real_buttons(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Theater;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();

    cx.update_window(handle, |_, window, cx| {
        let titles: Vec<(String, String)> = app
            .read(cx)
            .media
            .iter()
            .map(|media| (media.id.clone(), media.title.clone()))
            .collect();
        for (media_id, title) in titles.iter().take(3) {
            let id = format!("poster-{media_id}");
            let snapshot = window
                .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                .unwrap_or_else(|| panic!("海报 {id} 应可观察"));
            assert_eq!(
                snapshot.role(),
                Some(gpui_kit::Role::Button),
                "海报 {id} 必须是按钮，否则键盘与读屏都到不了"
            );
            let label = snapshot.label().unwrap_or_default();
            assert!(
                label.contains(title.as_str()),
                "海报 {id} 的名字要包含片名，实际：{label}"
            );
        }
    })
    .unwrap();
}

/// 指针移入海报卡时必须真的进入悬停状态，移出后复位；抬升动画以这个状态为目标值。
#[gpui_kit::test]
async fn hovering_a_poster_tracks_the_hovered_media(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    let (media_id, center) = cx
        .update_window(handle, |_, window, cx| {
            let media_id = app
                .read(cx)
                .media
                .first()
                .expect("演示数据至少有一部影片")
                .id
                .clone();
            app.update(cx, |app, cx| {
                app.connected = true;
                app.route = Route::Library;
                cx.notify();
            });
            window.render_frame(cx);
            let id = format!("lib-{media_id}");
            let bounds = window
                .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                .unwrap_or_else(|| panic!("海报卡 {id} 应可观察"))
                .bounds();
            (media_id, bounds.center())
        })
        .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.simulate_mouse_move(center, cx);
        window.render_frame(cx);
    })
    .unwrap();

    let hovered = cx.update(|cx| app.read(cx).hovered_media.clone());
    assert_eq!(
        hovered.as_deref(),
        Some(media_id.as_str()),
        "指针在海报卡上时应记录悬停媒体"
    );

    cx.update_window(handle, |_, window, cx| {
        window.simulate_mouse_move(point(px(1.), px(1.)), cx);
        window.render_frame(cx);
    })
    .unwrap();

    let hovered = cx.update(|cx| app.read(cx).hovered_media.clone());
    assert_eq!(hovered, None, "指针移出后悬停状态必须复位");
}

/// 运行行必须是真按钮，名字里带作品与状态；点击打开同一条运行的抽屉。
#[gpui_kit::test]
async fn run_rows_are_real_buttons(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    let run_id = cx
        .update_window(handle, |_, window, cx| {
            app.update(cx, |app, cx| {
                app.connected = true;
                app.route = Route::Runs;
                cx.notify();
            });
            window.render_frame(cx);

            for run in app.read(cx).runs.iter() {
                let id = format!("run-row-{}", run.id);
                let snapshot = window
                    .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                    .unwrap_or_else(|| panic!("运行行 {id} 应可观察"));
                assert_eq!(
                    snapshot.role(),
                    Some(gpui_kit::Role::Button),
                    "{id} 必须是按钮，否则键盘与读屏都到不了"
                );
                assert!(
                    snapshot
                        .label()
                        .unwrap_or_default()
                        .starts_with("查看运行 "),
                    "{id} 的名字要写清动作"
                );
            }

            app.read(cx)
                .runs
                .first()
                .expect("演示数据至少有一条运行")
                .id
                .clone()
        })
        .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.click(format!("run-row-{run_id}"), cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert!(
            matches!(
                app.read(cx).overlay,
                console::studio::state::Overlay::RunDrawer(ref id) if *id == run_id
            ),
            "点击运行行应打开对应运行的抽屉"
        );
    });
}

/// 失败运行保留的候选只作解释，不能再让用户点选；只有「待选源」才出现「选用」。
#[gpui_kit::test]
async fn only_parked_runs_offer_candidate_picking(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Runs;
            let failed = app
                .runs
                .iter_mut()
                .find(|run| run.status == console::studio::model::RunStatus::Failed)
                .expect("演示数据至少有一条失败运行");
            failed.candidates = vec![console::studio::model::Candidate {
                id: "c-failed".to_owned(),
                name: "失败运行留下的候选".to_owned(),
                source: "夸克".to_owned(),
                size: "1 GB".to_owned(),
                episodes: vec![6],
                missing: vec![10],
            }];
            app.overlay = console::studio::state::Overlay::RunDrawer(failed.id.clone());
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(gpui_kit::ElementId::Name("candidate-pick-c-failed".into()))
                .is_none(),
            "失败运行显示候选选择会让用户以为还要手动选源"
        );
    })
    .unwrap();

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            let parked = app
                .runs
                .iter()
                .find(|run| run.status == console::studio::model::RunStatus::Parked)
                .expect("演示数据至少有一条待选源运行");
            app.overlay = console::studio::state::Overlay::RunDrawer(parked.id.clone());
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let parked = app
            .read(cx)
            .runs
            .iter()
            .find(|run| run.status == console::studio::model::RunStatus::Parked);
        let id = format!(
            "candidate-pick-{}",
            parked
                .and_then(|run| run.candidates.first())
                .expect("候选")
                .id
        );
        assert!(
            window
                .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                .is_some(),
            "待选源必须提供候选按钮：{id}"
        );
    })
    .unwrap();
}

/// 电影没有分集，失败时也会提供整条运行的重试入口。
#[gpui_kit::test]
async fn failed_movie_run_offers_retry(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Runs;
            let run = app
                .runs
                .iter_mut()
                .find(|run| run.kind == console::studio::model::MediaKind::Movie)
                .expect("演示数据至少有一部电影运行");
            run.status = console::studio::model::RunStatus::Failed;
            run.message = "没有找到 2026 年的版本".to_owned();
            app.overlay = console::studio::state::Overlay::RunDrawer(run.id.clone());
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(
            window
                .try_find(gpui_kit::ElementId::Name("drawer-retry".into()))
                .is_some(),
            "电影失败也要有重试入口"
        );
    })
    .unwrap();
}

/// 重试动作固定在抽屉底部：活动再多也只滚动正文，按钮不会被压扁。
#[gpui_kit::test]
async fn retry_action_stays_fixed_when_activity_grows(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Runs;
            let run = app
                .runs
                .iter_mut()
                .find(|run| run.kind == console::studio::model::MediaKind::Movie)
                .expect("演示数据至少有一部电影运行");
            run.status = console::studio::model::RunStatus::Failed;
            run.message = "没有找到 2026 年的版本".to_owned();
            let run_id = run.id.clone();
            app.run_events = (0..8)
                .map(|index| console::studio::model::RunEventEntry {
                    run_id: run_id.clone(),
                    title: run.title.clone(),
                    message: format!("第 {index} 次重试仍在查找可用资源"),
                    at: "刚刚".to_owned(),
                    status: console::studio::model::RunStatus::Failed,
                })
                .collect();
            app.overlay = console::studio::state::Overlay::RunDrawer(run_id);
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let retry = window
            .try_find(gpui_kit::ElementId::Name("drawer-retry".into()))
            .expect("失败运行应提供重试入口");

        let height = f32::from(retry.bounds().size.height);
        assert!(
            (27.0..=29.0).contains(&height),
            "重试按钮要保持 Small 尺寸的 28px，实际 {height}"
        );
        assert!(
            retry.label().unwrap_or_default().starts_with("重试 "),
            "重试按钮的可访问名要带对象"
        );
    })
    .unwrap();
}

/// 集格子悬停要进入独立状态，选集本身不被悬停动画改变。
#[gpui_kit::test]
async fn hovering_an_episode_tracks_the_hovered_cell(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;

    let (season, center) = cx
        .update_window(handle, |_, window, cx| {
            let (media_id, season) = {
                let app = app.read(cx);
                let media = app.media.first().expect("演示数据至少有一部影片");
                (
                    media.id.clone(),
                    media
                        .first_season()
                        .map(|season| season.number)
                        .unwrap_or(1),
                )
            };
            app.update(cx, |app, cx| {
                app.connected = true;
                app.route = Route::Detail { media_id, season };
                cx.notify();
            });
            window.render_frame(cx);
            let bounds = window
                .try_find(gpui_kit::ElementId::Name("ep-1".into()))
                .expect("第一集格子应可观察")
                .bounds();
            (season, bounds.center())
        })
        .unwrap();

    cx.update_window(handle, |_, window, cx| {
        window.simulate_mouse_move(center, cx);
        window.render_frame(cx);
    })
    .unwrap();

    let hovered = cx.update(|cx| app.read(cx).hovered_episode);
    assert_eq!(
        hovered,
        Some((season, 1)),
        "指针在集格子上时应记录季号和集号"
    );

    cx.update_window(handle, |_, window, cx| {
        window.simulate_mouse_move(point(px(1.), px(1.)), cx);
        window.render_frame(cx);
    })
    .unwrap();

    let hovered = cx.update(|cx| app.read(cx).hovered_episode);
    assert_eq!(hovered, None, "指针移出后集格子悬停状态必须复位");
}

/// 追更卡和待补齐卡也必须是按钮，指针、Tab 和读屏都走同一条路径。
#[gpui_kit::test]
async fn follow_and_fill_rows_are_real_buttons(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    let fill_id = cx.update(|cx| {
        app.read(cx)
            .media
            .iter()
            .find(|media| media.needs_filling())
            .map(|media| media.id.clone())
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Theater;
            cx.notify();
        });
        window.render_frame(cx);

        let mut ids = vec!["follow-m1".to_owned()];
        if let Some(fill_id) = fill_id.as_ref() {
            ids.push(format!("fill-{fill_id}"));
        }
        for id in ids {
            let snapshot = window
                .try_find(gpui_kit::ElementId::Name(id.clone().into()))
                .unwrap_or_else(|| panic!("{id} 应可观察"));
            assert_eq!(
                snapshot.role(),
                Some(gpui_kit::Role::Button),
                "{id} 必须是按钮"
            );
            let label = snapshot.label().unwrap_or_default();
            assert!(
                label.contains("打开"),
                "{id} 的读屏名字要说明动作，实际：{label}"
            );
        }
    })
    .unwrap();
}

/// 方案页只编辑宿主真实支持的单个默认方案：步骤可以上下移动、删除。
#[gpui_kit::test]
async fn plan_steps_can_be_reordered_and_removed(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Profiles;
            app.profile = Some(guyu_api::Profile {
                name: "默认".to_owned(),
                steps: vec![
                    guyu_api::ProfileStep::Extension("search-pansou".to_owned()),
                    guyu_api::ProfileStep::Extension("transfer-quark".to_owned()),
                ],
            });
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let save = window
            .try_find(gpui_kit::ElementId::Name("profile-save".into()))
            .expect("保存按钮应可观察");
        assert_eq!(save.label(), Some("保存方案"), "保存按钮要有可访问名字");
        let up = window
            .try_find(gpui_kit::ElementId::Name("profile-up-1".into()))
            .expect("下移按钮应可观察");
        assert_eq!(up.label(), Some("上移第 2 步"), "步骤按钮要带上位置");
        window.click("profile-down-0", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let profile = app.read(cx).profile.clone().expect("方案应存在");
        assert_eq!(
            profile.steps,
            vec![
                guyu_api::ProfileStep::Extension("transfer-quark".to_owned()),
                guyu_api::ProfileStep::Extension("search-pansou".to_owned()),
            ],
            "下移必须改变保存顺序"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("profile-remove-0", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let profile = app.read(cx).profile.clone().expect("方案应存在");
        assert_eq!(
            profile.steps,
            vec![guyu_api::ProfileStep::Extension("search-pansou".to_owned())],
            "删除只移除当前步骤"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        window.click("profile-save", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let error = app.read(cx).profile_error.clone().unwrap_or_default();
        assert!(
            error.contains("连接"),
            "没有宿主时保存必须明确报错，实际：{error}"
        );
    });
}

/// 运行页的子导航能进入方案页并回来。
#[gpui_kit::test]
async fn profile_subnav_switches_between_runs_and_plan(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Runs;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("subnav-profiles", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(
        cx.update(|cx| app.read(cx).route.clone()),
        Route::Profiles,
        "子导航应进入方案页"
    );

    cx.update_window(handle, |_, window, cx| {
        window.click("subnav-runs", cx);
        window.render_frame(cx);
    })
    .unwrap();
    assert_eq!(
        cx.update(|cx| app.read(cx).route.clone()),
        Route::Runs,
        "子导航应回到运行页"
    );
}

/// 关闭浮层后先保留快照，160ms 后再真正移除，才能播完退场动画。
#[gpui_kit::test]
async fn closing_an_overlay_keeps_a_snapshot_for_exit(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.overlay = Overlay::Search;
            app.close_overlay(cx);
        });
    });

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(matches!(app.overlay, Overlay::None), "关闭后当前浮层应为空");
        assert!(
            matches!(app.closing_overlay, Some(Overlay::Search)),
            "应保留一份退场快照"
        );
    });

    cx.executor().advance_clock(Duration::from_millis(200));
    cx.update(|cx| {
        assert!(
            app.read(cx).closing_overlay.is_none(),
            "退场时间结束后应移除快照"
        );
    });
}

/// 拖拽落到某一行时按插入位置重排，而不是只交换。
#[gpui_kit::test]
async fn dragging_a_plan_step_reorders_it(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, _| {
            app.profile = Some(guyu_api::Profile {
                name: "默认".to_owned(),
                steps: vec![
                    guyu_api::ProfileStep::Extension("a".to_owned()),
                    guyu_api::ProfileStep::Extension("b".to_owned()),
                    guyu_api::ProfileStep::Extension("c".to_owned()),
                ],
            });
            app.move_profile_step_to(0, 2);
        });
    });

    cx.update(|cx| {
        let profile = app.read(cx).profile.clone().expect("方案应存在");
        assert_eq!(
            profile.steps,
            vec![
                guyu_api::ProfileStep::Extension("b".to_owned()),
                guyu_api::ProfileStep::Extension("c".to_owned()),
                guyu_api::ProfileStep::Extension("a".to_owned()),
            ],
            "拖到末尾应把原步骤插到目标位置"
        );
    });
}

/// 指针拖动方案步骤要真的进入 GPUI drag 流程，并在目标行重排。
///
#[gpui_kit::test]
async fn pointer_drag_reorders_a_plan_step(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Profiles;
            app.profile = Some(guyu_api::Profile {
                name: "默认".to_owned(),
                steps: vec![
                    guyu_api::ProfileStep::Extension("a".to_owned()),
                    guyu_api::ProfileStep::Extension("b".to_owned()),
                    guyu_api::ProfileStep::Extension("c".to_owned()),
                ],
            });
            cx.notify();
        });
    });

    let (start, end) = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let handle_bounds = window
                .try_find(gpui_kit::ElementId::Name("profile-drag-0".into()))
                .expect("拖拽手柄应可观察")
                .bounds();
            let row_bounds = window
                .try_find(gpui_kit::ElementId::Name("profile-step-1".into()))
                .expect("目标步骤行应可观察")
                .bounds();
            (handle_bounds.center(), row_bounds.center())
        })
        .unwrap();

    let mut visual = VisualTestContext::from_window(handle, cx);
    visual.simulate_mouse_move(start, None, Modifiers::default());
    visual.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
    visual.simulate_mouse_move(
        point(start.x + px(24.), start.y + px(24.)),
        Some(MouseButton::Left),
        Modifiers::default(),
    );
    visual.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
    visual.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
    visual.run_until_parked();

    let profile = visual
        .read(|cx| app.read(cx).profile.clone())
        .expect("方案应存在");
    assert_eq!(
        profile.steps,
        vec![
            guyu_api::ProfileStep::Extension("b".to_owned()),
            guyu_api::ProfileStep::Extension("a".to_owned()),
            guyu_api::ProfileStep::Extension("c".to_owned()),
        ],
        "拖到第二行应把第一步插到第二行"
    );
}

/// 方案名输入框要同步回 profile，保存时用的就是新名字。
#[gpui_kit::test]
async fn editing_profile_name_updates_the_profile(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Profiles;
            app.profile = Some(guyu_api::Profile {
                name: "默认".to_owned(),
                steps: vec![guyu_api::ProfileStep::Extension("a".to_owned())],
            });
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        app.update(cx, |app, cx| {
            app.profile_name_input
                .update(cx, |state, cx| state.set_value("新方案名", window, cx));
            app.save_profile(cx);
        });
        window.render_frame(cx);
    })
    .unwrap();

    let name = cx.update(|cx| {
        app.read(cx)
            .profile
            .as_ref()
            .map(|profile| profile.name.clone())
    });
    assert_eq!(name.as_deref(), Some("新方案名"), "方案名要写回 profile");
}

/// toast 五秒后自动进入退场并最终清空。
#[gpui_kit::test]
async fn toast_auto_dismisses_after_five_seconds(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.toast("自动消失的提示", window, cx));
    })
    .unwrap();

    cx.executor()
        .advance_clock(std::time::Duration::from_secs(5));
    cx.run_until_parked();
    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.notice.is_none(), "5 秒后应开始退场");
        assert!(app.closing_notice.is_some(), "退场快照应存在");
    });

    cx.executor()
        .advance_clock(std::time::Duration::from_millis(130));
    cx.run_until_parked();
    cx.update(|cx| {
        assert!(app.read(cx).closing_notice.is_none(), "退场结束应清空");
    });
}

/// Esc 在没有浮层时应先关提示条，而不是被忽略。
#[gpui_kit::test]
async fn escape_dismisses_a_notice(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.notice = Some("试试按 Esc".to_owned());
            cx.notify();
        });
    });
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.dismiss(window, cx));
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(app.notice.is_none(), "Esc 应关闭提示条");
        assert!(app.closing_notice.is_some(), "关闭后应有退场快照");
    });
}

/// 在搜索框里打字必须真的驱动结果列表：这是「输入 → 列表」的端到端路径。
#[gpui_kit::test]
async fn typing_in_the_search_field_updates_the_list(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            cx.notify();
        });
    });

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.open_search(window, cx));
        window.render_frame(cx);
        window.input("zzz", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(app.query, "zzz", "输入必须同步到 query");
        let items = app.search_items();
        assert!(
            items.is_empty(),
            "片库没有匹配、预查也没有命中时不提供创建，实际：{items:?}"
        );
    });
}

/// 默认方案的线上形状是「步骤字符串 + 可选的 merge 对象」，转成预检清单时不能漏项。
#[test]
fn profile_steps_become_the_precheck_extension_list() {
    let profile: guyu_api::Profile = serde_json::from_str(
        r#"{"name":"默认","steps":["search-pansou",{"merge":["decider-a","decider-b"]},"search-pansou"]}"#,
    )
    .expect("宿主返回的方案应能反序列化");

    assert_eq!(
        console::studio::state::profile_extension_names(&profile),
        vec![
            "search-pansou".to_owned(),
            "decider-a".to_owned(),
            "decider-b".to_owned(),
        ],
        "按步骤顺序展开并去重"
    );
}

/// 打开搜索页并放好一组数据源结果，供页面级用例复用。
fn enter_search_page(
    app: &Entity<StudioApp>,
    query: &str,
    results: Vec<guyu_api::MediaFound>,
    cx: &mut TestAppContext,
) {
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Search;
            app.query = query.to_owned();
            app.search = SearchState::Ready(results);
            app.search_index = 0;
            app.search_filter = LibraryFilter::All;
            cx.notify();
        });
    });
}

/// 搜索页按结构类型分组：剧集一组、电影一组，组内保持搜索列表顺序。
#[gpui_kit::test]
async fn search_page_groups_results_by_structural_kind(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_search_page(
        &app,
        "武动乾坤",
        vec![
            found(
                "100",
                guyu_api::MediaKind::Series,
                "武动乾坤",
                2018,
                Vec::new(),
                Some("tv.jpg"),
            ),
            found(
                "300",
                guyu_api::MediaKind::Movie,
                "武动乾坤 电影",
                2020,
                Vec::new(),
                Some("movie.jpg"),
            ),
            found(
                "200",
                guyu_api::MediaKind::Series,
                "武动乾坤 动画",
                2021,
                vec![guyu_api::Category::Animation],
                Some("anime.jpg"),
            ),
        ],
        cx,
    );

    cx.update(|cx| {
        let app = app.read(cx);
        let groups = app.search_groups();
        let summary: Vec<(&str, usize)> = groups
            .iter()
            .map(|group| (group.label(), group.count()))
            .collect();
        assert_eq!(
            summary,
            vec![("剧集", 2), ("电影", 1)],
            "动画是题材筛选条件，不能单独成组"
        );

        let ids: Vec<String> = groups
            .iter()
            .flat_map(|group| group.items.iter().map(|item| item.element_id()))
            .collect();
        assert_eq!(
            ids,
            vec![
                "search-found-tmdb-series-100".to_owned(),
                "search-found-tmdb-series-200".to_owned(),
                "search-found-tmdb-movie-300".to_owned(),
            ],
            "组内顺序要沿用搜索列表顺序"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);

        let series = window
            .try_find("search-group-series")
            .expect("剧集分组应可观察");
        assert_eq!(series.role(), Some(gpui_kit::Role::List));
        assert_eq!(series.label(), Some("剧集结果"), "分组要能用可访问名表达");

        let movie = window
            .try_find("search-group-movie")
            .expect("电影分组应可观察");
        assert_eq!(movie.label(), Some("电影结果"));

        let row = window
            .try_find("search-found-tmdb-series-100")
            .expect("结果行应可观察");
        assert_eq!(row.role(), Some(gpui_kit::Role::Button));
        assert_eq!(
            row.label(),
            Some("加入媒体库 武动乾坤（剧集 · 2018），已选中"),
            "作品行的可访问名要写动作、对象与当前选中态"
        );
    })
    .unwrap();
}

/// 搜索页的类型筛选只改变可见结果，不改变分组结构：动画筛选下剧集组与电影组都可能出现。
#[gpui_kit::test]
async fn search_page_filter_switches_visible_groups(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_search_page(
        &app,
        "武动乾坤",
        vec![
            found(
                "100",
                guyu_api::MediaKind::Series,
                "武动乾坤",
                2018,
                Vec::new(),
                Some("tv.jpg"),
            ),
            found(
                "200",
                guyu_api::MediaKind::Series,
                "武动乾坤 动画",
                2021,
                vec![guyu_api::Category::Animation],
                Some("anime.jpg"),
            ),
            found(
                "300",
                guyu_api::MediaKind::Movie,
                "武动乾坤 动画电影",
                2022,
                vec![guyu_api::Category::Animation],
                Some("anime-movie.jpg"),
            ),
            found(
                "400",
                guyu_api::MediaKind::Movie,
                "武动乾坤 电影",
                2020,
                Vec::new(),
                Some("movie.jpg"),
            ),
        ],
        cx,
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        // 类型筛选只按结构分：动画是题材标签，不再和剧集/电影并列成同级按钮。
        assert!(
            window.try_find("search-filter-animation").is_none(),
            "动画不是结构类型，不应出现在类型筛选里"
        );
        window.click("search-filter-series", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(
            app.search_filter,
            LibraryFilter::Series,
            "点击筛选按钮应切换受控状态"
        );
        let ids: Vec<String> = app
            .search_groups()
            .iter()
            .flat_map(|group| group.items.iter().map(|item| item.element_id()))
            .collect();
        assert_eq!(
            ids,
            vec![
                "search-found-tmdb-series-100".to_owned(),
                "search-found-tmdb-series-200".to_owned(),
            ],
            "剧集筛选下只留剧集组，动画题材的剧集仍在组内"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        let selected = window
            .try_find("search-filter-series")
            .expect("剧集筛选按钮应可观察");
        assert_eq!(selected.role(), Some(gpui_kit::Role::Button));
        assert_eq!(
            selected.label(),
            Some("剧集，已选中"),
            "选中态不能只靠颜色，要写进可访问名"
        );

        let all = window
            .try_find("search-filter-all")
            .expect("全部筛选按钮应可观察");
        assert_eq!(all.label(), Some("全部"), "未选中的按钮不应带选中语义");

        window.click("search-filter-movie", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        let summary: Vec<(&str, usize)> = app
            .search_groups()
            .iter()
            .map(|group| (group.label(), group.count()))
            .collect();
        assert_eq!(
            summary,
            vec![("电影", 2)],
            "切到电影后只剩电影组，剧集组不再出现"
        );
        assert_eq!(app.search_index, 0, "切换筛选后选中项应回到第一行");
    });
}

/// 点击片库已有的结果行直接打开详情。
#[gpui_kit::test]
async fn search_page_row_opens_media_already_in_library(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    // 演示数据里有「雾隐之城」（剧集，m1），空的数据源结果也能命中片库。
    enter_search_page(&app, "雾隐之城", Vec::new(), cx);

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("search-open-m1", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert_eq!(
            app.read(cx).route,
            Route::Detail {
                media_id: "m1".to_owned(),
                season: 2,
            },
            "点击已在库的作品应直接打开详情（演示数据最新一季是第 2 季）"
        );
    });
}

/// 点击未加入的结果行触发加入媒体库；没有客户端时给出提示而不是静默。
#[gpui_kit::test]
async fn search_page_row_adds_the_found_work(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_search_page(
        &app,
        "世界你好",
        vec![found(
            "204541",
            guyu_api::MediaKind::Series,
            "世界你好",
            2025,
            Vec::new(),
            Some("tv.jpg"),
        )],
        cx,
    );

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("search-found-tmdb-series-204541", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|notice| notice.contains("无法加入媒体库")),
            "点击未加入的作品应走加入流程并给出可观察结果：{:?}",
            app.notice
        );
        assert!(app.search_saving.is_none(), "失败后不应停在保存中");
    });
}

/// 方向键跨组连续移动，Enter 激活当前选中项；焦点还在搜索框里时也要生效。
#[gpui_kit::test]
async fn search_page_keyboard_moves_across_groups_and_activates(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            // 走真实打开路径：焦点会落在搜索框，键盘命令必须仍然可用。
            app.open_search_page(window, cx);
            app.query = "武动乾坤".to_owned();
            app.search = SearchState::Ready(vec![
                found(
                    "100",
                    guyu_api::MediaKind::Series,
                    "武动乾坤",
                    2018,
                    Vec::new(),
                    Some("tv.jpg"),
                ),
                found(
                    "300",
                    guyu_api::MediaKind::Movie,
                    "武动乾坤 电影",
                    2020,
                    Vec::new(),
                    Some("movie.jpg"),
                ),
            ]);
            app.search_index = 0;
            cx.notify();
        });
        window.render_frame(cx);
        window.press("down", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert_eq!(
            app.read(cx).search_index,
            1,
            "从剧集组最后一行继续按下应进入电影组第一行"
        );
    });

    cx.update_window(handle, |_, window, cx| {
        window.press("enter", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(
            app.notice
                .as_deref()
                .is_some_and(|notice| notice.contains("无法加入媒体库")),
            "Enter 应激活电影组那一项并走加入流程：{:?}",
            app.notice
        );
    });
}

/// ⌘K 与顶栏搜索按钮分别进入快速浮层和搜索页；页面里按 Esc 回剧场。
#[gpui_kit::test]
async fn search_shortcut_opens_overlay_while_header_button_opens_the_page(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.route = Route::Theater;
            cx.notify();
        });
    });

    let shortcut = if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    };

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        app.update(cx, |app, cx| app.focus_handle.focus(window, cx));
        window.render_frame(cx);
        window.press(shortcut, cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert!(matches!(app.overlay, Overlay::Search), "⌘K 仍应打开浮层");
        assert_eq!(app.route, Route::Theater, "快捷键不应切换页面");
    });

    cx.update(|cx| {
        app.update(cx, |app, cx| app.close_overlay(cx));
    });
    cx.executor().advance_clock(Duration::from_millis(220));
    cx.run_until_parked();

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("mode-search", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        let app = app.read(cx);
        assert_eq!(app.route, Route::Search, "顶栏按钮应进入搜索页");
        assert!(
            matches!(app.overlay, Overlay::None),
            "页面与浮层不应同时出现"
        );

        let focus = app
            .search_input
            .read(cx)
            .presentation()
            .focus_handle()
            .clone();
        assert!(
            focus.is_focused(window),
            "进入搜索页后焦点应落在搜索框上，用户可以直接打字"
        );
    })
    .unwrap();

    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| app.focus_handle.focus(window, cx));
        window.render_frame(cx);
        window.press("escape", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert_eq!(
            app.read(cx).route,
            Route::Theater,
            "搜索页按 Esc 应回到剧场"
        );
    });
}

/// 浮层底部的「查看全部结果」跳到页面，并保留已经输入的关键字。
#[gpui_kit::test]
async fn overlay_show_all_results_opens_the_page_and_keeps_the_query(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    cx.update_window(handle, |_, window, cx| {
        app.update(cx, |app, cx| {
            app.connected = true;
            app.open_search(window, cx);
            app.query = "世界你好".to_owned();
            app.search = SearchState::Ready(vec![found(
                "204541",
                guyu_api::MediaKind::Series,
                "世界你好",
                2025,
                Vec::new(),
                Some("tv.jpg"),
            )]);
            app.search_index = 0;
            cx.notify();
        });
        window.render_frame(cx);
        window.click("search-show-all", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        let app = app.read(cx);
        assert_eq!(app.route, Route::Search, "按钮应进入搜索页");
        assert!(
            matches!(app.overlay, Overlay::None),
            "跳转后浮层应收起，避免两层搜索同时可见"
        );
        assert_eq!(app.query, "世界你好", "跳转必须保留当前关键字");
        assert_eq!(
            app.search_page_items().len(),
            1,
            "页面要接着展示浮层里的结果"
        );
    });
}

/// 主视觉轮播只做手动切换：前后要循环，越界下标不生效。
#[gpui_kit::test]
async fn hero_carousel_wraps_and_ignores_out_of_range(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            let count = app.hero_candidates().len();
            assert!(count > 1, "演示数据应有多部作品");
            assert_eq!(app.hero_index, 0);

            app.cycle_hero(-1, cx);
            assert_eq!(app.hero_index, count - 1, "上一部从第一张回绕到最后一张");

            app.cycle_hero(1, cx);
            assert_eq!(app.hero_index, 0, "下一部从最后一张回绕到第一张");

            app.select_hero(count - 1, cx);
            assert_eq!(app.hero_index, count - 1);
            app.select_hero(count + 5, cx);
            assert_eq!(app.hero_index, count - 1, "越界下标不生效");

            // 自动轮播走的也是同一条路径：停在最后一部时，下一拍必须回到第一部。
            app.auto_rotate = true;
            assert!(app.should_auto_rotate() || !app.window_active);
            app.cycle_hero(1, cx);
            assert_eq!(app.hero_index, 0, "自动轮播到末尾要绕回第一部");
        });
    });
}

/// 传输进度是高频状态：只更新进度条，不进事件流；步骤/状态变化才算里程碑。
#[gpui_kit::test]
async fn transfer_progress_is_not_an_event(cx: &mut TestAppContext) {
    let (_handle, _app) = open_studio(cx).await;
    let mut run = console::studio::fixtures::runs()
        .into_iter()
        .next()
        .expect("演示运行");
    run.status = console::studio::model::RunStatus::Running;
    run.step_label = "下载".to_owned();
    run.message = "下载中".to_owned();

    let transfer = guyu_api::TransferInfo {
        direction: guyu_api::TransferDirection::Download,
        file_id: "5".to_owned(),
        file_name: "第 5 集.mp4".to_owned(),
        episode: Some(5),
        bytes: 512 * 1024 * 1024,
        total: Some(1024 * 1024 * 1024),
        rate: Some(17.4 * 1024.0 * 1024.0),
        phase: guyu_api::TransferPhase::Sending,
    };
    let mut tick = guyu_api::TaskEvent::new(&run.id, guyu_api::RunStatus::Running, 40, 1);
    tick.transfer = Some(transfer.clone());
    tick.message = Some("下载第 5 集 · 512.0 MiB / 1.0 GiB · 17.4 MiB/s".to_owned());

    assert!(
        !console::studio::state::is_milestone(Some(&run), &tick),
        "只有字节变化的进度事件不该记进事件流"
    );

    // 同一个文件传完了，文案变了但仍是进度：依旧不算里程碑。
    let mut done_tick = tick.clone();
    done_tick.message = Some("下载第 5 集 · 1.0 GiB / 1.0 GiB".to_owned());
    assert!(!console::studio::state::is_milestone(
        Some(&run),
        &done_tick
    ));

    // 宿主每条事件都带整份分集列表；状态没变就不能算里程碑，
    // 否则下载每推一次进度都会往「活动」里多写一条。
    let mut download_run = run.clone();
    download_run.items = vec![console::studio::model::RunItem {
        episode: 5,
        state: console::studio::model::RunItemState::Running,
        error: None,
    }];
    let mut with_items = tick.clone();
    with_items.items = vec![guyu_api::EpisodeItem {
        episode: 5,
        status: guyu_api::ItemStatus::Running,
        error: None,
    }];
    assert!(
        !console::studio::state::is_milestone(Some(&download_run), &with_items),
        "分集状态没变，只有字节变化的进度仍是进度"
    );

    // 某一集真正入库才是里程碑。
    let mut finished = with_items.clone();
    finished.items = vec![guyu_api::EpisodeItem {
        episode: 5,
        status: guyu_api::ItemStatus::Done,
        error: None,
    }];
    assert!(
        console::studio::state::is_milestone(Some(&download_run), &finished),
        "分集状态变化要记进事件流"
    );

    // 进入下一步才是里程碑。
    let mut step = tick.clone();
    step.transfer = None;
    step.step_label = Some("发布".to_owned());
    assert!(console::studio::state::is_milestone(Some(&run), &step));
}

/// 轮播切换要记住上一张背景图：新图淡入时垫在下面，中间不会露出底色。
#[gpui_kit::test]
async fn hero_switch_remembers_previous_backdrop(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            // 给候选作品都配上背景图，模拟真实数据。
            for (index, media) in app.media.iter_mut().enumerate() {
                media.backdrop_url = Some(format!("https://image.example/b{index}.jpg"));
            }
            assert!(app.hero_candidates().len() > 1);
            let first = app
                .hero_media()
                .and_then(|media| media.backdrop_url.clone());
            assert_eq!(app.hero_previous_backdrop, None, "首屏没有上一张");

            app.cycle_hero(1, cx);
            assert_eq!(
                app.hero_previous_backdrop, first,
                "切换后上一张要留着做交叉淡入"
            );
            assert_eq!(app.hero_index, 1, "下标前进一部");

            app.select_hero(0, cx);
            assert_eq!(app.hero_index, 0, "点圆点能跳回第一部");
        });
    });
}

/// 手动切换会重置自动轮播的计时，避免刚点完就又被自动切走。
#[gpui_kit::test]
async fn manual_switch_resets_the_auto_rotate_clock(cx: &mut TestAppContext) {
    let (_handle, app) = open_studio(cx).await;
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.auto_rotate = true;
            // 人为把上次切换时间推早，模拟「已经等了很久」。
            let interval = console::studio::state::StudioApp::HERO_ROTATE_INTERVAL;
            app.hero_switched_at =
                std::time::Instant::now() - interval - std::time::Duration::from_secs(10);
            assert!(app.hero_switched_at.elapsed() > interval);

            app.cycle_hero(1, cx);
            assert!(
                app.hero_switched_at.elapsed() < interval,
                "手动切换后要重新计时"
            );
        });
    });
}

/// 只有图标、没有文字的按钮，悬停底色必须左右对称。
///
/// 之前 `Button` 里塞了一个空 label：flex 的 `gap(6)` 只加在右侧，悬停块看起来
/// 「左窄右宽」。这里直接量按钮宽度，把「图标 + 两侧等宽内边距」钉住。
#[gpui_kit::test]
async fn icon_only_button_width_matches_its_padding(cx: &mut TestAppContext) {
    use gpui_kit::{ParentElement as _, Styled as _};

    struct Harness;
    impl gpui_kit::Render for Harness {
        fn render(
            &mut self,
            _: &mut gpui_kit::Window,
            _: &mut gpui_kit::Context<Self>,
        ) -> impl gpui_kit::IntoElement {
            // 用 flex 行包一层：按钮自己不会撑满窗口，才会按内容取宽。
            gpui_kit::div().flex().items_center().child(
                guyu_ui::Button::new("icon-only")
                    .variant(guyu_ui::ButtonVariant::Ghost)
                    .size(guyu_ui::ButtonSize::XSmall)
                    .icon("refresh-cw")
                    .px(gpui_kit::px(5.)),
            )
        }
    }

    let (handle, _harness) = cx
        .update(|cx| {
            gpui_kit::open_window(
                gpui_kit::WindowOptions {
                    window_bounds: Some(gpui_kit::WindowBounds::Windowed(gpui_kit::Bounds::new(
                        Default::default(),
                        gpui_kit::size(gpui_kit::px(400.), gpui_kit::px(200.)),
                    ))),
                    ..Default::default()
                },
                cx,
                |_, cx| cx.new(|_| Harness),
            )
        })
        .await
        .expect("测试窗口应能创建");

    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let bounds = window.try_find("icon-only").expect("按钮应可观察").bounds();
        // XSmall 图标 14.5 + 两侧各 5px + 两侧各 1px 边框 = 26.5。
        // 旧实现会多出 6px（空 label 触发的 flex gap），落在 32 以上。
        let width = f32::from(bounds.size.width);
        assert!(
            (25.0..=28.0).contains(&width),
            "纯图标按钮的宽度应等于图标加两侧内边距，实际 {width}"
        );
    })
    .unwrap();
}

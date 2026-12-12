//! Studio 界面的无头窗口集成测试：用真实按钮派发点击与按键，断言状态结果。
//!
//! 只覆盖已经接入 `guyu-ui::Button` 的控件——按钮由 base 实现为可命中元素，
//! 无头窗口可以直接定位与点击；纯 div 格子没有命中盒，改由状态层单测覆盖。

#![cfg(not(target_arch = "wasm32"))]

use console::studio::{
    platform::{Platform, WindowControls},
    state::{Overlay, Preset, Route, StudioApp},
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Bounds, Entity, TestAppContext, WindowBounds, WindowOptions,
    px, size, test::TestWindowExt as _,
};

async fn open_studio(cx: &mut TestAppContext) -> (AnyWindowHandle, Entity<StudioApp>) {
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

fn window_handle_of(handle: AnyWindowHandle) -> AnyWindowHandle {
    handle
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

#[gpui_kit::test]
async fn search_button_opens_overlay_and_escape_closes_it(cx: &mut TestAppContext) {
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
        window.click("chrome-search", cx);
        window.render_frame(cx);
    })
    .unwrap();

    cx.update(|cx| {
        assert!(
            matches!(app.read(cx).overlay, Overlay::Search),
            "点击搜索应打开搜索台"
        );
    });

    // 无头窗口不会把 action 派发到视图的 on_action（见 docs/design/README.md），
    // 这里验证命令背后的状态转移；键盘绑定与 on_action 接线由启动路径覆盖。
    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.dismiss_layer();
            cx.notify();
        });
    });

    cx.update(|cx| {
        assert!(
            matches!(app.read(cx).overlay, Overlay::None),
            "关闭命令应收起搜索台"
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
async fn demoting_a_queued_run_preserves_episodes(cx: &mut TestAppContext) {
    let (handle, app) = open_studio(cx).await;
    enter_detail(&app, cx);

    cx.update(|cx| {
        app.update(cx, |app, cx| {
            app.selection = [6, 10].into_iter().collect();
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
        assert_eq!(app.route, Route::Runs, "开始点播后应跳到运行页");
        let run = app.runs.first().expect("应生成一条运行");
        assert_eq!(run.episodes, vec![6, 10], "运行应带上所选集号");
    });
}

#[gpui_kit::test]
async fn search_shortcut_is_platform_aware(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    let shortcut = console::studio::state::SEARCH_SHORTCUT;
    if cfg!(target_os = "macos") {
        assert_eq!(shortcut, "cmd-k");
    } else {
        assert_eq!(shortcut, "ctrl-k");
    }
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

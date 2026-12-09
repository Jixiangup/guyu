use std::{borrow::Cow, cell::RefCell, rc::Rc, sync::Arc};

use gpui_kit::{
    Application, ApplicationHandle,
    assets::Assets,
    component::{Theme, ThemeMode},
    web::{CanvasFontFallback, WebBackendPreference, WebPlatform},
};
use wasm_bindgen::prelude::*;

thread_local! {
    static APPLICATION: RefCell<Option<ApplicationHandle>> = const { RefCell::new(None) };
}

/// 在当前页面启动控制台，API 请求发送到当前页面所在的源。
///
/// # Errors
///
/// 页面没有可读取的浏览器窗口或源地址时，返回 JS 错误。
#[wasm_bindgen]
pub fn start(dark: bool) -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let window = web_sys::window().ok_or_else(|| JsError::new("无法获取浏览器窗口"))?;
    let origin = window.location().origin()?;
    gpui_kit::platform::web_init();

    let platform = Rc::new(WebPlatform::new_with_backend_and_font_fallback(
        false,
        WebBackendPreference::Auto,
        CanvasFontFallback::EmojiAndCjk,
    ));
    let http_client = Arc::new(platform.fetch_http_client());
    let app = Application::with_platform(platform)
        .with_http_client(http_client)
        .with_assets(Assets::new(origin.clone()));

    let handle = app.run_embedded(move |cx| {
        gpui_kit::init(cx);
        // Web 平台解析 `.SystemUIFont` 时需要一个已注册的 IBM Plex Sans。
        let system_font =
            Cow::Borrowed(include_bytes!("../assets/IBMPlexSans-Regular.ttf").as_slice());
        if let Err(error) = cx.text_system().add_fonts(vec![system_font]) {
            show_problem(&format!("控制台字体加载失败。{error}"));
            return;
        }
        if dark {
            Theme::change(ThemeMode::Dark, None, cx);
        }
        Theme::update(cx, |theme| {
            theme.font_family = "IBM Plex Sans".into();
            theme.mono_font_family = "IBM Plex Sans".into();
        });
        super::open_console(cx, Some(origin));
    });
    APPLICATION.with(|application| *application.borrow_mut() = Some(handle));
    Ok(())
}

pub(crate) fn show_problem(message: &str) {
    if let Some(element) = status_element() {
        element.set_text_content(Some(message));
    }
}

pub(crate) fn show_ready() {
    if let Some(element) = status_element() {
        element.remove();
    }
}

fn status_element() -> Option<web_sys::Element> {
    web_sys::window()?.document()?.get_element_by_id("loading")
}

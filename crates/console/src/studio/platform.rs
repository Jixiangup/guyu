//! 平台判定：界面代码只认这个枚举，不写 `cfg(target_arch)` 分支。

/// 控制台运行所在的平台。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    /// Windows 桌面。
    Windows,
    /// macOS 桌面。
    Macos,
    /// Linux 桌面。
    Linux,
    /// 浏览器。
    Web,
}

impl Platform {
    /// 当前构建目标对应的平台。
    ///
    /// 开发辅助：`GUYU_STUDIO_PLATFORM=windows|macos|linux|web` 可强制指定，
    /// 便于在一台机器上核对四端标题栏与登录窗口布局。
    pub fn current() -> Self {
        if let Ok(forced) = std::env::var("GUYU_STUDIO_PLATFORM") {
            match forced.as_str() {
                "windows" => return Self::Windows,
                "macos" => return Self::Macos,
                "linux" => return Self::Linux,
                "web" => return Self::Web,
                _ => {}
            }
        }
        Self::compiled()
    }

    const fn compiled() -> Self {
        #[cfg(target_arch = "wasm32")]
        {
            Self::Web
        }
        #[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
        {
            Self::Windows
        }
        #[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
        {
            Self::Macos
        }
        #[cfg(all(
            not(target_arch = "wasm32"),
            not(target_os = "windows"),
            not(target_os = "macos")
        ))]
        {
            Self::Linux
        }
    }

    /// 是否为桌面窗口：只有桌面端有窗口边框与固定初始尺寸。
    pub fn is_desktop(self) -> bool {
        !matches!(self, Self::Web)
    }

    /// 窗口控件的摆放位置；浏览器没有窗口控件。
    pub fn window_controls(self) -> WindowControls {
        match self {
            Self::Macos => WindowControls::TrafficLightsLeft,
            Self::Windows => WindowControls::ButtonsRight,
            Self::Linux => WindowControls::RoundRight,
            Self::Web => WindowControls::None,
        }
    }

    /// 平台名，用于关于页与诊断信息。
    pub fn label(self) -> &'static str {
        match self {
            Self::Windows => "Windows",
            Self::Macos => "macOS",
            Self::Linux => "Linux",
            Self::Web => "Web",
        }
    }
}

/// 窗口控件的样式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowControls {
    /// macOS：左上角红黄绿圆点。
    TrafficLightsLeft,
    /// Windows：右上角最小化/最大化/关闭。
    ButtonsRight,
    /// Linux：右上角圆形按钮。
    RoundRight,
    /// 浏览器：没有窗口控件。
    None,
}

impl Platform {
    /// 是否由应用自己绘制整条标题栏。
    ///
    /// 桌面端隐藏系统标题栏，把导航与窗口控件放进同一条 52px 的横条；
    /// 浏览器没有窗口，标题栏只承载导航。
    pub fn draws_own_titlebar(self) -> bool {
        true
    }

    /// 标题栏高度：四端统一 52，避免「系统标题栏 + 应用顶栏」两层堆叠。
    pub fn titlebar_height(self) -> f32 {
        52.
    }

    /// 标题栏左侧为窗口控件预留的宽度。
    ///
    /// macOS 红绿灯从 x=20 开始，三个 14px 圆点加 8px 间距占到 78，
    /// 再留 14px 呼吸空间给品牌文字。
    pub fn titlebar_leading_inset(self) -> f32 {
        match self {
            Self::Macos => 92.,
            _ => 16.,
        }
    }

    /// 标题栏右侧为窗口控件预留的宽度（Windows / Linux 的最小化、最大化、关闭）。
    pub fn titlebar_trailing_inset(self) -> f32 {
        match self {
            Self::Windows | Self::Linux => 138.,
            _ => 16.,
        }
    }
}

/// 浏览器里当前页面的来源，例如 `https://guyu.example.com`。
///
/// 原生端返回 `None`：桌面可以用任意宿主地址。浏览器端必须同源，否则请求会被
/// 跨源策略拦下，所以登录表单的地址直接取这里的值。
pub fn page_origin() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        web_sys::window()?.location().origin().ok()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

/// 浏览器里的联调入口：`#studio-demo/theater`、`#studio-demo/library` 等。
///
/// 只用于在浏览器里核对界面渲染，不影响正常启动路径——正常访问不带这个前缀。
/// 原生端始终返回 `None`。
pub fn demo_hash() -> Option<String> {
    #[cfg(target_arch = "wasm32")]
    {
        let hash = web_sys::window()?.location().hash().ok()?;
        let hash = hash.trim_start_matches('#').to_owned();
        hash.starts_with("studio-demo").then_some(hash)
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        None
    }
}

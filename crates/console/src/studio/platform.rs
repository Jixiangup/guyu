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
    pub const fn current() -> Self {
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

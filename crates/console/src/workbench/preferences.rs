//! 控制台本机偏好：外观配色与读写位置。
//!
//! 偏好只属于当前设备上的控制台，不写入宿主、不按服务器区分。文件位于平台的
//! 用户配置目录；读取失败时回退到默认值（跟随系统），不会阻断启动。

use std::path::PathBuf;

use gpui_kit::{
    App, Global, Window, WindowAppearance,
    component::{ActiveTheme as _, Theme, ThemeMode},
};
#[cfg(not(target_arch = "wasm32"))]
use serde::{Deserialize, Serialize};

/// 控制台配色偏好。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppearancePreference {
    /// 跟随系统外观。
    #[default]
    System,
    /// 固定浅色。
    Light,
    /// 固定深色。
    Dark,
}

impl AppearancePreference {
    /// 下拉菜单里的显示名。
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "跟随系统",
            Self::Light => "浅色",
            Self::Dark => "深色",
        }
    }

    /// 用于下拉字段的稳定值。
    pub fn id(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    /// 由下拉字段的稳定值解析；未知值按跟随系统处理。
    pub fn from_id(id: &str) -> Self {
        match id {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }

    /// 解析成主题模式：跟随系统时读取窗口（或应用）的外观。
    pub fn resolve(self, window: Option<&Window>, cx: &App) -> ThemeMode {
        match self {
            Self::Light => ThemeMode::Light,
            Self::Dark => ThemeMode::Dark,
            Self::System => {
                let appearance = window
                    .map(Window::appearance)
                    .unwrap_or_else(|| cx.window_appearance());
                match appearance {
                    WindowAppearance::Dark | WindowAppearance::VibrantDark => ThemeMode::Dark,
                    WindowAppearance::Light | WindowAppearance::VibrantLight => ThemeMode::Light,
                }
            }
        }
    }
}

/// 控制台本机偏好集合。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConsolePreferences {
    /// 配色偏好。
    pub appearance: AppearancePreference,
    /// 是否把任务结束事件投递到系统通知中心；默认关闭。
    pub system_notifications: bool,
}

impl ConsolePreferences {
    /// 从磁盘读取；文件不存在或内容无效时返回默认值。
    pub fn load() -> Self {
        let Some(path) = preferences_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str(&text) {
            Ok(preferences) => preferences,
            Err(error) => {
                tracing::warn!(%error, path = %path.display(), "控制台偏好无法解析，使用默认值");
                Self::default()
            }
        }
    }

    /// 写回磁盘；失败只记录日志，不影响当前会话。
    pub fn save(&self) {
        let Some(path) = preferences_path() else {
            tracing::warn!("无法确定控制台偏好目录，本次偏好不会持久化");
            return;
        };
        if let Some(parent) = path.parent()
            && let Err(error) = std::fs::create_dir_all(parent)
        {
            tracing::warn!(%error, path = %parent.display(), "无法创建控制台偏好目录");
            return;
        }
        match serde_json::to_string_pretty(self) {
            Ok(text) => {
                if let Err(error) = std::fs::write(&path, text) {
                    tracing::warn!(%error, path = %path.display(), "控制台偏好写入失败");
                }
            }
            Err(error) => tracing::warn!(%error, "控制台偏好序列化失败"),
        }
    }
}

/// 应用级全局偏好状态。
pub struct ConsolePreferencesState(pub ConsolePreferences);

impl Global for ConsolePreferencesState {}

/// 读取当前偏好。
pub fn preferences(cx: &App) -> &ConsolePreferences {
    &cx.global::<ConsolePreferencesState>().0
}

/// 初始化偏好并应用一次主题。应在打开任何窗口之前调用。
pub fn init(cx: &mut App) {
    let preferences = ConsolePreferences::load();
    let appearance = preferences.appearance;
    cx.set_global(ConsolePreferencesState(preferences));
    let mode = appearance.resolve(None, cx);
    Theme::change(mode, None, cx);
}

/// 写入新的配色偏好并立即应用到所有窗口。
pub fn set_appearance(appearance: AppearancePreference, window: Option<&mut Window>, cx: &mut App) {
    let mut preferences = preferences(cx).clone();
    if preferences.appearance == appearance {
        return;
    }
    preferences.appearance = appearance;
    preferences.save();
    cx.set_global(ConsolePreferencesState(preferences));
    let mode = appearance.resolve(window.as_deref(), cx);
    Theme::change(mode, None, cx);
}

/// 写入系统通知开关。
pub fn set_system_notifications(enabled: bool, cx: &mut App) {
    let mut preferences = preferences(cx).clone();
    if preferences.system_notifications == enabled {
        return;
    }
    preferences.system_notifications = enabled;
    preferences.save();
    cx.set_global(ConsolePreferencesState(preferences));
}

/// 系统外观变化时，按当前偏好重新解析主题；固定配色不受影响。
pub fn sync_system_appearance(window: Option<&mut Window>, cx: &mut App) {
    let appearance = preferences(cx).appearance;
    if appearance != AppearancePreference::System {
        return;
    }
    let mode = appearance.resolve(window.as_deref(), cx);
    if cx.theme().mode == mode {
        return;
    }
    Theme::change(mode, None, cx);
}

fn preferences_path() -> Option<PathBuf> {
    let base = config_base()?;
    Some(base.join("guyu").join("console-preferences.json"))
}

fn config_base() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Application Support"))
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(PathBuf::from)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        None
    }
}

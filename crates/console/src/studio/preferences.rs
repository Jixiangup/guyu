//! 本机设置：主题与上次的连接，下次启动沿用。
//!
//! 这里只存**软件设置**（外观、连接地址与凭据），不存业务数据：媒体、季、集、
//! 运行进度都在宿主。
//!
//! - 桌面端写到 `~/.guyu/console.json`，文件权限收紧到 `0600`；
//! - 浏览器端写到 `localStorage`（同源，浏览器负责隔离）。
//!
//! 读写失败都只记一条 `warn`，不让设置问题挡住启动。

use serde::{Deserialize, Serialize};
use tracing::warn;

use guyu_ui::Appearance;

/// 上次成功连接的宿主。`api_key` 落盘，因此桌面端文件权限收紧到 `0600`。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedConnection {
    /// 宿主地址，例如 `http://127.0.0.1:5266`。
    pub server: String,
    /// 连接名称，界面上用来区分多个宿主。
    #[serde(default)]
    pub name: String,
    /// API Key。留空表示用户没有要求记住。
    #[serde(default)]
    pub api_key: String,
}

impl SavedConnection {
    /// 是否有可用的保存值。
    pub fn is_usable(&self) -> bool {
        !self.server.is_empty() && !self.api_key.is_empty()
    }
}

/// 落在磁盘/浏览器里的设置。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preferences {
    /// 上次使用的主题外观。
    #[serde(default)]
    pub appearance: Appearance,
    /// 上次成功连接的宿主；用户取消「记住连接」时为空。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<SavedConnection>,
}

impl Preferences {
    /// 读取偏好；没有文件、内容损坏或读取失败时返回默认值。
    pub fn load() -> Self {
        match read() {
            Ok(Some(text)) => match serde_json::from_str(&text) {
                Ok(preferences) => preferences,
                Err(error) => {
                    warn!(%error, "控制台偏好解析失败，使用默认值");
                    Self::default()
                }
            },
            Ok(None) => Self::default(),
            Err(error) => {
                warn!(%error, "控制台偏好读取失败，使用默认值");
                Self::default()
            }
        }
    }

    /// 保存偏好；失败时记一条 `warn`，不影响界面。
    pub fn save(&self) {
        if let Err(error) = write(self) {
            warn!(%error, "控制台偏好写入失败");
        }
    }
}

/// 从指定路径读取偏好，供测试与自定义位置使用。
///
/// # Errors
///
/// 文件存在但无法读取，或内容不是合法 JSON 时返回错误。
pub fn load_from(path: &std::path::Path) -> std::io::Result<Preferences> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            serde_json::from_str(&text).map_err(|error| std::io::Error::other(error.to_string()))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Preferences::default()),
        Err(error) => Err(error),
    }
}

/// 把偏好写到指定路径，父目录不存在时创建。
///
/// # Errors
///
/// 创建目录失败或写入失败时返回错误。
pub fn save_to(path: &std::path::Path, preferences: &Preferences) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(preferences)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    super::home::atomic_write(path, &format!("{text}\n"))?;
    super::home::restrict_to_owner(path)
}

#[cfg(not(target_arch = "wasm32"))]
fn preferences_path() -> Option<std::path::PathBuf> {
    super::home::preferences_path()
}

#[cfg(not(target_arch = "wasm32"))]
fn read() -> std::io::Result<Option<String>> {
    let Some(path) = preferences_path() else {
        return Ok(None);
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write(preferences: &Preferences) -> std::io::Result<()> {
    let Some(path) = preferences_path() else {
        return Ok(());
    };
    let text = serde_json::to_string_pretty(preferences)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    super::home::atomic_write(&path, &format!("{text}\n"))
}

#[cfg(target_arch = "wasm32")]
const STORAGE_KEY: &str = "guyu.console.preferences";

#[cfg(target_arch = "wasm32")]
fn read() -> Result<Option<String>, String> {
    let storage = web_sys::window()
        .ok_or_else(|| "无法获取浏览器窗口".to_owned())?
        .local_storage()
        .map_err(|_| "无法读取 localStorage".to_owned())?
        .ok_or_else(|| "浏览器没有启用 localStorage".to_owned())?;
    storage
        .get_item(STORAGE_KEY)
        .map_err(|_| "读取偏好失败".to_owned())
}

#[cfg(target_arch = "wasm32")]
fn write(preferences: &Preferences) -> Result<(), String> {
    let storage = web_sys::window()
        .ok_or_else(|| "无法获取浏览器窗口".to_owned())?
        .local_storage()
        .map_err(|_| "无法读取 localStorage".to_owned())?
        .ok_or_else(|| "浏览器没有启用 localStorage".to_owned())?;
    let text = serde_json::to_string(preferences).map_err(|error| error.to_string())?;
    storage
        .set_item(STORAGE_KEY, &text)
        .map_err(|_| "写入偏好失败".to_owned())
}

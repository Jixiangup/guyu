//! 本机界面偏好：记住主题选择，下次启动沿用。
//!
//! 只存界面偏好，不存连接凭据——地址与 API Key 属于会话，不落盘。
//!
//! - 桌面端写到用户配置目录下的 `guyu/console.json`；
//! - 浏览器端写到 `localStorage`。
//!
//! 读写失败都只记一条 `warn`，不让偏好问题挡住启动。

use serde::{Deserialize, Serialize};
use tracing::warn;

use guyu_ui::Appearance;

/// 落在磁盘/浏览器里的偏好快照。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Preferences {
    /// 上次使用的主题外观。
    #[serde(default)]
    pub appearance: Appearance,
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(preferences)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    std::fs::write(path, format!("{text}\n"))
}

#[cfg(not(target_arch = "wasm32"))]
fn preferences_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })
        .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))?;
    Some(base.join("guyu").join("console.json"))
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
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(preferences)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    std::fs::write(path, format!("{text}\n"))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_round_trip_through_json() {
        let preferences = Preferences {
            appearance: Appearance::Paper,
        };
        let text = serde_json::to_string(&preferences).expect("偏好应可序列化");
        let restored: Preferences = serde_json::from_str(&text).expect("偏好应可解析");
        assert_eq!(restored, preferences);
    }

    #[test]
    fn preferences_persist_to_a_file() {
        let directory = std::env::temp_dir().join(format!(
            "guyu-console-prefs-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or(0)
        ));
        let path = directory.join("console.json");

        // 文件不存在时返回默认值。
        assert_eq!(
            load_from(&path).expect("缺失文件应返回默认值"),
            Preferences::default()
        );

        let preferences = Preferences {
            appearance: Appearance::Paper,
        };
        save_to(&path, &preferences).expect("偏好应能写入");
        assert_eq!(load_from(&path).expect("偏好应能读回"), preferences);

        // 内容损坏时不 panic，由调用方决定回退。
        std::fs::write(&path, "{oops").expect("测试应能写入坏内容");
        assert!(load_from(&path).is_err());

        std::fs::remove_dir_all(&directory).ok();
    }

    #[test]
    fn missing_field_falls_back_to_default() {
        let restored: Preferences = serde_json::from_str("{}").expect("空对象应可解析");
        assert_eq!(restored, Preferences::default());
    }
}

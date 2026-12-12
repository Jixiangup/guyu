//! 控制台本机数据的落点。
//!
//! 这里只放**软件设置**（主题等），不放业务数据：媒体、季、集、运行都属于宿主，
//! 控制台只负责显示，不做本地副本。
//!
//! - `~/.guyu/console.json`：界面偏好
//! - `GUYU_HOME` 可以整体换掉这个目录，便于便携使用与测试隔离
//! - Windows 上没有 `HOME` 时退回 `USERPROFILE`

use std::io;
use std::path::{Path, PathBuf};

/// 控制台的配置目录；拿不到用户主目录时返回 `None`。
pub fn config_dir() -> Option<PathBuf> {
    if let Some(custom) = std::env::var_os("GUYU_HOME") {
        return Some(PathBuf::from(custom));
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".guyu"))
}

/// 界面偏好文件。
pub fn preferences_path() -> Option<PathBuf> {
    config_dir().map(|dir| dir.join("console.json"))
}

/// 原子地覆盖写入文本文件。
///
/// 偏好是「整份重写」的小文件，直接 `fs::write` 遇到中断会留下半截 JSON。
/// 先写同目录临时文件再 `rename`，读到的要么是旧内容要么是新内容。
///
/// # Errors
///
/// 创建目录、写临时文件或重命名失败时返回错误；失败时不会留下临时文件。
/// 把文件权限收紧到只有当前用户可读写。
///
/// 偏好文件里有 API Key，默认的 0644 会让同机其它用户读到。Windows 上没有
/// POSIX 权限位，这一步直接跳过。
///
/// # Errors
///
/// 无法修改权限时返回错误。
pub fn restrict_to_owner(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mut permissions = std::fs::metadata(path)?.permissions();
        permissions.set_mode(0o600);
        std::fs::set_permissions(path, permissions)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// 原子地覆盖写入文本文件。
///
/// 设置文件是「整份重写」的小文件，直接 `fs::write` 遇到中断会留下半截 JSON。
/// 先写同目录临时文件再 `rename`，读到的要么是旧内容要么是新内容。
///
/// # Errors
///
/// 创建目录、写临时文件或重命名失败时返回错误；失败时不会留下临时文件。
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, contents)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        if let Err(cleanup) = std::fs::remove_file(&temporary) {
            tracing::warn!(%cleanup, "清理临时文件失败");
        }
        return Err(error);
    }
    Ok(())
}

//! 本机小文件的落地细节：原子写入。
//!
//! 偏好与元数据快照都是「重写整份文件」的用法。直接 `fs::write` 在写入过程中被
//! 打断（崩溃、关机、并发启动两个控制台）会留下半截 JSON，下次启动只能整份丢弃。
//! 先写同目录临时文件再 `rename`，读到的要么是旧内容要么是新内容。

use std::io;
use std::path::Path;

/// 原子地覆盖写入文本文件。
///
/// 父目录不存在时创建；临时文件与目标同目录，保证 `rename` 不跨文件系统。
///
/// # Errors
///
/// 创建目录、写临时文件或重命名失败时返回错误。失败时不会留下临时文件。
pub fn atomic_write(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, contents)?;
    if let Err(error) = std::fs::rename(&temporary, path) {
        // 重命名失败时清掉临时文件，避免下次启动看到孤儿文件。
        if let Err(cleanup) = std::fs::remove_file(&temporary) {
            tracing::warn!(%cleanup, "清理临时文件失败");
        }
        return Err(error);
    }
    Ok(())
}

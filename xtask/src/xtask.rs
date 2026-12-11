//! Guyu 仓库的构建与本地开发命令。
//!
//! 模块 [`console_web`] 负责把控制台浏览器版从源码构建到 `dist/console`，并用本地静态服务器
//! 以同源方式托管：页面文件来自构建产物，`/api/v1/` 反向代理到 Guyu 宿主。命令由仓库根的
//! `cargo xtask` 别名调用，例如 `cargo xtask console-web`；本包不发布到 crates.io，也不参与
//! `cargo build` 的默认成员。

#![deny(missing_docs)]

pub mod console_web;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

/// 仓库根目录，即 `xtask` 包的上一层目录。
///
/// # Errors
///
/// 清单目录没有上一层时返回错误。
pub fn workspace_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context("xtask 的清单目录没有上一层目录，无法定位仓库根目录")
}

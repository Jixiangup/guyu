//! 桌面端资源源：GPUI Kit 默认图标 + 控制台额外使用的图标。
//!
//! `gpui_kit::assets::Assets` 只内嵌组件默认图标集（`default-icons.txt`），而
//! [`gpui_kit::assets::IconName`] 是完整 Lucide 目录。控制台用到的一些图标不在默认
//! 集合里（商店、关闭、删除、服务器、胶片等），不额外引入就会渲染成空白。
//!
//! 这里把默认集合与这些图标组合成一个资源源：仍在默认集合里的走原路径，缺失的
//! 才查补齐表，避免把整份 Lucide 目录都打进二进制。

use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

gpui_kit::assets::icon_assets!(
    ConsoleIconAssets,
    [
        Activity,
        ArrowRightToLine,
        Columns2,
        Film,
        Plug,
        Server,
        Store,
        Trash,
        X
    ]
);

/// 控制台桌面窗口使用的资源源。
///
/// [`gpui_kit::assets::Assets`] 提供组件默认图标，[`ConsoleIconAssets`] 补齐控制台
/// 额外引用的 Lucide 图标；两者合并后再交给 `application().with_assets`。
#[derive(Clone, Copy, Debug, Default)]
pub struct DesktopAssets;

impl DesktopAssets {
    /// 确认某个资源路径能被这个资源源解析。
    pub fn has(path: &str) -> bool {
        matches!(
            <Self as AssetSource>::load(&Self, path),
            Ok(Some(bytes)) if !bytes.is_empty()
        )
    }
}

impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }
        match gpui_kit::assets::Assets.load(path) {
            Ok(Some(bytes)) => Ok(Some(bytes)),
            Ok(None) | Err(_) => ConsoleIconAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut paths = gpui_kit::assets::Assets.list(path).unwrap_or_default();
        paths.extend(ConsoleIconAssets.list(path).unwrap_or_default());
        paths.sort_unstable();
        paths.dedup();
        Ok(paths)
    }
}

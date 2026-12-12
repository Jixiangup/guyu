//! 控制台的内嵌资源。
//!
//! 界面图标由 `guyu-ui` 的 `assets/icons/` 提供（例如扩展页的 `blocks`），
//! `gpui-kit` 的默认图标集合里没有这些文件。这里把两层合起来：
//!
//! - 先查 `guyu-ui` 自带的图标；
//! - 其余路径委托给 `gpui-kit` 的 `Assets`（默认 Lucide 集合）。
//!
//! 原生端内嵌字节；浏览器端的 `Assets` 按需从 `{origin}/assets/{path}` 下载，
//! `xtask build-console-web` 会把同一批图标复制进 `dist/console/assets/`。

use std::borrow::Cow;

use gpui_kit::AssetSource;

/// 控制台内嵌的图标：`(文件名, 字节)`，文件名不带 `.svg`。
///
/// 只列 `gpui-kit` 默认集合之外的图标；默认集合里的直接用 `IconName`。
const EXTRA_ICONS: &[(&str, &[u8])] =
    &[("blocks", include_bytes!("../../ui/assets/icons/blocks.svg"))];

/// 控制台的资源源。
pub struct ConsoleAssets {
    inner: gpui_kit::assets::Assets,
}

impl ConsoleAssets {
    /// 创建资源源。浏览器端需要页面来源，原生端忽略。
    pub fn new(endpoint: impl Into<gpui_kit::SharedString>) -> Self {
        Self {
            inner: gpui_kit::assets::Assets::new(endpoint),
        }
    }
}

impl AssetSource for ConsoleAssets {
    fn load(&self, path: &str) -> gpui_kit::Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = EXTRA_ICONS
            .iter()
            .find(|(name, _)| path == format!("icons/{name}.svg"))
        {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        self.inner.load(path)
    }

    fn list(&self, path: &str) -> gpui_kit::Result<Vec<gpui_kit::SharedString>> {
        let mut entries = self.inner.list(path)?;
        for (name, _) in EXTRA_ICONS {
            let icon = format!("icons/{name}.svg");
            if icon.starts_with(path) {
                entries.push(icon.into());
            }
        }
        Ok(entries)
    }
}

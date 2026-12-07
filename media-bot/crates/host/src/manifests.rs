//! 扩展目录扫描：每个插件 = 子目录 + manifest.yaml + 组件 .wasm。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use media_bot_core::{PluginKind, PluginManifest};

#[derive(Debug, Clone)]
pub struct LoadedManifest {
    pub manifest: PluginManifest,
    pub component_path: PathBuf,
}

/// 扫描扩展目录（`extensions/<name>/manifest.yaml` + `*.wasm`）。
/// 未构建出 .wasm 的插件跳过（不报错），doctor 里会提示。
pub fn load_manifests(dir: &Path) -> Result<Vec<LoadedManifest>> {
    let mut out = Vec::new();
    if !dir.exists() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(dir).context("无法读取扩展目录")? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let mpath = entry.path().join("manifest.yaml");
        if !mpath.exists() {
            continue;
        }
        let raw = std::fs::read_to_string(&mpath).with_context(|| {
            format!("无法读取 manifest:{}", mpath.display())
        })?;
        let manifest: PluginManifest =
            serde_yaml::from_str(&raw).with_context(|| format!("manifest 解析失败:{}", mpath.display()))?;
        if let Err(e) = manifest.check_abi() {
            tracing::warn!("{}", e);
            continue;
        }
        let Some(component_path) = std::fs::read_dir(entry.path())?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|x| x == "wasm"))
        else {
            tracing::debug!("插件 {} 尚无 .wasm 产物,跳过", manifest.name);
            continue;
        };
        out.push(LoadedManifest {
            manifest,
            component_path,
        });
    }
    Ok(out)
}

/// 解析 kind 字符串（manifest 里 kebab-case）
pub fn parse_kind(s: &str) -> Option<PluginKind> {
    PluginKind::parse(s)
}

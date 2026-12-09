//! 扩展目录扫描：每个扩展 = 子目录 + manifest.yaml + 组件 .wasm。

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use guyu_core::{ExtensionKind, ExtensionManifest};

#[derive(Debug, Clone)]
pub struct LoadedManifest {
    pub manifest: ExtensionManifest,
    /// `manifest.yaml` 的原始字节，参与扩展内容摘要，激活后不能再从磁盘拼回。
    pub manifest_raw: Vec<u8>,
    pub component_path: PathBuf,
}

impl LoadedManifest {
    /// 读取组件原始字节。调用方需要自己限制编译与内存；这里只负责读盘并补充路径上下文。
    pub fn read_component(&self) -> Result<Vec<u8>> {
        std::fs::read(&self.component_path)
            .with_context(|| format!("无法读取扩展组件:{}", self.component_path.display()))
    }
}

/// 扫描扩展安装目录（`<dir>/<name>/manifest.yaml` + `*.wasm`）。
/// 未构建出 .wasm 的扩展跳过（不报错），doctor 里会提示。
/// 以 `.` 开头的目录（包括发布的 `.guyu-install-staging` 暂存区）不是已安装扩展，直接忽略。
pub fn load_manifests(dir: &Path) -> Result<Vec<LoadedManifest>> {
    let mut out = Vec::new();
    if !dir.exists() {
        return Ok(out);
    }
    for entry in std::fs::read_dir(dir).context("无法读取扩展目录")? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() || is_hidden(&entry) {
            continue;
        }
        let mpath = entry.path().join("manifest.yaml");
        if !mpath.exists() {
            continue;
        }
        let manifest_raw = std::fs::read(&mpath)
            .with_context(|| format!("无法读取 manifest:{}", mpath.display()))?;
        let text = std::str::from_utf8(&manifest_raw)
            .with_context(|| format!("manifest 不是 UTF-8:{}", mpath.display()))?;
        let manifest = ExtensionManifest::parse(text)
            .with_context(|| format!("manifest 解析失败:{}", mpath.display()))?;
        let Some(component_path) = std::fs::read_dir(entry.path())?
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .find(|path| {
                path.extension()
                    .is_some_and(|extension| extension == "wasm")
            })
        else {
            tracing::debug!(extension = %manifest.declaration.name, "扩展尚无 WASM 产物，跳过");
            continue;
        };
        out.push(LoadedManifest {
            manifest,
            manifest_raw,
            component_path,
        });
    }
    Ok(out)
}

fn is_hidden(entry: &std::fs::DirEntry) -> bool {
    entry
        .file_name()
        .to_str()
        .is_some_and(|name| name.starts_with('.'))
}

/// 解析 kind 字符串（manifest 里 kebab-case）
pub fn parse_kind(s: &str) -> Option<ExtensionKind> {
    ExtensionKind::parse(s)
}

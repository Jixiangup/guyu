//! 元数据本地快照：把「不随时间变」的影片信息缓存到本机。
//!
//! # 为什么只缓存这些
//!
//! 宿主每次返回的任务元数据只带当前一次查询的字段，重启控制台后如果宿主不再提供
//! 元数据（扩展被卸载、宿主换了机器），海报与简介就会消失。缓存静态信息可以避免
//! 这种倒退。
//!
//! 但**集数与播出进度绝不进快照**：那些会随宿主更新，快照会让界面停在旧的一集上。
//! 因此这里只存标题、年份、简介、来源与演职员，季与集每次都从宿主现取。
//!
//! # 存储位置
//!
//! 与 [`super::preferences`] 同目录：桌面端 `~/.config/guyu/snapshot.json`，
//! 浏览器端 `localStorage`。读写失败只记 `warn`，不影响界面。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tracing::warn;

use super::model::{Media, Person};

/// 一部影片的静态元数据。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaSnapshot {
    /// 标题。
    pub title: String,
    /// 原名。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_title: Option<String>,
    /// 年份。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub year: Option<u32>,
    /// 元数据来源名。
    #[serde(default)]
    pub source: String,
    /// 简介。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overview: Option<String>,
    /// 导演。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub director: Option<String>,
    /// 编剧。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writers: Option<String>,
    /// 演员。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cast: Vec<Person>,
}

impl MediaSnapshot {
    /// 从界面媒体里抽出可缓存的字段。
    pub fn from_media(media: &Media) -> Self {
        Self {
            title: media.title.clone(),
            original_title: media.original_title.clone(),
            year: media.year,
            source: media.source.clone(),
            overview: media.overview.clone(),
            director: media.credits.director.clone(),
            writers: media.credits.writers.clone(),
            cast: media.credits.cast.clone(),
        }
    }

    /// 判断这份快照是否值得写：没有任何元数据的条目没有缓存价值。
    fn is_meaningful(&self) -> bool {
        self.overview.is_some() || self.year.is_some() || !self.cast.is_empty()
    }

    /// 把快照里的静态字段补进界面媒体；已有值不覆盖。
    ///
    /// 宿主给的元数据总是更新的，只有当宿主这一侧缺失时才用缓存补。
    pub fn fill_missing(&self, media: &mut Media) {
        if media.overview.is_none() {
            media.overview.clone_from(&self.overview);
        }
        if media.year.is_none() {
            media.year = self.year;
        }
        if media.original_title.is_none() {
            media.original_title.clone_from(&self.original_title);
        }
        if media.credits.director.is_none() {
            media.credits.director.clone_from(&self.director);
        }
        if media.credits.writers.is_none() {
            media.credits.writers.clone_from(&self.writers);
        }
        if media.credits.cast.is_empty() {
            media.credits.cast.clone_from(&self.cast);
        }
    }
}

/// 本机的元数据快照。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// 按媒体 ID 索引的静态元数据。
    #[serde(default)]
    pub media: BTreeMap<String, MediaSnapshot>,
    /// 上次载入是否失败。失败时下一次 `record` 必须重写，才能修好损坏的文件。
    #[serde(skip)]
    needs_rewrite: bool,
}

impl Snapshot {
    /// 读取快照；没有文件或内容损坏时返回空快照。
    pub fn load() -> Self {
        match read() {
            Ok(Some(text)) => match serde_json::from_str(&text) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    warn!(%error, "元数据快照已损坏，按空快照处理并在下次写入时修复");
                    Self {
                        needs_rewrite: true,
                        ..Self::default()
                    }
                }
            },
            Ok(None) => Self::default(),
            Err(error) => {
                warn!(%error, "元数据快照读取失败，按空快照处理");
                Self::default()
            }
        }
    }

    /// 用当前媒体列表刷新快照并落盘。
    ///
    /// 只写入有实际元数据的条目；已经消失的媒体会从快照里移除，避免无限增长。
    pub fn record(&mut self, media: &[Media]) {
        let mut next = BTreeMap::new();
        for entry in media {
            let snapshot = MediaSnapshot::from_media(entry);
            if snapshot.is_meaningful() {
                next.insert(entry.id.clone(), snapshot);
            }
        }
        if next == self.media && !self.needs_rewrite {
            return;
        }
        self.media = next;
        self.needs_rewrite = false;
        if let Err(error) = write(self) {
            warn!(%error, "元数据快照写入失败");
        }
    }

    /// 把快照补进媒体列表。
    pub fn apply(&self, media: &mut [Media]) {
        for entry in media {
            if let Some(snapshot) = self.media.get(&entry.id) {
                snapshot.fill_missing(entry);
            }
        }
    }

    /// 从指定路径载入快照，供测试与自定义位置使用。
    ///
    /// 内容损坏时返回空快照，并标记为需要重写。
    ///
    /// # Errors
    ///
    /// 文件存在但无法读取时返回错误。
    pub fn load_from_path(path: &std::path::Path) -> Result<Self, std::io::Error> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(match serde_json::from_str(&text) {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    warn!(%error, "元数据快照已损坏，按空快照处理并在下次写入时修复");
                    Self {
                        needs_rewrite: true,
                        ..Self::default()
                    }
                }
            }),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    /// 把快照写到指定路径，供测试与自定义位置使用。
    ///
    /// # Errors
    ///
    /// 写入失败时返回错误。
    pub fn save_to_path(&self, path: &std::path::Path) -> Result<(), std::io::Error> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        super::atomic_write(path, &format!("{text}\n"))
    }

    /// 载入时是否发现文件损坏：为真时下一次 `record` 会强制重写。
    pub fn needs_rewrite(&self) -> bool {
        self.needs_rewrite
    }

    /// 快照里是否记录过这部媒体。
    pub fn contains(&self, media_id: &str) -> bool {
        self.media.contains_key(media_id)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn snapshot_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| std::path::PathBuf::from(home).join(".config"))
        })
        .or_else(|| std::env::var_os("APPDATA").map(std::path::PathBuf::from))?;
    Some(base.join("guyu").join("snapshot.json"))
}

#[cfg(not(target_arch = "wasm32"))]
fn read() -> Result<Option<String>, std::io::Error> {
    let Some(path) = snapshot_path() else {
        return Ok(None);
    };
    match std::fs::read_to_string(&path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write(snapshot: &Snapshot) -> Result<(), std::io::Error> {
    let Some(path) = snapshot_path() else {
        return Ok(());
    };
    let text = serde_json::to_string_pretty(snapshot)
        .map_err(|error| std::io::Error::other(error.to_string()))?;
    super::atomic_write(&path, &format!("{text}\n"))
}

#[cfg(target_arch = "wasm32")]
const STORAGE_KEY: &str = "guyu.console.snapshot";

#[cfg(target_arch = "wasm32")]
fn storage() -> Result<web_sys::Storage, String> {
    web_sys::window()
        .ok_or_else(|| "无法获取浏览器窗口".to_owned())?
        .local_storage()
        .map_err(|_| "无法读取 localStorage".to_owned())?
        .ok_or_else(|| "浏览器没有启用 localStorage".to_owned())
}

#[cfg(target_arch = "wasm32")]
fn read() -> Result<Option<String>, String> {
    storage()?
        .get_item(STORAGE_KEY)
        .map_err(|_| "读取快照失败".to_owned())
}

#[cfg(target_arch = "wasm32")]
fn write(snapshot: &Snapshot) -> Result<(), String> {
    let text = serde_json::to_string(snapshot).map_err(|error| error.to_string())?;
    storage()?
        .set_item(STORAGE_KEY, &text)
        .map_err(|_| "写入快照失败".to_owned())
}

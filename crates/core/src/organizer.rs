//! 媒体文件整理规则（宿主导入阶段使用）。
//! 自 legacy `episodes.rs` 迁移：已验证的命名识别与归档规则。
//! 支持 `S01E201`、`EP201`、`第201集`、`201.mkv` 等格式。

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use regex::Regex;

static SEASON_EPISODE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"(?i)(?:^|[^a-z0-9])S(\d{1,3})[ ._-]*E(\d{1,4})(?:$|[^a-z0-9])"));
static EPISODE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:第\s*(\d{1,4})\s*[集话話]|(?:^|[^a-z0-9])EP?[ ._-]*(\d{1,4})(?:$|[^a-z0-9]))",
    )
});
static BARE_EPISODE: LazyLock<Result<Regex, regex::Error>> =
    LazyLock::new(|| Regex::new(r"^\s*(\d{1,4})(?:$|\s|[.\-_(\[])"));
static MULTI_EPISODE: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:E\d{1,4}[ ._]*[-~至][ ._]*(?:E|S\d+E)?\d{1,4}|E\d{1,4}E\d{1,4}|第\s*\d{1,4}\s*[-~至]\s*\d{1,4}\s*[集话話])",
    )
});

/// 点播指令解析：`/b 凡人修仙传 201 [链接]` → (Request, link)
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Request {
    pub title: String,
    pub episode: Option<u16>,
}

impl Request {
    pub fn parse(args: &str) -> Result<(Self, Option<String>)> {
        let mut words: Vec<_> = args.split_whitespace().collect();
        let link = words
            .last()
            .filter(|word| word.starts_with("https://"))
            .map(|word| (*word).to_owned());
        if link.is_some() {
            words.pop();
        }
        let episode = if words.len() > 1
            && words
                .last()
                .is_some_and(|word| word.bytes().all(|byte| byte.is_ascii_digit()))
        {
            let raw = words.pop().context("缺少集数")?;
            let value: u16 = raw.parse().context("集数必须在 1 到 9999 之间")?;
            ensure!((1..=9999).contains(&value), "集数必须在 1 到 9999 之间");
            Some(value)
        } else {
            None
        };
        let title = words.join(" ");
        ensure!(
            !title.is_empty()
                && title.chars().count() <= 80
                && title.len() <= 180
                && !title.starts_with('.')
                && !title.ends_with('.')
                && !title
                    .chars()
                    .any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)),
            "用法 /b 凡人修仙传 201"
        );
        Ok((Self { title, episode }, link))
    }
}

pub fn video_extension(name: &str) -> Option<String> {
    let ext = Path::new(name).extension()?.to_str()?.to_ascii_lowercase();
    matches!(
        ext.as_str(),
        "mkv" | "mp4" | "m4v" | "avi" | "mov" | "ts" | "m2ts" | "webm"
    )
    .then_some(ext)
}

/// 是否是可以本地解压的压缩包（当前只支持 zip；rar/7z 需要外部工具，暂不支持）。
pub fn is_archive(name: &str) -> bool {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

/// 从 zip 压缩包中解出第一个视频文件到 `dest_dir`，返回解压后的路径。
///
/// 夸克分享常把单集压成 zip；解压后由 [`install`] 按视频真实扩展名归档。
/// 压缩包内的条目只用文件名落到 `dest_dir`，路径穿越防护由 `file_name` 保证。
#[cfg(feature = "archive")]
pub fn extract_archive_video(archive: &Path, dest_dir: &Path) -> Result<PathBuf> {
    let file = fs::File::open(archive).context("无法打开压缩包")?;
    let mut zip = zip::ZipArchive::new(file).context("无法解析 zip 压缩包")?;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index).context("读取压缩包条目失败")?;
        let name = entry
            .name()
            .map_err(|error| anyhow!("读取压缩包条目名失败:{error}"))?
            .to_string();
        if entry.is_dir() || video_extension(&name).is_none() {
            continue;
        }
        let file_name = Path::new(&name)
            .file_name()
            .and_then(|part| part.to_str())
            .ok_or_else(|| anyhow!("压缩包内文件名无效:{name}"))?;
        let target = dest_dir.join(file_name);
        let mut out = fs::File::create(&target).context("创建解压文件失败")?;
        std::io::copy(&mut entry, &mut out).context("解压视频失败")?;
        return Ok(target);
    }
    bail!("压缩包内没有视频文件")
}

/// 从文件名解析累计集号（无法识别返回 None）
pub fn episode_number(name: &str) -> Option<u16> {
    let stem = Path::new(name).file_stem()?.to_str()?;
    let lower = stem.to_ascii_lowercase();
    if lower.contains("sample")
        || lower.contains("trailer")
        || stem.contains("预告")
        || stem.contains("花絮")
        || stem.contains("特别篇")
        || stem.contains("番外")
        || MULTI_EPISODE.as_ref().ok()?.is_match(stem)
    {
        return None;
    }
    if let Some(parts) = SEASON_EPISODE.as_ref().ok()?.captures(stem) {
        if parts.get(1)?.as_str().parse::<u16>().ok()? != 1 {
            return None;
        }
        return parts
            .get(2)?
            .as_str()
            .parse()
            .ok()
            .filter(|&value| value > 0);
    }
    if let Some(parts) = EPISODE.as_ref().ok()?.captures(stem) {
        return parts
            .get(1)
            .or_else(|| parts.get(2))?
            .as_str()
            .parse()
            .ok()
            .filter(|&value| value > 0);
    }
    BARE_EPISODE
        .as_ref()
        .ok()?
        .captures(stem)?
        .get(1)?
        .as_str()
        .parse()
        .ok()
        .filter(|&value| value > 0 && value != 1080 && value != 2160)
}

pub fn season_dir(root: &Path, title: &str) -> PathBuf {
    root.join("tv").join(title).join("Season 01")
}

/// 列出媒体库中已存在的剧集（集号 → 路径）
pub fn local_episodes(root: &Path, title: &str) -> Result<BTreeMap<u16, PathBuf>> {
    let dir = season_dir(root, title);
    let mut episodes = BTreeMap::new();
    reject_symlinks(root, title)?;
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(episodes),
        Err(error) => return Err(error).context("无法读取媒体目录"),
    };
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.file_type()?.is_file()
            && entry.metadata()?.len() > 0
            && video_extension(&name).is_some()
            && let Some(number) = episode_number(&name)
        {
            episodes.entry(number).or_insert_with(|| entry.path());
        }
    }
    Ok(episodes)
}

fn reject_symlinks(root: &Path, title: &str) -> Result<()> {
    for dir in [
        root.join("tv"),
        root.join("tv").join(title),
        season_dir(root, title),
    ] {
        match fs::symlink_metadata(dir) {
            Ok(metadata) if !metadata.file_type().is_dir() => bail!("媒体路径不是普通目录"),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error).context("无法检查媒体目录"),
        }
    }
    Ok(())
}

/// 把下载完成的文件归档进媒体库（同名集已存在时保留原文件）
/// 已播出但媒体库里还没有的集号，升序。
pub fn missing_episodes(aired: &[u32], have: &BTreeMap<u16, PathBuf>) -> Vec<u32> {
    let mut missing: Vec<u32> = aired
        .iter()
        .copied()
        .filter(|episode| {
            u16::try_from(*episode)
                .map(|number| !have.contains_key(&number))
                .unwrap_or(true)
        })
        .collect();
    missing.sort_unstable();
    missing.dedup();
    missing
}

/// 把集号压缩成区间文本，如 `[1, 2, 3, 7, 9, 10]` → `1-3、7、9-10`。
pub fn format_episode_ranges(episodes: &[u32]) -> String {
    let mut sorted = episodes.to_vec();
    sorted.sort_unstable();
    sorted.dedup();

    let mut parts: Vec<String> = Vec::new();
    let mut iter = sorted.into_iter();
    let Some(first) = iter.next() else {
        return String::new();
    };
    let (mut start, mut end) = (first, first);
    for episode in iter {
        if episode == end + 1 {
            end = episode;
            continue;
        }
        parts.push(range_text(start, end));
        (start, end) = (episode, episode);
    }
    parts.push(range_text(start, end));
    parts.join("、")
}

fn range_text(start: u32, end: u32) -> String {
    if start == end {
        start.to_string()
    } else {
        format!("{start}-{end}")
    }
}

pub fn install(
    root: &Path,
    title: &str,
    episode: u16,
    source: &Path,
    extension: &str,
    size: u64,
    replace: bool,
) -> Result<PathBuf> {
    check_download(source, size)?;
    if let Some(path) = local_episodes(root, title)?.remove(&episode) {
        if !replace {
            return Ok(path);
        }
        // 强制替换：先移除媒体库里已有的集文件，再归档新文件。
        fs::remove_file(&path).context("无法移除已有剧集文件")?;
    }
    let directory = season_dir(root, title);
    fs::create_dir_all(&directory).context("无法创建剧集目录")?;
    let target = directory.join(format!("{title} S01E{episode:02}.{extension}"));
    match fs::hard_link(source, &target) {
        Ok(()) => Ok(target),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            local_episodes(root, title)?
                .remove(&episode)
                .ok_or_else(|| anyhow!("目标文件已存在且无法识别"))
        }
        Err(error) => Err(error).context("无法把完整文件归档到媒体库"),
    }
}

pub fn check_download(source: &Path, size: u64) -> Result<()> {
    let metadata = fs::symlink_metadata(source).context("未找到已下载的文件")?;
    ensure!(
        metadata.is_file() && metadata.len() == size && size > 0,
        "下载文件大小与网盘不一致"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_request_and_cumulative_episodes() -> Result<()> {
        let (one, _) = Request::parse("凡人修仙传 201")?;
        assert_eq!(one.episode, Some(201));
        assert_eq!(Request::parse("凡人修仙传")?.0.episode, None);
        assert!(Request::parse("../test 1").is_err());
        assert!(Request::parse("凡人修仙传 0").is_err());
        for name in [
            "凡人修仙传 S01E201.mkv",
            "凡人修仙传 第201集.mp4",
            "201.mkv",
            "凡人 EP201 4K.mkv",
        ] {
            assert_eq!(episode_number(name), Some(201), "{name}");
        }
        for name in [
            "凡人 S04E25.mkv",
            "凡人 S01E201-E202.mkv",
            "凡人 S01E201 sample.mkv",
            "2160p.mkv",
        ] {
            assert_eq!(episode_number(name), None, "{name}");
        }
        Ok(())
    }

    #[test]
    fn preserves_existing_episode_and_places_only_complete_files() -> Result<()> {
        let tree = tempfile::tempdir()?;
        let root = tree.path();
        let folder = season_dir(root, "凡人修仙传");
        fs::create_dir_all(&folder)?;
        fs::write(folder.join("凡人修仙传 S01E202.mkv"), b"old")?;
        let temp = root.join("stage.mp4");
        fs::write(&temp, b"new")?;
        assert!(install(root, "凡人修仙传", 201, &temp, "mp4", 4, false).is_err());
        let imported = install(root, "凡人修仙传", 201, &temp, "mp4", 3, false)?;
        assert_eq!(fs::read(imported)?, b"new");
        let existing = install(root, "凡人修仙传", 202, &temp, "mp4", 3, false)?;
        assert_eq!(fs::read(existing)?, b"old");
        Ok(())
    }

    #[test]
    fn force_replace_overwrites_existing_episode() -> Result<()> {
        let tree = tempfile::tempdir()?;
        let root = tree.path();
        let folder = season_dir(root, "凡人修仙传");
        fs::create_dir_all(&folder)?;
        let old = folder.join("凡人修仙传 S01E201.mkv");
        fs::write(&old, b"old")?;
        let temp = root.join("stage.mkv");
        fs::write(&temp, b"new")?;

        // 默认：保留旧文件
        let kept = install(root, "凡人修仙传", 201, &temp, "mkv", 3, false)?;
        assert_eq!(fs::read(kept)?, b"old");

        // 强制替换：换成新文件
        let replaced = install(root, "凡人修仙传", 201, &temp, "mkv", 3, true)?;
        assert_eq!(fs::read(replaced)?, b"new");
        Ok(())
    }
}

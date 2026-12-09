//! 官方扩展目录及仅新增的安装服务。控制台或 CLI 可查询固定目录，并请求安装其中的版本。
//! 发布管线把完整包写入安装目录：先落暂存区，再按激活日志原子换位。激活日志存在代表发布
//! 尚未提交，崩溃后由 `recover_pending_publications` 回滚到上一版；只有调用方确认激活并
//! 删除日志后，新包才算发布成功。安装只验证组件及其 ABI，不执行组件或授予能力。
//!
//! # Examples
//!
//! ```no_run
//! let config = guyu_host::Config::load()?;
//! let catalog = guyu_host::installer::available(&config)?;
//! # Ok::<(), anyhow::Error>(())
//! ```

use std::{
    collections::HashSet,
    error::Error,
    fmt,
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use guyu_core::{ABI, ExtensionManifest};
use reqwest::{blocking::Client, redirect::Policy};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    Config,
    extension::{
        CandidatePackage, PACKAGE_METADATA_FILE, PackageMetadata, PackageSource, validate_component,
    },
    load_manifests,
};

const RELEASE_BASE: &str = "https://github.com/Jixiangup/guyu/releases/download";
const INDEX_URL: &str =
    "https://github.com/Jixiangup/guyu/releases/download/extension-store-v1/index.json";
const RELEASE_CDN: &str = "release-assets.githubusercontent.com";
const REPOSITORY_ID: &str = "1484609036";
const INDEX_LIMIT: u64 = 256 * 1024;
pub(crate) const MANIFEST_LIMIT: u64 = 64 * 1024;
pub(crate) const WASM_LIMIT: u64 = 32 * 1024 * 1024;
const STAGING_NAME: &str = ".guyu-install-staging";
const MANIFEST_NAME: &str = "manifest.yaml";
const JOURNAL_PREFIX: &str = "activate-";
const STAGED_PREFIX: &str = "package-";
const PREVIOUS_PREFIX: &str = "previous-";
static PUBLISH_LOCK: Mutex<()> = Mutex::new(());

type Result<T> = std::result::Result<T, InstallerError>;

/// 可用于向调用者区分输入、官方来源、安装冲突和本地故障。
#[derive(Debug)]
pub enum InstallerError {
    /// 请求的扩展名或版本无效。
    InvalidSelection(String),
    /// 官方目录未列出此扩展或版本。
    NotFound(String),
    /// 版本的 ABI 与当前宿主不兼容。
    Incompatible(String),
    /// 安装会覆盖路径、重复扩展名或使同种类拥有多个默认扩展。
    AlreadyInstalled(String),
    /// 访问官方目录或产物失败，可在排除网络和上游故障后重试。
    Source(String),
    /// 官方目录的格式或内容校验失败。
    InvalidIndex(String),
    /// 产物的大小、摘要、清单或组件校验失败。
    InvalidPackage(String),
    /// 安装目录或暂存文件操作失败。错误信息说明是否已发布。
    Storage(String),
}

impl fmt::Display for InstallerError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::InvalidSelection(message)
            | Self::NotFound(message)
            | Self::Incompatible(message)
            | Self::AlreadyInstalled(message)
            | Self::Source(message)
            | Self::InvalidIndex(message)
            | Self::InvalidPackage(message)
            | Self::Storage(message) => message,
        };
        formatter.write_str(message)
    }
}

impl Error for InstallerError {}

pub use guyu_core::{InstallResult, StoreArtifact, StoreExtension, StoreVersion};

/// 写入安装目录的商店包。注册表会在同一临界区内完成激活；直接调用下载路径的调用方
/// 需要再通过注册表发布/激活才能对客户端宣称安装成功。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WrittenPackage {
    /// 扩展清单里的 ID。
    pub name: String,
    /// 写入安装目录的版本号。
    pub version: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreIndex {
    schema_version: u64,
    extensions: Vec<StoreExtension>,
}

/// 与包目录同级的激活日志。写到它意味着换位可能已经开始，崩溃恢复据此收尾。
#[derive(Debug, Serialize, Deserialize)]
struct ActivationJournal {
    name: String,
    /// 暂存区里待换位的完整包目录名。
    staged: String,
    /// 已被移走的旧版本目录名；首次安装为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    previous: Option<String>,
}

/// 读取 GitHub Release 中的官方扩展目录，并用当前宿主 ABI 标记版本兼容性。
/// 此调用阻塞。它仅访问公开目录，不创建本地文件。
///
/// # Errors
/// 官方来源不可达时返回 [`InstallerError::Source`]，目录校验失败时返回
/// [`InstallerError::InvalidIndex`]。
pub fn available(_config: &Config) -> Result<Vec<StoreExtension>> {
    let client = official_client()?;
    read_index(&mut |url, limit| fetch(&client, url, limit))
}

/// 将指定版本写入当前配置的扩展安装目录。应在阻塞线程中调用。
/// 该函数只负责磁盘发布，不激活内存快照；需要立即可用的调用方应改用
/// [`crate::extension::ExtensionRegistry::install_store_package`]，由它在同一临界区内完成激活与回滚。
///
/// # Errors
/// 请求必须命中官方目录并通过版本兼容性、完整性、清单、组件和本地冲突检查。
/// 这些检查失败时不会发布。若发布成功后的目录同步报错，错误会说明已发布。
pub fn install(config: &Config, name: &str, version: &str) -> Result<WrittenPackage> {
    let client = official_client()?;
    install_with_fetch(config, name, version, |url, limit| {
        fetch(&client, url, limit)
    })
}

/// 为集成测试替换官方 HTTPS 请求。生产调用者应使用 [`install`]。
#[doc(hidden)]
pub fn install_with_fetch(
    config: &Config,
    name: &str,
    version: &str,
    fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<WrittenPackage> {
    let package = fetch_store_package(config, name, version, fetch)?;
    publish_to_install_dir(config, name, &package, false)?;
    Ok(WrittenPackage {
        name: name.to_owned(),
        version: version.to_owned(),
    })
}

/// 商店安装的下载与校验阶段：只返回完整包，不写安装目录。
///
/// # Errors
/// 名称或版本无效、目录未列出、ABI 不兼容、下载失败或产物校验失败时返回对应错误。
pub(crate) fn fetch_store_package(
    _config: &Config,
    name: &str,
    version: &str,
    mut fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<CandidatePackage> {
    if !valid_name(name) || !valid_version(version) {
        return Err(InstallerError::InvalidSelection(format!(
            "无效的扩展名或版本：{name:?} {version:?}，请使用目录中的名称和 X.Y.Z 版本"
        )));
    }

    let entries = read_index(&mut fetch)?;
    let entry = entries.iter().find(|entry| entry.name == name);
    let release = entry
        .and_then(|entry| {
            entry
                .versions
                .iter()
                .find(|release| release.version == version)
        })
        .ok_or_else(|| {
            InstallerError::NotFound(format!("官方目录没有扩展 {name} 的版本 {version}"))
        })?;
    if !release.compatible {
        return Err(InstallerError::Incompatible(format!(
            "扩展 {name} {version} 需要 ABI {}，当前宿主支持 {ABI}",
            release.abi
        )));
    }

    let manifest_url = format!("{RELEASE_BASE}/v{version}/{name}.manifest.yaml");
    let wasm_url = format!("{RELEASE_BASE}/v{version}/{name}.wasm");
    let manifest_bytes = fetch(&manifest_url, release.manifest.size)?;
    check_artifact(&manifest_bytes, &release.manifest, "扩展清单")?;
    let wasm_bytes = fetch(&wasm_url, release.wasm.size)?;
    check_artifact(&wasm_bytes, &release.wasm, "WASM 组件")?;

    check_manifest(&manifest_bytes, release, name)?;
    validate_component(&wasm_bytes).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展 {name} 的组件或 ABI 无效：{error:#}"))
    })?;

    Ok(CandidatePackage {
        manifest: manifest_bytes,
        wasm: wasm_bytes,
        version: Some(version.to_owned()),
        source: PackageSource::Store,
    })
}

/// 商店安装的官方来源下载器：生产路径用官方 HTTPS 客户端调用
/// [`fetch_store_package`]，HTTP 层不再直接走 [`install`]。
pub(crate) fn fetch_store_package_official(
    config: &Config,
    name: &str,
    version: &str,
) -> Result<CandidatePackage> {
    let client = official_client()?;
    fetch_store_package(config, name, version, |url, limit| {
        fetch(&client, url, limit)
    })
}

/// 已换位但尚未确认激活的发布。持有期间磁盘上是新包、旧包在备份目录、激活日志仍在；
/// 调用方确认内存激活成功后调用 [`commit_staged`]，否则调用 [`rollback_staged`] 恢复上一版。
#[derive(Debug)]
pub(crate) struct StagedPublish {
    name: String,
    destination: PathBuf,
    previous: Option<PathBuf>,
    journal: PathBuf,
    staging_root: PathBuf,
}

impl StagedPublish {
    /// 扩展名，用于日志与错误说明。
    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    /// 激活日志是否仍在；不在说明磁盘提交已完成，不能再回滚。
    pub(crate) fn journal_exists(&self) -> bool {
        self.journal.exists()
    }
}

/// 把完整包原子写入安装目录并保留回滚所需的备份，**不**提交激活。
///
/// 返回后新包已经在目标目录、旧包在暂存区、激活日志仍在。调用方必须在内存激活成功后调用
/// [`commit_staged`]，激活失败时调用 [`rollback_staged`]；进程在期间崩溃时，下次启动的
/// [`recover_pending_publications`] 会回滚到上一版。
///
/// `replace == false` 时目标已存在返回 [`InstallerError::AlreadyInstalled`]；
/// `replace == true` 允许同名替换，旧目录先移到暂存区，激活日志删除前不会丢弃。
///
/// # Errors
/// 包本身无效、路径冲突或文件操作失败时返回错误；失败时磁盘保持上一版。
pub(crate) fn stage_publish(
    config: &Config,
    name: &str,
    package: &CandidatePackage,
    replace: bool,
) -> Result<StagedPublish> {
    if !valid_name(name) {
        return Err(InstallerError::InvalidSelection(format!(
            "无效的扩展名：{name:?}"
        )));
    }
    let manifest = package_manifest(name, package)?;
    let root = &config.extensions_dir;
    let destination = root.join(name);
    let staging_root = staging_root(root)?;

    // 进程内串行检查启动时的约束，文件系统的独占重命名仍负责拒绝覆盖。
    let _lock = PUBLISH_LOCK
        .lock()
        .map_err(|_| InstallerError::Storage("无法锁定扩展发布操作".into()))?;

    let destination_exists = match fs::symlink_metadata(&destination) {
        Ok(_) if !replace => {
            return Err(InstallerError::AlreadyInstalled(format!(
                "扩展安装路径已存在：{}",
                destination.display()
            )));
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(InstallerError::Storage(format!(
                "扩展安装路径不能是符号链接：{}",
                destination.display()
            )));
        }
        Ok(metadata) if metadata.is_dir() => true,
        Ok(_) => {
            return Err(InstallerError::Storage(format!(
                "扩展安装路径不是目录：{}",
                destination.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(storage_error("检查扩展安装路径失败", &destination, error)),
    };
    if !destination_exists {
        check_conflicts(root, &manifest, None)?;
    }

    let staged_name = format!("{STAGED_PREFIX}{:016x}", fastrand::u64(..));
    let staged = staging_root.join(&staged_name);
    fs::create_dir(&staged).map_err(|error| storage_error("创建扩展暂存包失败", &staged, error))?;
    let prepared = (|| {
        let manifest_path = staged.join(MANIFEST_NAME);
        let wasm_path = staged.join(format!("{name}.wasm"));
        write_artifact(&manifest_path, &package.manifest)?;
        write_artifact(&wasm_path, &package.wasm)?;

        let marker = PackageMetadata {
            name: name.to_owned(),
            version: package.version.clone(),
            content_hash: package.content_hash(),
            source: package.source,
            published: true,
        };
        let marker_bytes = serde_json::to_vec(&marker)
            .map_err(|error| InstallerError::Storage(format!("扩展包元数据序列化失败：{error}")))?;
        write_artifact(&staged.join(PACKAGE_METADATA_FILE), &marker_bytes)?;
        sync_directory(&staged)
            .map_err(|error| storage_error("同步暂存包目录失败", &staged, error))?;
        Ok(())
    })();
    if let Err(error) = prepared {
        cleanup_staged(&staged);
        return Err(error);
    }

    let previous_name =
        destination_exists.then(|| format!("{PREVIOUS_PREFIX}{:016x}", fastrand::u64(..)));
    let journal = ActivationJournal {
        name: name.to_owned(),
        staged: staged_name.clone(),
        previous: previous_name.clone(),
    };
    let journal_path = staging_root.join(format!("{JOURNAL_PREFIX}{name}.json"));
    if let Err(error) = write_journal(&staging_root, &journal_path, &journal) {
        cleanup_staged(&staged);
        return Err(error);
    }

    let previous = previous_name
        .as_ref()
        .map(|previous_name| staging_root.join(previous_name));
    if let Some(previous) = &previous
        && let Err(error) = fs::rename(&destination, previous)
    {
        cleanup_staged(&staged);
        if let Err(cleanup_error) = remove_journal(&journal_path) {
            tracing::warn!(extension = %name, "清理扩展激活日志失败：{cleanup_error}");
        }
        return Err(storage_error("移走旧扩展目录失败", &destination, error));
    }

    if let Err(error) = fs::rename(&staged, &destination) {
        let staged_handle = StagedPublish {
            name: name.to_owned(),
            destination: destination.clone(),
            previous: previous.clone(),
            journal: journal_path.clone(),
            staging_root: staging_root.clone(),
        };
        if let Err(rollback_error) = rollback_staged(&staged_handle) {
            tracing::error!(
                extension = %name,
                "扩展发布失败且回滚未完成：{rollback_error}"
            );
        }
        return Err(storage_error("原子发布扩展失败", &destination, error));
    }

    if let Err(error) = sync_directory(root) {
        let staged_handle = StagedPublish {
            name: name.to_owned(),
            destination: destination.clone(),
            previous: previous.clone(),
            journal: journal_path.clone(),
            staging_root: staging_root.clone(),
        };
        if let Err(rollback_error) = rollback_staged(&staged_handle) {
            tracing::error!(
                extension = %name,
                "扩展目录同步失败且回滚未完成：{rollback_error}"
            );
        }
        return Err(InstallerError::Storage(format!(
            "扩展无法同步到安装目录，已尝试回滚上一版：{error}"
        )));
    }

    Ok(StagedPublish {
        name: name.to_owned(),
        destination,
        previous,
        journal: journal_path,
        staging_root,
    })
}

/// 把完整包原子写入安装目录并立即提交（不涉及内存激活）。
///
/// 只应在调用方随后一定会激活时使用；注册表的发布/安装路径改用
/// [`stage_publish`] + [`commit_staged`]，以便激活失败时回滚。
///
/// # Errors
/// 包本身无效、路径冲突或文件操作失败时返回错误；成功时返回最终目录。
pub(crate) fn publish_to_install_dir(
    config: &Config,
    name: &str,
    package: &CandidatePackage,
    replace: bool,
) -> Result<PathBuf> {
    let staged = stage_publish(config, name, package, replace)?;
    let destination = staged.destination.clone();
    match commit_staged(&staged) {
        Ok(()) => Ok(destination),
        Err(error) => Err(error),
    }
}

/// 确认激活成功：删除激活日志与旧版本备份。日志删除失败时保留日志与备份并返回错误，
/// 调用方应回滚；旧版本备份删除失败只记录告警，日志已删，重启不会再回滚。
///
/// # Errors
/// 无法删除激活日志时返回存储错误；此时新包与旧包都还在，可安全回滚。
pub(crate) fn commit_staged(staged: &StagedPublish) -> Result<()> {
    remove_journal(&staged.journal)?;
    if let Some(previous) = &staged.previous
        && previous.is_dir()
        && let Err(error) = remove_path(previous)
    {
        tracing::warn!(
            extension = %staged.name,
            "扩展已激活，但清理旧版本备份失败：{error}"
        );
    }
    sync_directory(&staged.staging_root)
        .map_err(|error| storage_error("同步扩展暂存目录失败", &staged.staging_root, error))?;
    Ok(())
}

/// 激活失败时恢复上一版：撤掉新包、把旧包换回目标目录，并删除激活日志。
///
/// # Errors
/// 无法恢复旧目录或删除日志时返回存储错误；激活日志会保留，下次启动继续回滚。
pub(crate) fn rollback_staged(staged: &StagedPublish) -> Result<()> {
    match &staged.previous {
        Some(previous) if previous.is_dir() => {
            remove_any(&staged.destination)?;
            fs::rename(previous, &staged.destination)
                .map_err(|error| storage_error("回滚旧扩展目录失败", &staged.destination, error))?;
        }
        Some(_) => {
            return Err(InstallerError::Storage(format!(
                "扩展 {} 的上一版备份不存在，无法回滚；激活日志已保留，重启后会再次尝试",
                staged.name
            )));
        }
        None => {
            remove_any(&staged.destination)?;
        }
    }
    remove_journal(&staged.journal)?;
    sync_directory(&staged.staging_root)
        .map_err(|error| storage_error("同步扩展暂存目录失败", &staged.staging_root, error))?;
    tracing::warn!(extension = %staged.name, "扩展发布未激活，已回滚到上一个可用版本");
    Ok(())
}

/// 启动时按激活日志回滚未完成的发布。
///
/// 激活日志只在内存激活成功后删除，因此任何残留日志都表示上次发布未成功：有旧版本备份时
/// 恢复旧目录，首次安装时撤掉新目录，避免重启加载未确认的包。返回本次真正收尾过的扩展名。
///
/// # Errors
/// 暂存区不是目录或文件操作失败时返回错误；单条日志内容损坏时只告警并跳过。
pub fn recover_pending_publications(config: &Config) -> Result<Vec<String>> {
    let root = &config.extensions_dir;
    let staging_root = root.join(STAGING_NAME);
    let metadata = match fs::symlink_metadata(&staging_root) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(storage_error("检查扩展暂存目录失败", &staging_root, error)),
    };
    if !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(InstallerError::Storage(format!(
            "扩展暂存路径不是目录：{}",
            staging_root.display()
        )));
    }

    let mut journals = Vec::new();
    for entry in fs::read_dir(&staging_root)
        .map_err(|error| storage_error("读取扩展暂存目录失败", &staging_root, error))?
    {
        let entry =
            entry.map_err(|error| storage_error("读取扩展暂存目录项失败", &staging_root, error))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if !name.starts_with(JOURNAL_PREFIX) || !name.ends_with(".json") {
            continue;
        }
        journals.push(entry.path());
    }
    journals.sort();

    let mut recovered = Vec::new();
    for journal_path in journals {
        let journal = match read_journal(&journal_path) {
            Ok(journal) => journal,
            Err(error) => {
                tracing::warn!(
                    journal = %journal_path.display(),
                    "忽略无法解析的扩展激活日志：{error}"
                );
                continue;
            }
        };
        if !valid_name(&journal.name) {
            tracing::warn!(
                journal = %journal_path.display(),
                "忽略扩展名非法的激活日志"
            );
            continue;
        }
        if recover_one(&staging_root, &journal)? {
            recovered.push(journal.name.clone());
        }
    }
    if !recovered.is_empty() {
        sync_directory(root).map_err(|error| storage_error("同步扩展安装目录失败", root, error))?;
        sync_directory(&staging_root)
            .map_err(|error| storage_error("同步扩展暂存目录失败", &staging_root, error))?;
    }
    Ok(recovered)
}

/// 读取一个完整的扩展包目录：`manifest.yaml` + 恰好一个 `.wasm`，忽略隐藏条目。
/// `reload_from_disk` 与恢复流程共用；源类型与版本来自 `.guyu-package.json`。
///
/// # Errors
/// 目录不可读、清单无法解析、缺少或存在多个 WASM 文件时返回错误。
pub(crate) fn read_package_dir(path: &Path) -> Result<CandidatePackage> {
    let metadata = fs::symlink_metadata(path)
        .map_err(|error| storage_error("检查扩展包目录失败", path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展包路径不是普通目录：{}",
            path.display()
        )));
    }

    let manifest_path = path.join(MANIFEST_NAME);
    let manifest = read_limited(&manifest_path, MANIFEST_LIMIT)?;
    let text = std::str::from_utf8(&manifest).map_err(|error| {
        InstallerError::InvalidPackage(format!(
            "扩展包 {} 的清单不是 UTF-8：{error}",
            path.display()
        ))
    })?;
    ExtensionManifest::parse(text)
        .map_err(|error| InstallerError::InvalidPackage(format!("扩展包清单无效：{error}")))?;

    let mut components = Vec::new();
    for entry in
        fs::read_dir(path).map_err(|error| storage_error("读取扩展包目录失败", path, error))?
    {
        let entry = entry.map_err(|error| storage_error("读取扩展包目录项失败", path, error))?;
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str() else {
            continue;
        };
        if file_name.starts_with('.') {
            continue;
        }
        let file_path = entry.path();
        if file_path
            .extension()
            .is_some_and(|extension| extension == "wasm")
        {
            components.push(file_path);
        }
    }
    if components.len() != 1 {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展包 {} 必须恰好包含一个 .wasm 文件，实际找到 {} 个",
            path.display(),
            components.len()
        )));
    }
    let wasm = read_limited(&components[0], WASM_LIMIT)?;

    let marker_path = path.join(PACKAGE_METADATA_FILE);
    let marker = match fs::symlink_metadata(&marker_path) {
        Ok(_) => {
            let bytes = read_limited(&marker_path, MANIFEST_LIMIT)?;
            let marker: PackageMetadata = serde_json::from_slice(&bytes).map_err(|error| {
                InstallerError::InvalidPackage(format!(
                    "扩展包元数据 {} 无效：{error}",
                    marker_path.display()
                ))
            })?;
            Some(marker)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(storage_error("检查扩展包元数据失败", &marker_path, error)),
    };

    let version = marker.as_ref().and_then(|marker| marker.version.clone());
    let source = marker
        .map(|marker| marker.source)
        .unwrap_or(PackageSource::Legacy);
    Ok(CandidatePackage {
        manifest,
        wasm,
        version,
        source,
    })
}

fn recover_one(staging_root: &Path, journal: &ActivationJournal) -> Result<bool> {
    let root = staging_root
        .parent()
        .ok_or_else(|| InstallerError::InvalidPackage("扩展暂存目录没有父目录".into()))?;
    if !valid_staging_entry(&journal.staged)
        || journal
            .previous
            .as_deref()
            .is_some_and(|previous| !valid_staging_entry(previous))
    {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展 {} 的激活日志包含非法暂存路径",
            journal.name
        )));
    }
    let destination = root.join(&journal.name);
    let staged = staging_root.join(&journal.staged);
    let previous = journal
        .previous
        .as_ref()
        .map(|previous| staging_root.join(previous));

    let Some(previous) = previous else {
        // 首次安装未确认激活：撤掉半成品，扩展保持未安装。
        if staged.is_dir() {
            remove_path(&staged)?;
        }
        remove_any(&destination)?;
        remove_journal(&staging_root.join(format!("{JOURNAL_PREFIX}{}.json", journal.name)))?;
        tracing::warn!(extension = %journal.name, "扩展首次发布未确认激活，已回滚为未安装");
        return Ok(true);
    };

    if !previous.is_dir() {
        // 日志存在但备份不见了，无法安全回滚；保留日志与现状，交给人工处理。
        return Err(InstallerError::Storage(format!(
            "扩展 {} 的激活日志存在，但上一版备份 {} 不存在；已保留现场，请人工核对安装目录",
            journal.name,
            previous.display()
        )));
    }

    remove_any(&destination)?;
    fs::rename(&previous, &destination)
        .map_err(|error| storage_error("回滚旧扩展目录失败", &destination, error))?;
    if staged.is_dir() {
        remove_path(&staged)?;
    }
    remove_journal(&staging_root.join(format!("{JOURNAL_PREFIX}{}.json", journal.name)))?;
    tracing::warn!(extension = %journal.name, "扩展发布未确认激活，已回滚到上一个可用版本");
    Ok(true)
}

fn package_manifest(name: &str, package: &CandidatePackage) -> Result<ExtensionManifest> {
    if package.manifest.is_empty() || package.manifest.len() as u64 > MANIFEST_LIMIT {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展 {name} 的清单大小必须在 1 到 {MANIFEST_LIMIT} 字节之间"
        )));
    }
    if package.wasm.is_empty() || package.wasm.len() as u64 > WASM_LIMIT {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展 {name} 的组件大小必须在 1 到 {WASM_LIMIT} 字节之间"
        )));
    }
    let text = std::str::from_utf8(&package.manifest).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展 {name} 的清单不是 UTF-8：{error}"))
    })?;
    let manifest = ExtensionManifest::parse(text).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展 {name} 的清单无效：{error}"))
    })?;
    if manifest.declaration.name != name {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展清单中的名称与目标目录不符：{name}"
        )));
    }
    if manifest.declaration.abi != ABI {
        return Err(InstallerError::Incompatible(format!(
            "扩展 {name} 需要 ABI {}，当前宿主支持 {ABI}",
            manifest.declaration.abi
        )));
    }
    Ok(manifest)
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        })
        && !matches!(
            name,
            "con"
                | "prn"
                | "aux"
                | "nul"
                | "com0"
                | "com1"
                | "com2"
                | "com3"
                | "com4"
                | "com5"
                | "com6"
                | "com7"
                | "com8"
                | "com9"
                | "lpt0"
                | "lpt1"
                | "lpt2"
                | "lpt3"
                | "lpt4"
                | "lpt5"
                | "lpt6"
                | "lpt7"
                | "lpt8"
                | "lpt9"
        )
}

fn valid_version(version: &str) -> bool {
    let parts = version.split('.');
    parts.clone().count() == 3
        && parts.into_iter().all(|part| {
            !part.is_empty()
                && part.len() <= 10
                && (part.len() == 1 || !part.starts_with('0'))
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && part.parse::<u32>().is_ok()
        })
}

fn official_client() -> Result<Client> {
    Client::builder()
        .user_agent(concat!("guyu/", env!("CARGO_PKG_VERSION")))
        .https_only(true)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .redirect(Policy::custom(|attempt| {
            if attempt.previous().len() == 1 && official_cdn(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("拒绝官方扩展来源之外的重定向")
            }
        }))
        .build()
        .map_err(|error| {
            InstallerError::Source(format!("无法创建扩展下载客户端：{}", error.without_url()))
        })
}

/// 检查 GitHub 的一次性 CDN 跳转是否指向官方仓库的发布产物。
#[doc(hidden)]
pub fn official_cdn(url: &Url) -> bool {
    if url.scheme() != "https"
        || url.host_str() != Some(RELEASE_CDN)
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    let Some(mut segments) = url.path_segments() else {
        return false;
    };
    let Some(directory) = segments.next() else {
        return false;
    };
    let release_directory = directory == "github-production-release-asset"
        || directory
            .strip_prefix("github-production-release-asset-")
            .is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            });
    release_directory
        && segments.next() == Some(REPOSITORY_ID)
        && segments.next().is_some_and(|asset| !asset.is_empty())
        && segments.next().is_none()
}

fn fetch(client: &Client, url: &str, limit: u64) -> Result<Vec<u8>> {
    let response = client
        .get(url)
        .send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| {
            InstallerError::Source(format!(
                "读取官方扩展文件失败：{url}：{}",
                error.without_url()
            ))
        })?;
    if response.content_length().is_some_and(|size| size > limit) {
        return Err(InstallerError::Source(format!(
            "官方扩展文件超过 {limit} 字节：{url}"
        )));
    }
    let mut bytes = Vec::new();
    response
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| {
            // 响应体的底层错误可能带有 GitHub CDN 的签名 URL。
            InstallerError::Source(format!("读取官方扩展响应失败：{url}（{}）", error.kind()))
        })?;
    if bytes.len() as u64 > limit {
        return Err(InstallerError::Source(format!(
            "官方扩展文件超过 {limit} 字节：{url}"
        )));
    }
    Ok(bytes)
}

fn read_index(fetch: &mut impl FnMut(&str, u64) -> Result<Vec<u8>>) -> Result<Vec<StoreExtension>> {
    let bytes = fetch(INDEX_URL, INDEX_LIMIT)?;
    if bytes.len() as u64 > INDEX_LIMIT {
        return Err(InstallerError::InvalidIndex(format!(
            "官方扩展目录超过 {INDEX_LIMIT} 字节"
        )));
    }
    let mut index: StoreIndex = serde_json::from_slice(&bytes).map_err(|error| {
        InstallerError::InvalidIndex(format!("官方扩展目录不是有效的 JSON 目录：{error}"))
    })?;
    if index.schema_version != 1 {
        return Err(InstallerError::InvalidIndex(format!(
            "官方扩展目录版本 {} 不受支持",
            index.schema_version
        )));
    }

    let mut names = HashSet::new();
    for entry in &mut index.extensions {
        if !valid_name(&entry.name) || !names.insert(entry.name.as_str()) {
            return Err(InstallerError::InvalidIndex(format!(
                "官方目录中的扩展名无效或重复：{:?}",
                entry.name
            )));
        }
        if entry.label.trim().is_empty()
            || entry.label.len() > 256
            || entry.label.chars().any(char::is_control)
            || entry.versions.is_empty()
        {
            return Err(InstallerError::InvalidIndex(format!(
                "官方目录中扩展 {} 的标签或版本列表无效",
                entry.name
            )));
        }
        let mut versions = HashSet::new();
        for release in &mut entry.versions {
            validate_release(release, &entry.name)?;
            if !versions.insert(release.version.as_str()) {
                return Err(InstallerError::InvalidIndex(format!(
                    "官方目录中的扩展版本重复：{} {}",
                    entry.name, release.version
                )));
            }
            release.compatible = release.abi == ABI;
        }
    }
    Ok(index.extensions)
}

fn validate_release(release: &StoreVersion, name: &str) -> Result<()> {
    if !valid_version(&release.version) {
        return Err(InstallerError::InvalidIndex(format!(
            "扩展 {name} 的版本无效：{:?}",
            release.version
        )));
    }
    if !release
        .abi
        .strip_prefix("guyu:abi@")
        .is_some_and(valid_version)
    {
        return Err(InstallerError::InvalidIndex(format!(
            "扩展 {name} {} 的 ABI 无效：{:?}",
            release.version, release.abi
        )));
    }
    for (kind, artifact, limit) in [
        ("manifest", &release.manifest, MANIFEST_LIMIT),
        ("wasm", &release.wasm, WASM_LIMIT),
    ] {
        if !(1..=limit).contains(&artifact.size)
            || artifact.sha256.len() != 64
            || !artifact
                .sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(InstallerError::InvalidIndex(format!(
                "扩展 {name} {} 的 {kind} 元数据无效",
                release.version
            )));
        }
    }
    Ok(())
}

fn check_artifact(bytes: &[u8], artifact: &StoreArtifact, kind: &str) -> Result<()> {
    if bytes.len() as u64 != artifact.size {
        return Err(InstallerError::InvalidPackage(format!(
            "{kind}大小与官方目录不符：预期 {} 字节，收到 {} 字节",
            artifact.size,
            bytes.len()
        )));
    }
    if hex::encode(Sha256::digest(bytes)) != artifact.sha256 {
        return Err(InstallerError::InvalidPackage(format!(
            "{kind}的 SHA-256 与官方目录不符"
        )));
    }
    Ok(())
}

fn check_manifest(bytes: &[u8], release: &StoreVersion, name: &str) -> Result<ExtensionManifest> {
    check_artifact(bytes, &release.manifest, "扩展清单")?;
    let text = std::str::from_utf8(bytes).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展 {name} 的清单不是 UTF-8：{error}"))
    })?;
    let manifest = ExtensionManifest::parse(text).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展 {name} 的清单无效：{error}"))
    })?;
    if manifest.declaration.name != name || manifest.declaration.abi != release.abi {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展清单中的名称或 ABI 与官方目录不符：{name}"
        )));
    }
    Ok(manifest)
}

fn staging_root(root: &Path) -> Result<PathBuf> {
    fs::create_dir_all(root).map_err(|error| storage_error("创建扩展目录失败", root, error))?;
    let staging_root = root.join(STAGING_NAME);
    match fs::create_dir(&staging_root) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&staging_root)
                .map_err(|error| storage_error("检查扩展暂存目录失败", &staging_root, error))?;
            if !metadata.file_type().is_dir() {
                return Err(InstallerError::Storage(format!(
                    "扩展暂存路径不是目录：{}",
                    staging_root.display()
                )));
            }
        }
        Err(error) => return Err(storage_error("创建扩展暂存目录失败", &staging_root, error)),
    }
    Ok(staging_root)
}

fn check_conflicts(root: &Path, manifest: &ExtensionManifest, skip: Option<&Path>) -> Result<()> {
    let installed = load_manifests(root).map_err(|error| {
        InstallerError::Storage(format!("检查现有扩展失败，请先修复扩展目录：{error:#}"))
    })?;
    for existing in installed {
        if skip.is_some_and(|skip| existing.component_path.starts_with(skip)) {
            continue;
        }
        if existing.manifest.declaration.name == manifest.declaration.name {
            return Err(InstallerError::AlreadyInstalled(format!(
                "扩展 {} 已安装",
                manifest.declaration.name
            )));
        }
        if manifest.default && existing.manifest.default && existing.manifest.kind == manifest.kind
        {
            return Err(InstallerError::AlreadyInstalled(format!(
                "同种类的默认扩展 {} 已安装",
                existing.manifest.declaration.name
            )));
        }
    }
    Ok(())
}

fn write_journal(
    staging_root: &Path,
    journal_path: &Path,
    journal: &ActivationJournal,
) -> Result<()> {
    let bytes = serde_json::to_vec(journal)
        .map_err(|error| InstallerError::Storage(format!("扩展激活日志序列化失败：{error}")))?;
    let temporary = staging_root.join(format!(
        ".{JOURNAL_PREFIX}{}.{:016x}.tmp",
        journal.name,
        fastrand::u64(..)
    ));
    write_artifact(&temporary, &bytes)?;
    fs::rename(&temporary, journal_path).map_err(|error| {
        if let Err(cleanup_error) = fs::remove_file(&temporary) {
            tracing::warn!(
                "清理扩展激活日志临时文件失败 {}：{cleanup_error}",
                temporary.display()
            );
        }
        storage_error("写入扩展激活日志失败", journal_path, error)
    })?;
    sync_directory(staging_root)
        .map_err(|error| storage_error("同步扩展暂存目录失败", staging_root, error))
}

/// 激活日志里的目录名只能是暂存区下的一层普通名字，防止坏日志把恢复引到别处。
fn valid_staging_entry(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\'])
        && !name.starts_with('.')
}

fn read_journal(path: &Path) -> Result<ActivationJournal> {
    let bytes = read_limited(path, MANIFEST_LIMIT)?;
    serde_json::from_slice(&bytes).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展激活日志 {} 无效：{error}", path.display()))
    })
}

fn remove_journal(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage_error("删除扩展激活日志失败", path, error)),
    }
}

fn read_limited(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|error| storage_error("读取扩展文件失败", path, error))?;
    if bytes.len() as u64 > limit {
        return Err(InstallerError::InvalidPackage(format!(
            "扩展文件超过 {limit} 字节：{}",
            path.display()
        )));
    }
    Ok(bytes)
}

fn write_artifact(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file =
        File::create_new(path).map_err(|error| storage_error("创建暂存文件失败", path, error))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| storage_error("持久化扩展文件失败", path, error))
}

fn cleanup_staged(path: &Path) {
    if let Err(error) = fs::remove_dir_all(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!("清理扩展暂存包失败 {}：{error}", path.display());
    }
}

fn remove_path(path: &Path) -> Result<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage_error("删除扩展暂存目录失败", path, error)),
    }
}

fn remove_any(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_dir() => remove_path(path),
        Ok(_) => match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(storage_error("删除扩展路径失败", path, error)),
        },
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage_error("检查扩展路径失败", path, error)),
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

fn storage_error(operation: &str, path: &Path, error: io::Error) -> InstallerError {
    InstallerError::Storage(format!("{operation} {}：{error}", path.display()))
}

//! 官方扩展目录及仅新增的安装服务。控制台或 CLI 可查询固定目录，并请求安装其中的版本。
//! 宿主目录扫描在重启时发现安装结果。安装只验证组件及其 ABI，不执行组件或授予能力。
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
    path::Path,
    sync::Mutex,
    time::Duration,
};

use guyu_core::{ABI, ExtensionManifest};
use reqwest::{blocking::Client, redirect::Policy};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::{Config, extension::validate_component, load_manifests};

const RELEASE_BASE: &str = "https://github.com/Jixiangup/guyu/releases/download";
const INDEX_URL: &str =
    "https://github.com/Jixiangup/guyu/releases/download/extension-store-v1/index.json";
const RELEASE_CDN: &str = "release-assets.githubusercontent.com";
const REPOSITORY_ID: &str = "1484609036";
const INDEX_LIMIT: u64 = 256 * 1024;
const MANIFEST_LIMIT: u64 = 64 * 1024;
const WASM_LIMIT: u64 = 32 * 1024 * 1024;
const STAGING_NAME: &str = ".guyu-install-staging";
const MANIFEST_NAME: &str = "manifest.yaml";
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoreIndex {
    schema_version: u64,
    extensions: Vec<StoreExtension>,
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
/// 封装目录通过同一文件系统上的原子操作发布，宿主重启后才加载。
///
/// # Errors
/// 请求必须命中官方目录并通过版本兼容性、完整性、清单、组件和本地冲突检查。
/// 这些检查失败时不会发布。若发布成功后的目录同步报错，错误会说明已发布。
pub fn install(config: &Config, name: &str, version: &str) -> Result<InstallResult> {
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
    mut fetch: impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> Result<InstallResult> {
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

    let root = &config.extensions_dir;
    let destination = root.join(name);
    require_missing(&destination)?;
    let manifest_url = format!("{RELEASE_BASE}/v{version}/{name}.manifest.yaml");
    let wasm_url = format!("{RELEASE_BASE}/v{version}/{name}.wasm");
    let manifest_bytes = fetch(&manifest_url, release.manifest.size)?;
    check_artifact(&manifest_bytes, &release.manifest, "扩展清单")?;
    let wasm_bytes = fetch(&wasm_url, release.wasm.size)?;
    check_artifact(&wasm_bytes, &release.wasm, "WASM 组件")?;

    stage_and_publish(
        root,
        &destination,
        name,
        release,
        &manifest_bytes,
        &wasm_bytes,
    )?;
    Ok(InstallResult {
        name: name.to_owned(),
        version: version.to_owned(),
        restart_required: true,
    })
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

fn require_missing(destination: &Path) -> Result<()> {
    match fs::symlink_metadata(destination) {
        Ok(_) => Err(InstallerError::AlreadyInstalled(format!(
            "扩展安装路径已存在：{}",
            destination.display()
        ))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(storage_error("检查扩展安装路径失败", destination, error)),
    }
}

fn stage_and_publish(
    root: &Path,
    destination: &Path,
    name: &str,
    release: &StoreVersion,
    manifest_bytes: &[u8],
    wasm_bytes: &[u8],
) -> Result<()> {
    fs::create_dir_all(root).map_err(|error| storage_error("创建扩展目录失败", root, error))?;
    let staging_root = root.join(STAGING_NAME);
    match fs::create_dir(&staging_root) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            let metadata = fs::symlink_metadata(&staging_root)
                .map_err(|error| storage_error("检查扩展暂存目录失败", &staging_root, error))?;
            if !metadata.is_dir() {
                return Err(InstallerError::Storage(format!(
                    "扩展暂存路径不是目录：{}",
                    staging_root.display()
                )));
            }
        }
        Err(error) => return Err(storage_error("创建扩展暂存目录失败", &staging_root, error)),
    }

    // 扫描器只查看根目录的一层子目录，崩溃时不会加载遗留的暂存包。
    let staged = tempfile::Builder::new()
        .prefix("package-")
        .tempdir_in(&staging_root)
        .map_err(|error| storage_error("创建扩展暂存包失败", &staging_root, error))?;
    let manifest_path = staged.path().join(MANIFEST_NAME);
    let wasm_path = staged.path().join(format!("{name}.wasm"));
    write_artifact(&manifest_path, manifest_bytes)?;
    write_artifact(&wasm_path, wasm_bytes)?;
    let manifest = check_manifest(
        &read_staged(&manifest_path, release.manifest.size)?,
        release,
        name,
    )?;
    let staged_wasm = read_staged(&wasm_path, release.wasm.size)?;
    check_artifact(&staged_wasm, &release.wasm, "暂存 WASM 组件")?;
    validate_component(&staged_wasm).map_err(|error| {
        InstallerError::InvalidPackage(format!("扩展 {name} 的组件或 ABI 无效：{error:#}"))
    })?;
    sync_directory(staged.path())
        .map_err(|error| storage_error("同步暂存包目录失败", staged.path(), error))?;

    // 进程内串行检查启动时的约束，文件系统的独占重命名仍负责拒绝覆盖。
    let _lock = PUBLISH_LOCK
        .lock()
        .map_err(|_| InstallerError::Storage("无法锁定扩展发布操作".into()))?;
    require_missing(destination)?;
    check_conflicts(root, &manifest)?;
    atomic_publish(staged.path(), destination).map_err(|error| {
        if matches!(
            error.kind(),
            io::ErrorKind::AlreadyExists | io::ErrorKind::DirectoryNotEmpty
        ) {
            InstallerError::AlreadyInstalled(format!(
                "扩展安装路径已存在：{}",
                destination.display()
            ))
        } else {
            storage_error("原子发布扩展失败", destination, error)
        }
    })?;
    sync_directory(root).map_err(|error| {
        storage_error("扩展已发布但无法同步安装目录，请核查安装结果", root, error)
    })?;
    Ok(())
}

fn check_conflicts(root: &Path, manifest: &ExtensionManifest) -> Result<()> {
    let installed = load_manifests(root).map_err(|error| {
        InstallerError::Storage(format!("检查现有扩展失败，请先修复扩展目录：{error:#}"))
    })?;
    for existing in installed {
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

fn read_staged(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|error| storage_error("读取暂存文件失败", path, error))?;
    Ok(bytes)
}

fn write_artifact(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file =
        File::create_new(path).map_err(|error| storage_error("创建暂存文件失败", path, error))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(|error| storage_error("持久化扩展文件失败", path, error))
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn atomic_publish(source: &Path, destination: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, source, CWD, destination, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn atomic_publish(source: &Path, destination: &Path) -> io::Result<()> {
    // Windows 的 std::fs::rename 不会覆盖任何已存在的目录。
    fs::rename(source, destination)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn atomic_publish(_: &Path, _: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "当前平台没有独占目录重命名实现",
    ))
}

fn storage_error(operation: &str, path: &Path, error: io::Error) -> InstallerError {
    InstallerError::Storage(format!("{operation} {}：{error}", path.display()))
}

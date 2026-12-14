//! 官方目录、组件验证和安装发布的集成测试。

use std::{collections::HashMap, fs, sync::Arc};

use anyhow::Result;
use guyu_core::ABI;
use guyu_host::{
    Config, ExtensionRegistry, State,
    installer::{InstallerError, install_with_fetch, official_cdn, recover_pending_publications},
    load_manifests,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::Url;

const NAME: &str = "search-fixture";
const VERSION: &str = "0.1.0";
const BASE: &str = "https://github.com/Jixiangup/guyu/releases/download";
const INDEX: &str =
    "https://github.com/Jixiangup/guyu/releases/download/extension-store-v1/index.json";
const COMPONENT: &str = include_str!("fixtures/extension-http.wat");

struct Fixture {
    index: Value,
    manifest: Vec<u8>,
    component: Vec<u8>,
}

impl Fixture {
    fn new() -> Result<Self> {
        Self::with_component(COMPONENT)
    }

    fn with_component(component: &str) -> Result<Self> {
        let component = wat::parse_str(component)?;
        let manifest = manifest(NAME, false);
        let index = json!({
            "schema_version": 1,
            "extensions": [{
                "name": NAME,
                "label": "测试搜索扩展",
                "versions": [{
                    "version": VERSION,
                    "abi": ABI,
                    "manifest": artifact(&manifest),
                    "wasm": artifact(&component),
                }],
            }],
        });
        Ok(Self {
            index,
            manifest,
            component,
        })
    }

    fn fetch(&self, url: &str, limit: u64) -> Result<Vec<u8>, InstallerError> {
        if url == INDEX {
            assert_eq!(limit, 256 * 1024);
            return serde_json::to_vec(&self.index)
                .map_err(|error| InstallerError::Source(error.to_string()));
        }
        if url == format!("{BASE}/v{VERSION}/{NAME}.manifest.yaml") {
            return Ok(self.manifest.clone());
        }
        if url == format!("{BASE}/v{VERSION}/{NAME}.wasm") {
            return Ok(self.component.clone());
        }
        Err(InstallerError::Source(format!("意外的请求：{url}")))
    }
}

fn manifest(name: &str, default: bool) -> Vec<u8> {
    format!(
        "name: {name}\nlabel: 测试搜索扩展\nkind: search\nabi: {ABI}\ninput: query\noutput: candidates\ndefault: {default}\n"
    )
    .into_bytes()
}

fn artifact(bytes: &[u8]) -> Value {
    json!({"size": bytes.len(), "sha256": hex::encode(Sha256::digest(bytes))})
}

fn config(temporary: &tempfile::TempDir) -> Result<Config> {
    Ok(Config::from_envs(HashMap::from([(
        "EXTENSIONS_DIR".into(),
        temporary
            .path()
            .join("extensions")
            .to_string_lossy()
            .into_owned(),
    )]))?)
}

#[test]
fn publishes_raw_files_loadable_by_existing_registry() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let fixture = Fixture::new()?;
    let mut requests = Vec::new();
    let outcome = install_with_fetch(&config, NAME, VERSION, |url, limit| {
        requests.push((url.to_owned(), limit));
        fixture.fetch(url, limit)
    })?;

    assert_eq!(outcome.name, NAME);
    assert_eq!(outcome.version, VERSION);
    assert_eq!(
        requests,
        vec![
            (INDEX.to_owned(), 256 * 1024),
            (
                format!("{BASE}/v{VERSION}/{NAME}.manifest.yaml"),
                fixture.manifest.len() as u64
            ),
            (
                format!("{BASE}/v{VERSION}/{NAME}.wasm"),
                fixture.component.len() as u64
            ),
        ]
    );
    let installed = config.extensions_dir.join(NAME);
    assert_eq!(fs::read(installed.join("manifest.yaml"))?, fixture.manifest);
    assert_eq!(
        fs::read(installed.join(format!("{NAME}.wasm")))?,
        fixture.component
    );
    let state = Arc::new(State::open_in_memory()?);
    assert!(state.grants_for(NAME)?.is_empty());
    let registry = ExtensionRegistry::load(&config, state)?;
    assert_eq!(registry.snapshot().count(), 1);
    assert!(registry.snapshot().get(NAME).is_some());
    Ok(())
}

#[test]
fn validates_component_abi_without_running_start_code() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    // Windows 签出下的 .wat 是 CRLF，注入点按 LF 匹配，先统一行尾。
    // 启动函数必须放在 import 之后（WAT 要求 import 先于定义），所以插在模块尾部。
    let component = COMPONENT.replace("\r\n", "\n").replacen(
        "    (@producers\n      (processed-by \"wit-component\"",
        "    (func $startup unreachable)\n    (start $startup)\n    (@producers\n      (processed-by \"wit-component\"",
        1,
    );
    assert_ne!(component, COMPONENT, "夹具应包含会触发 trap 的启动函数");
    let fixture = Fixture::with_component(&component)?;
    let outcome = install_with_fetch(&config, NAME, VERSION, |url, limit| {
        fixture.fetch(url, limit)
    })?;
    let state = Arc::new(State::open_in_memory()?);
    assert!(ExtensionRegistry::load(&config, state).is_err());
    Ok(())
}

#[test]
fn invalid_selection_is_rejected_before_any_fetch() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    for (name, version) in [
        ("../search", VERSION),
        ("search%2fpansou", VERSION),
        ("search--pansou", VERSION),
        ("con", VERSION),
        (NAME, "v0.1.0"),
        (NAME, "00.1.0"),
        (NAME, "0.1.0/../bad"),
        (NAME, "0.1.0+1"),
    ] {
        let result = install_with_fetch(&config, name, version, |_, _| {
            panic!("无效请求不应触发下载")
        });
        assert!(matches!(result, Err(InstallerError::InvalidSelection(_))));
    }
    assert!(!config.extensions_dir.exists());
    Ok(())
}

#[test]
fn missing_and_incompatible_versions_do_not_request_assets() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let mut fixture = Fixture::new()?;
    fixture.index["extensions"][0]["versions"][0]["abi"] = json!("guyu:abi@9.8.7");
    for version in [VERSION, "0.9.0"] {
        let error = install_with_fetch(&config, NAME, version, |url, limit| {
            assert_eq!(url, INDEX);
            fixture.fetch(url, limit)
        });
        match version {
            VERSION => assert!(matches!(error, Err(InstallerError::Incompatible(_)))),
            _ => assert!(matches!(error, Err(InstallerError::NotFound(_)))),
        }
    }
    assert!(!config.extensions_dir.exists());
    Ok(())
}

#[test]
fn invalid_catalog_entries_reject_the_whole_index() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let mut fixture = Fixture::new()?;
    let good = fixture.index.clone();
    let mut changes = Vec::new();
    for (key, value) in [
        ("size", json!(0)),
        ("size", json!(32 * 1024 * 1024 + 1)),
        ("sha256", json!("no-checksum")),
        ("sha256", json!("A".repeat(64))),
        ("url", json!("https://example.test/not-official")),
    ] {
        let mut invalid = good.clone();
        invalid["extensions"][0]["versions"][0]["wasm"][key] = value;
        changes.push(invalid);
    }
    let mut duplicate = good.clone();
    duplicate["extensions"] = json!([good["extensions"][0], good["extensions"][0]]);
    changes.push(duplicate);
    let mut duplicate = good.clone();
    let selected = &good["extensions"][0]["versions"][0];
    duplicate["extensions"][0]["versions"] = json!([selected, selected]);
    changes.push(duplicate);
    let mut newer = good;
    newer["schema_version"] = json!(2);
    changes.push(newer);
    for index in changes {
        fixture.index = index;
        let result = install_with_fetch(&config, NAME, VERSION, |url, limit| {
            assert_eq!(url, INDEX);
            fixture.fetch(url, limit)
        });
        assert!(matches!(result, Err(InstallerError::InvalidIndex(_))));
    }
    assert!(!config.extensions_dir.exists());
    Ok(())
}

#[test]
fn size_digest_manifest_and_component_failures_do_not_publish() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let mut truncated = Fixture::new()?;
    assert!(truncated.component.pop().is_some());
    let mut tampered = Fixture::new()?;
    let first = tampered
        .component
        .first_mut()
        .ok_or_else(|| anyhow::anyhow!("组件没有头部"))?;
    *first ^= 1;
    let mut wrong_name = Fixture::new()?;
    wrong_name.manifest = manifest("different-fixture", false);
    wrong_name.index["extensions"][0]["versions"][0]["manifest"] = artifact(&wrong_name.manifest);
    let wrong_abi = Fixture::with_component("(component)")?;
    let core_module = Fixture::with_component("(module)")?;
    for fixture in [truncated, tampered, wrong_name, wrong_abi, core_module] {
        let error = install_with_fetch(&config, NAME, VERSION, |url, limit| {
            fixture.fetch(url, limit)
        });
        assert!(
            matches!(error, Err(InstallerError::InvalidPackage(_))),
            "{error:?}"
        );
        assert!(!config.extensions_dir.join(NAME).exists());
        assert!(load_manifests(&config.extensions_dir)?.is_empty());
    }
    Ok(())
}

#[test]
fn incomplete_staging_is_invisible_and_conflicting_destination_is_preserved() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let fixture = Fixture::new()?;
    let crashed = config
        .extensions_dir
        .join(".guyu-install-staging/package-crashed");
    fs::create_dir_all(&crashed)?;
    fs::write(crashed.join("manifest.yaml"), b"WRONG MANIFEST")?;
    fs::write(crashed.join("fixture.wasm"), b"WRONG WASM")?;
    assert!(load_manifests(&config.extensions_dir)?.is_empty());

    let destination = config.extensions_dir.join(NAME);
    let error = install_with_fetch(&config, NAME, VERSION, |url, limit| {
        if url.ends_with(".wasm") {
            fs::create_dir(&destination)
                .map_err(|error| InstallerError::Storage(error.to_string()))?;
        }
        fixture.fetch(url, limit)
    });
    assert!(matches!(error, Err(InstallerError::AlreadyInstalled(_))));
    assert_eq!(fs::read_dir(destination)?.count(), 0);
    assert!(crashed.join("manifest.yaml").exists());
    Ok(())
}

#[test]
fn rejects_duplicate_declared_name_in_a_different_directory() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let fixture = Fixture::new()?;
    let existing = config.extensions_dir.join("custom-directory");
    fs::create_dir_all(&existing)?;
    fs::write(existing.join("manifest.yaml"), &fixture.manifest)?;
    fs::write(existing.join("fixture.wasm"), &fixture.component)?;
    let error = install_with_fetch(&config, NAME, VERSION, |url, limit| {
        fixture.fetch(url, limit)
    });
    assert!(matches!(error, Err(InstallerError::AlreadyInstalled(_))));
    assert_eq!(fs::read(existing.join("fixture.wasm"))?, fixture.component);
    assert!(!config.extensions_dir.join(NAME).exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn rejects_a_symlink_in_the_install_or_staging_path() -> Result<()> {
    use std::os::unix::fs::symlink;

    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let fixture = Fixture::new()?;
    let elsewhere = temporary.path().join("elsewhere");
    fs::create_dir_all(&config.extensions_dir)?;
    symlink(
        temporary.path().join("missing"),
        config.extensions_dir.join(NAME),
    )?;
    let error = install_with_fetch(&config, NAME, VERSION, |url, limit| {
        fixture.fetch(url, limit)
    });
    assert!(matches!(error, Err(InstallerError::AlreadyInstalled(_))));
    let other_temporary = tempfile::tempdir()?;
    let mut staging_config = config.clone();
    staging_config.extensions_dir = other_temporary.path().join("extensions");
    fs::create_dir(&staging_config.extensions_dir)?;
    fs::create_dir(&elsewhere)?;
    symlink(
        &elsewhere,
        staging_config.extensions_dir.join(".guyu-install-staging"),
    )?;
    let error = install_with_fetch(&staging_config, NAME, VERSION, |url, limit| {
        fixture.fetch(url, limit)
    });
    assert!(matches!(error, Err(InstallerError::Storage(_))));
    assert_eq!(fs::read_dir(elsewhere)?.count(), 0);
    Ok(())
}

#[test]
fn only_https_release_asset_paths_for_the_official_repository_are_allowed() -> Result<()> {
    let accepted = Url::parse(
        "https://release-assets.githubusercontent.com/github-production-release-asset/1484609036/1234-abcd?download=1",
    )?;
    assert!(official_cdn(&accepted));
    let accepted = Url::parse(
        "https://release-assets.githubusercontent.com/github-production-release-asset-2e65be/1484609036/1234-abcd",
    )?;
    assert!(official_cdn(&accepted));
    for url in [
        "http://release-assets.githubusercontent.com/github-production-release-asset/1484609036/asset",
        "https://release-assets.githubusercontent.com:8443/github-production-release-asset/1484609036/asset",
        "https://release-assets.githubusercontent.com.evil.test/github-production-release-asset/1484609036/asset",
        "https://user@release-assets.githubusercontent.com/github-production-release-asset/1484609036/asset",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1234567/asset",
        "https://release-assets.githubusercontent.com/github-production-release-asset/1484609036/asset/extra",
        "https://github.com/elsewhere/repo/releases/download/v0.1.0/package.wasm",
    ] {
        assert!(!official_cdn(&Url::parse(url)?), "{url}");
    }
    Ok(())
}

#[test]
fn recovery_rolls_back_publish_that_was_not_confirmed() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let fixture = Fixture::new()?;
    install_with_fetch(&config, NAME, VERSION, |url, limit| {
        fixture.fetch(url, limit)
    })?;

    let state = Arc::new(State::open_in_memory()?);
    let registry = ExtensionRegistry::load(&config, state)?;
    let previous_hash = registry
        .snapshot()
        .get(NAME)
        .expect("初始安装应加载")
        .content_hash
        .clone();
    let destination = config.extensions_dir.join(NAME);
    let previous_manifest = fs::read(destination.join("manifest.yaml"))?;

    // 模拟进程在磁盘换位后、内存激活前崩溃：新包已在目标目录，旧包在备份，激活日志仍在。
    let staging = config.extensions_dir.join(".guyu-install-staging");
    fs::create_dir_all(staging.join("package-crashed"))?;
    fs::create_dir_all(staging.join("previous-crashed"))?;
    fs::rename(&destination, staging.join("previous-crashed"))?;
    fs::create_dir_all(&destination)?;
    fs::write(destination.join("manifest.yaml"), manifest(NAME, false))?;
    fs::write(
        destination.join(format!("{NAME}.wasm")),
        b"not the previous component",
    )?;
    fs::write(
        staging.join(format!("activate-{NAME}.json")),
        serde_json::to_vec(&json!({
            "name": NAME,
            "staged": "package-crashed",
            "previous": "previous-crashed",
        }))?,
    )?;

    // 真实启动顺序：先按激活日志恢复，再加载扩展。
    let recovered = recover_pending_publications(&config)?;
    assert_eq!(recovered, vec![NAME.to_owned()]);
    assert_eq!(
        fs::read(config.extensions_dir.join(NAME).join("manifest.yaml"))?,
        previous_manifest
    );
    assert!(!staging.join(format!("activate-{NAME}.json")).exists());
    let registry = ExtensionRegistry::load(&config, Arc::new(State::open_in_memory()?))?;
    let restored = registry.snapshot().get(NAME).expect("回滚后应仍是上一版");
    assert_eq!(restored.content_hash, previous_hash);
    Ok(())
}

#[test]
fn recovery_removes_unconfirmed_first_install() -> Result<()> {
    let temporary = tempfile::tempdir()?;
    let config = config(&temporary)?;
    let destination = config.extensions_dir.join(NAME);
    fs::create_dir_all(&destination)?;
    fs::write(destination.join("manifest.yaml"), manifest(NAME, false))?;
    fs::write(
        destination.join(format!("{NAME}.wasm")),
        b"unconfirmed component",
    )?;

    let staging = config.extensions_dir.join(".guyu-install-staging");
    fs::create_dir_all(staging.join("package-crashed"))?;
    fs::write(
        staging.join(format!("activate-{NAME}.json")),
        serde_json::to_vec(&json!({ "name": NAME, "staged": "package-crashed" }))?,
    )?;

    let recovered = recover_pending_publications(&config)?;
    assert_eq!(recovered, vec![NAME.to_owned()]);
    assert!(!destination.exists(), "首次安装未确认激活应回滚为未安装");
    assert!(!staging.join(format!("activate-{NAME}.json")).exists());
    let registry = ExtensionRegistry::load(&config, Arc::new(State::open_in_memory()?))?;
    assert!(registry.snapshot().get(NAME).is_none());
    Ok(())
}

//! 扩展热重载：预检、原子激活、旧调用版本隔离、冲突拒绝与磁盘恢复。

mod support;

use std::{collections::HashMap, sync::Arc, thread, time::Duration};

use anyhow::Result;
use guyu_api::CatalogVersion;
use guyu_core::{ABI, Grant, MediaKind, SearchQuery};
use guyu_host::{
    Config, ExtensionRegistry, State,
    extension::{CandidatePackage, PackageSource, PublishError},
};

const SLOW_A: &str = include_str!("fixtures/extension-slow-a.wat");
const FAST_B: &str = include_str!("fixtures/extension-fast-b.wat");
const BROKEN: &str = include_str!("fixtures/extension-broken.wat");

fn manifest(name: &str, default: bool) -> String {
    format!(
        "name: {name}\nlabel: 热重载测试扩展\nkind: search\nabi: {ABI}\ninput: query\noutput: candidates\ndefault: {default}\n"
    )
}

fn manifest_with(name: &str, extra: &str) -> String {
    format!(
        "name: {name}\nlabel: 热重载测试扩展\nkind: search\nabi: {ABI}\ninput: query\noutput: candidates\n{extra}"
    )
}

fn package(_name: &str, manifest: String, wasm: &str) -> CandidatePackage {
    CandidatePackage {
        manifest: manifest.into_bytes(),
        wasm: wasm.as_bytes().to_vec(),
        version: Some("0.1.0".into()),
        source: PackageSource::Local,
    }
}

fn config(directory: &tempfile::TempDir) -> Config {
    Config::from_envs(HashMap::from([(
        "EXTENSIONS_DIR".into(),
        directory
            .path()
            .join("extensions")
            .to_string_lossy()
            .into_owned(),
    )]))
    .expect("测试配置应有效")
}

fn registry_for(config: &Config, state: Arc<State>) -> ExtensionRegistry {
    ExtensionRegistry::load(config, state).expect("注册表应能加载")
}

fn query() -> SearchQuery {
    SearchQuery {
        title: "测试".into(),
        episode: Some(1),
        season: None,
        year: None,
        kind: MediaKind::Series,
        categories: Vec::new(),
        params: "{}".into(),
    }
}

fn rejected(error: PublishError) -> (&'static str, String) {
    match error {
        PublishError::Rejected { code, message } => (code.as_str(), message),
        other => panic!("预期预检拒绝，实际是 {other:?}"),
    }
}

#[test]
fn publishes_new_version_and_isolates_in_flight_calls() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);

    let initial = registry.snapshot();
    let old = registry.publish_local(
        package("search-hot", manifest("search-hot", true), SLOW_A),
        None,
    )?;
    assert!(old.changed);
    assert!(old.revision > initial.revision());

    let before = registry.snapshot();
    let old_extension = before.get("search-hot").expect("旧版本已激活");
    assert_eq!(old_extension.content_hash, old.content_hash);

    // 旧版本调用在后台执行：忙等后 trap，给发布新版本留出时间窗口。
    let started = std::time::Instant::now();
    let running = {
        let extension = old_extension.clone();
        thread::spawn(move || extension.call_search(query(), &[1]))
    };
    thread::sleep(Duration::from_millis(30));

    let fresh = registry.publish_local(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    assert!(fresh.changed);
    assert_eq!(fresh.revision, before.revision() + 1);

    let new_extension = registry.snapshot().get("search-hot").expect("新版本已激活");
    assert_ne!(new_extension.content_hash, old_extension.content_hash);
    // 两个固件都在 run 里 trap，区别只在慢速固件会先忙等：新调用若还在旧版本上，
    // 就会像旧调用一样卡住；这里断言它立刻返回错误，证明换的是新组件。
    let new_result = new_extension.call_search(query(), &[1]);
    assert!(
        new_result
            .as_ref()
            .is_err_and(|error| error.to_string().contains("调用失败")),
        "新版本应立即执行自己的存根：{new_result:?}"
    );
    let new_elapsed = started.elapsed();

    let old_result = running.join().expect("旧调用线程应正常结束");
    assert!(
        matches!(&old_result, Err(error) if error.to_string().contains("调用失败")),
        "旧调用应执行旧版本的 trap：{old_result:?}"
    );
    assert!(
        started.elapsed() > Duration::from_millis(50),
        "旧调用应受旧版本忙等影响，说明发布没有切换正在执行的调用"
    );
    assert!(new_elapsed < Duration::from_secs(5));

    // 相同内容重复发布：不重新加载、不递增修订号。
    let again = registry.publish_local(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    assert!(!again.changed);
    assert_eq!(again.revision, fresh.revision);
    Ok(())
}

#[test]
fn rejects_bad_component_abi_and_contract_changes() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);

    let (code, _) = rejected(
        registry
            .publish_local(
                package("search-hot", manifest("search-hot", true), BROKEN),
                None,
            )
            .expect_err("坏组件应被拒绝"),
    );
    assert_eq!(code, "invalid_package");
    assert!(registry.snapshot().get("search-hot").is_none());

    let mismatch = format!(
        "name: search-hot\nlabel: 测试\nkind: search\nabi: guyu:abi@9.9.9\ninput: query\noutput: candidates\n"
    );
    let (code, _) = rejected(
        registry
            .publish_local(package("search-hot", mismatch, FAST_B), None)
            .expect_err("ABI 不匹配应被拒绝"),
    );
    assert_eq!(code, "incompatible_abi");

    registry.publish_local(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    let contract_change = format!(
        "name: search-hot\nlabel: 测试\nkind: search\nabi: {ABI}\ninput: query\noutput: choice\n"
    );
    let (code, message) = rejected(
        registry
            .publish_local(package("search-hot", contract_change, FAST_B), None)
            .expect_err("端口变化应拒绝热切换"),
    );
    assert_eq!(code, "extension_contract_changed");
    assert!(message.contains("output"), "原因应指出变化字段：{message}");
    Ok(())
}

#[test]
fn rejects_duplicate_names_default_conflicts_and_bad_disk_packages() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);

    registry.publish_local(
        package("search-one", manifest("search-one", true), SLOW_A),
        None,
    )?;
    let (code, _) = rejected(
        registry
            .publish_local(
                package("search-two", manifest("search-two", true), FAST_B),
                None,
            )
            .expect_err("同种类默认扩展冲突应被拒绝"),
    );
    assert_eq!(code, "default_conflict");
    assert!(registry.snapshot().get("search-two").is_none());

    // 坏包不覆盖最后一个可用版本：磁盘与内存都仍是 search-one。
    let name = "search-one";
    let (code, _) = rejected(
        registry
            .publish_local(package(name, manifest(name, true), BROKEN), None)
            .expect_err("坏包应被拒绝"),
    );
    assert_eq!(code, "invalid_package");
    let active = registry.snapshot().get(name).expect("旧版本仍激活");
    assert!(directory.path().join("extensions").join(name).exists());
    assert_eq!(active.manifest.declaration.name, name);
    // 重载失败后旧版本仍可执行（坏包没有覆盖它）。
    let result = active.call_search(query(), &[1]);
    assert!(
        result
            .as_ref()
            .is_err_and(|error| error.to_string().contains("调用失败")),
        "旧版本应仍执行旧二进制：{result:?}"
    );
    Ok(())
}

#[test]
fn rejects_incompatible_saved_config_and_grants() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state.clone());

    let with_config = manifest_with(
        "search-hot",
        "config:\n  - { key: LIMIT, label: Limit, type: number }\n",
    );
    registry.publish_local(package("search-hot", with_config, FAST_B), None)?;

    // 保存值在新声明里仍是 number，但内容无法解析：必须明确拒绝，而不是静默迁移/清空。
    state.extension_settings_set(
        "search-hot",
        &HashMap::from([("LIMIT".into(), "abc".into())]),
    )?;
    let (code, message) = rejected(
        registry
            .publish_local(
                package("search-hot", manifest_with("search-hot", ""), FAST_B),
                None,
            )
            .expect_err("类型不匹配的保存配置应被拒绝"),
    );
    assert_eq!(code, "incompatible_config");
    assert!(message.contains("LIMIT"), "{message}");

    state.extension_settings_replace("search-hot", &HashMap::new())?;
    let with_host = manifest_with(
        "search-hot",
        "capabilities:\n  - { id: http.fetch, hosts: [a.example.test] }\n",
    );
    registry.publish_local(package("search-hot", with_host, FAST_B), None)?;
    state.grant_set(
        "search-hot",
        "http.fetch",
        &Grant {
            granted: true,
            hosts: vec!["a.example.test".into()],
        },
    )?;
    let other_host = manifest_with(
        "search-hot",
        "capabilities:\n  - { id: http.fetch, hosts: [b.example.test] }\n",
    );
    let (code, message) = rejected(
        registry
            .publish_local(package("search-hot", other_host, FAST_B), None)
            .expect_err("缩小的授权范围应收敛为明确错误"),
    );
    assert_eq!(code, "incompatible_grant");
    assert!(message.contains("a.example.test"), "{message}");
    Ok(())
}

#[test]
fn concurrent_publishes_serialize_and_restart_loads_last_version() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = Arc::new(registry_for(&config, state));

    let first = match registry.publish_local(
        package("search-hot", manifest("search-hot", true), SLOW_A),
        None,
    ) {
        Ok(result) => result,
        Err(error) => panic!("首次发布应成功：{error}"),
    };

    let mut handles = Vec::new();
    for wasm in [FAST_B, SLOW_A] {
        let registry = registry.clone();
        handles.push(thread::spawn(move || {
            registry.publish_local(
                package("search-hot", manifest("search-hot", true), wasm),
                None,
            )
        }));
    }
    for handle in handles {
        handle
            .join()
            .expect("发布线程不应 panic")
            .expect("并发发布应成功");
    }

    let active = registry.snapshot().get("search-hot").expect("仍有激活版本");
    assert!(first.revision < registry.snapshot().revision());
    assert!(
        active.content_hash == first.content_hash
            || active.content_hash
                == package("search-hot", manifest("search-hot", true), FAST_B).content_hash()
    );

    // 重启后从磁盘恢复，磁盘与内存的内容摘要一致。
    drop(registry);
    let reloaded = registry_for(&config, Arc::new(State::open_in_memory()?));
    let restored = reloaded.snapshot().get("search-hot").expect("重启后应加载");
    assert_eq!(restored.content_hash, active.content_hash);
    assert_eq!(restored.manifest.declaration.name, "search-hot");
    Ok(())
}

#[test]
fn reload_activates_package_written_by_build_script() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state.clone());

    // 模拟崩溃恢复/手动重试：磁盘上已有完整包，内存还是空的。
    let installed = directory.path().join("extensions").join("search-hot");
    std::fs::create_dir_all(&installed)?;
    std::fs::write(
        installed.join("manifest.yaml"),
        manifest("search-hot", true),
    )?;
    std::fs::write(installed.join("search-hot.wasm"), FAST_B)?;

    let result = registry.reload_from_disk(None)?;
    assert_eq!(result.extensions.len(), 1);
    assert!(result.extensions[0].changed);
    assert_eq!(
        registry
            .snapshot()
            .get("search-hot")
            .map(|extension| extension.content_hash.clone()),
        Some(result.extensions[0].content_hash.clone())
    );

    // 再次重载：内容一致，不产生变化、不递增修订号。
    let again = registry.reload_from_disk(None)?;
    assert!(again.extensions.is_empty());
    assert_eq!(again.revision, result.revision);
    Ok(())
}

#[test]
fn store_install_activates_immediately_and_duplicate_is_rejected() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);

    let outcome = registry.install_store_package(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    assert_eq!(outcome.name, "search-hot");
    assert_eq!(outcome.revision, registry.snapshot().revision());
    assert!(registry.snapshot().get("search-hot").is_some());

    let (code, _) = rejected(
        registry
            .install_store_package(
                package("search-hot", manifest("search-hot", true), SLOW_A),
                None,
            )
            .expect_err("商店安装不覆盖已激活版本"),
    );
    assert_eq!(code, "duplicate_extension");
    Ok(())
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

fn wait_for_revision(registry: &ExtensionRegistry, expected: u64) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        if registry.snapshot().revision() >= expected {
            return true;
        }
        thread::sleep(Duration::from_millis(100));
    }
    false
}

/// 开发监听本身是异步任务，但注册表内部的阻塞 HTTP 客户端必须在非异步上下文创建/销毁，
/// 否则 reqwest 的内部 runtime 会在 async 上下文里被 drop 而 panic。
#[test]
fn dev_watch_activates_marker_and_ignores_missing_files() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = Arc::new(registry_for(&config, state));
    let extensions = config.extensions_dir.clone();
    let runtime = tokio::runtime::Runtime::new()?;

    runtime.block_on(async {
        let watcher = guyu_host::devwatch::spawn(registry.clone(), extensions.clone());

        let installed = extensions.join("search-hot");
        std::fs::create_dir_all(&installed)?;
        let manifest_bytes = manifest("search-hot", true).into_bytes();
        std::fs::write(installed.join("manifest.yaml"), &manifest_bytes)?;
        std::fs::write(installed.join("search-hot.wasm"), SLOW_A)?;
        let marker = serde_json::json!({
            "manifest_sha256": sha256_hex(&manifest_bytes),
            "wasm_sha256": sha256_hex(SLOW_A.as_bytes()),
        });
        write_marker(&installed, &marker)?;

        assert!(
            wait_for_revision(&registry, 2),
            "开发监听应在标记完整后激活新包"
        );
        assert!(registry.snapshot().get("search-hot").is_some());

        // 标记摘要与文件不一致：不得激活，修订号不变，并记录可排查的错误。
        let bad_marker = serde_json::json!({
            "manifest_sha256": "00".repeat(32),
            "wasm_sha256": "00".repeat(32),
        });
        write_marker(&installed, &bad_marker)?;
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(registry.snapshot().revision(), 2);
        assert!(
            registry
                .last_watch_error()
                .is_some_and(|error| !error.is_empty()),
            "摘要不一致应记录开发监听错误"
        );

        // 删除标记（例如切回普通构建）不等于卸载。
        std::fs::remove_file(installed.join(".guyu-published"))?;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(registry.snapshot().get("search-hot").is_some());

        watcher.abort();
        Ok::<_, anyhow::Error>(())
    })?;

    drop(runtime);
    Ok(())
}

fn write_marker(installed: &std::path::Path, marker: &serde_json::Value) -> Result<()> {
    let temporary = installed.join(".guyu-published.tmp");
    std::fs::write(&temporary, serde_json::to_vec(marker)?)?;
    std::fs::rename(temporary, installed.join(".guyu-published"))?;
    Ok(())
}

#[test]
fn restart_uses_new_instance_id_and_restarts_revision_numbers() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);
    let first = registry.publish_local(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    let before_restart = registry.snapshot();
    assert_eq!(before_restart.revision(), 2);
    assert_eq!(first.revision, 2);
    assert_eq!(first.instance_id, before_restart.instance_id());

    drop(registry);
    let restarted = registry_for(&config, Arc::new(State::open_in_memory()?));
    let after_restart = restarted.snapshot();
    assert_ne!(after_restart.instance_id(), first.instance_id);
    // 重启后的修订号从 1 重新开始；跨进程比较必须带 instance_id。
    assert_eq!(after_restart.revision(), 1);
    assert_eq!(
        after_restart
            .get("search-hot")
            .map(|extension| extension.version.clone()),
        Some(Some("0.1.0".to_owned()))
    );
    Ok(())
}

#[test]
fn same_version_wasm_replacement_survives_restart() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);
    let first = registry.publish_local(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    let replaced = registry.publish_local(
        package("search-hot", manifest("search-hot", true), SLOW_A),
        None,
    )?;
    assert!(replaced.changed);
    assert_eq!(replaced.version.as_deref(), Some("0.1.0"));
    assert_ne!(replaced.content_hash, first.content_hash);
    assert_eq!(replaced.revision, first.revision + 1);
    let active_hash = registry
        .snapshot()
        .get("search-hot")
        .expect("替换后应有激活版本")
        .content_hash
        .clone();
    assert_eq!(active_hash, replaced.content_hash);

    drop(registry);
    let restarted = registry_for(&config, Arc::new(State::open_in_memory()?));
    let restored = restarted
        .snapshot()
        .get("search-hot")
        .expect("重启后应加载");
    assert_eq!(restored.content_hash, active_hash);
    assert_eq!(restored.version.as_deref(), Some("0.1.0"));
    Ok(())
}

#[test]
fn failed_publish_rolls_back_disk_and_restart_keeps_previous_version() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = registry_for(&config, state);
    let good = registry.publish_local(
        package("search-hot", manifest("search-hot", true), FAST_B),
        None,
    )?;
    let version = registry.snapshot().catalog_version();

    // 用旧目录版本发布不同内容：提交临界区内的前置检查必须拒绝，并回滚磁盘。
    let stale = CatalogVersion {
        instance_id: version.instance_id.clone(),
        revision: version.revision - 1,
    };
    let error = registry
        .publish_local(
            package("search-hot", manifest("search-hot", true), SLOW_A),
            Some(&stale),
        )
        .expect_err("过期目录版本应被拒绝");
    assert_eq!(error.code().as_str(), "extension_catalog_changed");
    assert_eq!(registry.snapshot().revision(), version.revision);

    // 当前进程仍使用上一版，磁盘也已回滚。
    let active = registry
        .snapshot()
        .get("search-hot")
        .expect("上一版应仍激活");
    assert_eq!(active.content_hash, good.content_hash);
    let reload = registry.reload_from_disk(None)?;
    assert!(reload.extensions.is_empty(), "磁盘不应残留被拒绝的新包");

    drop(registry);
    let restarted = registry_for(&config, Arc::new(State::open_in_memory()?));
    let restored = restarted
        .snapshot()
        .get("search-hot")
        .expect("重启后应加载上一版");
    assert_eq!(restored.content_hash, good.content_hash);
    Ok(())
}

#[test]
fn concurrent_publishes_with_same_expected_version_reject_the_loser() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let state = Arc::new(State::open_in_memory()?);
    let config = config(&directory);
    let registry = Arc::new(registry_for(&config, state));
    let expected = registry.snapshot().catalog_version();

    let mut handles = Vec::new();
    for wasm in [FAST_B, SLOW_A] {
        let registry = registry.clone();
        let expected = expected.clone();
        handles.push(thread::spawn(move || {
            registry.publish_local(
                package("search-hot", manifest("search-hot", true), wasm),
                Some(&expected),
            )
        }));
    }
    let outcomes: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().expect("发布线程不应 panic"))
        .collect();
    let successes = outcomes.iter().filter(|outcome| outcome.is_ok()).count();
    assert_eq!(successes, 1, "并发发布应只有一个成功：{outcomes:?}");
    let failure = outcomes
        .iter()
        .find_map(|outcome| outcome.as_ref().err())
        .expect("应有一个失败结果");
    assert_eq!(failure.code().as_str(), "extension_catalog_changed");

    // 磁盘与内存一致：重载没有变化，拒绝方的包没有留在磁盘上。
    let reload = registry.reload_from_disk(None)?;
    assert!(reload.extensions.is_empty());
    Ok(())
}

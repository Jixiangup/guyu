use std::collections::BTreeMap;

use guyu_core::{
    ArtifactKind, CapabilityRequest, ConfigValueType, Decision, EpisodeItem, ExtensionDeclaration,
    Grant, HostFact, ItemStatus, MediaKind, Profile, RunStatus, TaskDocument, TaskStepView,
    authorize, failed_episodes,
    kernel::{CAP_HTTP_FETCH, CAP_KV_SELF},
    merge_decisions, partial_message, resolve_config, run_status, summarize_items, validate_grant,
};
use serde_json::{Map, json};

fn declaration(yaml: &str) -> ExtensionDeclaration {
    ExtensionDeclaration::parse(yaml).expect("manifest 应能通过检查")
}

fn declarations(list: &[ExtensionDeclaration]) -> BTreeMap<String, ExtensionDeclaration> {
    list.iter()
        .map(|extension| (extension.name.clone(), extension.clone()))
        .collect()
}

#[test]
fn sftp_manifest_keeps_placeholder_out_of_resolved_config() {
    let manifest = declaration(
        r#"
name: publisher-sftp
label: SFTP 上传
abi: guyu:abi@0.1.0
input: local-files
output: library-files
needs: [staging-dir]
capabilities:
  - id: fs.stage.read
config:
  - key: host
    label: 主机
    description: SFTP 服务器的域名或 IP
    placeholder: 203.0.113.10
    type: string
    required: true
    group: 连接
  - key: port
    label: 端口
    placeholder: "22"
    type: number
    default: 22
    min: 1
    max: 65535
    group: 连接
  - key: private-key
    label: 私钥
    type: secret
    multiline: true
    required: true
actions:
  - id: test
    label: 测试连接
"#,
    );

    assert_eq!(manifest.input, ArtifactKind::LocalFiles);
    assert_eq!(manifest.needs, vec![HostFact::StagingDir]);
    assert_eq!(
        manifest.config[0].placeholder.as_deref(),
        Some("203.0.113.10")
    );
    assert_eq!(manifest.config[1].value_type, ConfigValueType::Number);

    let mut values = Map::new();
    values.insert("host".to_string(), json!("203.0.113.10"));
    values.insert("private-key".to_string(), json!("-----BEGIN"));

    let resolved = resolve_config(&manifest.config, &values).expect("配置应合法");
    assert_eq!(resolved["port"], 22);
    assert!(resolved.get("placeholder").is_none());
    assert!(!resolved.contains_key("label"));
}

#[test]
fn secret_cannot_have_a_default() {
    let error = ExtensionDeclaration::parse(
        r#"
name: publisher-sftp
label: SFTP 上传
abi: guyu:abi@0.1.0
input: local-files
output: library-files
config:
  - key: private-key
    label: 私钥
    type: secret
    default: secret
"#,
    )
    .expect_err("secret 不能有默认值");
    assert!(error.to_string().contains("不能有默认值"), "{error}");
}

#[test]
fn http_grant_can_narrow_but_not_widen() {
    let declared = [CapabilityRequest {
        id: CAP_HTTP_FETCH.to_string(),
        hosts: vec!["quark.cn".to_string()],
    }];
    let narrowed = Grant {
        granted: true,
        hosts: vec!["pan.quark.cn".to_string()],
    };
    validate_grant(&declared[0], &narrowed).expect("子域名是收窄");
    authorize(
        &declared,
        &BTreeMap::from([(CAP_HTTP_FETCH.to_string(), narrowed.clone())]),
        CAP_HTTP_FETCH,
        Some("pan.quark.cn"),
    )
    .expect("批准的域名可以访问");

    let widened = Grant {
        granted: true,
        hosts: vec!["example.com".to_string()],
    };
    let error = validate_grant(&declared[0], &widened).expect_err("不能放宽");
    assert!(error.to_string().contains("未申请"), "{error}");

    let denied = authorize(
        &declared,
        &BTreeMap::from([(CAP_HTTP_FETCH.to_string(), narrowed)]),
        CAP_HTTP_FETCH,
        Some("example.com"),
    )
    .expect_err("批准范围外的域名要拒绝");
    assert!(denied.to_string().contains("example.com"), "{denied}");

    let missing = authorize(&declared, &BTreeMap::new(), CAP_KV_SELF, None).expect_err("未申请");
    assert!(missing.to_string().contains("未申请"), "{missing}");
}

#[test]
fn remote_profile_rejects_quark_fed_to_openlist() {
    let installed = declarations(&[
        declaration(
            r#"
name: search-pansou
label: PanSou 搜索
abi: guyu:abi@0.1.0
input: query
output: candidates
"#,
        ),
        declaration(
            r#"
name: decider-user-choice
label: 等待选择
abi: guyu:abi@0.1.0
input: candidates
output: choice
"#,
        ),
        declaration(
            r#"
name: transfer-quark
label: 夸克转存
abi: guyu:abi@0.1.0
input: choice
output: remote-files
produces: quark
"#,
        ),
        declaration(
            r#"
name: downloader-openlist
label: OpenList 下载
abi: guyu:abi@0.1.0
input: remote-files
output: local-files
accepts: [openlist]
"#,
        ),
    ]);
    let profile = Profile::parse(
        r#"
name: 远程
steps:
  - search-pansou
  - decider-user-choice
  - transfer-quark
  - downloader-openlist
"#,
    )
    .expect("方案语法应合法");

    let error = profile.check(&installed).expect_err("格式对不上");
    let message = error.to_string();
    assert!(message.contains("quark"), "{message}");
    assert!(message.contains("openlist"), "{message}");
}

#[test]
fn matching_remote_format_and_search_merge_are_accepted() {
    let installed = declarations(&[
        declaration(
            r#"
name: search-pansou
label: PanSou 搜索
abi: guyu:abi@0.1.0
input: query
output: candidates
"#,
        ),
        declaration(
            r#"
name: search-other
label: 另一个搜索
abi: guyu:abi@0.1.0
input: query
output: candidates
"#,
        ),
        declaration(
            r#"
name: validator-pansou
label: 校验
abi: guyu:abi@0.1.0
input: candidates
output: candidates
"#,
        ),
        declaration(
            r#"
name: decider-user-choice
label: 等待选择
abi: guyu:abi@0.1.0
input: candidates
output: choice
"#,
        ),
        declaration(
            r#"
name: transfer-quark
label: 夸克转存
abi: guyu:abi@0.1.0
input: choice
output: remote-files
produces: openlist
"#,
        ),
        declaration(
            r#"
name: downloader-openlist
label: OpenList 下载
abi: guyu:abi@0.1.0
input: remote-files
output: local-files
accepts: [openlist]
"#,
        ),
    ]);
    let profile = Profile::parse(
        r#"
name: 远程
steps:
  - merge:
      - search-pansou
      - search-other
  - validator-pansou
  - decider-user-choice
  - transfer-quark
  - downloader-openlist
"#,
    )
    .unwrap();
    profile.check(&installed).expect("这条链应该接得上");

    let unmerged = Profile::parse(
        r#"
name: 远程
steps:
  - search-pansou
  - search-other
"#,
    )
    .unwrap();
    let error = unmerged
        .check(&installed)
        .expect_err("两个搜索必须写 merge");
    assert!(error.to_string().contains("candidates"), "{error}");
}

#[test]
fn partial_task_keeps_each_episode_error() {
    let items = vec![
        EpisodeItem {
            episode: 1,
            status: ItemStatus::Done,
            error: None,
        },
        EpisodeItem {
            episode: 2,
            status: ItemStatus::Done,
            error: None,
        },
        EpisodeItem {
            episode: 3,
            status: ItemStatus::Failed,
            error: Some("下载后大小不符".to_string()),
        },
        EpisodeItem {
            episode: 4,
            status: ItemStatus::Done,
            error: None,
        },
        EpisodeItem {
            episode: 5,
            status: ItemStatus::Done,
            error: None,
        },
    ];
    assert_eq!(summarize_items(&items), RunStatus::Partial);
    assert_eq!(
        run_status(guyu_core::ScheduleStatus::Done, &items),
        RunStatus::Partial
    );
    assert_eq!(
        run_status(guyu_core::ScheduleStatus::Parked, &[]),
        RunStatus::Parked
    );
    assert_eq!(failed_episodes(&items), vec![3]);
    assert_eq!(partial_message(&items), "4 集完成，第 3 集失败");

    let document = TaskDocument {
        id: "42".to_string(),
        media_id: None,
        title: "凡人修仙传".to_string(),
        episodes: vec![1, 2, 3, 4, 5],
        kind: MediaKind::Series,
        profile: "远程".to_string(),
        status: RunStatus::Partial,
        step: Some(TaskStepView {
            extension: "downloader-openlist".to_string(),
            label: "OpenList 下载".to_string(),
            index: 5,
            total: 6,
        }),
        progress: 80,
        message: Some(partial_message(&items)),
        items,
        error: None,
        created_at: 1,
        updated_at: 2,
    };
    let json = serde_json::to_value(&document).expect("任务应能序列化");
    assert_eq!(json["items"][2]["error"], "下载后大小不符");
    assert!(json.get("error").is_none());
    assert_eq!(json["status"], "partial");
}

#[test]
fn profile_accepts_direct_candidates_and_host_library_organization() {
    let installed = declarations(&[
        declaration(
            "name: choose
label: 选定
abi: guyu:abi@0.1.0
input: candidates
output: choice
",
        ),
        declaration(
            "name: store
label: 转存
abi: guyu:abi@0.1.0
input: choice
output: remote-files
produces: openlist
",
        ),
        declaration(
            "name: download
label: 下载
abi: guyu:abi@0.1.0
input: remote-files
output: local-files
accepts: [openlist]
",
        ),
        declaration(
            "name: notify
label: 通知
abi: guyu:abi@0.1.0
input: library-files
output: indexed
",
        ),
    ]);
    let profile = Profile::parse(
        "name: 直链
steps: [choose, store, download, notify]
",
    )
    .expect("方案应能解析");
    profile
        .check(&installed)
        .expect("直链可作为候选起点，宿主把下载产物整理后交给通知");
}

#[test]
fn merge_decisions_waits_when_anyone_waits_and_keeps_the_first_pick() {
    assert_eq!(
        merge_decisions(&[
            Decision::Pick("a".into()),
            Decision::AwaitUser,
            Decision::RejectAll("不要".into()),
        ]),
        Decision::AwaitUser
    );
    assert_eq!(
        merge_decisions(&[
            Decision::RejectAll("太小".into()),
            Decision::Pick("b".into()),
            Decision::Pick("c".into()),
        ]),
        Decision::Pick("b".into())
    );
    assert_eq!(
        merge_decisions(&[
            Decision::RejectAll("太小".into()),
            Decision::RejectAll("失效".into()),
        ]),
        Decision::RejectAll("太小；失效".into())
    );
}

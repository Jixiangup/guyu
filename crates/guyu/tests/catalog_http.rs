//! 扩展目录 HTTP 契约：实例号 + 修订号、完整快照 SSE、本地发布与重载。

mod support;

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    Router,
    http::{Method, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use guyu_api::CatalogVersion;
use guyu_client::Client;
use guyu_host::{
    Config, Engine, ExtensionRegistry, State,
    events::EventBus,
    http::{AppState, router},
};
use serde_json::{Value, json};
use support::{TOKEN, get, request, send};
use tempfile::TempDir;

const FAST_B: &str = include_str!("fixtures/extension-fast-b.wat");
const SLOW_A: &str = include_str!("fixtures/extension-slow-a.wat");
const INSTANCE_HEADER: &str = "x-guyu-catalog-instance";
const REVISION_HEADER: &str = "x-guyu-catalog-revision";

fn manifest(name: &str) -> String {
    format!(
        "name: {name}\nlabel: 目录接口测试\nkind: search\nabi: {}\ninput: query\noutput: candidates\ndefault: false\n",
        guyu_core::ABI
    )
}

struct Fixture {
    app: Router,
    _directory: TempDir,
}

async fn fixture() -> Fixture {
    tokio::task::spawn_blocking(|| {
        let directory = tempfile::tempdir()?;
        let config = Config::from_envs(HashMap::from([
            ("GUYU_API_KEY".into(), TOKEN.into()),
            (
                "EXTENSIONS_DIR".into(),
                directory
                    .path()
                    .join("extensions")
                    .to_string_lossy()
                    .into_owned(),
            ),
        ]))?;
        let state = Arc::new(State::open_in_memory()?);
        let registry = Arc::new(ExtensionRegistry::load(&config, state.clone())?);
        let engine = Arc::new(Engine::new(config, state.clone(), registry));
        let bus = Arc::new(EventBus::new(state, Default::default()));
        Ok::<_, anyhow::Error>(Fixture {
            app: router(AppState::new(engine, bus, Default::default())),
            _directory: directory,
        })
    })
    .await
    .expect("装配线程不应 panic")
    .expect("装配应成功")
}

fn publish_body(name: &str, wasm: &str) -> Value {
    json!({
        "manifest": manifest(name),
        "wasm": STANDARD.encode(wasm.as_bytes()),
        "version": "0.1.0",
    })
}

fn version_of(reply: &support::Reply) -> CatalogVersion {
    CatalogVersion {
        instance_id: reply.header(INSTANCE_HEADER).to_owned(),
        revision: reply
            .header(REVISION_HEADER)
            .parse()
            .expect("响应头里应有目录修订号"),
    }
}

fn version_query(version: &CatalogVersion) -> String {
    format!(
        "?instance={}&revision={}",
        version.instance_id, version.revision
    )
}

fn with_version_headers(
    request: axum::http::Request<axum::body::Body>,
    version: &CatalogVersion,
) -> axum::http::Request<axum::body::Body> {
    let (mut parts, body) = request.into_parts();
    parts.headers.insert(
        INSTANCE_HEADER,
        version.instance_id.parse().expect("实例号应是合法头值"),
    );
    parts.headers.insert(
        REVISION_HEADER,
        version
            .revision
            .to_string()
            .parse()
            .expect("修订号应是合法头值"),
    );
    axum::http::Request::from_parts(parts, body)
}

async fn publish(app: &Router, name: &str, wasm: &str) -> support::Reply {
    send(
        app,
        request(
            Method::POST,
            "/api/v1/extensions/publish",
            Some(TOKEN),
            Some(&publish_body(name, wasm)),
        ),
    )
    .await
}

async fn publish_at(
    app: &Router,
    name: &str,
    wasm: &str,
    version: &CatalogVersion,
) -> support::Reply {
    let request = with_version_headers(
        request(
            Method::POST,
            "/api/v1/extensions/publish",
            Some(TOKEN),
            Some(&publish_body(name, wasm)),
        ),
        version,
    );
    send(app, request).await
}

#[tokio::test]
async fn list_exposes_catalog_version_and_rejects_stale_queries() {
    let fixture = fixture().await;
    let app = &fixture.app;

    let listing = get(app, "/api/v1/extensions").await;
    assert_eq!(listing.status, StatusCode::OK);
    let version = version_of(&listing);
    assert_eq!(version.revision, 1);
    assert_eq!(listing.json()["instance_id"], version.instance_id);
    assert_eq!(listing.json()["revision"], 1);

    let current = get(
        app,
        &format!("/api/v1/extensions{}", version_query(&version)),
    )
    .await;
    assert_eq!(current.status, StatusCode::OK);

    let other_instance = CatalogVersion {
        instance_id: "ffffffffffffffff".into(),
        revision: version.revision,
    };
    let stale_instance = get(
        app,
        &format!("/api/v1/extensions{}", version_query(&other_instance)),
    )
    .await;
    assert_eq!(stale_instance.status, StatusCode::CONFLICT);
    assert_eq!(stale_instance.error_code(), "extension_catalog_changed");

    let stale_revision = get(
        app,
        &format!(
            "/api/v1/extensions?instance={}&revision=99",
            version.instance_id
        ),
    )
    .await;
    assert_eq!(stale_revision.status, StatusCode::CONFLICT);
    assert_eq!(
        stale_revision.json()["error"]["details"]["revision"],
        json!(1)
    );
    assert_eq!(
        stale_revision.json()["error"]["details"]["instance_id"],
        json!(version.instance_id)
    );

    // 实例号与修订号必须同时提供。
    let only_revision = get(app, "/api/v1/extensions?revision=1").await;
    assert_eq!(only_revision.status, StatusCode::BAD_REQUEST);
    assert_eq!(only_revision.error_code(), "invalid_field");
    let only_instance = get(
        app,
        &format!("/api/v1/extensions?instance={}", version.instance_id),
    )
    .await;
    assert_eq!(only_instance.status, StatusCode::BAD_REQUEST);

    let malformed = get(
        app,
        &format!(
            "/api/v1/extensions?instance={}&revision=abc",
            version.instance_id
        ),
    )
    .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.error_code(), "invalid_field");
}

#[tokio::test]
async fn publish_activates_and_increments_catalog_version() {
    let fixture = fixture().await;
    let app = &fixture.app;
    let initial = version_of(&get(app, "/api/v1/extensions").await);

    let unauthorized = send(
        app,
        request(
            Method::POST,
            "/api/v1/extensions/publish",
            None,
            Some(&publish_body("search-hot", FAST_B)),
        ),
    )
    .await;
    assert_eq!(unauthorized.status, StatusCode::UNAUTHORIZED);

    let created = publish(app, "search-hot", FAST_B).await;
    assert_eq!(created.status, StatusCode::CREATED);
    assert_eq!(
        created.header(header::LOCATION.as_str()),
        "/api/v1/extensions/search-hot"
    );
    let result = created.json();
    assert_eq!(result["name"], "search-hot");
    assert_eq!(result["changed"], true);
    assert_eq!(result["revision"], 2);
    assert!(result.get("activated").is_none());
    assert!(result.get("error").is_none());
    let after = version_of(&created);
    assert_eq!(after.instance_id, initial.instance_id);
    assert_eq!(after.revision, 2);
    assert_eq!(result["instance_id"], after.instance_id);

    let listing = get(app, "/api/v1/extensions").await;
    assert_eq!(version_of(&listing).revision, 2);
    assert_eq!(listing.json()["items"][0]["name"], "search-hot");

    let detail = get(
        app,
        &format!("/api/v1/extensions/search-hot{}", version_query(&after)),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(version_of(&detail).revision, 2);

    let stale_detail = get(
        app,
        &format!("/api/v1/extensions/search-hot{}", version_query(&initial)),
    )
    .await;
    assert_eq!(stale_detail.status, StatusCode::CONFLICT);
    assert_eq!(stale_detail.error_code(), "extension_catalog_changed");

    // 相同内容重复发布：修订号不变，明确告知没有重新加载。
    let repeated = publish_at(app, "search-hot", FAST_B, &after).await;
    assert_eq!(repeated.status, StatusCode::CREATED);
    assert_eq!(repeated.json()["changed"], false);
    assert_eq!(repeated.json()["revision"], 2);
}

#[tokio::test]
async fn publishing_same_version_replaces_wasm_without_changing_stored_version() {
    let fixture = fixture().await;
    let app = &fixture.app;

    let first = publish(app, "search-hot", FAST_B).await;
    assert_eq!(first.status, StatusCode::CREATED);
    let first_hash = first.json()["content_hash"]
        .as_str()
        .expect("结果应带内容摘要")
        .to_owned();
    assert_eq!(first.json()["version"], "0.1.0");

    let second = publish(app, "search-hot", SLOW_A).await;
    assert_eq!(second.status, StatusCode::CREATED);
    let second_version = version_of(&second);
    assert_eq!(second_version.revision, 3);
    assert_eq!(second.json()["version"], "0.1.0");
    assert_ne!(second.json()["content_hash"], json!(first_hash));

    let detail = get(
        app,
        &format!(
            "/api/v1/extensions/search-hot{}",
            version_query(&second_version)
        ),
    )
    .await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(version_of(&detail), second_version);

    // 磁盘与内存一致：重载没有需要激活的变化。
    let reload = send(
        app,
        request(Method::POST, "/api/v1/extensions/reload", Some(TOKEN), None),
    )
    .await;
    assert_eq!(reload.status, StatusCode::OK);
    assert_eq!(
        reload.json()["extensions"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(reload.json()["revision"], second_version.revision);
    assert_eq!(reload.json()["instance_id"], second_version.instance_id);
}

#[tokio::test]
async fn publish_rejections_keep_previous_catalog_version() {
    let fixture = fixture().await;
    let app = &fixture.app;
    let initial = version_of(&get(app, "/api/v1/extensions").await);

    let malformed_base64 = send(
        app,
        request(
            Method::POST,
            "/api/v1/extensions/publish",
            Some(TOKEN),
            Some(&json!({"manifest": manifest("search-hot"), "wasm": "不是 base64"})),
        ),
    )
    .await;
    assert_eq!(malformed_base64.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed_base64.error_code(), "invalid_field");

    let broken = publish(app, "search-hot", "(module)").await;
    assert_eq!(broken.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(broken.error_code(), "invalid_package");

    let wrong_abi = send(
        app,
        request(
            Method::POST,
            "/api/v1/extensions/publish",
            Some(TOKEN),
            Some(&json!({
                "manifest": "name: search-hot\nlabel: 测试\nkind: search\nabi: guyu:abi@9.9.9\ninput: query\noutput: candidates\n",
                "wasm": STANDARD.encode(FAST_B.as_bytes()),
            })),
        ),
    )
    .await;
    assert_eq!(wrong_abi.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(wrong_abi.error_code(), "incompatible_abi");

    assert!(get(app, "/api/v1/extensions/search-hot").await.status == StatusCode::NOT_FOUND);
    assert_eq!(version_of(&get(app, "/api/v1/extensions").await), initial);
}

#[tokio::test]
async fn reload_activates_package_already_written_to_disk() {
    let fixture = fixture().await;
    let app = &fixture.app;
    let installed = fixture
        ._directory
        .path()
        .join("extensions")
        .join("search-hot");
    std::fs::create_dir_all(&installed).expect("创建安装目录");
    std::fs::write(installed.join("manifest.yaml"), manifest("search-hot")).expect("写清单");
    std::fs::write(installed.join("search-hot.wasm"), SLOW_A).expect("写组件");

    let reloaded = send(
        app,
        request(Method::POST, "/api/v1/extensions/reload", Some(TOKEN), None),
    )
    .await;
    assert_eq!(reloaded.status, StatusCode::OK);
    let body = reloaded.json();
    assert_eq!(body["revision"], 2);
    assert_eq!(body["extensions"][0]["name"], "search-hot");
    assert!(body["extensions"][0].get("activated").is_none());

    let again = send(
        app,
        request(Method::POST, "/api/v1/extensions/reload", Some(TOKEN), None),
    )
    .await;
    assert_eq!(again.json()["extensions"].as_array().map(Vec::len), Some(0));
    assert_eq!(again.json()["revision"], 2);
}

#[tokio::test]
async fn write_requests_reject_stale_catalog_version_headers() {
    let fixture = fixture().await;
    let app = &fixture.app;
    let before = version_of(&publish(app, "search-hot", FAST_B).await);

    let stale = with_version_headers(
        request(
            Method::PATCH,
            "/api/v1/extensions/search-hot/config",
            Some(TOKEN),
            Some(&json!({})),
        ),
        &CatalogVersion {
            instance_id: before.instance_id.clone(),
            revision: before.revision - 1,
        },
    );
    let rejected = send(app, stale).await;
    assert_eq!(rejected.status, StatusCode::CONFLICT);
    assert_eq!(rejected.error_code(), "extension_catalog_changed");
    assert_eq!(
        rejected.json()["error"]["details"]["revision"],
        json!(before.revision)
    );

    let current = with_version_headers(
        request(
            Method::PATCH,
            "/api/v1/extensions/search-hot/config",
            Some(TOKEN),
            Some(&json!({})),
        ),
        &before,
    );
    let accepted = send(app, current).await;
    assert_eq!(accepted.status, StatusCode::OK);
    assert_eq!(version_of(&accepted), before);

    // 只带实例号、不带修订号是请求错误。
    let mut partial = request(
        Method::PATCH,
        "/api/v1/extensions/search-hot/config",
        Some(TOKEN),
        Some(&json!({})),
    );
    partial.headers_mut().insert(
        INSTANCE_HEADER,
        before.instance_id.parse().expect("合法头值"),
    );
    let malformed = send(app, partial).await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.error_code(), "invalid_field");
}

#[tokio::test]
async fn concurrent_publishes_with_same_expected_version_serialize() {
    let fixture = fixture().await;
    let app = &fixture.app;
    let initial = version_of(&get(app, "/api/v1/extensions").await);

    let (left, right) = tokio::join!(
        publish_at(app, "search-hot", FAST_B, &initial),
        publish_at(app, "search-hot", SLOW_A, &initial),
    );
    let statuses = [left.status, right.status];
    assert!(
        statuses.contains(&StatusCode::CREATED) && statuses.contains(&StatusCode::CONFLICT),
        "并发发布应一个成功、一个因目录版本变化被拒绝：{statuses:?}"
    );
    let winner = if left.status == StatusCode::CREATED {
        &left
    } else {
        &right
    };
    let winning_version = version_of(winner);
    assert_eq!(winning_version.revision, 2);

    // 目录、磁盘与内存保持一致：重载没有变化。
    let reload = send(
        app,
        request(Method::POST, "/api/v1/extensions/reload", Some(TOKEN), None),
    )
    .await;
    assert_eq!(reload.status, StatusCode::OK);
    assert_eq!(
        reload.json()["extensions"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(reload.json()["revision"], 2);
}

async fn serve(app: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定回环端口");
    let address = listener.local_addr().expect("本地地址");
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            panic!("测试服务异常退出:{error}");
        }
    });
    address.to_string()
}

#[tokio::test]
async fn catalog_sse_streams_full_snapshot_on_first_connect_and_every_change() {
    let fixture = fixture().await;
    let address = serve(fixture.app).await;
    let client = Client::new(&format!("http://{address}"), TOKEN).expect("客户端应创建");

    let mut subscription = client
        .subscribe_extension_catalog()
        .await
        .expect("目录订阅应建立");
    let first = tokio::time::timeout(Duration::from_secs(3), subscription.next())
        .await
        .expect("3 秒内应收到首帧")
        .expect("首帧应有效");
    assert_eq!(first.revision, 1);
    assert!(first.extensions.is_empty());
    let instance = first.instance_id.clone();

    let page = client
        .list_catalog_extensions(100, None, Some(&first.version()))
        .await
        .expect("按快照版本读取列表");
    assert_eq!(page.version(), first.version());

    client
        .publish_extension(
            &manifest("search-hot"),
            FAST_B.as_bytes(),
            Some("0.1.0"),
            None,
        )
        .await
        .expect("发布应成功");

    let second = tokio::time::timeout(Duration::from_secs(3), subscription.next())
        .await
        .expect("3 秒内应收到新快照")
        .expect("快照应有效");
    assert_eq!(second.instance_id, instance);
    assert_eq!(second.revision, 2);
    assert_eq!(second.extensions.len(), 1);
    assert_eq!(second.extensions[0].name, "search-hot");

    let page = client
        .list_catalog_extensions(100, None, Some(&second.version()))
        .await
        .expect("按新快照版本读取列表");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name, "search-hot");

    // 旧版本详情请求必须拒绝，避免控制台混合新旧状态。
    let stale = client
        .get_extension_at("search-hot", Some(&first.version()))
        .await;
    assert!(
        stale.as_ref().is_err_and(|error| matches!(
            error,
            guyu_client::ClientError::Http { status: 409, .. }
        )),
        "旧目录版本应 409：{stale:?}"
    );
}

#[tokio::test]
async fn catalog_instance_changes_after_restart_even_when_revision_repeats() {
    let first = fixture().await;
    let second = fixture().await;
    let first_version = version_of(&get(&first.app, "/api/v1/extensions").await);
    let second_version = version_of(&get(&second.app, "/api/v1/extensions").await);
    assert_eq!(first_version.revision, 1);
    assert_eq!(second_version.revision, 1);
    assert_ne!(first_version.instance_id, second_version.instance_id);

    // 新实例的 revision=1 不能被旧实例的 revision=1 当成同一份目录。
    let cross = get(
        &second.app,
        &format!("/api/v1/extensions{}", version_query(&first_version)),
    )
    .await;
    assert_eq!(cross.status, StatusCode::CONFLICT);
    assert_eq!(cross.error_code(), "extension_catalog_changed");
    assert_eq!(
        cross.json()["error"]["details"]["instance_id"],
        json!(second_version.instance_id)
    );
}

#[tokio::test]
async fn failed_publish_keeps_previous_catalog_version() {
    let fixture = fixture().await;
    let app = &fixture.app;
    let good = publish(app, "search-hot", FAST_B).await;
    assert_eq!(good.status, StatusCode::CREATED);

    // 目录冲突：携带过期版本发布不同内容，发布必须回滚并保持上一版。
    let stale = publish_at(
        app,
        "search-hot",
        SLOW_A,
        &CatalogVersion {
            instance_id: version_of(&good).instance_id,
            revision: 1,
        },
    )
    .await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.error_code(), "extension_catalog_changed");
    assert_eq!(
        stale.json()["error"]["details"]["revision"],
        json!(2),
        "发布冲突的 409 应带当前目录版本"
    );
    assert_eq!(
        stale.json()["error"]["details"]["instance_id"],
        json!(version_of(&good).instance_id)
    );

    let listing = get(app, "/api/v1/extensions").await;
    assert_eq!(version_of(&listing).revision, 2);
    // 目录、磁盘与内存一致：重载没有变化。
    let reload = send(
        app,
        request(Method::POST, "/api/v1/extensions/reload", Some(TOKEN), None),
    )
    .await;
    assert_eq!(
        reload.json()["extensions"].as_array().map(Vec::len),
        Some(0)
    );
}

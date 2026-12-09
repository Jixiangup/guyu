//! 扩展目录 HTTP 契约：修订号、目录 SSE、本地发布与重载。

mod support;

use std::{collections::HashMap, sync::Arc, time::Duration};

use axum::{
    Router,
    http::{Method, StatusCode, header},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use guyu_api::PublishExtensionResult;
use guyu_client::{CatalogEvent, Client};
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

fn revision_of(reply: &support::Reply) -> u64 {
    reply
        .header("x-guyu-catalog-revision")
        .parse()
        .expect("响应头里应有目录修订号")
}

#[tokio::test]
async fn list_exposes_revision_and_rejects_stale_queries() {
    let fixture = fixture().await;
    let app = &fixture.app;

    let listing = get(app, "/api/v1/extensions").await;
    assert_eq!(listing.status, StatusCode::OK);
    assert_eq!(listing.json()["revision"], 1);
    assert_eq!(revision_of(&listing), 1);

    let current = get(app, "/api/v1/extensions?revision=1").await;
    assert_eq!(current.status, StatusCode::OK);

    let stale = get(app, "/api/v1/extensions?revision=99").await;
    assert_eq!(stale.status, StatusCode::CONFLICT);
    assert_eq!(stale.error_code(), "extension_catalog_changed");
    assert_eq!(
        stale.json()["error"]["details"]["current_revision"],
        json!(1)
    );

    let malformed = get(app, "/api/v1/extensions?revision=abc").await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    assert_eq!(malformed.error_code(), "invalid_field");
}

#[tokio::test]
async fn publish_activates_extension_and_increments_revision() {
    let fixture = fixture().await;
    let app = &fixture.app;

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
    assert_eq!(result["activated"], true);
    assert_eq!(result["changed"], true);
    assert_eq!(result["revision"], 2);
    assert_eq!(revision_of(&created), 2);
    assert!(result["error"].is_null());

    let listing = get(app, "/api/v1/extensions").await;
    assert_eq!(listing.json()["revision"], 2);
    assert_eq!(listing.json()["items"][0]["name"], "search-hot");

    let detail = get(app, "/api/v1/extensions/search-hot?revision=2").await;
    assert_eq!(detail.status, StatusCode::OK);
    assert_eq!(revision_of(&detail), 2);

    let stale_detail = get(app, "/api/v1/extensions/search-hot?revision=1").await;
    assert_eq!(stale_detail.status, StatusCode::CONFLICT);
    assert_eq!(stale_detail.error_code(), "extension_catalog_changed");

    // 相同内容重复发布：修订号不变，明确告知没有重新加载。
    let repeated = publish(app, "search-hot", FAST_B).await;
    assert_eq!(repeated.status, StatusCode::CREATED);
    assert_eq!(repeated.json()["changed"], false);
    assert_eq!(repeated.json()["revision"], 2);
}

#[tokio::test]
async fn publish_rejections_keep_previous_revision_and_version() {
    let fixture = fixture().await;
    let app = &fixture.app;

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
    assert_eq!(get(app, "/api/v1/extensions").await.json()["revision"], 1);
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
    assert_eq!(body["extensions"][0]["activated"], true);

    let again = send(
        app,
        request(Method::POST, "/api/v1/extensions/reload", Some(TOKEN), None),
    )
    .await;
    assert_eq!(again.json()["extensions"].as_array().map(Vec::len), Some(0));
    assert_eq!(again.json()["revision"], 2);
}

#[tokio::test]
async fn write_requests_reject_stale_catalog_revision_header() {
    let fixture = fixture().await;
    let app = &fixture.app;
    publish(app, "search-hot", FAST_B).await;

    let mut stale = request(
        Method::PATCH,
        "/api/v1/extensions/search-hot/config",
        Some(TOKEN),
        Some(&json!({})),
    );
    stale
        .headers_mut()
        .insert("x-guyu-catalog-revision", "1".parse().expect("合法头值"));
    let rejected = send(app, stale).await;
    assert_eq!(rejected.status, StatusCode::CONFLICT);
    assert_eq!(rejected.error_code(), "extension_catalog_changed");
    assert_eq!(
        rejected.json()["error"]["details"]["current_revision"],
        json!(2)
    );

    let mut current = request(
        Method::PATCH,
        "/api/v1/extensions/search-hot/config",
        Some(TOKEN),
        Some(&json!({})),
    );
    current
        .headers_mut()
        .insert("x-guyu-catalog-revision", "2".parse().expect("合法头值"));
    let accepted = send(app, current).await;
    assert_eq!(accepted.status, StatusCode::OK);
    assert_eq!(revision_of(&accepted), 2);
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
async fn catalog_sse_streams_snapshot_then_change_to_client() {
    let fixture = fixture().await;
    let address = serve(fixture.app).await;
    let client = Client::new(&format!("http://{address}"), TOKEN).expect("客户端应创建");

    // 先订阅再拉列表：首次快照给出一致的修订号，客户端据此请求同一修订的目录。
    let mut subscription = client
        .subscribe_extension_catalog()
        .await
        .expect("目录订阅应建立");
    let first = tokio::time::timeout(Duration::from_secs(3), subscription.next())
        .await
        .expect("3 秒内应收到首帧")
        .expect("首帧应有效");
    let CatalogEvent::Snapshot(snapshot) = first else {
        panic!("首帧应是完整快照：{first:?}");
    };
    assert_eq!(snapshot.revision, 1);
    assert!(snapshot.extensions.is_empty());

    let page = client
        .list_catalog_extensions(100, None, Some(snapshot.revision))
        .await
        .expect("按快照修订号读取列表");
    assert_eq!(page.revision, snapshot.revision);

    client
        .publish_extension(&manifest("search-hot"), FAST_B.as_bytes(), Some("0.1.0"))
        .await
        .expect("发布应成功");

    let changed = tokio::time::timeout(Duration::from_secs(3), subscription.next())
        .await
        .expect("3 秒内应收到目录变更")
        .expect("变更应有效");
    let CatalogEvent::Changed(change) = changed else {
        panic!("第二帧应是增量：{changed:?}");
    };
    assert_eq!(change.revision, 2);
    assert_eq!(change.changed, vec!["search-hot".to_string()]);
    assert!(change.removed.is_empty());

    let page = client
        .list_catalog_extensions(100, None, Some(change.revision))
        .await
        .expect("按新修订号读取列表");
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].name, "search-hot");

    // 旧修订号的详情请求必须拒绝，避免控制台混合新旧状态。
    let stale = client.get_extension_at("search-hot", Some(1)).await;
    assert!(
        stale.as_ref().is_err_and(|error| matches!(
            error,
            guyu_client::ClientError::Http { status: 409, .. }
        )),
        "旧修订号应 409：{stale:?}"
    );

    let published: PublishExtensionResult = client
        .publish_extension(&manifest("search-hot"), FAST_B.as_bytes(), Some("0.1.0"))
        .await
        .expect("重复发布应成功");
    assert!(!published.changed);
}

//! 扩展目录、配置变更和秘密状态的 HTTP 契约测试。

mod support;

use std::{collections::HashMap, fs, sync::Arc};

use anyhow::Result;
use axum::{
    Router,
    body::Body,
    http::{Method, Request, StatusCode, header},
};
use guyu_host::{
    Config, Engine, ExtensionRegistry, State,
    events::EventBus,
    http::{AppState, router},
};
use serde_json::{Value, json};
use support::{Reply, TOKEN, get, request, send};

const CONFIG: &str = "/api/v1/extensions/search-pansou/config";
const STATUS: &str = "/api/v1/extensions/search-pansou/config-status";
const LEGACY_SECRET: &str = "fixture-legacy-secret";
const STORED_SECRET: &str = "fixture-stored-secret";

struct LoadedFixture {
    app: Router,
    state: Arc<State>,
}

async fn loaded_fixture() -> Result<LoadedFixture> {
    tokio::task::spawn_blocking(|| {
        let directory = tempfile::tempdir()?;
        for name in ["zeta-test", "search-pansou", "alpha-test"] {
            let path = directory.path().join(name);
            fs::create_dir(&path)?;
            fs::write(
                path.join("manifest.yaml"),
                format!(
                    "name: {name}\nlabel: Test extension\nabi: {}\n{}",
                    guyu_core::ABI,
                    r#"kind: search
input: query
output: candidates
capabilities:
  - id: http.fetch
    hosts: [catalog.example.test]
config:
  - { key: PANSOU_PASSWORD, label: Password, type: secret, required: true }
  - { key: EXTRA_TOKEN, label: Token, type: secret, pattern: '^fixture-' }
  - { key: LIMIT, label: Limit, type: number, default: 5, min: 1, max: 10 }
  - { key: ENABLED, label: Enabled, type: bool, default: false }
  - { key: ADDRESS, label: Address, type: url }
  - key: MODE
    label: Mode
    type: enum
    options: [{ value: normal, label: Normal }]
"#,
                ),
            )?;
            fs::write(
                path.join("test.wasm"),
                include_str!("fixtures/extension-http.wat"),
            )?;
        }
        let config = Config::from_envs(HashMap::from([
            ("GUYU_API_KEY".into(), TOKEN.into()),
            ("PANSOU_PASSWORD".into(), LEGACY_SECRET.into()),
            (
                "EXTENSIONS_DIR".into(),
                directory.path().to_string_lossy().into_owned(),
            ),
        ]))?;
        let state = Arc::new(State::open_in_memory()?);
        let registry = Arc::new(ExtensionRegistry::load(&config, state.clone())?);
        let engine = Arc::new(Engine::new(config, state.clone(), registry));
        let bus = Arc::new(EventBus::new(state.clone(), Default::default()));
        let app = router(AppState::new(engine, bus, Default::default()));
        Ok(LoadedFixture { app, state })
    })
    .await?
}

async fn update(app: &Router, method: Method, body: Value) -> Reply {
    send(app, request(method, CONFIG, Some(TOKEN), Some(&body))).await
}

fn assert_redacted(reply: &Reply) {
    let body = String::from_utf8_lossy(&reply.body);
    assert!(!body.contains(LEGACY_SECRET));
    assert!(!body.contains(STORED_SECRET));
}

#[tokio::test]
async fn extensions_list_requires_auth_and_paginates_by_name() -> Result<()> {
    let fixture = loaded_fixture().await?;
    let app = &fixture.app;
    let listing = "/api/v1/extensions";
    let unauth = send(app, request(Method::GET, listing, None, None)).await;
    assert_eq!(unauth.status, StatusCode::UNAUTHORIZED);
    assert_eq!(unauth.header("www-authenticate"), "Bearer");

    let obsolete_session = Request::builder()
        .uri(listing)
        .header(header::COOKIE, format!("guyu_session={TOKEN}"))
        .body(Body::empty())?;
    let denied = send(app, obsolete_session).await;
    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);

    let first = get(app, &format!("{listing}?limit=1&limit=3&cursor=")).await;
    assert_eq!(first.status, StatusCode::OK);
    let first = first.json();
    assert_eq!(first["limit"], 1);
    assert!(first["cursor"].is_null());
    assert_eq!(first["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(first["items"][0]["name"], "alpha-test");
    assert_eq!(first["items"][0]["config"][0]["type"], "secret");
    assert_eq!(
        first["items"][0]["capabilities"][0]["hosts"][0],
        "catalog.example.test"
    );
    let cursor = first["next_cursor"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("第一页应有下一页游标"))?;

    let last = get(app, &format!("{listing}?cursor={cursor}&limit=1000")).await;
    assert_eq!(last.status, StatusCode::OK);
    let last = last.json();
    assert_eq!(last["limit"], 100);
    assert_eq!(last["cursor"], cursor);
    assert!(last["next_cursor"].is_null());
    assert_eq!(last["items"].as_array().map(Vec::len), Some(2));
    assert_eq!(last["items"][0]["name"], "search-pansou");
    assert_eq!(last["items"][1]["name"], "zeta-test");

    let default_page = get(app, &format!("{listing}?limit=")).await;
    assert_eq!(default_page.json()["limit"], 20);
    assert_eq!(
        default_page.json()["items"].as_array().map(Vec::len),
        Some(3)
    );
    let empty_page = get(&support::harness().app, listing).await;
    let empty = empty_page.json();
    assert_eq!(empty["items"], json!([]));
    assert_eq!(empty["limit"], 20);
    assert!(empty["cursor"].is_null());
    assert!(empty["next_cursor"].is_null());
    assert_eq!(empty["revision"], 1);
    assert_eq!(
        empty["instance_id"],
        empty_page.header("x-guyu-catalog-instance")
    );
    for (query, code) in [
        ("limit=0", "invalid_field"),
        ("cursor=not-hex", "invalid_cursor"),
        ("cursor=76313a6f66667365743a31", "invalid_cursor"),
    ] {
        let rejected = get(app, &format!("{listing}?{query}")).await;
        assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
        assert_eq!(rejected.error_code(), code);
        assert_eq!(
            rejected.json()["error"]["trace_id"],
            rejected.header("x-request-id")
        );
    }
    Ok(())
}

#[tokio::test]
async fn extension_config_patch_preserves_omitted_values_and_redacts_secrets() -> Result<()> {
    let fixture = loaded_fixture().await?;
    let app = &fixture.app;
    let legacy = get(app, CONFIG).await;
    assert_eq!(legacy.status, StatusCode::OK);
    assert_eq!(legacy.json(), json!({"LIMIT": 5, "ENABLED": false}));
    assert_redacted(&legacy);

    let stored = update(
        app,
        Method::PUT,
        json!({"PANSOU_PASSWORD": STORED_SECRET, "EXTRA_TOKEN": STORED_SECRET, "LIMIT": 8}),
    )
    .await;
    assert_eq!(stored.status, StatusCode::OK);
    assert_eq!(stored.json(), json!({"LIMIT": 8, "ENABLED": false}));
    assert_redacted(&stored);

    fixture.state.extension_settings_set(
        "search-pansou",
        &HashMap::from([("RETIRED_TOKEN".into(), STORED_SECRET.into())]),
    )?;
    let patched = update(
        app,
        Method::PATCH,
        json!({"ENABLED": true, "ADDRESS": "https://service.example.test", "MODE": "normal"}),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK);
    assert_redacted(&patched);
    let expected = json!({
        "values": {"LIMIT": 8, "ENABLED": true, "ADDRESS": "https://service.example.test", "MODE": "normal"},
        "configured_secrets": {"PANSOU_PASSWORD": true, "EXTRA_TOKEN": true}
    });
    assert_eq!(patched.json(), expected);
    assert_eq!(get(app, STATUS).await.json(), expected);
    assert_eq!(get(app, CONFIG).await.json(), expected["values"]);
    let saved_state = fixture.state.extension_settings("search-pansou")?;
    for key in ["PANSOU_PASSWORD", "EXTRA_TOKEN", "RETIRED_TOKEN"] {
        assert_eq!(
            saved_state.get(key).map(String::as_str),
            Some(STORED_SECRET)
        );
    }
    let list = get(app, "/api/v1/extensions").await;
    assert_redacted(&list);
    // 列表与单条详情必须给同一份批准范围，否则客户端从列表拿不到地址配置带来的主机。
    assert_eq!(
        list.json()["items"][1]["capabilities"][0]["hosts"],
        json!(["catalog.example.test", "service.example.test"])
    );
    let detail = get(app, "/api/v1/extensions/search-pansou").await;
    assert_eq!(
        detail.json()["capabilities"][0]["hosts"],
        json!(["catalog.example.test", "service.example.test"])
    );

    let cleared = update(
        app,
        Method::PATCH,
        json!({"PANSOU_PASSWORD": null, "EXTRA_TOKEN": null, "LIMIT": null}),
    )
    .await;
    assert_eq!(cleared.status, StatusCode::OK);
    assert_redacted(&cleared);
    assert_eq!(cleared.json()["values"]["LIMIT"], 5);
    assert_eq!(
        cleared.json()["configured_secrets"],
        json!({"PANSOU_PASSWORD": true, "EXTRA_TOKEN": false})
    );
    let saved_state = fixture.state.extension_settings("search-pansou")?;
    assert!(!saved_state.contains_key("PANSOU_PASSWORD"));
    assert!(!saved_state.contains_key("EXTRA_TOKEN"));
    assert_eq!(
        saved_state.get("RETIRED_TOKEN").map(String::as_str),
        Some(STORED_SECRET)
    );
    let noop = update(app, Method::PATCH, json!({})).await;
    assert_eq!(noop.status, StatusCode::OK);
    assert_eq!(noop.json(), cleared.json());
    assert_eq!(
        fixture.state.extension_settings("search-pansou")?,
        saved_state
    );

    let legacy_clear = update(
        app,
        Method::PUT,
        json!({"EXTRA_TOKEN": STORED_SECRET, "ADDRESS": ""}),
    )
    .await;
    assert_eq!(legacy_clear.status, StatusCode::OK);
    assert_eq!(legacy_clear.json(), json!({"LIMIT": 5, "ENABLED": false}));
    let legacy_replace = update(app, Method::PUT, json!({"LIMIT": 2})).await;
    assert_eq!(legacy_replace.status, StatusCode::OK);
    assert_eq!(legacy_replace.json(), json!({"LIMIT": 2, "ENABLED": false}));
    assert_eq!(
        fixture.state.extension_settings("search-pansou")?,
        HashMap::from([("LIMIT".into(), "2".into())])
    );
    Ok(())
}

#[tokio::test]
async fn extension_config_patch_validates_every_change_before_writing() -> Result<()> {
    let fixture = loaded_fixture().await?;
    let app = &fixture.app;
    let seeded = update(
        app,
        Method::PATCH,
        json!({"EXTRA_TOKEN": STORED_SECRET, "LIMIT": 2}),
    )
    .await;
    assert_eq!(seeded.status, StatusCode::OK);
    assert_redacted(&seeded);
    let saved_state = fixture.state.extension_settings("search-pansou")?;

    for (body, status, code) in [
        (json!([]), StatusCode::BAD_REQUEST, "invalid_field"),
        (
            json!({"ENABLED": true, "UNKNOWN": null}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "unknown_config_key",
        ),
        (
            json!({"ENABLED": true, "LIMIT": "6"}),
            StatusCode::BAD_REQUEST,
            "invalid_field",
        ),
        (
            json!({"ENABLED": true, "LIMIT": 11}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_config",
        ),
        (
            json!({"ADDRESS": "ftp://service.example.test"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_config",
        ),
        (
            json!({"MODE": "unknown"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_config",
        ),
        (
            json!({"EXTRA_TOKEN": ""}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_config",
        ),
        (
            json!({"EXTRA_TOKEN": "must-not-echo"}),
            StatusCode::UNPROCESSABLE_ENTITY,
            "invalid_config",
        ),
    ] {
        let rejected = update(app, Method::PATCH, body).await;
        assert_eq!(rejected.status, status);
        assert_eq!(rejected.error_code(), code);
        assert_eq!(
            rejected.json()["error"]["trace_id"],
            rejected.header("x-request-id")
        );
        assert!(!String::from_utf8_lossy(&rejected.body).contains("must-not-echo"));
        assert_eq!(
            fixture.state.extension_settings("search-pansou")?,
            saved_state
        );
    }
    for (method, uri) in [(Method::GET, STATUS), (Method::PATCH, CONFIG)] {
        let body = json!({"LIMIT": 1});
        let rejected = send(app, request(method, uri, None, Some(&body))).await;
        assert_eq!(rejected.status, StatusCode::UNAUTHORIZED);
    }
    for (method, uri) in [
        (Method::GET, "/api/v1/extensions/missing/config-status"),
        (Method::PATCH, "/api/v1/extensions/missing/config"),
    ] {
        let body = json!({});
        let missing = send(app, request(method, uri, Some(TOKEN), Some(&body))).await;
        assert_eq!(missing.status, StatusCode::NOT_FOUND);
        assert_eq!(missing.error_code(), "extension_not_found");
    }
    let unsupported = send(
        app,
        request(Method::PUT, STATUS, Some(TOKEN), Some(&json!({}))),
    )
    .await;
    assert_eq!(unsupported.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(unsupported.header("allow").contains("GET"));
    assert_eq!(
        get(app, "/api/v1/extensions/missing/unknown")
            .await
            .error_code(),
        "route_not_found"
    );
    Ok(())
}

#[tokio::test]
async fn concurrent_extension_patches_preserve_disjoint_fields() -> Result<()> {
    let fixture = loaded_fixture().await?;
    let app = &fixture.app;
    let (secret, number, boolean) = tokio::join!(
        update(app, Method::PATCH, json!({"EXTRA_TOKEN": STORED_SECRET})),
        update(app, Method::PATCH, json!({"LIMIT": 7})),
        update(app, Method::PATCH, json!({"ENABLED": true})),
    );
    for reply in [secret, number, boolean] {
        assert_eq!(reply.status, StatusCode::OK);
        assert_redacted(&reply);
    }
    assert_eq!(
        get(app, STATUS).await.json(),
        json!({
            "values": {"LIMIT": 7, "ENABLED": true},
            "configured_secrets": {"EXTRA_TOKEN": true, "PANSOU_PASSWORD": true}
        })
    );
    Ok(())
}

/// 列表要回显按当前配置计算出的 `http.fetch` 范围。
///
/// 客户端按列表里的范围显示并提交批准；只回显清单原文的话，`url` 配置带来的主机
/// 在界面上永远显示不出来，用户批不了，任何批准都会撞上「批准范围为空」。
#[tokio::test]
async fn extension_list_reports_hosts_from_url_config() -> Result<()> {
    let fixture = loaded_fixture().await?;
    let app = &fixture.app;

    let patched = update(
        app,
        Method::PATCH,
        json!({"ADDRESS": "https://pansou.example.test"}),
    )
    .await;
    assert_eq!(patched.status, StatusCode::OK);

    let listing = get(app, "/api/v1/extensions?limit=100").await.json();
    let item = listing["items"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|item| item["name"] == "search-pansou")
        .ok_or_else(|| anyhow::anyhow!("列表应包含 search-pansou"))?;
    let hosts: Vec<&str> = item["capabilities"][0]["hosts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        hosts.contains(&"catalog.example.test"),
        "清单里声明的域名要保留：{hosts:?}"
    );
    assert!(
        hosts.contains(&"pansou.example.test"),
        "地址配置带来的域名要出现在批准范围：{hosts:?}"
    );

    let saved = send(
        app,
        request(
            Method::PUT,
            "/api/v1/extensions/search-pansou/grants",
            Some(TOKEN),
            Some(&json!({
                "http.fetch": {"granted": true, "hosts": ["pansou.example.test"]}
            })),
        ),
    )
    .await;
    assert_eq!(
        saved.status,
        StatusCode::OK,
        "列表给出的范围必须可以直接批准：{}",
        saved.json()
    );
    Ok(())
}

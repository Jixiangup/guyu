//! 公共客户端与 Guyu HTTP/JSON 和 SSE 边界的集成测试。

#![cfg(not(target_arch = "wasm32"))]

use std::{
    error::Error,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Duration,
};

use guyu_client::{Client, ClientError, MediaKind, RunStatus, TaskEvent};
use serde_json::{Value, json};

const TOKEN: &str = "test-console-key";
const IO_TIMEOUT: Duration = Duration::from_secs(5);

type TestResult = Result<(), Box<dyn Error>>;

fn fixture(
    handler: impl FnOnce(TcpStream) -> io::Result<()> + Send + 'static,
) -> (String, JoinHandle<io::Result<()>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fixture");
    let origin = format!("http://{}", listener.local_addr().expect("fixture address"));
    let server = thread::spawn(move || {
        let (connection, _) = listener.accept()?;
        connection.set_read_timeout(Some(IO_TIMEOUT))?;
        connection.set_write_timeout(Some(IO_TIMEOUT))?;
        handler(connection)
    });
    (origin, server)
}

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
}

fn request(connection: &mut TcpStream) -> io::Result<(String, String, Vec<u8>)> {
    let mut reader = BufReader::new(connection);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut headers = String::new();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 || header == "\r\n" {
            break;
        }
        headers.push_str(&header.to_ascii_lowercase());
    }
    let body_size = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"))
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or_default();
    let mut body = vec![0; body_size];
    reader.read_exact(&mut body)?;
    Ok((line, headers, body))
}

fn json_response(connection: &mut TcpStream, status: &str, body: &Value) -> io::Result<()> {
    let body = body.to_string();
    write!(
        connection,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn json_fixture(
    expected_request: &'static str,
    expected_body: Option<Value>,
    reply: Value,
) -> (String, JoinHandle<io::Result<()>>) {
    fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(line, format!("{expected_request} HTTP/1.1\r\n"));
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        if let Some(expected_body) = expected_body {
            assert_eq!(serde_json::from_slice::<Value>(&body)?, expected_body);
        } else {
            assert!(body.is_empty());
        }
        json_response(&mut connection, "200 OK", &reply)
    })
}

fn extension() -> Value {
    json!({
        "name": "search-pansou", "label": "搜索", "abi": "guyu:abi@0.1.0",
        "input": "query", "output": "candidates",
        "capabilities": [{"id": "http.fetch", "hosts": ["catalog.example.test"]}],
        "config": [{"key": "TOKEN", "label": "Token", "type": "secret"}],
        "actions": [{"id": "test", "label": "测试连通性"}]
    })
}

#[test]
fn extension_listing_preserves_cursor_and_uses_typed_declarations() -> TestResult {
    let runtime = runtime()?;
    let (origin, server) = json_fixture(
        "GET /api/v1/extensions?limit=2&cursor=opaque+%2B%3F%23",
        None,
        json!({"items": [extension()], "limit": 2, "cursor": "opaque +?#", "next_cursor": "more"}),
    );
    let client = Client::new(&origin, TOKEN)?;
    let page = runtime.block_on(client.list_extensions(2, Some("opaque +?#")))?;
    assert_eq!(page.limit, 2);
    assert_eq!(page.cursor.as_deref(), Some("opaque +?#"));
    assert_eq!(page.next_cursor.as_deref(), Some("more"));
    let [declaration] = page.items.as_slice() else {
        panic!("expected one extension")
    };
    assert_eq!(declaration.name, "search-pansou");
    server.join().expect("fixture panicked")?;

    let (origin, server) = json_fixture("GET /api/v1/extensions/search-pansou", None, extension());
    let client = Client::new(&origin, TOKEN)?;
    let detail = runtime.block_on(client.get_extension("search-pansou"))?;
    assert_eq!(detail, *declaration);
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn extension_config_preserves_omitted_fields_and_sends_explicit_nulls() -> TestResult {
    let runtime = runtime()?;
    let (origin, server) = json_fixture(
        "GET /api/v1/extensions/search-pansou/config-status",
        None,
        json!({"values": {"LIMIT": 5}, "configured_secrets": {"TOKEN": true, "EXTRA": true}}),
    );
    let client = Client::new(&origin, TOKEN)?;
    let status = runtime.block_on(client.get_extension_config("search-pansou"))?;
    assert_eq!(status.values.get("LIMIT"), Some(&json!(5)));
    assert!(!status.values.contains_key("TOKEN"));
    assert_eq!(status.configured_secrets.get("TOKEN"), Some(&true));
    server.join().expect("fixture panicked")?;

    let patch = serde_json::Map::from_iter([
        ("LIMIT".to_owned(), json!(8)),
        ("EXTRA".to_owned(), Value::Null),
    ]);
    let (origin, server) = json_fixture(
        "PATCH /api/v1/extensions/search-pansou/config",
        Some(json!({"LIMIT": 8, "EXTRA": null})),
        json!({"values": {"LIMIT": 8}, "configured_secrets": {"TOKEN": true, "EXTRA": false}}),
    );
    let client = Client::new(&origin, TOKEN)?;
    let status = runtime.block_on(client.patch_extension_config("search-pansou", &patch))?;
    assert_eq!(status.configured_secrets.get("TOKEN"), Some(&true));
    assert_eq!(status.configured_secrets.get("EXTRA"), Some(&false));
    assert_eq!(status.values.get("LIMIT"), Some(&json!(8)));
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn extension_grants_and_actions_use_distinct_resources() -> TestResult {
    let runtime = runtime()?;
    let grants = json!({"http.fetch": {"granted": true, "hosts": ["catalog.example.test"]}});
    let (origin, server) = json_fixture(
        "GET /api/v1/extensions/search-pansou/grants",
        None,
        grants.clone(),
    );
    let client = Client::new(&origin, TOKEN)?;
    let saved = runtime.block_on(client.get_extension_grants("search-pansou"))?;
    assert!(saved.get("http.fetch").is_some_and(|grant| grant.granted));
    server.join().expect("fixture panicked")?;

    let (origin, server) = json_fixture(
        "PUT /api/v1/extensions/search-pansou/grants",
        Some(grants.clone()),
        grants,
    );
    let client = Client::new(&origin, TOKEN)?;
    assert_eq!(
        runtime.block_on(client.put_extension_grants("search-pansou", &saved))?,
        saved
    );
    server.join().expect("fixture panicked")?;

    let (origin, server) = json_fixture(
        "POST /api/v1/extensions/search-pansou/actions/test",
        None,
        json!({"result": "连接成功"}),
    );
    let client = Client::new(&origin, TOKEN)?;
    assert_eq!(
        runtime.block_on(client.run_extension_action("search-pansou", "test"))?,
        "连接成功"
    );
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn profile_and_global_config_keep_their_wire_shapes() -> TestResult {
    let runtime = runtime()?;
    let profile =
        json!({"name": "默认方案", "steps": ["search-pansou", {"merge": ["check-a", "check-b"]}]});
    let (origin, server) = json_fixture("GET /api/v1/profile", None, profile.clone());
    let client = Client::new(&origin, TOKEN)?;
    let fetched = runtime.block_on(client.get_profile())?;
    assert_eq!(fetched.steps.len(), 2);
    server.join().expect("fixture panicked")?;

    let (origin, server) = json_fixture("PUT /api/v1/profile", Some(profile.clone()), profile);
    let client = Client::new(&origin, TOKEN)?;
    assert_eq!(runtime.block_on(client.put_profile(&fetched))?, fetched);
    server.join().expect("fixture panicked")?;

    let view =
        json!({"stored": {}, "env_overrides": {}, "defaults": {"GUYU_COMPLETE_LIMIT": "10"}});
    let (origin, server) = json_fixture("GET /api/v1/config", None, view.clone());
    let client = Client::new(&origin, TOKEN)?;
    let config = runtime.block_on(client.get_config())?;
    assert_eq!(
        config
            .defaults
            .get("GUYU_COMPLETE_LIMIT")
            .map(String::as_str),
        Some("10")
    );
    server.join().expect("fixture panicked")?;

    let (origin, server) = json_fixture(
        "PATCH /api/v1/config",
        Some(json!({"values": {"GUYU_COMPLETE_LIMIT": ""}})),
        view,
    );
    let client = Client::new(&origin, TOKEN)?;
    let patch =
        std::collections::BTreeMap::from([("GUYU_COMPLETE_LIMIT".to_owned(), String::new())]);
    assert!(
        runtime
            .block_on(client.patch_config(&patch))?
            .stored
            .is_empty()
    );
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn store_lists_compatible_versions_and_installs_the_selected_release() -> TestResult {
    let runtime = runtime()?;
    let artifact = json!({"size": 42, "sha256": "a".repeat(64)});
    let (origin, server) = json_fixture(
        "GET /api/v1/store-extensions?limit=20&cursor=more",
        None,
        json!({
            "items": [{"name": "search-example", "label": "搜索", "installed": false,
                "versions": [{"version": "0.1.0", "abi": "guyu:abi@0.1.0", "compatible": true,
                    "manifest": artifact, "wasm": artifact}]}],
            "limit": 20, "cursor": "more", "next_cursor": null
        }),
    );
    let client = Client::new(&origin, TOKEN)?;
    let page = runtime.block_on(client.list_store_extensions(20, Some("more")))?;
    assert_eq!(page.cursor.as_deref(), Some("more"));
    assert!(page.next_cursor.is_none());
    let [extension] = page.items.as_slice() else {
        panic!("expected one store extension")
    };
    let [version] = extension.versions.as_slice() else {
        panic!("expected one store version")
    };
    assert!(!extension.installed);
    assert!(version.compatible);
    assert_eq!(version.wasm.size, 42);
    server.join().expect("fixture panicked")?;

    let (origin, server) = json_fixture(
        "POST /api/v1/store-extensions/search-example/install",
        Some(json!({"version": "0.1.0"})),
        json!({
            "name": "search-example", "version": "0.1.0",
            "instance_id": "host-a", "revision": 4
        }),
    );
    let client = Client::new(&origin, TOKEN)?;
    let result = runtime.block_on(client.install_store_extension(
        &extension.name,
        &version.version,
        None,
    ))?;
    assert_eq!(result.name, extension.name);
    assert_eq!(result.version, version.version);
    assert_eq!(result.instance_id, "host-a");
    assert_eq!(result.revision, 4);
    server.join().expect("fixture panicked")?;
    Ok(())
}

fn task() -> Value {
    json!({
        "id": "task-42", "title": "测试剧集", "episodes": [7],
        "kind": "series", "status": "queued", "progress": 0, "created_at": 100, "updated_at": 100,
        "items": [{"episode": 7, "status": "pending"}]
    })
}

#[test]
fn lists_first_page_with_bearer_and_maps_host_task_status() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        let (line, headers, _) = request(&mut connection)?;
        assert_eq!(line, "GET /api/v1/tasks?limit=20 HTTP/1.1\r\n");
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        json_response(
            &mut connection,
            "200 OK",
            &json!({
                "items": [task()], "limit": 20, "cursor": null, "next_cursor": null
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let rows = runtime()?.block_on(client.list_tasks())?;
    let [row] = rows.as_slice() else {
        panic!("expected exactly one task")
    };
    assert_eq!(row.id, "task-42");
    assert_eq!(row.kind, MediaKind::Series);
    assert_eq!(row.status, RunStatus::Queued);
    assert_eq!(row.episodes, [7]);
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn sends_only_creation_fields_and_preserves_idempotency_key() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(line, "POST /api/v1/tasks HTTP/1.1\r\n");
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert!(headers.contains("idempotency-key: draft-42\r\n"));
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?,
            json!({"title": "测试剧集", "episodes": [7]})
        );
        json_response(&mut connection, "201 Created", &task())
    });
    let client = Client::new(&origin, TOKEN)?;
    let created = runtime()?.block_on(client.create_task(
        &guyu_api::CreateTaskRequest {
            title: "测试剧集".into(),
            episodes: vec![7],
            ..guyu_api::CreateTaskRequest::default()
        },
        Some("draft-42"),
    ))?;
    assert_eq!(created.episodes, [7]);
    assert_eq!(created.id, "task-42");
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn task_actions_send_the_host_paths_and_return_updated_resources() -> TestResult {
    for (path, response_status, task_status) in [
        (
            "/api/v1/tasks/task-42/cancel",
            "200 OK",
            RunStatus::Cancelled,
        ),
        (
            "/api/v1/tasks/task-42/retry",
            "202 Accepted",
            RunStatus::Queued,
        ),
        (
            "/api/v1/tasks/task-42/candidates/item%20%3F%23/confirm",
            "202 Accepted",
            RunStatus::Running,
        ),
    ] {
        let (origin, server) = fixture(move |mut connection| {
            let (line, headers, body) = request(&mut connection)?;
            assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
            assert!(headers.contains("authorization: bearer test-console-key\r\n"));
            assert!(body.is_empty());
            let mut updated = task();
            updated["status"] = json!(task_status);
            json_response(&mut connection, response_status, &updated)
        });
        let client = Client::new(&origin, TOKEN)?;
        let row = runtime()?.block_on(async {
            match task_status {
                RunStatus::Cancelled => client.cancel_task("task-42").await,
                RunStatus::Queued => client.retry_task("task-42").await,
                _ => client.confirm_candidate("task-42", "item ?#").await,
            }
        })?;
        assert_eq!(row.status, task_status);
        server.join().expect("fixture panicked")?;
    }
    Ok(())
}

#[test]
fn distinguishes_auth_failure_from_an_invalid_response() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        let (line, _, body) = request(&mut connection)?;
        assert_eq!(line, "POST /api/v1/tasks HTTP/1.1\r\n");
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?,
            json!({"title": "测试剧集"})
        );
        json_response(
            &mut connection,
            "401 Unauthorized",
            &json!({
                "error": {"code": "unauthorized", "message": "API Key 无效", "trace_id": "request-42"}
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let error = runtime()?
        .block_on(client.create_task(
            &guyu_api::CreateTaskRequest {
                title: "测试剧集".into(),
                ..guyu_api::CreateTaskRequest::default()
            },
            None,
        ))
        .expect_err("invalid key");
    let ClientError::Http {
        status: 401,
        error: Some(error),
        ..
    } = error
    else {
        panic!("expected Guyu error envelope, got {error:?}");
    };
    assert_eq!(error.code.as_str(), "unauthorized");
    assert_eq!(error.trace_id.as_deref(), Some("request-42"));
    server.join().expect("fixture panicked")?;

    let (origin, server) = fixture(|mut connection| {
        request(&mut connection)?;
        json_response(&mut connection, "200 OK", &json!({"unexpected": []}))
    });
    let client = Client::new(&origin, TOKEN)?;
    assert!(matches!(
        runtime()?.block_on(client.list_tasks()),
        Err(ClientError::InvalidResponse(_))
    ));
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn validates_server_origins_and_never_accepts_cleartext_remote_urls() {
    for valid in [
        "http://127.0.0.1:5266",
        "http://[::1]:5266/",
        "http://localhost:5266",
        "https://guyu.example",
    ] {
        assert!(Client::new(valid, TOKEN).is_ok(), "{valid}");
    }
    for invalid in [
        "http://192.0.2.10:5266",
        "http://localhost.example",
        "https://guyu.example/subpath",
        "https://user:pass@guyu.example",
        "https://guyu.example/?key=abc",
    ] {
        assert!(
            matches!(Client::new(invalid, TOKEN), Err(ClientError::InvalidUrl)),
            "{invalid}"
        );
    }
    assert!(matches!(
        Client::new("http://127.0.0.1:5266", "x\r\ny"),
        Err(ClientError::InvalidApiKey)
    ));
}

fn open_sse(connection: &mut TcpStream) -> io::Result<()> {
    let (line, headers, _) = request(connection)?;
    assert_eq!(line, "GET /api/v1/events/stream HTTP/1.1\r\n");
    assert!(headers.contains("authorization: bearer test-console-key\r\n"));
    assert!(headers.contains("accept: text/event-stream\r\n"));
    connection.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n")
}

fn write_chunk(connection: &mut TcpStream, body: &[u8]) -> io::Result<()> {
    write!(connection, "{:x}\r\n", body.len())?;
    connection.write_all(body)?;
    connection.write_all(b"\r\n")
}

#[test]
fn sse_handles_comments_chunk_splits_multiline_json_and_eof() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        open_sse(&mut connection)?;
        let event = TaskEvent {
            message: Some("请确认候选".to_owned()),
            candidates: vec![guyu_client::Candidate {
                id: "candidate-7".to_owned(),
                title: "测试候选".to_owned(),
                share_url: "https://example.test/resource".to_owned(),
                source: "fixture".to_owned(),
                size: None,
                files: Vec::new(),
                meta: String::new(),
            }],
            ..TaskEvent::new("task-42", RunStatus::Parked, 25, 200)
        };
        write_chunk(
            &mut connection,
            b": heartbeat\r\n\r\nevent: other\r\ndata: ignored\r\n\r\n",
        )?;
        write_chunk(&mut connection, b"event: task\r")?;
        write_chunk(&mut connection, b"\nid: 1\r\ndata: {\r\ndata: ")?;
        let serialized = serde_json::to_string(&event)?;
        let payload = serialized
            .strip_prefix('{')
            .expect("TaskEvent is an object");
        let split = payload.find('请').expect("Chinese text in test event") + 1;
        write_chunk(&mut connection, &payload.as_bytes()[..split])?;
        write_chunk(&mut connection, &payload.as_bytes()[split..])?;
        write_chunk(&mut connection, b"\r\n\r\n")?;
        connection.write_all(b"0\r\n\r\n")
    });
    let client = Client::new(&origin, TOKEN)?;
    runtime()?.block_on(async {
        let mut subscription = client.subscribe_tasks().await?;
        let event = subscription.next().await?;
        assert_eq!(event.status, RunStatus::Parked);
        assert_eq!(event.message.as_deref(), Some("请确认候选"));

        let mut row = serde_json::from_value::<guyu_client::TaskRow>(task())?;
        assert!(row.apply_event(&event));
        assert_eq!(row.progress, 25);
        assert_eq!(row.updated_at, 200);
        let [candidate] = row.candidates.as_slice() else {
            panic!("expected the streamed candidate");
        };
        assert_eq!(candidate.id, "candidate-7");
        let stale = TaskEvent::new("task-42", RunStatus::Queued, 0, 199);
        assert!(!row.apply_event(&stale));
        assert!(matches!(
            subscription.next().await,
            Err(ClientError::StreamClosed)
        ));
        Ok::<_, Box<dyn Error>>(())
    })?;
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn dropping_native_subscription_closes_the_connection() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        open_sse(&mut connection)?;
        write_chunk(&mut connection, b": heartbeat\n\n")?;
        let mut received = [0];
        match connection.read(&mut received) {
            Ok(0) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::ConnectionReset => Ok(()),
            other => panic!("client failed to close the SSE connection on drop: {other:?}"),
        }
    });
    let client = Client::new(&origin, TOKEN)?;
    let subscription = runtime()?.block_on(client.subscribe_tasks())?;
    drop(subscription);
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn draft_commands_use_the_host_paths() -> TestResult {
    for path in [
        "/api/v1/tasks/task-42/start",
        "/api/v1/tasks/task-42/unqueue",
        "/api/v1/tasks/task-42/revert-to-draft",
        "/api/v1/tasks/task-42/copy",
        "/api/v1/tasks/task-42/metadata/refresh",
    ] {
        let (origin, server) = fixture(move |mut connection| {
            let (line, _, body) = request(&mut connection)?;
            assert_eq!(line, format!("POST {path} HTTP/1.1\r\n"));
            assert!(body.is_empty());
            let mut updated = task();
            updated["status"] = json!("draft");
            json_response(&mut connection, "200 OK", &updated)
        });
        let client = Client::new(&origin, TOKEN)?;
        let row = runtime()?.block_on(async {
            match path {
                p if p.ends_with("/start") => client.start_task("task-42").await,
                p if p.ends_with("/unqueue") => client.unqueue_task("task-42").await,
                p if p.ends_with("/revert-to-draft") => client.revert_to_draft("task-42").await,
                p if p.ends_with("/copy") => client.copy_task("task-42").await,
                _ => client.refresh_metadata("task-42").await,
            }
        })?;
        assert_eq!(row.status, RunStatus::Draft);
        server.join().expect("fixture panicked")?;
    }
    Ok(())
}

#[test]
fn update_task_patches_only_editable_fields() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        let (line, _, body) = request(&mut connection)?;
        assert_eq!(line, "PATCH /api/v1/tasks/task-42 HTTP/1.1\r\n");
        assert_eq!(
            serde_json::from_slice::<Value>(&body)?,
            json!({"title": "新片名", "kind": "movie", "episodes": []})
        );
        let mut updated = task();
        updated["title"] = json!("新片名");
        updated["kind"] = json!("movie");
        updated["status"] = json!("draft");
        json_response(&mut connection, "200 OK", &updated)
    });
    let client = Client::new(&origin, TOKEN)?;
    let row = runtime()?.block_on(client.update_task(
        "task-42",
        &guyu_api::UpdateTaskRequest {
            title: Some("新片名".into()),
            kind: Some(MediaKind::Movie),
            episodes: Some(Vec::new()),
            ..guyu_api::UpdateTaskRequest::default()
        },
    ))?;
    assert_eq!(row.title, "新片名");
    server.join().expect("fixture panicked")?;
    Ok(())
}

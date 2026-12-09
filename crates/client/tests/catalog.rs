//! 扩展目录订阅与发布/重载接口的公共客户端边界测试。

#![cfg(not(target_arch = "wasm32"))]

use std::{
    error::Error,
    io::{self, BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    thread::{self, JoinHandle},
    time::Duration,
};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use guyu_client::{CatalogEvent, Client, ClientError};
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

fn json_response(
    connection: &mut TcpStream,
    status: &str,
    headers: &str,
    body: &Value,
) -> io::Result<()> {
    let body = body.to_string();
    write!(
        connection,
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

fn declaration() -> Value {
    json!({
        "name": "search-pansou", "label": "搜索", "abi": "guyu:abi@0.1.0",
        "input": "query", "output": "candidates",
        "capabilities": [{"id": "http.fetch", "hosts": ["catalog.example.test"]}],
        "config": [{"key": "TOKEN", "label": "Token", "type": "secret"}],
        "actions": [{"id": "test", "label": "测试连通性"}]
    })
}

fn open_catalog_sse(connection: &mut TcpStream) -> io::Result<()> {
    let (line, headers, _) = request(connection)?;
    assert_eq!(line, "GET /api/v1/extensions/events/stream HTTP/1.1\r\n");
    assert!(headers.contains("authorization: bearer test-console-key\r\n"));
    assert!(headers.contains("accept: text/event-stream\r\n"));
    connection.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n",
    )
}

fn write_chunk(connection: &mut TcpStream, body: &[u8]) -> io::Result<()> {
    write!(connection, "{:x}\r\n", body.len())?;
    connection.write_all(body)?;
    connection.write_all(b"\r\n")
}

fn write_event(connection: &mut TcpStream, event: &str, data: &Value) -> io::Result<()> {
    let payload = format!("event: {event}\ndata: {data}\n\n");
    write_chunk(connection, payload.as_bytes())
}

#[test]
fn catalog_subscription_parses_snapshot_then_changes() -> TestResult {
    let snapshot = json!({
        "revision": 3,
        "extensions": [
            {"name": "search-pansou", "label": "搜索", "page": true, "version": "0.1.0"}
        ]
    });
    let change = json!({"revision": 4, "changed": ["search-pansou"], "removed": []});
    let (origin, server) = fixture(move |mut connection| {
        open_catalog_sse(&mut connection)?;
        write_event(&mut connection, "catalog", &snapshot)?;
        write_chunk(&mut connection, b": heartbeat\n\n")?;
        write_event(&mut connection, "catalog", &change)?;
        connection.write_all(b"0\r\n\r\n")
    });
    let client = Client::new(&origin, TOKEN)?;
    runtime()?.block_on(async {
        let mut subscription = client.subscribe_extension_catalog().await?;
        match subscription.next().await? {
            CatalogEvent::Snapshot(snapshot) => {
                assert_eq!(snapshot.revision, 3);
                let [extension] = snapshot.extensions.as_slice() else {
                    panic!("expected one extension in the snapshot");
                };
                assert_eq!(extension.name, "search-pansou");
                assert_eq!(extension.version.as_deref(), Some("0.1.0"));
                assert!(extension.page);
            }
            other => panic!("expected the initial snapshot, got {other:?}"),
        }
        match subscription.next().await? {
            CatalogEvent::Changed(change) => {
                assert_eq!(change.revision, 4);
                assert_eq!(change.changed, ["search-pansou"]);
                assert!(change.removed.is_empty());
            }
            other => panic!("expected a catalog change, got {other:?}"),
        }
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
fn catalog_listing_carries_revision_and_passes_409_through() -> TestResult {
    let runtime = runtime()?;
    let (origin, server) = fixture(|mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "GET /api/v1/extensions?limit=2&revision=7 HTTP/1.1\r\n"
        );
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "200 OK",
            "",
            &json!({
                "items": [declaration()], "limit": 2, "cursor": null,
                "next_cursor": "more", "revision": 7
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let page = runtime.block_on(client.list_catalog_extensions(2, None, Some(7)))?;
    assert_eq!(page.revision, 7);
    assert_eq!(page.limit, 2);
    assert_eq!(page.next_cursor.as_deref(), Some("more"));
    let [extension] = page.items.as_slice() else {
        panic!("expected one extension");
    };
    assert_eq!(extension.name, "search-pansou");
    server.join().expect("fixture panicked")?;

    let (origin, server) = fixture(|mut connection| {
        request(&mut connection)?;
        json_response(
            &mut connection,
            "409 Conflict",
            "",
            &json!({
                "error": {
                    "code": "extension_catalog_changed",
                    "message": "扩展目录已经变化",
                    "details": {"current_revision": 9}
                }
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let error = runtime
        .block_on(client.list_catalog_extensions(2, None, Some(7)))
        .expect_err("stale revision");
    let ClientError::Http {
        status: 409,
        error: Some(error),
        ..
    } = error
    else {
        panic!("expected a 409 Guyu error envelope, got {error:?}");
    };
    assert_eq!(error.code, "extension_catalog_changed");
    assert_eq!(
        error
            .details
            .as_ref()
            .and_then(|details| details.get("current_revision")),
        Some(&json!(9))
    );
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn extension_detail_reads_the_catalog_revision_header() -> TestResult {
    let runtime = runtime()?;
    let (origin, server) = fixture(|mut connection| {
        let (line, _, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "GET /api/v1/extensions/search-pansou?revision=9 HTTP/1.1\r\n"
        );
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "200 OK",
            "X-Guyu-Catalog-Revision: 9\r\n",
            &declaration(),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let (extension, revision) =
        runtime.block_on(client.get_extension_at("search-pansou", Some(9)))?;
    assert_eq!(revision, 9);
    assert_eq!(extension.name, "search-pansou");
    server.join().expect("fixture panicked")?;

    let (origin, server) = fixture(|mut connection| {
        let (line, _, _) = request(&mut connection)?;
        assert_eq!(line, "GET /api/v1/extensions/search-pansou HTTP/1.1\r\n");
        json_response(&mut connection, "200 OK", "", &declaration())
    });
    let client = Client::new(&origin, TOKEN)?;
    assert!(matches!(
        runtime.block_on(client.get_extension_at("search-pansou", None)),
        Err(ClientError::InvalidResponse(_))
    ));
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn publish_extension_base64_encodes_the_wasm_and_parses_201() -> TestResult {
    const MANIFEST: &str = "name: search-pansou\nlabel: 搜索\n";
    const WASM: [u8; 8] = [0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00];
    let (origin, server) = fixture(|mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(line, "POST /api/v1/extensions/publish HTTP/1.1\r\n");
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert!(headers.contains("content-type: application/json\r\n"));
        let body = serde_json::from_slice::<Value>(&body).map_err(io::Error::other)?;
        assert_eq!(body["manifest"], json!(MANIFEST));
        assert_eq!(body["version"], json!("0.2.0"));
        let encoded = body["wasm"]
            .as_str()
            .expect("wasm should be serialized as base64 text");
        assert_eq!(STANDARD.decode(encoded).map_err(io::Error::other)?, WASM);
        json_response(
            &mut connection,
            "201 Created",
            "Location: /api/v1/extensions/search-pansou\r\n",
            &json!({
                "name": "search-pansou", "version": "0.2.0",
                "content_hash": "a".repeat(64), "revision": 5,
                "activated": true, "changed": true
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let result = runtime()?.block_on(client.publish_extension(MANIFEST, &WASM, Some("0.2.0")))?;
    assert_eq!(result.name, "search-pansou");
    assert_eq!(result.version.as_deref(), Some("0.2.0"));
    assert_eq!(result.revision, 5);
    assert!(result.activated);
    assert!(result.changed);
    assert!(result.error.is_none());
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn reload_extensions_parses_changed_entries() -> TestResult {
    let (origin, server) = fixture(|mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(line, "POST /api/v1/extensions/reload HTTP/1.1\r\n");
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "200 OK",
            "",
            &json!({
                "revision": 6,
                "extensions": [{
                    "name": "search-pansou", "version": "0.2.0",
                    "content_hash": "b".repeat(64), "revision": 6,
                    "activated": true, "changed": true
                }]
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let result = runtime()?.block_on(client.reload_extensions())?;
    assert_eq!(result.revision, 6);
    let [extension] = result.extensions.as_slice() else {
        panic!("expected one reloaded extension");
    };
    assert_eq!(extension.name, "search-pansou");
    assert!(extension.activated);
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn revision_carrying_writes_send_the_catalog_header_and_pass_409_through() -> TestResult {
    let runtime = runtime()?;
    let (origin, server) = fixture(|mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "PATCH /api/v1/extensions/search-pansou/config HTTP/1.1\r\n"
        );
        assert!(headers.contains("x-guyu-catalog-revision: 4\r\n"));
        assert_eq!(
            serde_json::from_slice::<Value>(&body).map_err(io::Error::other)?,
            json!({"LIMIT": 8})
        );
        json_response(
            &mut connection,
            "200 OK",
            "",
            &json!({"values": {"LIMIT": 8}, "configured_secrets": {"TOKEN": true}}),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let patch = serde_json::Map::from_iter([("LIMIT".to_owned(), json!(8))]);
    let status = runtime.block_on(client.patch_extension_config_at("search-pansou", &patch, 4))?;
    assert_eq!(status.values.get("LIMIT"), Some(&json!(8)));
    server.join().expect("fixture panicked")?;

    let grants: guyu_client::ExtensionGrants = serde_json::from_value(
        json!({"http.fetch": {"granted": true, "hosts": ["catalog.example.test"]}}),
    )?;
    let expected = serde_json::to_value(&grants)?;
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, _) = request(&mut connection)?;
        assert_eq!(
            line,
            "PUT /api/v1/extensions/search-pansou/grants HTTP/1.1\r\n"
        );
        assert!(headers.contains("x-guyu-catalog-revision: 4\r\n"));
        json_response(&mut connection, "200 OK", "", &expected)
    });
    let client = Client::new(&origin, TOKEN)?;
    let saved = runtime.block_on(client.put_extension_grants_at("search-pansou", &grants, 4))?;
    assert!(saved.get("http.fetch").is_some_and(|grant| grant.granted));
    server.join().expect("fixture panicked")?;

    let (origin, server) = fixture(|mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "POST /api/v1/extensions/search-pansou/actions/test HTTP/1.1\r\n"
        );
        assert!(headers.contains("x-guyu-catalog-revision: 4\r\n"));
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "409 Conflict",
            "",
            &json!({
                "error": {"code": "extension_catalog_changed", "message": "扩展目录已经变化"}
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let error = runtime
        .block_on(client.run_extension_action_at("search-pansou", "test", 4))
        .expect_err("stale revision");
    assert!(
        matches!(error, ClientError::Http { status: 409, .. }),
        "expected a 409 Guyu error, got {error:?}"
    );
    server.join().expect("fixture panicked")?;
    Ok(())
}

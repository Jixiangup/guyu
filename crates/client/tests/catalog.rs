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
use guyu_client::{CatalogVersion, Client, ClientError};
use serde_json::{Value, json};

const TOKEN: &str = "test-console-key";
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const INSTANCE: &str = "host-a";
const NEXT_INSTANCE: &str = "host-b";

type TestResult = Result<(), Box<dyn Error>>;

fn version(instance: &str, revision: u64) -> CatalogVersion {
    CatalogVersion {
        instance_id: instance.to_owned(),
        revision,
    }
}

fn catalog_headers(version: &CatalogVersion) -> String {
    format!(
        "X-Guyu-Catalog-Instance: {}\r\nX-Guyu-Catalog-Revision: {}\r\n",
        version.instance_id, version.revision
    )
}

fn assert_catalog_headers(headers: &str, version: &CatalogVersion) {
    assert!(
        headers.contains(&format!(
            "x-guyu-catalog-instance: {}\r\n",
            version.instance_id
        )),
        "missing catalog instance header in {headers:?}"
    );
    assert!(
        headers.contains(&format!(
            "x-guyu-catalog-revision: {}\r\n",
            version.revision
        )),
        "missing catalog revision header in {headers:?}"
    );
}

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
fn catalog_subscription_parses_consecutive_full_snapshots() -> TestResult {
    let first = json!({
        "instance_id": INSTANCE,
        "revision": 3,
        "extensions": [
            {"name": "search-pansou", "label": "搜索", "page": true, "version": "0.1.0"}
        ]
    });
    let second = json!({
        "instance_id": NEXT_INSTANCE,
        "revision": 1,
        "extensions": [
            {"name": "search-pansou", "label": "搜索", "page": true, "version": "0.1.0"},
            {"name": "search-hot", "label": "热门", "page": false}
        ]
    });
    let (origin, server) = fixture(move |mut connection| {
        open_catalog_sse(&mut connection)?;
        write_event(&mut connection, "catalog", &first)?;
        write_chunk(&mut connection, b": heartbeat\n\n")?;
        write_event(&mut connection, "catalog", &second)?;
        connection.write_all(b"0\r\n\r\n")
    });
    let client = Client::new(&origin, TOKEN)?;
    runtime()?.block_on(async {
        let mut subscription = client.subscribe_extension_catalog().await?;

        let snapshot = subscription.next().await?;
        assert_eq!(snapshot.version(), version(INSTANCE, 3));
        let [extension] = snapshot.extensions.as_slice() else {
            panic!("expected one extension in the first snapshot");
        };
        assert_eq!(extension.name, "search-pansou");
        assert_eq!(extension.version.as_deref(), Some("0.1.0"));
        assert!(extension.page);

        // 宿主重启后实例号变化，修订号从 1 重新开始；客户端必须接受新实例的快照。
        let snapshot = subscription.next().await?;
        assert_eq!(snapshot.version(), version(NEXT_INSTANCE, 1));
        assert_eq!(snapshot.extensions.len(), 2);
        assert_eq!(snapshot.extensions[1].name, "search-hot");
        assert!(!snapshot.extensions[1].page);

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
fn catalog_listing_sends_instance_and_revision_and_passes_409_through() -> TestResult {
    let runtime = runtime()?;
    let catalog = version(INSTANCE, 7);
    let response_catalog = catalog.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "GET /api/v1/extensions?limit=2&instance=host-a&revision=7 HTTP/1.1\r\n"
        );
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "200 OK",
            &catalog_headers(&response_catalog),
            &json!({
                "items": [declaration()], "limit": 2, "cursor": null,
                "next_cursor": "more", "instance_id": INSTANCE, "revision": 7
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let page = runtime.block_on(client.list_catalog_extensions(2, None, Some(&catalog)))?;
    assert_eq!(page.version(), catalog);
    assert_eq!(page.limit, 2);
    assert_eq!(page.next_cursor.as_deref(), Some("more"));
    let [extension] = page.items.as_slice() else {
        panic!("expected one extension");
    };
    assert_eq!(extension.name, "search-pansou");
    server.join().expect("fixture panicked")?;

    let stale = version(INSTANCE, 7);
    let (origin, server) = fixture(|mut connection| {
        let (line, _, _) = request(&mut connection)?;
        assert_eq!(
            line,
            "GET /api/v1/extensions?limit=2&instance=host-a&revision=7 HTTP/1.1\r\n"
        );
        json_response(
            &mut connection,
            "409 Conflict",
            "",
            &json!({
                "error": {
                    "code": "extension_catalog_changed",
                    "message": "扩展目录已经变化",
                    "details": {"instance_id": INSTANCE, "revision": 9}
                }
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let error = runtime
        .block_on(client.list_catalog_extensions(2, None, Some(&stale)))
        .expect_err("stale catalog version");
    let ClientError::Http {
        status: 409,
        error: Some(error),
        ..
    } = error
    else {
        panic!("expected a 409 Guyu error envelope, got {error:?}");
    };
    assert_eq!(error.code.as_str(), "extension_catalog_changed");
    let details = error.details.as_ref().expect("expected catalog details");
    assert_eq!(details.get("instance_id"), Some(&json!(INSTANCE)));
    assert_eq!(details.get("revision"), Some(&json!(9)));
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn extension_detail_reads_both_catalog_headers() -> TestResult {
    let runtime = runtime()?;
    let catalog = version(INSTANCE, 9);
    let response_catalog = catalog.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, _, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "GET /api/v1/extensions/search-pansou?instance=host-a&revision=9 HTTP/1.1\r\n"
        );
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "200 OK",
            &catalog_headers(&response_catalog),
            &declaration(),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let (extension, returned) =
        runtime.block_on(client.get_extension_at("search-pansou", Some(&catalog)))?;
    assert_eq!(returned, catalog);
    assert_eq!(extension.name, "search-pansou");
    server.join().expect("fixture panicked")?;

    // 只回写修订号、缺少实例号：响应不符合契约。
    let (origin, server) = fixture(|mut connection| {
        request(&mut connection)?;
        json_response(
            &mut connection,
            "200 OK",
            "X-Guyu-Catalog-Revision: 9\r\n",
            &declaration(),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    assert!(matches!(
        runtime.block_on(client.get_extension_at("search-pansou", None)),
        Err(ClientError::InvalidResponse(_))
    ));
    server.join().expect("fixture panicked")?;

    // 只回写实例号、缺少修订号：同样拒绝。
    let (origin, server) = fixture(|mut connection| {
        request(&mut connection)?;
        json_response(
            &mut connection,
            "200 OK",
            "X-Guyu-Catalog-Instance: host-a\r\n",
            &declaration(),
        )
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
    let catalog = version(INSTANCE, 9);
    let published = version(INSTANCE, 10);
    let request_catalog = catalog.clone();
    let response_catalog = published.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(line, "POST /api/v1/extensions/publish HTTP/1.1\r\n");
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert!(headers.contains("content-type: application/json\r\n"));
        assert_catalog_headers(&headers, &request_catalog);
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
            &format!(
                "Location: /api/v1/extensions/search-pansou\r\n{}",
                catalog_headers(&response_catalog)
            ),
            &json!({
                "name": "search-pansou", "version": "0.2.0",
                "content_hash": "a".repeat(64), "instance_id": INSTANCE,
                "revision": 10, "changed": true
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let result = runtime()?.block_on(client.publish_extension(
        MANIFEST,
        &WASM,
        Some("0.2.0"),
        Some(&catalog),
    ))?;
    assert_eq!(result.name, "search-pansou");
    assert_eq!(result.version.as_deref(), Some("0.2.0"));
    assert_eq!(result.content_hash, "a".repeat(64));
    assert_eq!(result.version(), published);
    assert!(result.changed);
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn reload_extensions_parses_changed_entries() -> TestResult {
    let catalog = version(INSTANCE, 6);
    let reloaded = version(INSTANCE, 7);
    let request_catalog = catalog.clone();
    let response_catalog = reloaded.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(line, "POST /api/v1/extensions/reload HTTP/1.1\r\n");
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert_catalog_headers(&headers, &request_catalog);
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "200 OK",
            &catalog_headers(&response_catalog),
            &json!({
                "instance_id": INSTANCE,
                "revision": 7,
                "extensions": [{
                    "name": "search-pansou", "version": "0.2.0",
                    "content_hash": "b".repeat(64), "instance_id": INSTANCE,
                    "revision": 7, "changed": true
                }]
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let result = runtime()?.block_on(client.reload_extensions(Some(&catalog)))?;
    assert_eq!(result.version(), reloaded);
    let [extension] = result.extensions.as_slice() else {
        panic!("expected one reloaded extension");
    };
    assert_eq!(extension.name, "search-pansou");
    assert_eq!(extension.version(), reloaded);
    assert!(extension.changed);
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn catalog_versioned_writes_send_both_headers_and_pass_409_through() -> TestResult {
    let runtime = runtime()?;
    let catalog = version(INSTANCE, 4);
    let request_catalog = catalog.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "PATCH /api/v1/extensions/search-pansou/config HTTP/1.1\r\n"
        );
        assert_catalog_headers(&headers, &request_catalog);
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
    let status =
        runtime.block_on(client.patch_extension_config_at("search-pansou", &patch, &catalog))?;
    assert_eq!(status.values.get("LIMIT"), Some(&json!(8)));
    server.join().expect("fixture panicked")?;

    let grants: guyu_client::ExtensionGrants = serde_json::from_value(
        json!({"http.fetch": {"granted": true, "hosts": ["catalog.example.test"]}}),
    )?;
    let expected = serde_json::to_value(&grants)?;
    let catalog = version(INSTANCE, 4);
    let request_catalog = catalog.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, _) = request(&mut connection)?;
        assert_eq!(
            line,
            "PUT /api/v1/extensions/search-pansou/grants HTTP/1.1\r\n"
        );
        assert_catalog_headers(&headers, &request_catalog);
        json_response(&mut connection, "200 OK", "", &expected)
    });
    let client = Client::new(&origin, TOKEN)?;
    let saved =
        runtime.block_on(client.put_extension_grants_at("search-pansou", &grants, &catalog))?;
    assert!(saved.get("http.fetch").is_some_and(|grant| grant.granted));
    server.join().expect("fixture panicked")?;

    let catalog = version(INSTANCE, 4);
    let request_catalog = catalog.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "POST /api/v1/extensions/search-pansou/actions/test HTTP/1.1\r\n"
        );
        assert_catalog_headers(&headers, &request_catalog);
        assert!(body.is_empty());
        json_response(
            &mut connection,
            "409 Conflict",
            "",
            &json!({
                "error": {
                    "code": "extension_catalog_changed",
                    "message": "扩展目录已经变化",
                    "details": {"instance_id": INSTANCE, "revision": 11}
                }
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let error = runtime
        .block_on(client.run_extension_action_at("search-pansou", "test", &catalog))
        .expect_err("stale catalog version");
    let ClientError::Http {
        status: 409,
        error: Some(error),
        ..
    } = error
    else {
        panic!("expected a 409 Guyu error envelope, got {error:?}");
    };
    assert_eq!(error.code.as_str(), "extension_catalog_changed");
    let details = error.details.as_ref().expect("expected catalog details");
    assert_eq!(details.get("instance_id"), Some(&json!(INSTANCE)));
    assert_eq!(details.get("revision"), Some(&json!(11)));
    server.join().expect("fixture panicked")?;
    Ok(())
}

#[test]
fn store_install_sends_the_catalog_version_headers() -> TestResult {
    let catalog = version(INSTANCE, 5);
    let installed = version(INSTANCE, 6);
    let request_catalog = catalog.clone();
    let response_catalog = installed.clone();
    let (origin, server) = fixture(move |mut connection| {
        let (line, headers, body) = request(&mut connection)?;
        assert_eq!(
            line,
            "POST /api/v1/store-extensions/search-example/install HTTP/1.1\r\n"
        );
        assert!(headers.contains("authorization: bearer test-console-key\r\n"));
        assert_catalog_headers(&headers, &request_catalog);
        assert_eq!(
            serde_json::from_slice::<Value>(&body).map_err(io::Error::other)?,
            json!({"version": "0.1.0"})
        );
        json_response(
            &mut connection,
            "201 Created",
            &catalog_headers(&response_catalog),
            &json!({
                "name": "search-example", "version": "0.1.0",
                "instance_id": INSTANCE, "revision": 6
            }),
        )
    });
    let client = Client::new(&origin, TOKEN)?;
    let result = runtime()?.block_on(client.install_store_extension(
        "search-example",
        "0.1.0",
        Some(&catalog),
    ))?;
    assert_eq!(result.name, "search-example");
    assert_eq!(result.version, "0.1.0");
    assert_eq!(result.instance_id, installed.instance_id);
    assert_eq!(result.revision, installed.revision);
    server.join().expect("fixture panicked")?;
    Ok(())
}

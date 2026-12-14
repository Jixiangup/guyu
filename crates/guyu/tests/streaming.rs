//! WebSocket 与 SSE：起真实回环端口，走完整的握手、快照、增量。

mod support;

use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use guyu_core::ScheduleStatus;
use serde_json::{Value, json};
use support::{Harness, TOKEN, harness, seed_deciding, seed_task};
use tokio::net::TcpListener;
use tokio_tungstenite::{
    connect_async,
    tungstenite::{Message, client::IntoClientRequest, http::HeaderValue},
};

async fn serve(harness: &Harness) -> String {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定回环端口");
    let addr = listener.local_addr().expect("本地地址");
    let app = harness.app.clone();
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            panic!("测试服务异常退出:{error}");
        }
    });
    addr.to_string()
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

async fn connect(addr: &str, query: &str) -> Socket {
    let mut request = format!("ws://{addr}/api/v1/events{query}")
        .into_client_request()
        .expect("请求应能构造");
    request.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {TOKEN}")).expect("合法头值"),
    );
    connect_async(request).await.expect("握手应成功").0
}

async fn next_event(socket: &mut Socket) -> Value {
    loop {
        let message = tokio::time::timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("3 秒内应收到消息")
            .expect("连接未关闭")
            .expect("帧应有效");
        if let Message::Text(text) = message {
            return serde_json::from_str(text.as_str()).expect("文本帧是事件 JSON");
        }
    }
}

async fn no_event_within(socket: &mut Socket, wait: Duration) -> bool {
    tokio::time::timeout(wait, socket.next()).await.is_err()
}

fn api(addr: &str, path: &str) -> String {
    format!("http://{addr}{path}")
}

#[tokio::test]
async fn websocket_sends_snapshot_then_increments() {
    let h = harness();
    let existing = seed_task(&h, "已有任务", ScheduleStatus::Running);
    let addr = serve(&h).await;
    let mut socket = connect(&addr, "").await;

    let snapshot = next_event(&mut socket).await;
    assert_eq!(snapshot["task_id"], existing.as_str());
    assert_eq!(snapshot["status"], "running");
    assert!(snapshot.get("stage").is_none());
    assert!(snapshot["at"].as_i64().unwrap_or(0) > 0);

    let client = reqwest::Client::new();
    let created: Value = client
        .post(api(&addr, "/api/v1/tasks"))
        .bearer_auth(TOKEN)
        .json(&json!({"title": "新任务", "kind": "series", "episodes": [1]}))
        .send()
        .await
        .expect("创建请求")
        .json()
        .await
        .expect("创建响应");
    let new_id = created["id"].as_str().expect("id").to_string();

    let draft = next_event(&mut socket).await;
    assert_eq!(draft["task_id"], new_id.as_str());
    assert_eq!(draft["status"], "draft");
    assert_eq!(draft["actions"]["start"], true);

    client
        .post(api(&addr, &format!("/api/v1/tasks/{new_id}/start")))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("开始请求");
    let queued = next_event(&mut socket).await;
    assert_eq!(queued["task_id"], new_id.as_str());
    assert_eq!(queued["status"], "queued");

    client
        .post(api(&addr, &format!("/api/v1/tasks/{new_id}/cancel")))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("取消请求");
    let cancelled = next_event(&mut socket).await;
    assert_eq!(cancelled["task_id"], new_id.as_str());
    assert_eq!(cancelled["status"], "cancelled");
    assert!(cancelled.get("candidates").is_none());
}

#[tokio::test]
async fn websocket_filters_by_task_id_and_status() {
    let h = harness();
    let first = seed_task(&h, "一", ScheduleStatus::Queued);
    let second = seed_deciding(&h, "二", &["a", "b"]);
    let addr = serve(&h).await;

    let mut by_task = connect(&addr, &format!("?task_id={first}")).await;
    let snapshot = next_event(&mut by_task).await;
    assert_eq!(snapshot["task_id"], first.as_str());
    assert!(
        no_event_within(&mut by_task, Duration::from_millis(200)).await,
        "别的任务的快照不应推送"
    );

    let mut by_status = connect(&addr, "?status=parked").await;
    let parked = next_event(&mut by_status).await;
    assert_eq!(parked["task_id"], second.as_str());
    assert_eq!(
        parked["candidates"].as_array().map(Vec::len),
        Some(2),
        "等待选择的事件携带候选"
    );
    assert!(no_event_within(&mut by_status, Duration::from_millis(200)).await);
}

#[tokio::test]
async fn websocket_requires_bearer_header_not_query() {
    let h = harness();
    let addr = serve(&h).await;

    let no_header = connect_async(format!("ws://{addr}/api/v1/events"))
        .await
        .expect_err("无鉴权头应被拒绝");
    assert!(format!("{no_header}").contains("401"), "{no_header}");

    let in_query = connect_async(format!("ws://{addr}/api/v1/events?token={TOKEN}"))
        .await
        .expect_err("query 传 token 应被拒绝");
    assert!(format!("{in_query}").contains("401"), "{in_query}");
}

#[tokio::test]
async fn websocket_answers_ping_frames_and_text_ping() {
    let h = harness();
    let addr = serve(&h).await;
    let mut socket = connect(&addr, "").await;

    socket
        .send(Message::Ping(b"hi".to_vec().into()))
        .await
        .expect("发送 Ping");
    let pong = tokio::time::timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("应收到 Pong")
        .expect("连接未关闭")
        .expect("帧有效");
    assert!(matches!(pong, Message::Pong(_)), "{pong:?}");

    socket
        .send(Message::Text(r#"{"type":"ping"}"#.into()))
        .await
        .expect("发送文本 ping");
    let reply = next_event(&mut socket).await;
    assert_eq!(reply, json!({"type": "pong"}));

    assert!(
        no_event_within(&mut socket, Duration::from_millis(400)).await,
        "服务端不主动断开，也不主动发消息"
    );
}

#[tokio::test]
async fn sse_streams_snapshot_with_sequence_ids() {
    let h = harness();
    let first = seed_task(&h, "一", ScheduleStatus::Queued);
    let second = seed_task(&h, "二", ScheduleStatus::Done);
    let addr = serve(&h).await;

    let mut response = reqwest::Client::new()
        .get(api(&addr, "/api/v1/events/stream"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("SSE 请求");
    assert_eq!(response.status(), 200);
    let content_type = response.headers()["content-type"]
        .to_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        content_type.starts_with("text/event-stream"),
        "{content_type}"
    );

    let mut text = String::new();
    while text.matches("event: task").count() < 2 {
        let chunk = tokio::time::timeout(Duration::from_secs(3), response.chunk())
            .await
            .expect("应在 3 秒内收到数据")
            .expect("读取响应")
            .expect("流未结束");
        text.push_str(&String::from_utf8_lossy(&chunk));
    }

    assert!(
        text.contains("id: 1\n") && text.contains("id: 2\n"),
        "{text}"
    );
    let data_lines: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("data: "))
        .collect();
    let ids: Vec<String> = data_lines
        .iter()
        .map(|line| {
            serde_json::from_str::<Value>(line).expect("data 是事件 JSON")["task_id"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    assert_eq!(ids, [first, second], "快照按最近更新从旧到新");
}

#[tokio::test]
async fn sse_requires_auth_and_supports_filters() {
    let h = harness();
    let wanted = seed_task(&h, "要的", ScheduleStatus::Done);
    seed_task(&h, "不要的", ScheduleStatus::Queued);
    let addr = serve(&h).await;
    let client = reqwest::Client::new();

    let denied = client
        .get(api(&addr, "/api/v1/events/stream"))
        .send()
        .await
        .expect("请求");
    assert_eq!(denied.status(), 401);

    let mut response = client
        .get(api(&addr, "/api/v1/events/stream?status=done"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("SSE 请求");
    let chunk = tokio::time::timeout(Duration::from_secs(3), response.chunk())
        .await
        .expect("应收到数据")
        .expect("读取响应")
        .expect("流未结束");
    let text = String::from_utf8_lossy(&chunk);
    assert!(
        text.contains(&format!("\"task_id\":\"{wanted}\"")),
        "{text}"
    );
    assert!(!text.contains("queued"), "{text}");
}

#[tokio::test]
async fn sse_stream_stays_open_when_idle() {
    // 15 秒心跳间隔不适合在测试里真等，这里只确认空闲时连接保持打开。
    let h = harness();
    let addr = serve(&h).await;
    let mut response = reqwest::Client::new()
        .get(api(&addr, "/api/v1/events/stream"))
        .bearer_auth(TOKEN)
        .send()
        .await
        .expect("SSE 请求");

    let waited = tokio::time::timeout(Duration::from_millis(300), response.chunk()).await;
    assert!(waited.is_err(), "空闲时流保持打开");
}

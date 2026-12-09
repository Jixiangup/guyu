//! Webhook 出站：签名、只推阶段变更与终态、失败退避。

mod support;

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use guyu_core::{RunStatus, ScheduleStatus, TaskEvent};
use guyu_host::webhook::{WebhookOptions, WebhookTarget, sign, spawn_dispatcher};
use support::{harness_with, seed_task};
use tokio::net::TcpListener;

const SECRET: &str = "a-very-long-secret-1234";

#[derive(Default)]
struct Received {
    requests: Mutex<Vec<(HeaderMap, Bytes)>>,
    fail_first: Mutex<usize>,
}

async fn receive(
    State(received): State<Arc<Received>>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let mut fail_first = received.fail_first.lock().expect("锁");
    received.requests.lock().expect("锁").push((headers, body));
    if *fail_first > 0 {
        *fail_first -= 1;
        return StatusCode::INTERNAL_SERVER_ERROR;
    }
    StatusCode::OK
}

async fn receiver(fail_first: usize) -> (String, Arc<Received>) {
    let received = Arc::new(Received {
        requests: Mutex::default(),
        fail_first: Mutex::new(fail_first),
    });
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("绑定回环端口");
    let url = format!("http://{}/hook", listener.local_addr().expect("本地地址"));
    let app = Router::new()
        .route("/hook", post(receive))
        .with_state(received.clone());
    tokio::spawn(async move {
        if let Err(error) = axum::serve(listener, app).await {
            panic!("接收端异常退出:{error}");
        }
    });
    (url, received)
}

fn fast_options() -> WebhookOptions {
    WebhookOptions {
        retry_delays: vec![
            Duration::from_millis(30),
            Duration::from_millis(60),
            Duration::from_millis(90),
        ],
        request_timeout: Duration::from_secs(2),
    }
}

fn event(status: guyu_core::RunStatus, step: Option<&str>, progress: u8) -> TaskEvent {
    let mut event = TaskEvent::new("42", status, progress, 1_796_630_700_000);
    event.step = step.map(str::to_string);
    event
}

#[test]
fn signature_is_hmac_sha256_over_raw_body() {
    // RFC 4231 test case 2 的 key/data 换成项目用的 `sha256=` 前缀格式。
    let signature = sign("Jefe", b"what do ya want for nothing?");
    assert_eq!(
        signature,
        "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
    );
}

#[tokio::test]
async fn pushes_stage_changes_and_terminal_but_not_progress() {
    let h = harness_with(Default::default(), None);
    let (url, received) = receiver(0).await;
    spawn_dispatcher(
        &h.bus,
        h.engine.state.clone(),
        Arc::new(tokio::sync::RwLock::new(Some(WebhookTarget {
            url,
            secret: SECRET.into(),
        }))),
        fast_options(),
    )
    .expect("启动分发器");

    h.bus
        .publish(event(RunStatus::Running, Some("search-pansou"), 0));
    h.bus
        .publish(event(RunStatus::Running, Some("search-pansou"), 10));
    h.bus
        .publish(event(RunStatus::Running, Some("search-pansou"), 20));
    h.bus
        .publish(event(RunStatus::Running, Some("validator-pansou"), 20));
    h.bus
        .publish(event(RunStatus::Running, Some("validator-pansou"), 25));
    h.bus.publish(event(RunStatus::Done, None, 100));
    tokio::time::sleep(Duration::from_millis(500)).await;

    let requests = received.requests.lock().expect("锁").clone();
    let steps: Vec<String> = requests
        .iter()
        .map(|(_, body)| {
            let event: TaskEvent = serde_json::from_slice(body).expect("事件 JSON");
            event
                .step
                .clone()
                .unwrap_or_else(|| event.status.as_str().to_string())
        })
        .collect();
    assert_eq!(
        steps,
        ["search-pansou", "validator-pansou", "done"],
        "进度事件不推"
    );

    let (headers, body) = &requests[0];
    assert_eq!(headers["content-type"], "application/json");
    assert_eq!(headers["x-guyu-event"], "task");
    assert_eq!(
        headers["x-guyu-signature"].to_str().unwrap_or_default(),
        sign(SECRET, body)
    );
}

#[tokio::test]
async fn retries_with_backoff_then_succeeds() {
    let h = harness_with(Default::default(), None);
    let (url, received) = receiver(2).await;
    spawn_dispatcher(
        &h.bus,
        h.engine.state.clone(),
        Arc::new(tokio::sync::RwLock::new(Some(WebhookTarget {
            url,
            secret: SECRET.into(),
        }))),
        fast_options(),
    )
    .expect("启动分发器");

    h.bus.publish(event(RunStatus::Failed, None, 100));
    tokio::time::sleep(Duration::from_millis(600)).await;

    assert_eq!(
        received.requests.lock().expect("锁").len(),
        3,
        "失败两次后第三次成功，共 3 次请求"
    );
}

#[tokio::test]
async fn gives_up_after_three_retries_without_affecting_others() {
    let h = harness_with(Default::default(), None);
    let (url, received) = receiver(usize::MAX).await;
    spawn_dispatcher(
        &h.bus,
        h.engine.state.clone(),
        Arc::new(tokio::sync::RwLock::new(Some(WebhookTarget {
            url,
            secret: SECRET.into(),
        }))),
        fast_options(),
    )
    .expect("启动分发器");

    h.bus.publish(event(RunStatus::Done, None, 100));
    tokio::time::sleep(Duration::from_millis(800)).await;

    assert_eq!(
        received.requests.lock().expect("锁").len(),
        4,
        "首次 + 3 次重试"
    );
}

#[tokio::test]
async fn registered_webhooks_receive_events_with_their_own_secret() {
    let h = harness_with(Default::default(), None);
    let (url, received) = receiver(0).await;
    h.engine.state.webhook_add(&url, SECRET).expect("注册");
    spawn_dispatcher(
        &h.bus,
        h.engine.state.clone(),
        Arc::new(tokio::sync::RwLock::new(None)),
        fast_options(),
    )
    .expect("启动分发器");
    seed_task(&h, "占位", ScheduleStatus::Queued);

    h.bus.publish(event(RunStatus::Done, None, 100));
    tokio::time::sleep(Duration::from_millis(300)).await;

    let requests = received.requests.lock().expect("锁").clone();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].0["x-guyu-signature"]
            .to_str()
            .unwrap_or_default(),
        sign(SECRET, &requests[0].1)
    );
}

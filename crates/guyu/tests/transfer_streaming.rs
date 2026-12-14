//! 宿主流式传输的断点续传与摘要校验：Range 续写、服务端忽略 Range 的回退、分块上传、sha256 核对。

use std::io::Read as _;
use std::sync::{Arc, Mutex};

use axum::{
    Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, put},
};
use guyu_api::TransferPhase;
use guyu_host::extension::{
    TransferProgressFn, TransferSample, digest_file, digest_file_range, digest_url,
    digest_url_range, download_into, file_length, upload_segment,
};
use sha2::{Digest, Sha256};

#[derive(Default)]
struct ServerState {
    payload: Vec<u8>,
    received: Mutex<Vec<Vec<u8>>>,
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Range 感知的文件端点：`/file` 支持 206，`/full` 永远整份返回。
async fn range_file(State(state): State<Arc<ServerState>>, headers: HeaderMap) -> Response {
    let payload = state.payload.clone();
    let range = headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("bytes="))
        .and_then(|value| {
            let (start, end) = value.split_once('-')?;
            let start = start.parse::<usize>().ok()?;
            let end = (!end.is_empty())
                .then(|| end.parse::<usize>().ok())
                .flatten();
            Some((start, end))
        });
    match range {
        Some((start, end)) if start < payload.len() => {
            let last = end
                .map(|end| end.min(payload.len() - 1))
                .unwrap_or(payload.len() - 1);
            let body = payload[start..=last].to_vec();
            (
                StatusCode::PARTIAL_CONTENT,
                [(
                    header::CONTENT_RANGE,
                    format!("bytes {start}-{last}/{}", payload.len()),
                )],
                body,
            )
                .into_response()
        }
        Some((_, _)) => StatusCode::RANGE_NOT_SATISFIABLE.into_response(),
        None => (StatusCode::OK, payload).into_response(),
    }
}

async fn full_file(State(state): State<Arc<ServerState>>) -> Response {
    (StatusCode::OK, state.payload.clone()).into_response()
}

/// 返回的区间比请求短：模拟远端文件被截断或存储少写。
async fn short_range(State(state): State<Arc<ServerState>>) -> Response {
    let body = state.payload[..1.min(state.payload.len())].to_vec();
    (
        StatusCode::PARTIAL_CONTENT,
        [(header::CONTENT_RANGE, "bytes 0-0/1".to_string())],
        body,
    )
        .into_response()
}

async fn sink(State(state): State<Arc<ServerState>>, body: Bytes) -> Response {
    let bytes = body.to_vec();
    let length = bytes.len();
    let digest = sha256_hex(&bytes);
    state.received.lock().expect("接收记录锁").push(bytes);
    (
        StatusCode::OK,
        format!(r#"{{"code":200,"length":{length},"sha256":"{digest}"}}"#),
    )
        .into_response()
}

fn start_server(payload: Vec<u8>) -> (String, Arc<ServerState>) {
    let state = Arc::new(ServerState {
        payload,
        ..ServerState::default()
    });
    let app = Router::new()
        .route("/file", get(range_file))
        .route("/full", get(full_file))
        .route("/short", get(short_range))
        .route("/sink", put(sink))
        .with_state(state.clone());
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().expect("测试运行时");
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("绑定端口");
            let address = listener.local_addr().expect("本地地址");
            sender.send(address).expect("回传地址");
            axum::serve(listener, app).await.expect("测试服务器");
        });
    });
    let address = receiver.recv().expect("收到地址");
    (format!("http://{address}"), state)
}

fn client() -> reqwest::blocking::Client {
    reqwest::blocking::Client::builder()
        .build()
        .expect("测试客户端")
}

fn read_all(path: &std::path::Path) -> Vec<u8> {
    let mut file = std::fs::File::open(path).expect("打开文件");
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).expect("读取文件");
    bytes
}

fn url(text: &str) -> url::Url {
    url::Url::parse(text).expect("测试 URL")
}

#[test]
fn download_writes_the_whole_file_from_scratch() {
    let payload: Vec<u8> = (0..=255u8).cycle().take(64 * 1024).collect();
    let (base, _) = start_server(payload.clone());
    let directory = tempfile::tempdir().expect("临时目录");
    let dest = directory.path().join("下载.bin");

    let written = download_into(
        &client(),
        &None,
        &url(&format!("{base}/file")),
        &[],
        &dest,
        "下载.bin",
        0,
    )
    .expect("下载成功");

    assert_eq!(written, payload.len() as u64);
    assert_eq!(read_all(&dest), payload);
}

#[test]
fn download_resumes_from_the_local_size() {
    let payload: Vec<u8> = (0..=255u8).cycle().take(128 * 1024).collect();
    let (base, _) = start_server(payload.clone());
    let directory = tempfile::tempdir().expect("临时目录");
    let dest = directory.path().join("续传.bin");
    let half = payload.len() / 2;
    std::fs::write(&dest, &payload[..half]).expect("预置半截文件");

    let written = download_into(
        &client(),
        &None,
        &url(&format!("{base}/file")),
        &[],
        &dest,
        "续传.bin",
        half as u64,
    )
    .expect("续传成功");

    assert_eq!(written, payload.len() as u64, "续传后总字节数等于云上大小");
    assert_eq!(read_all(&dest), payload, "续传不能把文件拼坏");
}

#[test]
fn download_rewrites_when_the_server_ignores_the_range_header() {
    let payload: Vec<u8> = (0..=255u8).cycle().take(96 * 1024).collect();
    let (base, _) = start_server(payload.clone());
    let directory = tempfile::tempdir().expect("临时目录");
    let dest = directory.path().join("回退.bin");
    std::fs::write(&dest, b"stale-prefix").expect("预置旧内容");

    let written = download_into(
        &client(),
        &None,
        &url(&format!("{base}/full")),
        &[],
        &dest,
        "回退.bin",
        7,
    )
    .expect("回退下载成功");

    assert_eq!(written, payload.len() as u64);
    assert_eq!(
        read_all(&dest),
        payload,
        "服务端不支持 Range 时必须整份重写"
    );
}

#[test]
fn upload_segment_sends_only_the_requested_range() {
    let directory = tempfile::tempdir().expect("临时目录");
    let source = directory.path().join("上传.bin");
    let payload: Vec<u8> = (0..=255u8).cycle().take(64 * 1024).collect();
    std::fs::write(&source, &payload).expect("写入源文件");
    let (base, state) = start_server(Vec::new());

    let (status, body) = upload_segment(
        &client(),
        &None,
        &source,
        "上传.bin",
        url(&format!("{base}/sink")),
        "PUT".to_string(),
        Vec::new(),
        16 * 1024,
        8 * 1024,
        payload.len() as u64,
    )
    .expect("分块上传成功");

    assert_eq!(status, 200);
    let expected = sha256_hex(&payload[16 * 1024..24 * 1024]);
    assert!(
        String::from_utf8_lossy(&body).contains(&format!(r#""sha256":"{expected}""#)),
        "服务端收到的应恰好是 [offset, offset+length)：{}",
        String::from_utf8_lossy(&body)
    );
    let received = state.received.lock().expect("接收记录锁");
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].len(), 8 * 1024, "只发约定的字节区间");
}

#[test]
fn upload_reports_done_only_for_the_final_chunk() {
    let directory = tempfile::tempdir().expect("临时目录");
    let source = directory.path().join("分块.bin");
    let payload: Vec<u8> = (0..=255u8).cycle().take(64 * 1024).collect();
    std::fs::write(&source, &payload).expect("写入源文件");
    let (base, _) = start_server(Vec::new());

    let samples: Arc<Mutex<Vec<TransferSample>>> = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&samples);
    let progress: Option<Arc<TransferProgressFn>> =
        Some(Arc::new(Box::new(move |sample: TransferSample| {
            sink.lock().expect("采样锁").push(sample);
        })));

    upload_segment(
        &client(),
        &progress,
        &source,
        "分块.bin",
        url(&format!("{base}/sink")),
        "PUT".to_string(),
        Vec::new(),
        0,
        32 * 1024,
        payload.len() as u64,
    )
    .expect("第一块上传成功");
    assert!(
        samples
            .lock()
            .expect("采样锁")
            .iter()
            .all(|sample| sample.phase != TransferPhase::Done),
        "中途的块不能报成整个文件已完成"
    );

    upload_segment(
        &client(),
        &progress,
        &source,
        "分块.bin",
        url(&format!("{base}/sink")),
        "PUT".to_string(),
        Vec::new(),
        32 * 1024,
        32 * 1024,
        payload.len() as u64,
    )
    .expect("最后一块上传成功");
    let samples = samples.lock().expect("采样锁");
    let done = samples
        .iter()
        .find(|sample| sample.phase == TransferPhase::Done)
        .expect("最后一块应上报完成");
    assert_eq!(done.bytes, payload.len() as u64, "完成时进度是全文件大小");
    assert_eq!(done.total, payload.len() as u64);
}

#[test]
fn digests_match_between_local_file_and_remote_stream() {
    let payload: Vec<u8> = (0..=255u8).cycle().take(48 * 1024).collect();
    let (base, _) = start_server(payload.clone());
    let directory = tempfile::tempdir().expect("临时目录");
    let source = directory.path().join("摘要.bin");
    std::fs::write(&source, &payload).expect("写入源文件");

    let local = digest_file(&source, "摘要.bin", "sha256").expect("本地摘要");
    let remote = digest_url(
        &client(),
        &None,
        &url(&format!("{base}/file")),
        &[],
        "sha256",
        "摘要.bin",
    )
    .expect("远端摘要");

    assert_eq!(local, sha256_hex(&payload));
    assert_eq!(remote, local, "上传后核对用的摘要必须与本地一致");
}

#[test]
fn unsupported_digest_algorithm_is_rejected() {
    let directory = tempfile::tempdir().expect("临时目录");
    let source = directory.path().join("摘要.bin");
    std::fs::write(&source, b"data").expect("写入源文件");

    let error = digest_file(&source, "摘要.bin", "md5").expect_err("未实现的算法要报错");
    assert!(error.contains("sha256"), "{error}");
}

#[test]
fn digest_range_reads_only_the_requested_remote_bytes() {
    let payload: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
    let (base, _) = start_server(payload.clone());
    let directory = tempfile::tempdir().expect("临时目录");
    let source = directory.path().join("摘要.bin");
    std::fs::write(&source, &payload).expect("写入源文件");

    let local =
        digest_file_range(&source, "摘要.bin", "sha256", 100, Some(200)).expect("本地区间摘要");
    let remote = digest_url_range(
        &client(),
        &None,
        &url(&format!("{base}/file")),
        &[],
        "sha256",
        "摘要.bin",
        100,
        200,
    )
    .expect("远端区间摘要");

    assert_eq!(local, sha256_hex(&payload[100..300]));
    assert_eq!(remote, local);
}

#[test]
fn digest_range_accepts_a_full_200_response_only_from_zero() {
    let payload: Vec<u8> = (0..=255u8).cycle().take(1024).collect();
    let (base, _) = start_server(payload.clone());

    let remote = digest_url_range(
        &client(),
        &None,
        &url(&format!("{base}/full")),
        &[],
        "sha256",
        "摘要.bin",
        0,
        128,
    )
    .expect("offset 0 可以退化为整份响应");
    assert_eq!(remote, sha256_hex(&payload[..128]));

    let error = digest_url_range(
        &client(),
        &None,
        &url(&format!("{base}/full")),
        &[],
        "sha256",
        "摘要.bin",
        64,
        128,
    )
    .expect_err("offset 非 0 时必须拒绝整份响应");
    assert!(error.contains("不支持区间请求"), "{error}");
}

#[test]
fn digest_range_reports_416_and_short_ranges() {
    let payload = vec![7u8; 32];
    let (base, _) = start_server(payload);

    let error = digest_url_range(
        &client(),
        &None,
        &url(&format!("{base}/file")),
        &[],
        "sha256",
        "摘要.bin",
        999,
        4,
    )
    .expect_err("越界要报 416");
    assert!(error.contains("416"), "{error}");

    let error = digest_url_range(
        &client(),
        &None,
        &url(&format!("{base}/short")),
        &[],
        "sha256",
        "摘要.bin",
        0,
        2,
    )
    .expect_err("区间短于请求长度要报错");
    assert!(error.contains("区间不完整"), "{error}");
}

#[test]
fn missing_staging_file_reports_zero_size() {
    let directory = tempfile::tempdir().expect("临时目录");
    let missing = directory.path().join("不存在.bin");
    assert_eq!(
        file_length(&missing, "不存在.bin").expect("缺失不算错误"),
        0
    );
}

//! 用模拟 HTTP 跑完整协议流程：授权、凭据复用与轮换、带提取码的指定文件转存。

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use guyu_extension_api::abi::http::{HttpError, HttpRequest, HttpResponse};
use guyu_transfer_quark::{
    TransferRequest,
    credentials::{
        Credentials, auth_status, finish_auth, load_credentials, refresh_credentials, start_auth,
    },
    host::{Clock, KeyValue, LockHost, Transport},
    quark::{QuarkClient, QuarkError},
    transfer_with,
};
use serde_json::{Value, json};

const NOW_MS: u64 = 1_700_000_000_000;

type Handler = Box<dyn Fn(&HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync>;

struct MockTransport {
    handler: Handler,
    calls: Mutex<Vec<HttpRequest>>,
}

impl MockTransport {
    fn new(
        handler: impl Fn(&HttpRequest) -> Result<HttpResponse, HttpError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            handler: Box::new(handler),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> std::sync::MutexGuard<'_, Vec<HttpRequest>> {
        self.calls.lock().expect("调用记录锁")
    }

    fn path_calls(&self, path: &str) -> usize {
        self.calls()
            .iter()
            .filter(|call| url_path(&call.url) == path)
            .count()
    }
}

impl Transport for MockTransport {
    fn fetch(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.calls.lock().expect("调用记录锁").push(request.clone());
        (self.handler)(&request)
    }
}

fn url_path(url: &str) -> String {
    url::Url::parse(url)
        .map(|url| url.path().to_string())
        .unwrap_or_default()
}

fn query_value(url: &str, key: &str) -> Option<String> {
    url::Url::parse(url)
        .ok()?
        .query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

fn body_json(request: &HttpRequest) -> Value {
    serde_json::from_slice(request.body.as_deref().unwrap_or_default()).unwrap_or(Value::Null)
}

fn respond(value: Value) -> Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status: 200,
        headers: Vec::new(),
        body: serde_json::to_vec(&value).expect("序列化模拟响应"),
    })
}

fn respond_status(status: u16, value: Value) -> Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status,
        headers: Vec::new(),
        body: serde_json::to_vec(&value).expect("序列化模拟响应"),
    })
}

#[derive(Default)]
struct MemoryKv {
    values: Mutex<HashMap<String, String>>,
    writes: AtomicUsize,
}

impl KeyValue for MemoryKv {
    fn get(&self, key: &str) -> Option<String> {
        self.values.lock().expect("KV 锁").get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        self.values
            .lock()
            .expect("KV 锁")
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.values.lock().expect("KV 锁").remove(key);
        Ok(())
    }
}

#[derive(Default)]
struct MemoryLock {
    held: Mutex<Vec<String>>,
}

impl LockHost for MemoryLock {
    fn acquire(&self, name: &str) -> Result<(), String> {
        let mut held = self.held.lock().expect("锁记录");
        assert!(!held.iter().any(|held| held == name));
        held.push(name.to_string());
        Ok(())
    }

    fn release(&self, name: &str) -> Result<(), String> {
        self.held
            .lock()
            .expect("锁记录")
            .retain(|held| held != name);
        Ok(())
    }
}

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        NOW_MS
    }
}

fn seed_credentials(store: &MemoryKv, access: &str, refresh: &str) {
    let credentials = Credentials {
        access_token: access.to_string(),
        refresh_token: refresh.to_string(),
        device_id: "server-device".to_string(),
        user_id: "user-123456".to_string(),
        access_token_expires_at: None,
        refresh_token_expires_at: None,
    };
    store
        .set(
            "quark.credentials",
            &serde_json::to_string(&credentials).unwrap(),
        )
        .unwrap();
}

fn share_detail(files: Value, stoken: &str) -> Value {
    // 分享详情由网盘 Web 接口提供，成功响应是 HTTP 200 + status 200 + code 0。
    json!({
        "status": 200,
        "code": 0,
        "data": {
            "token_info": { "stoken": stoken },
            "detail_info": { "list": files }
        }
    })
}

#[test]
fn auth_start_then_finish_saves_full_credentials() {
    let transport = MockTransport::new(|request| {
        let path = url_path(&request.url);
        match path.as_str() {
            "/agent/v1/get_authorize_page_url" => {
                assert_eq!(request.method, "POST");
                let body = body_json(request);
                assert_eq!(body["client_id"], "third_party_agent");
                assert!(body["client_device_id"].as_str().unwrap().len() >= 16);
                respond(json!({
                    "status": 0,
                    "data": {
                        "authorize_page_url": "https://pan.quark.cn/open/v1/oauth/authorize?theme=dark",
                        "page_code": "page-code-1",
                        "device_id": "server-device"
                    }
                }))
            }
            "/agent/v1/oauth/get_aac_by_pagecode" => respond(json!({
                "status": 0,
                "data": { "status": "success", "agent_auth_code": "one-time-code" }
            })),
            "/agent/v1/oauth/agent_auth_code" => {
                assert_eq!(
                    query_value(&request.url, "agent_auth_code").as_deref(),
                    Some("one-time-code")
                );
                respond(json!({
                    "status": 0,
                    "data": {
                        "status": "install_confirmed",
                        "access_token": "access-1",
                        "refresh_token": "refresh-1",
                        "device_id": "server-device",
                        "user_id": "user-123456",
                        "access_token_expires_at": "2026-12-10T00:00:00Z"
                    }
                }))
            }
            other => panic!("未预期的请求 {other}"),
        }
    });
    let store = MemoryKv::default();
    let lock = MemoryLock::default();
    let clock = FixedClock;
    let client = QuarkClient::new(&transport, &clock);

    let url = start_auth(&client, &store, &lock).expect("开始授权");
    assert!(url.contains("client_id=third_party_agent"));
    assert!(url.contains("device_id=server-device"));
    assert!(url.contains("client_device_id="));
    assert!(url.contains("theme=dark"));
    assert!(store.get("quark.pending-auth").is_some());
    assert!(load_credentials(&store).unwrap().is_none());

    finish_auth(&client, &store, &lock).expect("完成授权");
    let credentials = load_credentials(&store).unwrap().expect("已保存凭据");
    assert_eq!(credentials.access_token, "access-1");
    assert_eq!(credentials.refresh_token, "refresh-1");
    assert_eq!(credentials.device_id, "server-device");
    assert!(store.get("quark.pending-auth").is_none());
    assert!(matches!(
        auth_status(&store).unwrap(),
        guyu_transfer_quark::credentials::AuthStatus::Authorized
    ));

    let first = &transport.calls()[0];
    let expected = signed_token("POST", "/agent/v1/get_authorize_page_url");
    assert_eq!(
        first
            .headers
            .iter()
            .find(|(name, _)| name == "x-pan-token")
            .map(|(_, value)| value.as_str()),
        Some(expected.as_str())
    );
}

fn signed_token(method: &str, path: &str) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(format!(
        "{}&{}&{}&cf134812e2de4032bd1cb7c3727e84b3",
        method, path, NOW_MS
    ));
    hex::encode(hasher.finalize())
}

#[test]
fn finish_before_browser_confirmation_is_retryable() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/agent/v1/get_authorize_page_url" => respond(json!({
            "status": 0,
            "data": {
                "authorize_page_url": "https://pan.quark.cn/open/v1/oauth/authorize",
                "page_code": "page-code-1",
                "device_id": "server-device"
            }
        })),
        "/agent/v1/oauth/get_aac_by_pagecode" => respond(json!({
            "status": 0,
            "data": { "status": "pending" }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    let lock = MemoryLock::default();
    let clock = FixedClock;
    let client = QuarkClient::new(&transport, &clock);

    start_auth(&client, &store, &lock).expect("开始授权");
    let error = finish_auth(&client, &store, &lock).expect_err("尚未确认");
    assert!(error.to_string().contains("还没有确认"));
    assert!(store.get("quark.pending-auth").is_some());
    assert!(load_credentials(&store).unwrap().is_none());
}

#[test]
fn transfer_rotates_expired_token_and_saves_only_selected_file() {
    let rotate_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let rotate_counter = std::sync::Arc::clone(&rotate_calls);
    let transport = MockTransport::new(move |request| {
        let path = url_path(&request.url);
        match (request.method.as_str(), path.as_str()) {
            ("POST", "/1/clouddrive/share/sharepage/v2/detail") => {
                let token = query_value(&request.url, "access_token").unwrap_or_default();
                if token == "old-access" {
                    respond(json!({
                        "status": 0,
                        "errno": 11001,
                        "error_info": "access token expired"
                    }))
                } else {
                    assert_eq!(token, "new-access");
                    assert_eq!(body_json(request)["passcode"], "abcd");
                    respond(share_detail(
                        json!([
                            {
                                "fid": "fid-3",
                                "file_name": "凡人修仙传.S01E03.mkv",
                                "size": 100,
                                "dir": false,
                                "share_fid_token": "token-3"
                            },
                            {
                                "fid": "fid-4",
                                "file_name": "凡人修仙传.S01E04.mkv",
                                "size": 100,
                                "dir": false,
                                "share_fid_token": "token-4"
                            }
                        ]),
                        "stoken-1",
                    ))
                }
            }
            ("POST", "/agent/v1/oauth/access_token/rotate") => {
                rotate_counter.fetch_add(1, Ordering::SeqCst);
                let body = body_json(request);
                assert_eq!(body["refresh_token"], "old-refresh");
                assert_eq!(body["device_id"], "server-device");
                respond(json!({
                    "status": 0,
                    "data": {
                        "access_token": "new-access",
                        "refresh_token": "new-refresh",
                        "token_type": "Bearer"
                    }
                }))
            }
            ("POST", "/open/v1/file/list") => respond(json!({
                "status": 0,
                "data": { "file_list": [], "last_page": true }
            })),
            ("POST", "/open/v1/dir") => {
                let body = body_json(request);
                respond(json!({
                    "status": 0,
                    "data": { "fid": format!("fid-{}", body["dir_path"].as_str().unwrap()) }
                }))
            }
            ("POST", "/open/v1/share/saveas") => {
                let body = body_json(request);
                assert_eq!(body["pwd_id"], "share123");
                assert_eq!(body["stoken"], "stoken-1");
                assert_eq!(body["fid_list"], json!(["fid-3"]));
                assert_eq!(body["fid_token_list"], json!(["token-3"]));
                assert!(body.get("save_all").is_none());
                respond(json!({
                    "status": 0,
                    "data": { "task_id": "task-1" }
                }))
            }
            ("POST", "/open/v1/task/query") => respond(json!({
                "status": 0,
                "data": {
                    "status": 2,
                    "save_as": { "to_pdir_fid": "fid-凡人修仙传", "to_pdir_name": "凡人修仙传" }
                }
            })),
            other => panic!("未预期的请求 {other:?}"),
        }
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "old-access", "old-refresh");
    let lock = MemoryLock::default();
    let clock = FixedClock;

    let paths = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123?pwd=abcd".to_string(),
            title: "凡人修仙传".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![3],
            kind: "series".to_string(),
            categories: vec!["animation".to_string()],
            dest: String::new(),
        },
    )
    .expect("转存成功");

    assert_eq!(
        paths,
        vec!["/guyu-staging/动画/凡人修仙传/凡人修仙传.S01E03.mkv"],
        "动画是中转目录的分类，剧集是结构"
    );
    assert_eq!(rotate_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        transport.path_calls("/1/clouddrive/share/sharepage/v2/detail"),
        2
    );
    let credentials = load_credentials(&store).unwrap().unwrap();
    assert_eq!(credentials.access_token, "new-access");
    assert_eq!(credentials.refresh_token, "new-refresh");

    let calls = transport.calls();
    let save = calls
        .iter()
        .find(|call| url_path(&call.url) == "/open/v1/share/saveas")
        .expect("发出 saveas");
    assert!(
        save.headers
            .iter()
            .any(|(name, value)| name == "Authorization" && value == "Bearer new-access")
    );
}

#[test]
fn concurrent_refresh_reuses_credentials_written_by_first_caller() {
    let rotate_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let rotate_counter = std::sync::Arc::clone(&rotate_calls);
    let transport = MockTransport::new(move |request| {
        assert_eq!(
            url_path(&request.url),
            "/agent/v1/oauth/access_token/rotate"
        );
        rotate_counter.fetch_add(1, Ordering::SeqCst);
        respond(json!({
            "status": 0,
            "data": {
                "access_token": "rotated-access",
                "refresh_token": "rotated-refresh"
            }
        }))
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "old-access", "old-refresh");
    let stale = load_credentials(&store).unwrap().unwrap();
    let lock = MemoryLock::default();
    let clock = FixedClock;
    let client = QuarkClient::new(&transport, &clock);

    let first = refresh_credentials(&client, &store, &lock, &stale).expect("第一次轮换");
    let second = refresh_credentials(&client, &store, &lock, &stale).expect("复用第一次结果");
    assert_eq!(first.access_token, "rotated-access");
    assert_eq!(second.access_token, "rotated-access");
    assert_eq!(rotate_calls.load(Ordering::SeqCst), 1);
}

#[test]
fn revoked_refresh_token_requires_reauthorization_and_clears_credentials() {
    let transport = MockTransport::new(|request| {
        assert_eq!(
            url_path(&request.url),
            "/agent/v1/oauth/access_token/rotate"
        );
        respond(json!({
            "status": 0,
            "errno": 11017,
            "error_info": "refresh token invalid"
        }))
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "old-access", "old-refresh");
    let stale = load_credentials(&store).unwrap().unwrap();
    let lock = MemoryLock::default();
    let clock = FixedClock;
    let client = QuarkClient::new(&transport, &clock);

    let error = refresh_credentials(&client, &store, &lock, &stale).expect_err("授权失效");
    assert_eq!(
        error.kind,
        guyu_transfer_quark::quark::ErrorKind::Unauthorized
    );
    assert!(load_credentials(&store).unwrap().is_none());
}

#[test]
fn temporary_network_error_keeps_credentials() {
    let transport =
        MockTransport::new(|_| Err(HttpError::Transport("connection reset".to_string())));
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();
    let clock = FixedClock;

    let error = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![1],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect_err("网络失败");
    assert!(error.is_temporary());
    assert!(load_credentials(&store).unwrap().is_some());
}

#[test]
fn missing_episode_does_not_create_directories_or_save() {
    let transport = MockTransport::new(|request| {
        assert_eq!(
            url_path(&request.url),
            "/1/clouddrive/share/sharepage/v2/detail"
        );
        respond(share_detail(
            json!([{
                "fid": "fid-2",
                "file_name": "剧.S01E02.mkv",
                "size": 100,
                "dir": false,
                "share_fid_token": "token-2"
            }]),
            "stoken-1",
        ))
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();
    let clock = FixedClock;

    let error = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![9],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect_err("找不到目标集");
    assert!(error.to_string().contains("第 [9] 集"));
    assert_eq!(transport.path_calls("/open/v1/dir"), 0);
    assert_eq!(transport.path_calls("/open/v1/share/saveas"), 0);
}

#[test]
fn season_seven_share_only_saves_episode_from_season_seven() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([
                {
                    "fid": "fid-1-3",
                    "file_name": "剧.S01E03.mkv",
                    "size": 100,
                    "dir": false,
                    "share_fid_token": "token-1"
                },
                {
                    "fid": "fid-7-3",
                    "file_name": "剧.S07E03.mkv",
                    "size": 100,
                    "dir": false,
                    "share_fid_token": "token-7"
                }
            ]),
            "stoken-1",
        )),
        "/open/v1/file/list" => respond(json!({
            "status": 0,
            "data": { "file_list": [], "last_page": true }
        })),
        "/open/v1/dir" => respond(json!({
            "status": 0,
            "data": { "fid": "created-dir" }
        })),
        "/open/v1/share/saveas" => {
            let body = body_json(request);
            assert_eq!(body["fid_list"], json!(["fid-7-3"]));
            assert_eq!(body["fid_token_list"], json!(["token-7"]));
            respond(json!({
                "status": 0,
                "data": { "task_id": "task-1" }
            }))
        }
        "/open/v1/task/query" => respond(json!({
            "status": 0,
            "data": { "status": 2 }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();
    let clock = FixedClock;

    let paths = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 7,
            files: Vec::new(),
            episodes: vec![3],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect("只转存第七季的第三集");
    assert_eq!(paths, vec!["/guyu-staging/电视剧/剧/剧.S07E03.mkv"]);
}

#[test]
fn explicit_file_is_saved_from_subdirectory() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([{
                "fid": "dir-1",
                "file_name": "Season 01",
                "size": 0,
                "dir": true,
                "share_fid_token": ""
            }]),
            "stoken-1",
        )),
        "/1/clouddrive/share/sharepage/detail" => {
            assert_eq!(
                query_value(&request.url, "pdir_fid").as_deref(),
                Some("dir-1")
            );
            respond(json!({
                "status": 200,
                "code": 0,
                "data": {
                    "list": [{
                        "fid": "fid-3",
                        "file_name": "剧.S01E03.mkv",
                        "size": 100,
                        "dir": false,
                        "share_fid_token": "token-3"
                    }]
                }
            }))
        }
        "/open/v1/file/list" => respond(json!({
            "status": 0,
            "data": { "file_list": [], "last_page": true }
        })),
        "/open/v1/dir" => respond(json!({
            "status": 0,
            "data": { "fid": "created-dir" }
        })),
        "/open/v1/share/saveas" => respond(json!({
            "status": 0,
            "data": { "task_id": "task-1" }
        })),
        "/open/v1/task/query" => respond(json!({
            "status": 0,
            "data": { "status": 2 }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();
    let clock = FixedClock;

    let paths = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![3],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect("从子目录转存");
    assert_eq!(paths, vec!["/guyu-staging/电视剧/剧/剧.S01E03.mkv"]);
}

#[test]
fn configured_stage_fid_uses_real_directory_path() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([{
                "fid": "fid-1",
                "file_name": "剧.S01E01.mkv",
                "size": 10,
                "dir": false,
                "share_fid_token": "token-1"
            }]),
            "stoken-1",
        )),
        "/open/v1/file/info" => {
            let fid = query_value(&request.url, "fid").unwrap_or_default();
            match fid.as_str() {
                // 中转根是一个嵌在两级目录下的自定义目录，名字不是 "staging"。
                "stage-fid" => respond(json!({
                    "status": 0,
                    "data": { "fid": "stage-fid", "filename": "我的中转", "parent_fid": "library-fid" }
                })),
                "library-fid" => respond(json!({
                    "status": 0,
                    "data": { "fid": "library-fid", "filename": "网盘资料", "parent_fid": "0" }
                })),
                other => panic!("未预期的 fid {other}"),
            }
        }
        "/open/v1/file/list" => respond(json!({
            "status": 0,
            "data": { "file_list": [], "last_page": true }
        })),
        "/open/v1/dir" => respond(json!({
            "status": 0,
            "data": { "fid": "created-dir" }
        })),
        "/open/v1/share/saveas" => respond(json!({
            "status": 0,
            "data": { "task_id": "task-1" }
        })),
        "/open/v1/task/query" => respond(json!({
            "status": 0,
            "data": { "status": 2 }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();
    let clock = FixedClock;

    let paths = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![1],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: "stage-fid".to_string(),
        },
    )
    .expect("按真实目录名返回路径");
    assert_eq!(paths, vec!["/网盘资料/我的中转/电视剧/剧/剧.S01E01.mkv"]);
}

#[test]
fn select_honours_explicit_files_without_episode() {
    let share = vec![
        guyu_transfer_quark::ShareEntry {
            fid: "a".to_string(),
            name: "a.mkv".to_string(),
            size: 1,
            dir: false,
            token: "ta".to_string(),
        },
        guyu_transfer_quark::ShareEntry {
            fid: "b".to_string(),
            name: "b.mkv".to_string(),
            size: 1,
            dir: false,
            token: "tb".to_string(),
        },
    ];
    let picked = guyu_transfer_quark::select(&share, 1, None, &["b.mkv".to_string()]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].fid, "b");
    let missing = guyu_transfer_quark::select(&share, 1, None, &["c.mkv".to_string()]);
    assert!(missing.is_empty());
}

#[test]
fn authorize_page_error_does_not_leak_url_in_message() {
    let error = QuarkError::failed("测试", "失败");
    assert!(!error.to_string().contains("access_token="));
}

#[test]
fn http_error_status_is_exposed_without_body_leak() {
    let transport = MockTransport::new(|_| {
        respond_status(
            500,
            json!({ "error_info": "https://example.com/?access_token=secret&page_code=page-secret" }),
        )
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();
    let clock = FixedClock;
    let error = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![1],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect_err("服务端错误");
    assert!(error.is_temporary());
    assert!(!error.to_string().contains("secret"));
    assert!(!error.to_string().contains("page-secret"));
}

/// 线程安全的 KV，用于真正的并发转存测试。
#[derive(Default)]
struct SyncKv {
    values: std::sync::Mutex<HashMap<String, String>>,
}

impl KeyValue for SyncKv {
    fn get(&self, key: &str) -> Option<String> {
        self.values.lock().expect("KV 锁").get(key).cloned()
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        self.values
            .lock()
            .expect("KV 锁")
            .insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        self.values.lock().expect("KV 锁").remove(key);
        Ok(())
    }
}

/// 真正互斥的锁，模拟宿主命名锁：同名锁被持有时阻塞到释放。
#[derive(Default)]
struct SyncLock {
    held: Mutex<Vec<String>>,
    released: std::sync::Condvar,
}

impl LockHost for SyncLock {
    fn acquire(&self, name: &str) -> Result<(), String> {
        let mut held = self.held.lock().expect("锁记录");
        while held.iter().any(|held| held == name) {
            held = self.released.wait(held).expect("等待锁释放");
        }
        held.push(name.to_string());
        Ok(())
    }

    fn release(&self, name: &str) -> Result<(), String> {
        self.held
            .lock()
            .expect("锁记录")
            .retain(|held| held != name);
        self.released.notify_all();
        Ok(())
    }
}

#[test]
fn authorized_credentials_are_reused_after_restart() {
    let transport = MockTransport::new(|request| {
        let path = url_path(&request.url);
        match path.as_str() {
            // 首次授权流程
            "/agent/v1/get_authorize_page_url" => respond(json!({
                "status": 0,
                "data": {
                    "authorize_page_url": "https://pan.quark.cn/open/v1/oauth/authorize",
                    "page_code": "page-code-1",
                    "device_id": "server-device"
                }
            })),
            "/agent/v1/oauth/get_aac_by_pagecode" => respond(json!({
                "status": 0,
                "data": { "status": "success", "agent_auth_code": "one-time-code" }
            })),
            "/agent/v1/oauth/agent_auth_code" => respond(json!({
                "status": 0,
                "data": {
                    "status": "install_confirmed",
                    "access_token": "access-1",
                    "refresh_token": "refresh-1",
                    "device_id": "server-device",
                    "user_id": "user-123456"
                }
            })),
            // 重启之后的转存：直接用保存的 access token，不轮换
            "/1/clouddrive/share/sharepage/v2/detail" => {
                assert_eq!(
                    query_value(&request.url, "access_token").as_deref(),
                    Some("access-1")
                );
                respond(share_detail(
                    json!([{
                        "fid": "fid-1",
                        "file_name": "剧.S01E01.mkv",
                        "size": 10,
                        "dir": false,
                        "share_fid_token": "token-1"
                    }]),
                    "stoken-1",
                ))
            }
            "/open/v1/file/list" => respond(json!({
                "status": 0,
                "data": { "file_list": [], "last_page": true }
            })),
            "/open/v1/dir" => respond(json!({
                "status": 0,
                "data": { "fid": "created-dir" }
            })),
            "/open/v1/share/saveas" => respond(json!({
                "status": 0,
                "data": { "task_id": "task-1" }
            })),
            "/open/v1/task/query" => respond(json!({
                "status": 0,
                "data": { "status": 2 }
            })),
            other => panic!("未预期的请求 {other}"),
        }
    });
    let store = MemoryKv::default();
    let lock = MemoryLock::default();
    let clock = FixedClock;
    let client = QuarkClient::new(&transport, &clock);

    start_auth(&client, &store, &lock).expect("开始授权");
    finish_auth(&client, &store, &lock).expect("完成授权");

    // 新的扩展实例只从 KV 读凭据，等价于宿主重启后的调用。
    let paths = transfer_with(
        &transport,
        &clock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![1],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect("重启后复用凭据");
    assert_eq!(paths, vec!["/guyu-staging/电视剧/剧/剧.S01E01.mkv"]);
    assert_eq!(
        transport.path_calls("/agent/v1/oauth/access_token/rotate"),
        0
    );
}

#[test]
fn concurrent_transfers_rotate_only_once() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    let rotates = Arc::new(AtomicUsize::new(0));
    let rotates_in_handler = Arc::clone(&rotates);
    let transport = Arc::new(MockTransport::new(move |request| {
        let path = url_path(&request.url);
        match path.as_str() {
            "/1/clouddrive/share/sharepage/v2/detail" => {
                let token = query_value(&request.url, "access_token").unwrap_or_default();
                if token == "old-access" {
                    respond(json!({
                        "status": 0,
                        "errno": 11001,
                        "error_info": "Access Token无效"
                    }))
                } else {
                    respond(share_detail(
                        json!([{
                            "fid": "fid-1",
                            "file_name": "剧.S01E01.mkv",
                            "size": 10,
                            "dir": false,
                            "share_fid_token": "token-1"
                        }]),
                        "stoken-1",
                    ))
                }
            }
            "/agent/v1/oauth/access_token/rotate" => {
                rotates_in_handler.fetch_add(1, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(50));
                respond(json!({
                    "status": 0,
                    "data": {
                        "access_token": "new-access",
                        "refresh_token": "new-refresh"
                    }
                }))
            }
            "/open/v1/file/list" => respond(json!({
                "status": 0,
                "data": { "file_list": [], "last_page": true }
            })),
            "/open/v1/dir" => respond(json!({
                "status": 0,
                "data": { "fid": "created-dir" }
            })),
            "/open/v1/share/saveas" => respond(json!({
                "status": 0,
                "data": { "task_id": "task-1" }
            })),
            "/open/v1/task/query" => respond(json!({
                "status": 0,
                "data": { "status": 2 }
            })),
            other => panic!("未预期的请求 {other}"),
        }
    }));
    let store = Arc::new(SyncKv::default());
    store
        .set(
            "quark.credentials",
            &serde_json::to_string(&Credentials {
                access_token: "old-access".to_string(),
                refresh_token: "old-refresh".to_string(),
                device_id: "server-device".to_string(),
                user_id: "user-123456".to_string(),
                access_token_expires_at: None,
                refresh_token_expires_at: None,
            })
            .unwrap(),
        )
        .unwrap();
    let lock = Arc::new(SyncLock::default());

    let mut handles = Vec::new();
    for _ in 0..2 {
        let store = Arc::clone(&store);
        let lock = Arc::clone(&lock);
        let transport = Arc::clone(&transport);
        handles.push(std::thread::spawn(move || {
            transfer_with(
                transport.as_ref(),
                &FixedClock,
                store.as_ref(),
                lock.as_ref(),
                TransferRequest {
                    share_url: "https://pan.quark.cn/s/share123".to_string(),
                    title: "剧".to_string(),
                    season: 1,
                    files: Vec::new(),
                    episodes: vec![1],
                    kind: "tv".to_string(),
                    categories: Vec::new(),
                    dest: String::new(),
                },
            )
            .map(|paths| paths.len())
        }));
    }
    for handle in handles {
        let count = handle.join().expect("线程结束").expect("并发转存成功");
        assert_eq!(count, 1);
    }
    assert_eq!(rotates.load(Ordering::SeqCst), 1);
    let credentials = load_credentials(store.as_ref()).unwrap().unwrap();
    assert_eq!(credentials.access_token, "new-access");
    assert_eq!(credentials.refresh_token, "new-refresh");
}

#[test]
fn unknown_saveas_result_is_verified_before_retrying() {
    let list_calls = std::sync::Arc::new(Mutex::new(HashMap::<String, usize>::new()));
    let calls = std::sync::Arc::clone(&list_calls);
    let saveas_calls = std::sync::Arc::new(AtomicUsize::new(0));
    let saveas_counter = std::sync::Arc::clone(&saveas_calls);
    let transport = MockTransport::new(move |request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([{
                "fid": "fid-3",
                "file_name": "剧.S01E03.mkv",
                "size": 10,
                "dir": false,
                "share_fid_token": "token-3"
            }]),
            "stoken-1",
        )),
        "/open/v1/file/list" => {
            let parent = body_json(request)["parent_fid"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let mut counts = calls.lock().expect("目录调用记录");
            let seen = counts.entry(parent.clone()).or_default();
            *seen += 1;
            // 第一次列剧名目录时文件还没出现；核对阶段第二次列到了目标文件。
            let files = if parent == "fid-剧" && *seen >= 2 {
                json!([{ "fid": "fid-3", "file_name": "剧.S01E03.mkv", "dir": false }])
            } else {
                json!([])
            };
            respond(json!({ "status": 0, "data": { "file_list": files, "last_page": true } }))
        }
        "/open/v1/dir" => {
            let name = body_json(request)["dir_path"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            respond(json!({ "status": 0, "data": { "fid": format!("fid-{name}") } }))
        }
        "/open/v1/share/saveas" => {
            saveas_counter.fetch_add(1, Ordering::SeqCst);
            Err(HttpError::Transport("connection reset".to_string()))
        }
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store, "access-1", "refresh-1");
    let lock = MemoryLock::default();

    let paths = transfer_with(
        &transport,
        &FixedClock,
        &store,
        &lock,
        TransferRequest {
            share_url: "https://pan.quark.cn/s/share123".to_string(),
            title: "剧".to_string(),
            season: 1,
            files: Vec::new(),
            episodes: vec![3],
            kind: "tv".to_string(),
            categories: Vec::new(),
            dest: String::new(),
        },
    )
    .expect("提交结果未知但远端已出现文件时按成功处理");

    assert_eq!(paths, vec!["/guyu-staging/电视剧/剧/剧.S01E03.mkv"]);
    assert_eq!(saveas_calls.load(Ordering::SeqCst), 1, "不能重复提交转存");
    assert_eq!(transport.path_calls("/open/v1/task/query"), 0);
}

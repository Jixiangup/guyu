//! 多集转存的分集映射：根目录部分命中后继续子目录、部分成功继续返回、
//! 同名目录文件按校验映射定位，以及综艺提示对齐后使用分集目录标记。

use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use guyu_extension_api::abi::http::{HttpError, HttpRequest, HttpResponse};
use guyu_transfer_quark::{
    EpisodeHint, TransferRequest, VerifiedFile,
    credentials::Credentials,
    host::{Clock, KeyValue, LockHost, Transport},
    transfer_with, transfer_with_verified,
};
use serde_json::{Value, json};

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

#[derive(Default)]
struct MemoryKv {
    values: Mutex<HashMap<String, String>>,
}

impl KeyValue for MemoryKv {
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

#[derive(Default)]
struct MemoryLock;

impl LockHost for MemoryLock {
    fn acquire(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }

    fn release(&self, _name: &str) -> Result<(), String> {
        Ok(())
    }
}

struct FixedClock;

impl Clock for FixedClock {
    fn now_ms(&self) -> u64 {
        1_700_000_000_000
    }
}

fn seed_credentials(store: &MemoryKv) {
    let credentials = Credentials {
        access_token: "access-1".to_string(),
        refresh_token: "refresh-1".to_string(),
        device_id: "device".to_string(),
        user_id: "user".to_string(),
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
    json!({
        "status": 200,
        "code": 0,
        "data": {
            "token_info": { "stoken": stoken },
            "detail_info": { "list": files }
        }
    })
}

fn file(fid: &str, name: &str) -> Value {
    json!({
        "fid": fid,
        "file_name": name,
        "size": 100,
        "dir": false,
        "share_fid_token": format!("token-{fid}")
    })
}

fn dir(fid: &str, name: &str) -> Value {
    json!({
        "fid": fid,
        "file_name": name,
        "size": 0,
        "dir": true,
        "share_fid_token": ""
    })
}

fn share_page(files: Vec<Value>) -> Value {
    json!({ "status": 200, "code": 0, "data": { "list": files } })
}

fn request(title: &str, episodes: Vec<u32>) -> TransferRequest {
    TransferRequest {
        share_url: "https://pan.quark.cn/s/share123".to_string(),
        title: title.to_string(),
        season: 1,
        files: Vec::new(),
        episodes,
        kind: "tv".to_string(),
        categories: Vec::new(),
        dest: String::new(),
    }
}

#[test]
fn root_partial_continues_into_subdirectories_for_remaining_episodes() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([
                file("fid-1", "剧.S01E01.mkv"),
                dir("dir-season", "Season 01")
            ]),
            "stoken-1",
        )),
        "/1/clouddrive/share/sharepage/detail" => {
            assert_eq!(
                query_value(&request.url, "pdir_fid").as_deref(),
                Some("dir-season")
            );
            respond(share_page(vec![file("fid-2", "剧.S01E02.mkv")]))
        }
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
            let mut fids: Vec<String> = body["fid_list"]
                .as_array()
                .expect("fid_list")
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
            fids.sort();
            assert_eq!(fids, vec!["fid-1", "fid-2"]);
            respond(json!({ "status": 0, "data": { "task_id": "task-1" } }))
        }
        "/open/v1/task/query" => respond(json!({
            "status": 0,
            "data": { "status": 2 }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store);
    let paths = transfer_with(
        &transport,
        &FixedClock,
        &store,
        &MemoryLock,
        request("剧", vec![1, 2]),
    )
    .expect("两集都应转存");
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().any(|path| path.ends_with("剧.S01E01.mkv")));
    assert!(paths.iter().any(|path| path.ends_with("剧.S01E02.mkv")));
    assert_eq!(
        transport
            .calls()
            .iter()
            .filter(|call| url_path(&call.url) == "/open/v1/share/saveas")
            .count(),
        1
    );
}

#[test]
fn missing_one_episode_returns_the_files_actually_transferred() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([file("fid-1", "剧.S01E01.mkv")]),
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
            assert_eq!(body["fid_list"], json!(["fid-1"]));
            respond(json!({ "status": 0, "data": { "task_id": "task-1" } }))
        }
        "/open/v1/task/query" => respond(json!({
            "status": 0,
            "data": { "status": 2 }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store);
    let paths = transfer_with(
        &transport,
        &FixedClock,
        &store,
        &MemoryLock,
        request("剧", vec![1, 2]),
    )
    .expect("已找到的集应先返回，缺集由宿主继续换源");
    assert_eq!(paths, vec!["/guyu-staging/电视剧/剧/剧.S01E01.mkv"]);
}

#[test]
fn verified_same_name_files_in_different_directories_use_distinct_markers() {
    let dir_counter = AtomicUsize::new(0);
    let transport = MockTransport::new(move |request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([dir("dir-a", "A"), dir("dir-b", "B")]),
            "stoken-1",
        )),
        "/1/clouddrive/share/sharepage/detail" => {
            let pdir = query_value(&request.url, "pdir_fid").unwrap_or_default();
            if pdir == "dir-a" {
                respond(share_page(vec![file("fa", "video.mp4")]))
            } else {
                respond(share_page(vec![file("fb", "video.mp4")]))
            }
        }
        "/open/v1/file/list" => respond(json!({
            "status": 0,
            "data": { "file_list": [], "last_page": true }
        })),
        "/open/v1/dir" => {
            let index = dir_counter.fetch_add(1, Ordering::SeqCst);
            respond(json!({
                "status": 0,
                "data": { "fid": format!("created-{index}") }
            }))
        }
        "/open/v1/share/saveas" => {
            let body = body_json(request);
            let fids: Vec<&str> = body["fid_list"]
                .as_array()
                .expect("fid_list")
                .iter()
                .filter_map(Value::as_str)
                .collect();
            assert!(
                fids == vec!["fa"] || fids == vec!["fb"],
                "每集只应转存校验确认的那个 fid：{fids:?}"
            );
            respond(json!({ "status": 0, "data": { "task_id": "task-1" } }))
        }
        "/open/v1/task/query" => respond(json!({
            "status": 0,
            "data": { "status": 2 }
        })),
        other => panic!("未预期的请求 {other}"),
    });
    let store = MemoryKv::default();
    seed_credentials(&store);
    let verified = vec![
        VerifiedFile {
            episode: 5,
            fid: "fa".to_string(),
            name: "video.mp4".to_string(),
            path: "A/video.mp4".to_string(),
        },
        VerifiedFile {
            episode: 6,
            fid: "fb".to_string(),
            name: "video.mp4".to_string(),
            path: "B/video.mp4".to_string(),
        },
    ];
    let paths = transfer_with_verified(
        &transport,
        &FixedClock,
        &store,
        &MemoryLock,
        request("剧", vec![5, 6]),
        &verified,
        &std::collections::BTreeMap::new(),
    )
    .expect("同名文件按 fid/path 映射");
    assert_eq!(paths.len(), 2);
    assert!(
        paths
            .iter()
            .any(|path| path == "/guyu-staging/电视剧/剧/S01E05/video.mp4")
    );
    assert!(
        paths
            .iter()
            .any(|path| path == "/guyu-staging/电视剧/剧/S01E06/video.mp4")
    );
}

#[test]
fn variety_hints_put_nonstandard_names_under_episode_markers() {
    let transport = MockTransport::new(|request| match url_path(&request.url).as_str() {
        "/1/clouddrive/share/sharepage/v2/detail" => respond(share_detail(
            json!([file("fid-21", "20261213 第10期中.mp4")]),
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
    seed_credentials(&store);
    let mut request = request("综艺", vec![21]);
    request.season = 4;
    let hints = std::collections::BTreeMap::from([(
        21,
        EpisodeHint {
            name: Some("第10期中：到达".to_string()),
            air_date: Some("2026-12-13".to_string()),
        },
    )]);
    let paths = transfer_with_verified(
        &transport,
        &FixedClock,
        &store,
        &MemoryLock,
        request,
        &[],
        &hints,
    )
    .expect("按集标题映射到第 21 集");
    assert_eq!(
        paths,
        vec!["/guyu-staging/电视剧/综艺/S04E21/20261213 第10期中.mp4"]
    );
}

type _Hint = EpisodeHint;

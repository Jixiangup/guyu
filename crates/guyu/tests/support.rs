//! 集成测试共用的装配：内存状态库 + 空扩展注册表 + 事件总线 + 完整路由。
#![allow(dead_code)]

use std::{sync::Arc, time::Duration};

use axum::{
    Router,
    body::{Body, Bytes},
    http::{HeaderMap, Method, Request, StatusCode, header},
};
use guyu_core::{Candidate, MediaKind, ScheduleStatus, TaskRequest};
use guyu_host::{
    Config, Engine, ExtensionRegistry, State,
    events::{BusOptions, EventBus},
    http::{AppState, router},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tower::ServiceExt;

pub const TOKEN: &str = "test-token-0123456789abcdef";

pub struct Harness {
    pub engine: Arc<Engine>,
    pub bus: Arc<EventBus>,
    pub app: Router,
}

pub fn harness() -> Harness {
    harness_with(BusOptions::default(), None)
}

pub fn harness_with(options: BusOptions, rate_limit: Option<(u32, Duration)>) -> Harness {
    let config = Config::from_envs(Default::default()).expect("默认配置应有效");
    harness_from_config(config, options, rate_limit)
}

pub fn harness_from_config(
    config: Config,
    options: BusOptions,
    rate_limit: Option<(u32, Duration)>,
) -> Harness {
    let mut envs = config.envs;
    envs.insert("GUYU_API_KEY".to_string(), TOKEN.to_string());
    let config = Config::from_envs(envs).expect("测试配置应有效");
    let state = Arc::new(State::open_in_memory().expect("内存状态库应能打开"));
    let engine = Arc::new(Engine::new(
        config,
        state.clone(),
        Arc::new(ExtensionRegistry::empty()),
    ));
    let bus = Arc::new(EventBus::new(state, options));
    engine.set_event_sink({
        let bus = bus.clone();
        Arc::new(move |event| bus.publish(event))
    });

    let mut app_state = AppState::new(
        engine.clone(),
        bus.clone(),
        Arc::new(tokio::sync::RwLock::new(None)),
    );
    if let Some((limit, window)) = rate_limit {
        app_state = app_state.with_rate_limit(limit, window);
    }
    Harness {
        engine,
        bus,
        app: router(app_state),
    }
}

pub struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Reply {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body)
            .unwrap_or_else(|error| panic!("响应体不是 JSON（{error}）:{:?}", self.body))
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_else(|| panic!("缺少响应头 {name}:{:?}", self.headers))
    }

    pub fn error_code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or_else(|| panic!("不是统一错误结构:{:?}", self.body))
            .to_string()
    }
}

pub fn request(
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<&Value>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    match body {
        Some(value) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(value.to_string())),
        None => builder.body(Body::empty()),
    }
    .expect("请求应能构造")
}

pub async fn send(app: &Router, request: Request<Body>) -> Reply {
    let response = app
        .clone()
        .oneshot(request)
        .await
        .expect("路由的错误类型是 Infallible");
    let (parts, body) = response.into_parts();
    let body = body.collect().await.expect("响应体应能读取").to_bytes();
    Reply {
        status: parts.status,
        headers: parts.headers,
        body,
    }
}

pub async fn get(app: &Router, uri: &str) -> Reply {
    send(app, request(Method::GET, uri, Some(TOKEN), None)).await
}

pub async fn post(app: &Router, uri: &str, body: Option<&Value>) -> Reply {
    send(app, request(Method::POST, uri, Some(TOKEN), body)).await
}

pub async fn delete(app: &Router, uri: &str) -> Reply {
    send(app, request(Method::DELETE, uri, Some(TOKEN), None)).await
}

pub fn task_request(title: &str) -> TaskRequest {
    TaskRequest {
        title: title.into(),
        episodes: Vec::new(),
        kind: MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    }
}

pub fn candidate(id: &str) -> Candidate {
    Candidate {
        id: id.into(),
        title: format!("候选 {id}"),
        share_url: format!("https://pan.example/s/{id}"),
        source: "test".into(),
        size: Some(1024),
        files: vec![],
        meta: "{}".into(),
    }
}

/// 新建草稿并直接入队，模拟用户已经点过「开始任务」。
pub fn create_queued(state: &State, request: &TaskRequest) -> String {
    let id = state.create_task(request, None).expect("建任务应成功");
    state.start_task(&id).expect("入队应成功");
    id
}

/// 直接建一个任务并推到指定阶段，绕过需要真实扩展的管线。
pub fn seed_task(harness: &Harness, title: &str, schedule: ScheduleStatus) -> String {
    let id = create_queued(&harness.engine.state, &task_request(title));
    if schedule != ScheduleStatus::Queued {
        harness
            .engine
            .state
            .update_task(&id, schedule, 30, None, None, None, None)
            .expect("推进阶段应成功");
    }
    id
}

pub fn seed_deciding(harness: &Harness, title: &str, candidate_ids: &[&str]) -> String {
    let id = seed_task(harness, title, ScheduleStatus::Queued);
    let candidates: Vec<Candidate> = candidate_ids.iter().map(|id| candidate(id)).collect();
    harness
        .engine
        .state
        .update_task(
            &id,
            ScheduleStatus::Running,
            30,
            Some("决策"),
            Some(&candidates),
            None,
            None,
        )
        .expect("进入 deciding 应成功");
    harness
        .engine
        .state
        .mark_parked(&id, "等待用户选择候选")
        .expect("记下等待选择");
    id
}

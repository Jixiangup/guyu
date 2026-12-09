//! 事件出口：WebSocket（主）与 SSE（备）。两者共用事件总线的订阅、过滤、快照与背压。

use std::{convert::Infallible, time::Duration};

use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection},
    },
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::stream;
use serde::Deserialize;
use tracing::{debug, info, warn};

use guyu_core::RunStatus;

use crate::events::{EventFilter, Subscription};

use super::{AppState, QueryParams, error::ApiError};

/// 心跳间隔：防止反向代理或负载均衡把空闲的 SSE 连接断掉。
const SSE_HEARTBEAT: Duration = Duration::from_secs(15);

fn filter_from(params: &QueryParams) -> Result<EventFilter, ApiError> {
    if params.get("stage").is_some() {
        return Err(ApiError::invalid_field("stage 已不再使用，请改用 status"));
    }
    let status = params
        .get("status")
        .map(|raw| {
            raw.parse::<RunStatus>()
                .map_err(|error| ApiError::invalid_field(error.to_string()))
        })
        .transpose()?;
    Ok(EventFilter {
        task_id: params.get("task_id").map(str::to_string),
        status,
    })
}

async fn subscribe(app: &AppState, filter: EventFilter) -> Result<Subscription, ApiError> {
    app.bus.subscribe(filter).await.map_err(ApiError::from)
}

/// `GET /api/v1/events`：WebSocket 升级。
///
/// 先校验过滤参数、再检查握手，非法请求都在升级之前以统一的 JSON 错误返回。
pub async fn events_ws(
    State(app): State<AppState>,
    params: QueryParams,
    upgrade: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Result<Response, ApiError> {
    let filter = filter_from(&params)?;
    let upgrade = upgrade.map_err(|rejection| {
        ApiError::invalid_handshake(
            rejection.status(),
            "该接口需要 WebSocket 升级请求（Connection: Upgrade、Upgrade: websocket）",
        )
    })?;
    let subscription = subscribe(&app, filter).await?;

    info!("事件 WebSocket 连接建立");
    Ok(upgrade
        .on_upgrade(move |socket| serve_socket(socket, subscription))
        .into_response())
}

#[derive(Deserialize)]
struct ControlFrame {
    r#type: String,
}

/// 浏览器类客户端发不出协议层 Ping 帧，约定用文本帧 `{"type":"ping"}` 代替。
fn is_text_ping(text: &str) -> bool {
    serde_json::from_str::<ControlFrame>(text).is_ok_and(|frame| frame.r#type == "ping")
}

async fn serve_socket(mut socket: WebSocket, subscription: Subscription) {
    loop {
        tokio::select! {
            event = subscription.recv() => {
                let Some(event) = event else {
                    // 总线关闭（服务正在优雅关停）。
                    if let Err(error) = socket.send(Message::Close(None)).await {
                        debug!("发送 Close 帧失败：{error}");
                    }
                    break;
                };
                let payload = match serde_json::to_string(&event) {
                    Ok(payload) => payload,
                    Err(error) => {
                        warn!("事件序列化失败，已跳过：{error}");
                        continue;
                    }
                };
                if let Err(error) = socket.send(Message::Text(payload.into())).await {
                    debug!("WebSocket 发送失败，连接结束：{error}");
                    break;
                }
            }
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Text(text))) if is_text_ping(text.as_str()) => {
                    if let Err(error) = socket.send(Message::Text(r#"{"type":"pong"}"#.into())).await {
                        debug!("WebSocket 发送 pong 失败，连接结束：{error}");
                        break;
                    }
                }
                // 协议层 Ping 由底层库自动回 Pong；服务端不设空闲超时，是否断开由客户端决定。
                Some(Ok(Message::Close(_))) | None => break,
                Some(Err(error)) => {
                    debug!("WebSocket 读取失败，连接结束：{error}");
                    break;
                }
                Some(Ok(_)) => {}
            }
        }
    }
    info!("事件 WebSocket 连接关闭");
}

/// `GET /api/v1/events/stream`：SSE，WebSocket 不可用时的降级通道。
///
/// `id` 是本连接内从 1 递增的序号，重连后重新开始，因此不支持 `Last-Event-ID` 续传，
/// 重连后由快照补齐状态。
pub async fn events_sse(
    State(app): State<AppState>,
    params: QueryParams,
) -> Result<Response, ApiError> {
    let filter = filter_from(&params)?;
    let subscription = subscribe(&app, filter).await?;

    let events = stream::unfold(
        (subscription, 0u64),
        |(subscription, sequence)| async move {
            let event = subscription.recv().await?;
            let sequence = sequence + 1;
            let message = Event::default()
                .event("task")
                .id(sequence.to_string())
                .json_data(&event)
                .unwrap_or_else(|error| {
                    warn!("SSE 事件序列化失败，已替换为注释：{error}");
                    Event::default().comment("event serialization failed")
                });
            Some((Ok::<_, Infallible>(message), (subscription, sequence)))
        },
    );

    info!("事件 SSE 连接建立");
    Ok(Sse::new(events)
        .keep_alive(KeepAlive::new().interval(SSE_HEARTBEAT))
        .into_response())
}

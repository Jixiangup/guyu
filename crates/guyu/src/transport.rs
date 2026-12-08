//! serve 模式：事件总线 + 任务 worker + HTTP 服务。
//!
//! 宿主只提供 HTTP API 与事件出口，没有任何聊天平台的代码；Telegram bot、社区前端
//! 都是通过这些接口接入的外部进程。

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use tracing::{debug, info, warn};

use guyu_core::TaskStage;

use crate::{
    config::Config,
    engine::Engine,
    events::{BusOptions, EventBus},
    http::{AppState, router},
    state::TaskError,
    webhook::{WebhookOptions, WebhookTarget, spawn_dispatcher},
};

/// serve：构建事件总线 → 启动 worker → 启动 HTTP 服务，直到收到 Ctrl-C / SIGTERM。
///
/// # Errors
///
/// 缺少 `GUYU_API_TOKEN`、webhook 配置不完整、监听地址被占用时在启动阶段返回错误，不会带着半个配置运行。
pub async fn serve(config: Config, engine: Arc<Engine>) -> Result<()> {
    let api_token = config.require_api_token()?.to_string();
    if api_token.len() < 16 {
        warn!("GUYU_API_TOKEN 少于 16 个字符，容易被猜中，建议换成随机长串");
    }
    let global_webhook = config.webhook_target()?.map(|(url, secret)| WebhookTarget {
        url: url.to_string(),
        secret: secret.to_string(),
    });

    let bus = Arc::new(EventBus::new(engine.state.clone(), BusOptions::default()));
    engine.set_event_sink({
        let bus = bus.clone();
        Arc::new(move |event| bus.publish(event))
    });

    spawn_worker(engine.clone());
    spawn_dispatcher(
        &bus,
        engine.state.clone(),
        global_webhook,
        WebhookOptions::default(),
    )?;

    let listener = TcpListener::bind(config.listen_addr)
        .await
        .with_context(|| {
            format!(
                "无法监听 {}（GUYU_LISTEN_ADDR 被占用或无权限？）",
                config.listen_addr
            )
        })?;
    info!("HTTP 服务监听 http://{}", config.listen_addr);

    let app = router(AppState::new(engine, bus.clone(), api_token));
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            wait_for_shutdown_signal().await;
            info!("收到关停信号，正在断开事件连接并退出");
            bus.close();
        })
        .await
        .context("HTTP 服务异常退出")
}

#[cfg(unix)]
async fn wait_for_shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};

    // 容器里 `docker stop` 发的是 SIGTERM，只接 Ctrl-C 会等到被强杀。
    match signal(SignalKind::terminate()) {
        Ok(mut terminate) => {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = terminate.recv() => {}
            }
        }
        Err(error) => {
            warn!("无法监听 SIGTERM：{error}，仅响应 Ctrl-C");
            wait_for_ctrl_c().await;
        }
    }
}

#[cfg(not(unix))]
async fn wait_for_shutdown_signal() {
    wait_for_ctrl_c().await;
}

async fn wait_for_ctrl_c() {
    if let Err(error) = tokio::signal::ctrl_c().await {
        warn!("无法监听 Ctrl-C：{error}，服务将无法被信号优雅关停");
        std::future::pending::<()>().await;
    }
}

/// 启动任务 worker：`EngineHandle::wake` 送来的任务 id 在这里串行执行。
/// 扩展调用是阻塞的 WASM 调用，所以放进 `spawn_blocking`。
pub fn spawn_worker(engine: Arc<Engine>) -> JoinHandle<()> {
    let (sender, mut receiver) = mpsc::unbounded_channel::<String>();
    engine.handle.set_wake(Arc::new(move |id| {
        if sender.send(id.to_string()).is_err() {
            warn!("worker 已退出，任务 {id} 不会被执行");
        }
    }));

    tokio::spawn(async move {
        while let Some(id) = receiver.recv().await {
            let run = {
                let engine = engine.clone();
                let id = id.clone();
                tokio::task::spawn_blocking(move || run_and_report(&engine, &id)).await
            };
            if let Err(error) = run {
                warn!("任务 {id} 的执行线程异常退出：{error}");
                continue;
            }
            schedule_decision_fallback(&engine, &id);
        }
    })
}

/// 执行任务；出错时把任务落成 failed，但已被用户取消或删除的任务不再覆盖状态。
fn run_and_report(engine: &Engine, id: &str) {
    let Err(error) = engine.run_task(id) else {
        return;
    };
    if matches!(
        error.downcast_ref::<TaskError>(),
        Some(TaskError::Finished | TaskError::NotFound)
    ) {
        info!("任务 {id} 已被取消或删除，停止执行");
        return;
    }

    warn!("任务 {id} 执行失败:{error:#}");
    // 管线内部已经 mark_failed 过的任务不要再发一遍终态事件。
    match engine.state.get_task(id) {
        Ok(Some(record)) if record.stage.is_terminal() => {}
        _ => {
            if let Err(mark_error) = engine.mark_failed(id, &error.to_string()) {
                debug!("任务 {id} 无法标记为失败:{mark_error:#}");
            }
        }
    }
}

/// 任务停在 deciding 且还没有人选时，按 `decision_timeout` 安排兜底。
/// 到期时若 HTTP 确认或取消已经发生，`decide_fallback` 会让位。
fn schedule_decision_fallback(engine: &Arc<Engine>, id: &str) {
    let record = match engine.state.get_task(id) {
        Ok(Some(record)) => record,
        Ok(None) => return,
        Err(error) => {
            warn!("任务 {id} 读取失败，无法安排决策兜底:{error:#}");
            return;
        }
    };
    if record.stage != TaskStage::Deciding || record.chosen.is_some() {
        return;
    }

    let timeout = Duration::from_secs(engine.decision_timeout(&record));
    let engine = engine.clone();
    let id = id.to_string();
    tokio::spawn(async move {
        tokio::time::sleep(timeout).await;

        let advance = {
            let engine = engine.clone();
            let id = id.clone();
            tokio::task::spawn_blocking(move || match engine.decide_fallback(&id) {
                Ok(advance) => advance,
                Err(error) => {
                    warn!("任务 {id} 兜底决策失败:{error:#}");
                    if let Err(mark_error) = engine.mark_failed(&id, &error.to_string()) {
                        debug!("任务 {id} 无法标记为失败:{mark_error:#}");
                    }
                    false
                }
            })
            .await
        };
        match advance {
            Ok(true) => {
                info!("任务 {id} 决策超时，已由兜底策略选定候选");
                engine.handle.wake(&id);
            }
            Ok(false) => {}
            Err(error) => warn!("任务 {id} 兜底决策线程异常退出：{error}"),
        }
    });
}

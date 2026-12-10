//! serve 模式：事件总线 + 任务 worker + HTTP 服务。
//!
//! 宿主只提供 HTTP API 与事件出口，没有任何聊天平台的代码；Telegram bot、社区前端
//! 都是通过这些接口接入的外部进程。

use std::{sync::Arc, time::Duration};

use anyhow::{Context, Result};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};
use tracing::{debug, info, warn};

use guyu_core::ScheduleStatus;

use crate::{
    config::{Config, DEFAULT_API_KEY},
    devwatch,
    engine::Engine,
    events::{BusOptions, EventBus},
    http::{AppState, router},
    state::{TaskError, now_ms},
    webhook::{WebhookOptions, WebhookTarget, spawn_dispatcher},
};

/// serve：构建事件总线 → 启动 worker → 启动 HTTP 服务，直到收到 Ctrl-C / SIGTERM。
///
/// # Errors
///
/// webhook 配置不完整、监听地址被占用时在启动阶段返回错误，不会带着半个配置运行。
pub async fn serve(config: Config, engine: Arc<Engine>) -> Result<()> {
    let api_key = config.effective_api_key().to_string();
    if api_key == DEFAULT_API_KEY {
        warn!(
            "正在使用默认 API Key（{DEFAULT_API_KEY}），只建议在默认监听（本机回环）下使用；请将 GUYU_API_KEY 设为随机长串"
        );
    } else if api_key.len() < 16 {
        warn!("GUYU_API_KEY 少于 16 个字符，容易被猜中，建议换成随机长串");
    }
    if !config.is_loopback() {
        warn!(
            "HTTP 服务监听 {}，不是回环地址：请务必修改默认 API Key 并放在反向代理或内网之后",
            config.listen_addr
        );
    }
    let global_webhook = Arc::new(tokio::sync::RwLock::new(config.webhook_target()?.map(
        |(url, secret)| WebhookTarget {
            url: url.to_string(),
            secret: secret.to_string(),
        },
    )));

    let bus = Arc::new(EventBus::new(engine.state.clone(), BusOptions::default()));
    engine.set_event_sink({
        let bus = bus.clone();
        Arc::new(move |event| bus.publish(event))
    });

    spawn_dispatcher(
        &bus,
        engine.state.clone(),
        global_webhook.clone(),
        WebhookOptions::default(),
    )?;

    // 开发监听只有在启动期开关打开时才运行；句柄丢弃后任务随 runtime 结束。
    if config.dev_watch {
        devwatch::spawn(engine.registry.clone(), config.extensions_dir.clone());
    }

    let listener = TcpListener::bind(config.listen_addr)
        .await
        .with_context(|| {
            format!(
                "无法监听 {}（GUYU_LISTEN_ADDR 被占用或无权限？）",
                config.listen_addr
            )
        })?;
    info!("HTTP 服务监听 http://{}", config.listen_addr);
    engine
        .recover_interrupted_metadata()
        .context("恢复中断的元数据查询失败")?;
    spawn_worker(engine.clone())?;

    let app = router(AppState::new(engine, bus.clone(), global_webhook));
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

/// 启动串行任务 worker，先恢复状态库中未结束的任务，再处理新的唤醒。
///
/// # Errors
/// 状态库无法读取时返回错误，此时 worker 尚未启动。
pub fn spawn_worker(engine: Arc<Engine>) -> Result<JoinHandle<()>> {
    let unfinished = engine
        .state
        .unfinished_tasks()
        .context("无法读取待恢复任务")?;
    let (sender, mut receiver) = mpsc::unbounded_channel::<String>();
    engine.handle.set_wake(Arc::new(move |id| {
        if sender.send(id.to_string()).is_err() {
            warn!(task_id = %id, "worker 已退出，任务等待服务重启后恢复");
        }
    }));
    let mut recovered = Vec::new();
    for (id, schedule) in unfinished {
        if schedule == ScheduleStatus::Parked {
            schedule_decision_fallback(&engine, &id);
        } else {
            recovered.push(id);
        }
    }

    Ok(tokio::spawn(async move {
        let mut recovered = recovered.into_iter();
        loop {
            let id = match recovered.next() {
                Some(id) => id,
                None => match receiver.recv().await {
                    Some(id) => id,
                    None => break,
                },
            };
            let run = {
                let engine = engine.clone();
                let id = id.clone();
                tokio::task::spawn_blocking(move || run_and_report(&engine, &id)).await
            };
            if let Err(error) = run {
                warn!(task_id = %id, %error, "执行线程异常退出");
                continue;
            }
            schedule_decision_fallback(&engine, &id);
        }
    }))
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
        Ok(Some(record)) if record.schedule.is_terminal() => {}
        _ => {
            if let Err(mark_error) = engine.mark_failed(id, &short_error(&error)) {
                debug!("任务 {id} 无法标记为失败:{mark_error:#}");
            }
        }
    }
}

/// 落给用户的失败原因只保留首行与末行：wasm trap 的堆栈夹在中间（首行是阶段上下文，
/// 末行是 trap 种类），完整错误进日志，避免把几百行 backtrace 塞给 Telegram/CLI。
fn short_error(error: &anyhow::Error) -> String {
    let text = format!("{error:#}");
    let lines: Vec<&str> = text.lines().collect();
    match (lines.first(), lines.last()) {
        (Some(first), Some(last)) if lines.len() > 2 => {
            format!("{first}\n{last}\n…（完整错误见 server 日志）")
        }
        _ => text,
    }
}

/// 任务停在等待选择且还没有人选时，按 `decision_timeout` 安排兜底。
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
    if record.schedule != ScheduleStatus::Parked || record.chosen.is_some() {
        return;
    }

    let elapsed = now_ms().saturating_sub(record.updated_at).max(0) as u64;
    let timeout = Duration::from_secs(engine.decision_timeout(&record))
        .saturating_sub(Duration::from_millis(elapsed));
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

//! 聊天传输适配器与 serve 模式。

pub mod telegram;

use std::sync::Arc;

use anyhow::Result;
use tokio::sync::mpsc;
use tracing::{info, warn};

use guyu_core::{Action, ExtensionKind, TaskEvent, TaskStage};

use crate::config::Config;
use crate::engine::Engine;
use crate::extension::ExtensionRegistry;
use crate::state::State;

/// serve：引擎 worker 队列 + Telegram 传输器
pub async fn serve(
    config: Config,
    state: Arc<State>,
    registry: Arc<ExtensionRegistry>,
    engine: Arc<Engine>,
) -> Result<()> {
    // 任务执行队列（EngineHandle.wake → 这里）
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    engine.handle.set_wake(Arc::new(move |id| {
        let _ = tx.send(id.to_string());
    }));
    {
        let engine = engine.clone();
        tokio::spawn(async move {
            while let Some(id) = rx.recv().await {
                let engine = engine.clone();
                let run = {
                    let engine = engine.clone();
                    let id = id.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Err(e) = engine.run_task(&id) {
                            warn!("任务 {id} 执行失败:{e:#}");
                            let _ = engine.mark_failed(&id, &e.to_string());
                        }
                    })
                    .await
                };
                if run.is_err() {
                    warn!("任务 {id} 线程异常");
                    continue;
                }
                // 决策等待用户 → 安排超时兜底(fallback decider)
                if let Ok(Some(rec)) = engine.state.get_task(&id)
                    && rec.stage == TaskStage::Deciding
                    && rec.chosen.is_none()
                {
                    let timeout = engine.decision_timeout(&rec);
                    let engine2 = engine.clone();
                    let id2 = id.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(std::time::Duration::from_secs(timeout)).await;
                        let Ok(Some(rec)) = engine2.state.get_task(&id2) else {
                            return;
                        };
                        if rec.stage != TaskStage::Deciding || rec.chosen.is_some() {
                            return;
                        }
                        let advance = match engine2.decide_fallback(&id2) {
                            Ok(b) => b,
                            Err(e) => {
                                warn!("任务 {id2} 兜底决策失败:{e:#}");
                                let _ = engine2.mark_failed(&id2, &e.to_string());
                                false
                            }
                        };
                        if advance {
                            let engine3 = engine2.clone();
                            tokio::task::spawn_blocking(move || {
                                if let Err(e) = engine3.run_task(&id2) {
                                    warn!("任务 {id2} 兜底续跑失败:{e:#}");
                                    let _ = engine3.mark_failed(&id2, &e.to_string());
                                }
                            });
                        }
                    });
                }
            }
        });
    }

    // Telegram 传输器（无 token 时不启动）
    let tg = match &config.telegram_bot_token {
        Some(_) => Some(telegram::Telegram::new(&config, state.clone())?),
        None => None,
    };

    // 事件分发：run_task 各阶段事件 → 所有 frontend 扩展 → 界面动作。
    // 事件 sink 在 worker 的 spawn_blocking 线程内同步调用（扩展 ABI 是阻塞调用）。
    {
        let state_for_sink = state.clone();
        let registry = registry.clone();
        let tg = tg.clone();
        engine.set_event_sink(Arc::new(move |ev: TaskEvent| {
            let Some(chat_id) =
                state_for_sink.kv_get(&format!("host/task/{}/chat", ev.task_id))
            else {
                return;
            };
            for extension in registry.by_kind(ExtensionKind::Frontend) {
                let actions = match extension.call_handle_task_event(ev.clone()) {
                    Ok(a) => a,
                    Err(e) => {
                        warn!("frontend 扩展处理任务事件失败:{e:#}");
                        continue;
                    }
                };
                if let Some(tg) = &tg {
                    tg.execute_actions(chat_id.clone(), actions);
                }
            }
        }));
    }

    match tg {
        Some(tg) => {
            info!("Telegram 长轮询启动");
            tg.run(engine, registry).await
        }
        None => {
            warn!("未配置 TELEGRAM_BOT_TOKEN，跳过 Telegram 传输器（本地 CLI 模式）");
            tokio::signal::ctrl_c().await?;
            Ok(())
        }
    }
}

/// 执行管道类动作（StartTask/ConfirmCandidate/CancelTask）
pub fn execute_pipeline_actions(engine: &Engine, chat_id: &str, actions: Vec<Action>) {
    for action in actions {
        match action {
            Action::StartTask(req) => {
                if let Err(e) = engine.handle.start_task_with_chat(req, chat_id) {
                    warn!("启动任务失败:{e:#}");
                }
            }
            Action::ConfirmCandidate {
                task_id,
                candidate_id,
            } => {
                if let Err(e) = engine.handle.confirm_candidate(&task_id, &candidate_id) {
                    warn!("确认候选失败:{e:#}");
                }
            }
            Action::CancelTask { task_id } => {
                if let Err(e) = engine.handle.cancel_task(&task_id) {
                    warn!("取消任务失败:{e:#}");
                }
            }
            _ => {}
        }
    }
}

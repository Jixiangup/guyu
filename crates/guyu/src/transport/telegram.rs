//! Telegram 传输适配器（宿主原生）：
//! - getUpdates 长轮询（30s，支持 TELEGRAM_PROXY_URL 代理）
//! - sendMessage / editMessageText / answerCallbackQuery
//! - 管理员鉴权（TELEGRAM_ADMIN_ID）
//! WASM frontend 扩展只做"消息→动作"纯逻辑，网络脏活在此完成。

use std::sync::Arc;

use anyhow::{bail, Context, Result};
use reqwest::blocking::Client as BlockingClient;
use serde_json::{Value, json};
use tracing::{debug, warn};

use guyu_core::{Action, MessageEvent};

use crate::config::Config;
use crate::engine::Engine;
use crate::extension::ExtensionRegistry;
use crate::transport::execute_pipeline_actions;

#[derive(Clone)]
pub struct Telegram {
    api: reqwest::Client,
    sync_api: Arc<BlockingClient>,
    token: String,
    admin_id: Option<String>,
    state: Arc<crate::state::State>,
}

impl Telegram {
    pub fn new(config: &Config, state: Arc<crate::state::State>) -> Result<Self> {
        let token = config
            .telegram_bot_token
            .clone()
            .context("缺少 TELEGRAM_BOT_TOKEN")?;
        let proxy = config
            .telegram_proxy_url
            .as_deref()
            .map(|url| reqwest::Proxy::all(url).context("TELEGRAM_PROXY_URL 无效"))
            .transpose()?;
        let mut builder = reqwest::Client::builder().user_agent("guyu/0.1");
        let mut sbuilder = BlockingClient::builder().user_agent("guyu/0.1");
        if let Some(p) = proxy {
            builder = builder.proxy(p.clone());
            sbuilder = sbuilder.proxy(p);
        }
        Ok(Self {
            api: builder.build().context("创建 Telegram HTTP 客户端失败")?,
            sync_api: Arc::new(sbuilder.build().context("创建 Telegram 同步客户端失败")?),
            token,
            admin_id: config.telegram_admin_id.clone(),
            state,
        })
    }

    fn base(&self) -> String {
        format!("https://api.telegram.org/bot{}", self.token)
    }

    /// 长轮询主循环
    pub async fn run(&self, engine: Arc<Engine>, registry: Arc<ExtensionRegistry>) -> Result<()> {
        let mut offset: i64 = 0;
        loop {
            let url = format!("{}/getUpdates?timeout=30&offset={offset}", self.base());
            let resp = match self.api.get(&url).send().await {
                Ok(r) => r,
                Err(e) => {
                    warn!("Telegram getUpdates 失败:{e:#}（3s 后重试）");
                    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                    continue;
                }
            };
            let value: Value = match resp.json().await {
                Ok(v) => v,
                Err(e) => {
                    warn!("Telegram 响应解析失败:{e:#}");
                    continue;
                }
            };
            if value["ok"] != true {
                warn!(
                    "Telegram API 错误:{}（3s 后重试）",
                    value["description"].as_str().unwrap_or_default()
                );
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
                continue;
            }
            let Some(updates) = value["result"].as_array() else {
                continue;
            };
            for update in updates {
                if let Some(id) = update["update_id"].as_i64() {
                    offset = id + 1;
                }
                self.handle_update(update, &engine, &registry).await;
            }
        }
    }

    async fn handle_update(
        &self,
        update: &Value,
        engine: &Arc<Engine>,
        registry: &Arc<ExtensionRegistry>,
    ) {
        // callback query 优先
        if let Some(cq) = update.get("callback_query") {
            let chat_id = cq["message"]["chat"]["id"]
                .as_i64()
                .map(|v| v.to_string())
                .unwrap_or_default();
            let sender_id = cq["from"]["id"]
                .as_i64()
                .map(|v| v.to_string())
                .unwrap_or_default();
            let callback_id = cq["id"].as_str().unwrap_or_default().to_string();
            let data = cq["data"].as_str().unwrap_or_default().to_string();
            if !self.authorized(&chat_id) {
                debug!("忽略未授权 chat {chat_id} 的 callback");
                return;
            }
            let _ = engine
                .state
                .kv_set(&format!("host/chat/{chat_id}/callback_id"), &callback_id);
            let ev = MessageEvent {
                chat_id: chat_id.clone(),
                sender_id,
                text: String::new(),
                is_callback: true,
                callback_data: Some(data),
            };
            self.dispatch(ev, chat_id, engine, registry).await;
            return;
        }
        // 普通消息
        let Some(message) = update.get("message") else {
            return;
        };
        let Some(chat_id) = message["chat"]["id"].as_i64().map(|v| v.to_string()) else {
            return;
        };
        if !self.authorized(&chat_id) {
            debug!("忽略未授权 chat {chat_id} 的消息");
            return;
        }
        let sender_id = message["from"]["id"]
            .as_i64()
            .map(|v| v.to_string())
            .unwrap_or_default();
        let text = message["text"].as_str().unwrap_or_default().to_string();
        if text.is_empty() {
            return;
        }
        let message_id = message["message_id"].as_i64();
        if let Some(mid) = message_id {
            let _ = engine
                .state
                .kv_set(&format!("host/chat/{chat_id}/last_msg_id"), &mid.to_string());
        }
        let ev = MessageEvent {
            chat_id: chat_id.clone(),
            sender_id,
            text,
            is_callback: false,
            callback_data: None,
        };
        self.dispatch(ev, chat_id, engine, registry).await;
    }

    fn authorized(&self, chat_id: &str) -> bool {
        self.admin_id
            .as_deref()
            .is_none_or(|admin| admin == chat_id)
    }

    /// 消息 → frontend 扩展 handle-message → 动作
    async fn dispatch(
        &self,
        ev: MessageEvent,
        chat_id: String,
        engine: &Arc<Engine>,
        registry: &Arc<ExtensionRegistry>,
    ) {
        let registry = registry.clone();
        let actions = tokio::task::spawn_blocking(move || {
            let mut actions = Vec::new();
            for extension in registry.by_kind(guyu_core::ExtensionKind::Frontend) {
                match extension.call_handle_message(ev.clone()) {
                    Ok(a) => actions.extend(a),
                    Err(e) => warn!("frontend 扩展处理消息失败:{e:#}"),
                }
            }
            actions
        })
        .await
        .unwrap_or_default();
        self.execute_actions(chat_id.clone(), actions.clone());
        execute_pipeline_actions(engine, &chat_id, actions);
    }

    /// 执行界面动作（发送/编辑消息、回执）
    pub fn execute_actions(&self, chat_id: String, actions: Vec<Action>) {
        for action in actions {
            match action {
                Action::SendMessage {
                    text,
                    parse_mode,
                    reply_markup,
                } => {
                    if let Ok(mid) =
                        self.send_message(&chat_id, &text, parse_mode.as_deref(), reply_markup.as_deref())
                    {
                        let _ = self.state.kv_set(
                            &format!("host/chat/{chat_id}/last_msg_id"),
                            &mid.to_string(),
                        );
                    }
                }
                Action::EditMessage {
                    text,
                    reply_markup,
                } => {
                    let mid = self
                        .last_message_id(&chat_id)
                        .unwrap_or_default();
                    if mid != 0 {
                        let _ = self.edit_message(&chat_id, mid, &text, reply_markup.as_deref());
                    }
                }
                Action::AnswerCallback { text } => {
                    let cb = self
                        .last_callback_id(&chat_id)
                        .unwrap_or_default();
                    if !cb.is_empty() {
                        let _ = self.answer_callback(&cb, &text);
                    }
                }
                Action::StartTask(_) | Action::ConfirmCandidate { .. } | Action::CancelTask { .. } => {
                    // 由 execute_pipeline_actions 处理（在 dispatch 中调用）
                }
                Action::Noop => {}
            }
        }
    }

    // ---------- 底层 API ----------

    fn last_message_id(&self, chat_id: &str) -> Option<i64> {
        self.state
            .kv_get(&format!("host/chat/{chat_id}/last_msg_id"))
            .and_then(|v| v.parse().ok())
    }

    fn last_callback_id(&self, chat_id: &str) -> Option<String> {
        self.state.kv_get(&format!("host/chat/{chat_id}/callback_id"))
    }

    pub fn send_message(
        &self,
        chat_id: &str,
        text: &str,
        parse_mode: Option<&str>,
        reply_markup: Option<&str>,
    ) -> Result<i64> {
        let mut form: Vec<(&str, String)> = vec![
            ("chat_id", chat_id.to_string()),
            ("text", text.to_string()),
        ];
        if let Some(pm) = parse_mode {
            form.push(("parse_mode", pm.to_string()));
        }
        if let Some(rm) = reply_markup {
            form.push(("reply_markup", rm.to_string()));
        }
        let resp = self
            .sync_api
            .post(format!("{}/sendMessage", self.base()))
            .form(&form)
            .send()
            .context("sendMessage 失败")?;
        let v: Value = resp.json().context("sendMessage 响应解析失败")?;
        if v["ok"] != true {
            bail!(
                "sendMessage 错误:{}",
                v["description"].as_str().unwrap_or_default()
            );
        }
        Ok(v["result"]["message_id"].as_i64().unwrap_or(0))
    }

    pub fn edit_message(
        &self,
        chat_id: &str,
        message_id: i64,
        text: &str,
        reply_markup: Option<&str>,
    ) -> Result<()> {
        let mut form: Vec<(&str, String)> = vec![
            ("chat_id", chat_id.to_string()),
            ("message_id", message_id.to_string()),
            ("text", text.to_string()),
        ];
        if let Some(rm) = reply_markup {
            form.push(("reply_markup", rm.to_string()));
        }
        let resp = self
            .sync_api
            .post(format!("{}/editMessageText", self.base()))
            .form(&form)
            .send()
            .context("editMessageText 失败")?;
        let v: Value = resp.json().context("editMessageText 响应解析失败")?;
        if v["ok"] != true {
            bail!(
                "editMessageText 错误:{}",
                v["description"].as_str().unwrap_or_default()
            );
        }
        Ok(())
    }

    pub fn answer_callback(&self, callback_id: &str, text: &str) -> Result<()> {
        let resp = self
            .sync_api
            .post(format!("{}/answerCallbackQuery", self.base()))
            .json(&json!({ "callback_query_id": callback_id, "text": text }))
            .send()
            .context("answerCallbackQuery 失败")?;
        let v: Value = resp.json().context("answerCallbackQuery 响应解析失败")?;
        if v["ok"] != true {
            bail!(
                "answerCallbackQuery 错误:{}",
                v["description"].as_str().unwrap_or_default()
            );
        }
        Ok(())
    }
}

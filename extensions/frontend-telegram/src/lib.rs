//! frontend-telegram:Telegram 聊天前端(纯"消息→动作"逻辑,网络由宿主传输器完成)。
//!
//! 指令:
//! - /b <剧名> [集号] [https://...分享链接] [--strategy auto|ai|user-choice]
//! - /OnDemand <剧名> [集号]        (与 /b 语义相同,kind=tv)
//! - /status [任务id]              查看任务状态(无 id 用最近任务)
//! - /cancel|/stop <任务id>        取消任务
//! - /help                         指令列表
//!
//! 候选点选回环:宿主把 inline keyboard callback 转成 MessageEvent(is_callback,
//! callback_data="cid:{task_id}:{candidate_id}"),本扩展解析后返回
//! ConfirmCandidate + AnswerCallback,宿主完成候选确认并继续任务。

wit_bindgen::generate!({ path: "../../wit", world: "frontend-extension" });

use guyu::abi::{kv, log, pipeline};
use guyu::abi::types::{
    Candidate, ConfirmAction, MediaKind, MessageAction, TaskRequest, TaskStage,
};
use serde_json::json;

struct Component;

const HELP_TEXT: &str = "/b 凡人修仙传 201    补指定第 201 集\n\
/b 凡人修仙传         补缺集并追更\n\
/OnDemand 剧名 [集号]  同 /b\n\
/status [任务id]      查看任务状态\n\
/cancel 任务id        取消任务\n\
/stop 任务id          取消任务\n\
/help                 查看指令\n\
/b 剧名 --strategy auto|ai|user-choice  指定决策策略\n\
也可以在 /b 指令末尾附一个夸克分享链接。";

fn stage_name(stage: TaskStage) -> &'static str {
    match stage {
        TaskStage::Queued => "排队",
        TaskStage::Searching => "搜索",
        TaskStage::Validating => "校验",
        TaskStage::Deciding => "决策",
        TaskStage::Transferring => "转存",
        TaskStage::Downloading => "下载",
        TaskStage::Organizing => "整理",
        TaskStage::Notifying => "通知",
        TaskStage::Done => "完成",
        TaskStage::Failed => "失败",
        TaskStage::Cancelled => "已取消",
    }
}

pub fn fmt_size(size: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let f = size as f64;
    if f >= GB {
        format!("{:.1}GB", f / GB)
    } else if f >= MB {
        format!("{:.1}MB", f / MB)
    } else if f >= KB {
        format!("{:.1}KB", f / KB)
    } else {
        format!("{size}B")
    }
}

fn send_msg(text: String) -> Action {
    Action::SendMessage(MessageAction {
        text,
        parse_mode: None,
        reply_markup: None,
    })
}

/// 策略别名 → 实际 decider 扩展名
pub fn map_strategy(v: &str) -> Result<String, String> {
    match v.trim() {
        "auto" => Ok("decider-auto".to_string()),
        "ai" => Ok("decider-ai".to_string()),
        "user-choice" => Ok("decider-user-choice".to_string()),
        other if other.starts_with("decider-") => Ok(other.to_string()),
        other => Err(format!("未知策略 {other}(可选 auto|ai|user-choice)")),
    }
}

/// 解析 /b、/OnDemand 参数 → TaskRequest
/// 规则:链接=最后一个以 https:// 开头的词;集号=最后一个纯数字词(1..=9999);
/// --strategy <名> 或 --strategy=<名>;其余为剧名(非空)。
pub fn parse_on_demand(args: &str) -> Result<TaskRequest, String> {
    let mut words: Vec<&str> = args.split_whitespace().collect();

    // 分享链接:最后一个以 https:// 开头的词
    let share_url = words
        .iter()
        .rposition(|w| w.starts_with("https://"))
        .map(|pos| words.remove(pos).to_string());

    // 决策策略
    let mut decision_strategy = None;
    if let Some(pos) = words.iter().position(|w| w.starts_with("--strategy")) {
        let raw = words.remove(pos);
        let value = match raw.split_once('=') {
            Some((_, v)) => v.to_string(),
            None => {
                if pos < words.len() {
                    words.remove(pos).to_string()
                } else {
                    return Err("用法 /b 凡人修仙传 201(--strategy 后需要策略名)".to_string());
                }
            }
        };
        decision_strategy = Some(map_strategy(&value)?);
    }

    // 集号:最后一个纯数字词(1..=9999)
    let episode = match words.last() {
        Some(w) if !w.is_empty() && w.bytes().all(|b| b.is_ascii_digit()) => {
            let n: u32 = w.parse().map_err(|_| "集数必须在 1 到 9999 之间".to_string())?;
            if !(1..=9999).contains(&n) {
                return Err("集数必须在 1 到 9999 之间".to_string());
            }
            words.pop();
            Some(n)
        }
        _ => None,
    };

    // 剧名
    let title = words.join(" ").trim().to_string();
    if title.is_empty() {
        return Err("用法 /b 凡人修仙传 201".to_string());
    }
    if title.chars().count() > 80 || title.len() > 180 {
        return Err("剧名过长(最多 80 字)".to_string());
    }
    if title.chars().any(|c| c.is_control() || "/\\:*?\"<>|".contains(c)) {
        return Err("剧名包含非法字符".to_string());
    }

    Ok(TaskRequest {
        title,
        episode,
        kind: MediaKind::Tv,
        decision_strategy,
        share_url,
        decision_params: None,
    })
}

/// /b、/OnDemand:返回 StartTask(宿主建任务并记录 chat 映射)+ 确认消息
fn cmd_on_demand(args: &str) -> Vec<Action> {
    let req = match parse_on_demand(args) {
        Ok(r) => r,
        Err(e) => return vec![send_msg(e)],
    };
    let mut confirm = format!("已创建点播任务:《{}》", req.title);
    match req.episode {
        Some(ep) => confirm.push_str(&format!(" 第 {ep} 集")),
        None => confirm.push_str(" 补缺集"),
    }
    if req.share_url.is_some() {
        confirm.push_str(" 已附分享链接");
    }
    if let Some(s) = &req.decision_strategy {
        confirm.push_str(&format!(" 策略:{s}"));
    }
    vec![Action::StartTask(req), send_msg(confirm)]
}

/// /status [任务id]
fn cmd_status(args: &str) -> Vec<Action> {
    let arg = args.trim();
    let id = if arg.is_empty() {
        match kv::get("last_task") {
            Some(v) => v,
            None => return vec![send_msg("没有任务。先用 /b 创建一个点播任务。".to_string())],
        }
    } else {
        arg.to_string()
    };
    match pipeline::get_status(&id) {
        Some(st) => {
            let mut text = format!(
                "任务 {}:\n阶段:{} {}%\n消息:{}",
                st.id,
                stage_name(st.stage),
                st.progress,
                st.message.as_deref().unwrap_or("-")
            );
            text.push_str(&format!("\n候选:{} 个", st.candidates.len()));
            if let Some(c) = &st.chosen {
                text.push_str(&format!("\n已选:{c}"));
            }
            if let Some(e) = &st.error {
                text.push_str(&format!("\n错误:{e}"));
            }
            vec![send_msg(text)]
        }
        None => vec![send_msg(format!("任务 {id} 不存在。"))],
    }
}

/// /cancel、/stop <任务id>
fn cmd_cancel(args: &str) -> Vec<Action> {
    let id = args.trim();
    if id.is_empty() {
        return vec![send_msg("用法 /cancel <任务id>".to_string())];
    }
    match pipeline::cancel_task(id) {
        Ok(()) => vec![send_msg(format!("已取消任务 {id}。"))],
        Err(e) => vec![send_msg(format!("取消失败:{e}"))],
    }
}

/// 暂存候选(宿主在"等待用户选择候选"事件中不再携带候选,这里兜底)
fn stash_candidates(task_id: &str, candidates: &[Candidate]) {
    let arr: Vec<serde_json::Value> = candidates
        .iter()
        .map(|c| {
            json!({
                "id": &c.id,
                "title": &c.title,
                "share_url": &c.share_url,
                "source": &c.source,
                "size": &c.size,
                "files": &c.files,
                "meta": &c.meta,
            })
        })
        .collect();
    if let Ok(json) = serde_json::to_string(&arr) {
        let _ = kv::set(&format!("cands_{task_id}"), &json);
    }
}

fn load_candidates(task_id: &str) -> Vec<Candidate> {
    let Some(json) = kv::get(&format!("cands_{task_id}")) else {
        return Vec::new();
    };
    let Ok(arr) = serde_json::from_str::<Vec<serde_json::Value>>(&json) else {
        return Vec::new();
    };
    arr.into_iter()
        .filter_map(|v| {
            Some(Candidate {
                id: v.get("id")?.as_str()?.to_string(),
                title: v.get("title").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
                share_url: v.get("share_url").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
                source: v.get("source").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
                size: v.get("size").and_then(|s| s.as_u64()),
                files: v
                    .get("files")
                    .and_then(|f| f.as_array())
                    .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
                meta: v.get("meta").and_then(|t| t.as_str()).unwrap_or_default().to_string(),
            })
        })
        .collect()
}

/// 候选点选菜单:文本列出候选 + inline keyboard(最多 10 个)
fn show_candidate_menu(task_id: &str, candidates: &[Candidate]) -> Vec<Action> {
    let _ = kv::set(&format!("menu_sent_{task_id}"), "1");
    let _ = kv::set("deciding_task", task_id);

    let mut text = format!("任务 {task_id} 请选择候选资源:");
    let mut rows: Vec<serde_json::Value> = Vec::new();
    for (i, c) in candidates.iter().take(10).enumerate() {
        let source = if c.source.is_empty() { "未知" } else { c.source.as_str() };
        let size = c.size.map(fmt_size).unwrap_or_default();
        if size.is_empty() {
            text.push_str(&format!("\n{}. {} 来源:{}", i + 1, c.title, source));
        } else {
            text.push_str(&format!("\n{}. {} [{}] 来源:{}", i + 1, c.title, size, source));
        }
        if !c.share_url.is_empty() {
            text.push(' ');
            text.push_str(&c.share_url);
        }
        let btn = if size.is_empty() {
            format!("{}. {}", i + 1, c.title)
        } else {
            format!("{}. {} [{}]", i + 1, c.title, size)
        };
        rows.push(json!([{
            "text": btn,
            "callback_data": format!("cid:{task_id}:{}", c.id),
        }]));
    }
    if candidates.len() > 10 {
        text.push_str("\n(仅显示前 10 个候选)");
    }
    let markup = json!({ "inline_keyboard": rows }).to_string();
    vec![Action::SendMessage(MessageAction {
        text,
        parse_mode: None,
        reply_markup: Some(markup),
    })]
}

impl Guest for Component {
    fn init(config_json: String) -> Result<(), String> {
        // 配置已由宿主写入 kv("config"),这里只做加载确认
        let _ = config_json;
        log::info("frontend-telegram 已初始化");
        Ok(())
    }

    fn handle_message(ev: MessageEvent) -> Vec<Action> {
        // 候选点选回环:宿主把 callback 转成 MessageEvent
        if ev.is_callback {
            let data = ev.callback_data.as_deref().unwrap_or_default();
            if let Some(rest) = data.strip_prefix("cid:") {
                return match rest.split_once(':') {
                    Some((task_id, cid)) if !task_id.is_empty() && !cid.is_empty() => {
                        vec![
                            Action::ConfirmCandidate(ConfirmAction {
                                task_id: task_id.to_string(),
                                candidate_id: cid.to_string(),
                            }),
                            Action::AnswerCallback("已选择候选".to_string()),
                        ]
                    }
                    _ => vec![Action::AnswerCallback("回调数据格式错误".to_string())],
                };
            }
            return vec![Action::AnswerCallback("未知回调".to_string())];
        }

        let text = ev.text.trim();
        let (cmd, args) = match text.split_once(char::is_whitespace) {
            Some((c, a)) => (c, a.trim()),
            None => (text, ""),
        };
        match cmd {
            "/b" | "/OnDemand" => cmd_on_demand(args),
            "/status" => cmd_status(args),
            "/cancel" | "/stop" => cmd_cancel(args),
            "/help" | "/start" => vec![send_msg(HELP_TEXT.to_string())],
            _ => vec![send_msg("未知指令,发送 /help 查看用法。".to_string())],
        }
    }

    fn handle_task_event(ev: TaskEvent) -> Vec<Action> {
        // 维护最近任务 id(供 /status 无参查询;StartTask 动作由宿主执行,
        // 任务 id 通过首个任务事件回流)
        let _ = kv::set("last_task", &ev.task_id);

        // 决策阶段:候选点选菜单
        if ev.stage == TaskStage::Deciding && ev.chosen.is_none() {
            if !ev.candidates.is_empty() {
                stash_candidates(&ev.task_id, &ev.candidates);
                return show_candidate_menu(&ev.task_id, &ev.candidates);
            }
            if ev.message.as_deref() == Some("等待用户选择候选") {
                if kv::get(&format!("menu_sent_{}", ev.task_id)).is_none() {
                    let stashed = load_candidates(&ev.task_id);
                    let cands = if !stashed.is_empty() {
                        stashed
                    } else {
                        pipeline::get_status(&ev.task_id)
                            .map(|s| s.candidates)
                            .unwrap_or_default()
                    };
                    if !cands.is_empty() {
                        return show_candidate_menu(&ev.task_id, &cands);
                    }
                    log::warn(&format!(
                        "frontend-telegram:任务 {} 等待选择候选但无候选数据",
                        ev.task_id
                    ));
                }
                return Vec::new();
            }
            // 其余 Deciding 事件落到进度行
        }

        // 终态:必定提示
        match ev.stage {
            TaskStage::Done => {
                let msg = ev
                    .message
                    .as_deref()
                    .filter(|m| *m != "完成")
                    .unwrap_or("已入库媒体库");
                let _ = kv::delete(&format!("cands_{}", ev.task_id));
                let _ = kv::delete(&format!("menu_sent_{}", ev.task_id));
                return vec![send_msg(format!("任务完成:任务 {} {}", ev.task_id, msg))];
            }
            TaskStage::Failed => {
                let reason = ev
                    .error
                    .as_deref()
                    .or(ev.message.as_deref())
                    .unwrap_or("未知错误");
                let _ = kv::delete(&format!("cands_{}", ev.task_id));
                let _ = kv::delete(&format!("menu_sent_{}", ev.task_id));
                return vec![send_msg(format!("任务失败:任务 {} {}", ev.task_id, reason))];
            }
            TaskStage::Cancelled => {
                let _ = kv::delete(&format!("cands_{}", ev.task_id));
                let _ = kv::delete(&format!("menu_sent_{}", ev.task_id));
                return vec![send_msg(format!("任务已取消:任务 {}", ev.task_id))];
            }
            _ => {}
        }

        // 常规进度行:阶段变化或进度每跨 20% 才发,减少刷屏
        let stage_now = stage_name(ev.stage);
        let key_stage = format!("last_stage_{}", ev.task_id);
        let key_prog = format!("last_prog_{}", ev.task_id);
        let stage_changed = kv::get(&key_stage).as_deref() != Some(stage_now);
        let last_prog: u32 = kv::get(&key_prog).and_then(|v| v.parse().ok()).unwrap_or(0);
        let crossed = ev.progress as u32 / 20 > last_prog / 20;
        if !stage_changed && !crossed {
            return Vec::new();
        }
        let _ = kv::set(&key_stage, stage_now);
        let _ = kv::set(&key_prog, &ev.progress.to_string());

        let mut line = format!("任务 {} 阶段:{} {}%", ev.task_id, stage_now, ev.progress);
        if let Some(m) = &ev.message {
            line.push_str(&format!(" 消息:{m}"));
        }
        if let Some(e) = &ev.error {
            line.push_str(&format!(" 错误:{e}"));
        }
        vec![send_msg(line)]
    }
}

export!(Component);

//! decider-ai:决策策略——调用 OpenAI 兼容 LLM,按候选元数据选择最合适的候选。
//!
//! 配置(二选一或组合):
//! - 宿主 env 注入(kv env/ 前缀):AI_BASE_URL / AI_API_KEY / AI_MODEL
//! - 任务决策参数 JSON:{"model":"...","base_url":"...","api_key":"...",
//!   "api_key_env":"AI_API_KEY","fallback":"decider-auto"}
//! 缺任一配置返回错误;LLM 只应输出候选 id,扩展会从回复中提取第一个匹配的候选 id。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::{Candidate, StepOutput};

use guyu::abi::{http, kv, log};
use serde_json::{Value, json};

struct Component;

fn decide(candidates: &[Candidate], raw_params: &str) -> Result<String, String> {
    if candidates.is_empty() {
        return Err("没有候选".to_string());
    }

    // 配置解析:params JSON 优先,其次宿主 env(AI_API_KEY / AI_BASE_URL / AI_MODEL)
    let params: Value = serde_json::from_str(raw_params).unwrap_or(Value::Null);
    let api_key = params
        .get("api_key")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| {
            let env_key = params
                .get("api_key_env")
                .and_then(|v| v.as_str())
                .unwrap_or("AI_API_KEY");
            kv::get(&format!("env/{env_key}")).filter(|v| !v.is_empty())
        })
        .or_else(|| kv::get("env/AI_API_KEY").filter(|v| !v.is_empty()));
    let base_url = params
        .get("base_url")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| kv::get("env/AI_BASE_URL").filter(|v| !v.is_empty()));
    let model = params
        .get("model")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
        .or_else(|| kv::get("env/AI_MODEL").filter(|v| !v.is_empty()));
    let (Some(api_key), Some(base_url), Some(model)) = (api_key, base_url, model) else {
        return Err("decider-ai 未配置:需要 AI_BASE_URL/AI_API_KEY/AI_MODEL".to_string());
    };

    // base_url 归一化:去尾斜杠后补 /chat/completions
    let url = {
        let base = base_url.trim_end_matches('/');
        if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        }
    };

    // 候选列表 JSON 作为 user 消息(含 id/title/size/files/meta)
    let cand_list: Vec<Value> = candidates
        .iter()
        .map(|c| {
            json!({
                "id": &c.id,
                "title": &c.title,
                "source": &c.source,
                "size": &c.size,
                "files": &c.files,
                "meta": &c.meta,
                "share_url": &c.share_url,
            })
        })
        .collect();
    let user_content =
        serde_json::to_string(&cand_list).map_err(|e| format!("候选列表序列化失败:{e}"))?;

    let body = json!({
        "model": model,
        "messages": [
            {
                "role": "system",
                "content": "你是资源选择助手。根据候选列表选择一个最合适的候选,只输出候选 id,不要解释。",
            },
            {
                "role": "user",
                "content": user_content,
            },
        ],
        "temperature": 0,
    });
    let req = http::HttpRequest {
        method: "POST".to_string(),
        url: url.clone(),
        headers: vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Authorization".to_string(), format!("Bearer {api_key}")),
        ],
        body: Some(serde_json::to_vec(&body).map_err(|e| format!("请求体序列化失败:{e}"))?),
        timeout_ms: Some(60_000),
    };
    log::info(&format!("decider-ai:请求 {url} 模型 {model}"));
    let resp = http::fetch(&req).map_err(|e| match e {
        http::HttpError::Timeout => "AI 接口请求超时".to_string(),
        http::HttpError::Denied(d) => format!("AI 接口域名被宿主拒绝:{d}"),
        http::HttpError::Transport(t) => format!("AI 接口请求失败:{t}"),
    })?;
    if !(200..300).contains(&resp.status) {
        let snippet: String = String::from_utf8_lossy(&resp.body)
            .chars()
            .take(300)
            .collect();
        return Err(format!("AI 接口 HTTP {}:{}", resp.status, snippet));
    }

    // 解析 choices[0].message.content
    let v: Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("AI 响应解析失败:{e}"))?;
    let content = v
        .pointer("/choices/0/message/content")
        .and_then(|c| c.as_str())
        .map(str::trim)
        .unwrap_or_default();
    if content.is_empty() {
        return Err("AI 返回内容为空".to_string());
    }
    log::info(&format!(
        "decider-ai:模型输出 {}",
        content.chars().take(200).collect::<String>()
    ));

    // 提取候选 id:先匹配带引号的完整 id(减少 "c1" 误匹配 "c10"),
    // 再退化为裸子串;取最早出现者
    let mut best: Option<(usize, String)> = None;
    for quoted in [true, false] {
        for c in candidates {
            if c.id.is_empty() {
                continue;
            }
            let needle = if quoted {
                format!("\"{}\"", c.id)
            } else {
                c.id.clone()
            };
            if let Some(pos) = content.find(&needle) {
                let take = match &best {
                    Some((p, _)) => *p > pos,
                    None => true,
                };
                if take {
                    best = Some((pos, c.id.clone()));
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    let Some((_, cid)) = best else {
        return Err(format!("AI 未返回有效候选 id:{content}"));
    };
    log::info(&format!("decider-ai:选择候选 {cid}"));
    Ok(cid)
}

impl Guest for Component {
    fn run(input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Candidates(batch) = input else {
            return Ok(StepResult::Failed("decider-ai 只接受 candidates".into()));
        };
        let candidates = batch.items.clone();
        match decide(&batch.items, &batch.query.params) {
            Ok(id) => {
                let Some(candidate) = candidates.into_iter().find(|item| item.id == id) else {
                    return Ok(StepResult::Failed(format!("选中的候选 {id} 不存在")));
                };
                Ok(StepResult::Done(StepOutput::Choice(candidate)))
            }
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(name: String, _ctx: CallContext) -> Result<String, String> {
        Err(format!("decider-ai 没有动作 {name}"))
    }
}

export!(Component);

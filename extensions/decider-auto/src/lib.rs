//! 决策策略：自动选择（decider 扩展，追更场景）。
//!
//! 候选列表已由 validator 排序（episode 匹配优先 → 全集/集数 → 大小），
//! 本扩展在其基础上按 params 偏好进一步挑选第一条：
//! ```json
//! {"prefer":"full-season|4k|default","owner_allowlist":["分享者名"]}
//! ```
//! 规则：
//! - owner_allowlist 非空时，优先选 meta 里分享者在白名单的候选（无命中则保持原顺序）；
//! - prefer=full-season：优先 meta.full=true（全集标记）的候选；
//! - prefer=4k：优先文件名含 4K/2160 的候选；
//! - prefer=default（或未指定）：按候选列表顺序选第一条；
//! - 无候选返回 RejectAll("没有候选")，否则返回 Pick(第一条候选的 id)。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::StepOutput;

use guyu::abi::log;
use guyu::abi::types::Candidate;
use serde::Deserialize;
use serde_json::Value;

#[derive(Default, Deserialize)]
struct Params {
    #[serde(default)]
    prefer: Option<String>,
    #[serde(default)]
    owner_allowlist: Vec<String>,
}

struct Component;

/// meta 里的分享者是否命中白名单（sharer 优先，source 兜底，包含匹配）
pub fn owner_in(c: &Candidate, allowlist: &[String]) -> bool {
    let Ok(meta) = serde_json::from_str::<Value>(&c.meta) else {
        return false;
    };
    let Some(sharer) = meta
        .get("sharer")
        .and_then(Value::as_str)
        .or_else(|| meta.get("source").and_then(Value::as_str))
    else {
        return false;
    };
    let sharer = sharer.to_lowercase();
    allowlist.iter().any(|entry| {
        let entry = entry.trim().to_lowercase();
        !entry.is_empty() && (sharer.contains(&entry) || entry.contains(&sharer))
    })
}

/// meta 全集标记（搜索扩展写入 meta.full=true）；按 title 关键词兜底
pub fn is_full(c: &Candidate) -> bool {
    if let Ok(meta) = serde_json::from_str::<Value>(&c.meta) {
        if meta.get("full").and_then(Value::as_bool) == Some(true) {
            return true;
        }
        if let Some(note) = meta.get("note").and_then(Value::as_str)
            && is_full_keyword(note)
        {
            return true;
        }
    }
    is_full_keyword(&c.title)
}

pub fn is_full_keyword(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["全集", "合集", "全季", "完整", "full"]
        .iter()
        .any(|k| lower.contains(k))
}

/// 文件名含 4K/2160（files 为空时用 title 兜底）
pub fn is_4k(c: &Candidate) -> bool {
    let hit = |s: &str| {
        let lower = s.to_ascii_lowercase();
        lower.contains("4k") || lower.contains("2160")
    };
    if c.files.iter().any(|f| hit(f)) {
        return true;
    }
    c.files.is_empty() && hit(&c.title)
}

fn decide(candidates: &[Candidate], raw_params: &str) -> Result<String, String> {
    if candidates.is_empty() {
        return Err("没有候选".to_string());
    }
    let params: Params = serde_json::from_str(raw_params).unwrap_or_default();

    // 1. owner_allowlist：优先分享者在白名单的候选（无命中则保持全部原顺序）
    let mut pool: Vec<&Candidate> = candidates.iter().collect();
    if !params.owner_allowlist.is_empty() {
        let matched: Vec<&Candidate> = pool
            .iter()
            .copied()
            .filter(|c| owner_in(c, &params.owner_allowlist))
            .collect();
        if !matched.is_empty() {
            pool = matched;
        }
    }

    // 2. prefer 偏好：命中子集非空则在其内按原顺序取第一条，否则回退整个池
    let preferred: Vec<&Candidate> = match params.prefer.as_deref() {
        Some("full-season") => pool.iter().copied().filter(|c| is_full(c)).collect(),
        Some("4k") => pool.iter().copied().filter(|c| is_4k(c)).collect(),
        _ => Vec::new(), // default：按候选列表顺序（validator 已排序）选第一条
    };
    if !preferred.is_empty() {
        pool = preferred;
    }

    let chosen = pool.first().ok_or_else(|| "没有候选".to_string())?;
    log::info(&format!("自动选择候选 {}:{}", chosen.id, chosen.title));
    Ok(chosen.id.clone())
}

impl Guest for Component {
    fn run(input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Candidates(batch) = input else {
            return Ok(StepResult::Failed("decider-auto 只接受 candidates".into()));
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
        Err(format!("decider-auto 没有动作 {name}"))
    }
}

export!(Component);

//! 决策策略：用户点选（decider 扩展）。
//!
//! 永远返回 `Decision::AwaitUser`，任务停在 `deciding`，由外部接入方展示候选并收集用户点选，
//! 接入方调用 `POST /api/v1/tasks/{task_id}/candidates/{candidate_id}/confirm` 后宿主继续任务。
//!
//! params 约定（本扩展只认这个约定，不实现计时）：
//! `{"timeout_sec":120,"fallback":"decider-auto"}` —— 超时后的兜底切换由宿主
//! 按 params 处理，本扩展不参与。
//! 候选为空时返回 `RejectAll("没有候选")`，避免前端出现空选择列表。

use guyu_extension_api as guyu;

use guyu::abi::log;
use guyu::abi::types::Candidate;
use guyu::{CallContext, StepInput, StepResult};

struct Component;

fn decide(candidates: &[Candidate], params: &str) -> Result<(), String> {
    if candidates.is_empty() {
        return Err("没有候选".to_string());
    }
    log::info(&format!(
        "等待用户选择候选(共 {} 个),params:{params}",
        candidates.len()
    ));
    Ok(())
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, _ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Candidates(batch) = input else {
            return Ok(StepResult::Failed(
                "decider-user-choice 只接受 candidates".into(),
            ));
        };
        match decide(&batch.items, &batch.query.params) {
            Ok(()) => Ok(StepResult::Park),
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }
}

guyu::register_extension!(Component);

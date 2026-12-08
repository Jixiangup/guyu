//! 决策策略：用户点选（decider 扩展）。
//!
//! 永远返回 `Decision::AwaitUser`，任务停在 `deciding`，由外部接入方展示候选并收集用户点选，
//! 接入方调用 `POST /api/v1/tasks/{task_id}/candidates/{candidate_id}/confirm` 后宿主继续任务。
//!
//! params 约定（本扩展只认这个约定，不实现计时）：
//! `{"timeout_sec":120,"fallback":"decider-auto"}` —— 超时后的兜底切换由宿主
//! 按 params 处理，本扩展不参与。
//! 候选为空时返回 `RejectAll("没有候选")`，避免前端出现空选择列表。

wit_bindgen::generate!({ path: "../../wit", world: "decider-extension" });

use guyu::abi::log;

struct Component;

impl Guest for Component {
    fn decide(ctx: DecisionContext) -> Result<Decision, String> {
        if ctx.candidates.is_empty() {
            return Ok(Decision::RejectAll("没有候选".to_string()));
        }
        log::info(&format!(
            "等待用户选择候选(共 {} 个),params:{}",
            ctx.candidates.len(),
            ctx.params
        ));
        Ok(Decision::AwaitUser)
    }
}

export!(Component);

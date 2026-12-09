//! Guyu HTTP API 的通用响应。

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::Grant;

/// Guyu API 的游标分页结果。
#[derive(Debug, Deserialize, Serialize)]
pub struct Page<T> {
    /// 本页资源。
    pub items: Vec<T>,
    /// 服务端实际应用的页大小上限。
    pub limit: usize,
    /// 当前页面的游标。第一页为 `None`。
    pub cursor: Option<String>,
    /// 下一页的游标。最后一页为 `None`。
    pub next_cursor: Option<String>,
}

/// 扩展的非秘密生效值和秘密字段的设置状态。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct ExtensionConfigStatus {
    /// 非秘密的生效值，按声明的字段名索引。
    pub values: Map<String, Value>,
    /// 秘密字段是否已设置，包含来自默认或兼容配置来源的生效状态。
    pub configured_secrets: BTreeMap<String, bool>,
}

/// 以扩展声明的能力 ID 为键，保存对应的批准记录。
pub type ExtensionGrants = BTreeMap<String, Grant>;

/// 宿主全局配置的各个来源。值可能包含凭据，只供受认证的配置流程使用。
#[derive(Clone, Deserialize, Serialize)]
pub struct ConfigView {
    /// 数据库中保存的值。
    pub stored: BTreeMap<String, String>,
    /// 真实环境变量提供的覆盖值。
    pub env_overrides: BTreeMap<String, String>,
    /// 内置默认值。
    pub defaults: BTreeMap<String, String>,
}

/// Guyu API 错误对象。反向代理返回其他错误格式时，仍可读取 HTTP 状态码。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ErrorObject {
    /// 稳定的错误代码。
    pub code: String,
    /// 宿主给出的错误说明。
    pub message: String,
    /// 宿主给出的字段级错误。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    /// 可用于查询服务端日志的请求 ID。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trace_id: Option<String>,
}

/// 单条失败响应的外层对象。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ErrorEnvelope {
    /// 宿主返回的结构化错误。
    pub error: ErrorObject,
}

/// 局部更新宿主配置的请求。省略键保留保存值，空字符串删除保存值。
#[derive(Clone, Deserialize, Serialize)]
pub struct ConfigPatch {
    /// 要写入或清除的键和值，可能包含凭据。
    pub values: BTreeMap<String, String>,
}

/// 扩展操作成功时返回的文本结果。
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
pub struct ActionResult {
    /// 由扩展生成的结果文本。
    pub result: String,
}

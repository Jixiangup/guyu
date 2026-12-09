//! 扩展目录快照、变更通知与本地发布。控制台据此在不重启宿主的情况下同步扩展列表与详情。
//!
//! 目录修订号在每次成功激活新扩展集合后递增；同一修订号内的列表、详情与授权都属于同一份
//! 宿主内存快照。通知只携带扩展标识和展示字段，不包含配置值、凭据或宿主文件路径。

use serde::{Deserialize, Serialize};

/// 扩展目录中的一项，只含列表与侧栏需要的公开字段。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionSummary {
    /// 扩展清单里的 ID。
    pub name: String,
    /// 展示给用户的名称。
    pub label: String,
    /// 是否在控制台侧栏提供入口。
    pub page: bool,
    /// 已激活包声明的版本；本地发布的包可能没有版本号。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// 建立订阅时下发的完整目录快照。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionCatalogSnapshot {
    /// 生成这份快照时的目录修订号。
    pub revision: u64,
    /// 按扩展名升序排列的已激活扩展。
    pub extensions: Vec<ExtensionSummary>,
}

/// 一次目录变更。客户端应按修订号丢弃晚到的旧通知。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionCatalogChange {
    /// 变更后的目录修订号。
    pub revision: u64,
    /// 新增或内容发生变化的扩展名。
    pub changed: Vec<String>,
    /// 被移除的扩展名。
    pub removed: Vec<String>,
}

/// 带目录修订号的分页结果。翻页时携带首次拿到的修订号，宿主会拒绝跨越修订号的请求。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ExtensionCatalogPage<T> {
    /// 本页资源。
    pub items: Vec<T>,
    /// 服务端实际应用的页大小上限。
    pub limit: usize,
    /// 产生本页的游标，首页为 `None`。
    pub cursor: Option<String>,
    /// 下一页的游标，最后一页为 `None`。
    pub next_cursor: Option<String>,
    /// 本页所属的目录修订号。
    pub revision: u64,
}

/// 本地发布请求：调用方先在本机构建并校验完整包，再把清单与组件提交给宿主。
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct PublishExtensionRequest {
    /// `manifest.yaml` 的完整文本。
    pub manifest: String,
    /// WASM 组件的完整字节，使用标准 base64 编码。
    pub wasm: String,
    /// 可选版本号，只用于展示与排查，不参与 ABI 校验。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// 本地发布或重载的结果。`activated == false` 表示包已通过预检并可能已落盘，但内存激活失败。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PublishExtensionResult {
    /// 扩展清单里的 ID。
    pub name: String,
    /// 本次发布的版本号，没有时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 完整包内容的 SHA-256（小写十六进制），用于判断重复发布。
    pub content_hash: String,
    /// 目录修订号；重复发布相同内容时保持不变。
    pub revision: u64,
    /// 内存快照是否已经切换到这个包。
    pub activated: bool,
    /// 本次调用是否真的改变了目录；相同内容重复发布为 `false`。
    pub changed: bool,
    /// 已落盘但未激活时的原因；成功激活时省略。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// 重新扫描安装目录并激活磁盘版本的结果。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReloadExtensionsResult {
    /// 处理完成后的目录修订号。
    pub revision: u64,
    /// 本次发生变化的扩展；没有变化时为空。
    pub extensions: Vec<PublishExtensionResult>,
}

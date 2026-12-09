//! 扩展目录版本、完整快照与本地发布。控制台据此在不重启宿主的情况下同步扩展列表与详情。
//!
//! 目录版本由宿主进程实例号与进程内修订号共同组成：修订号每次成功激活新扩展集合后递增，
//! 但宿主重启后会从 1 重新开始，因此任何跨请求、跨重启的比较都必须同时带上实例号。
//! 目录通知始终是完整快照，只包含扩展标识和展示字段，不包含配置值、凭据或宿主文件路径。

use serde::{Deserialize, Serialize};

/// 目录版本：宿主进程实例号 + 进程内递增修订号。
///
/// `instance_id` 在每次宿主启动时重新生成；同一实例内 `revision` 严格递增。
/// 客户端必须把两个字段作为一个整体比较，不能用旧实例的修订号拒绝新实例的快照。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct CatalogVersion {
    /// 生成该目录的宿主进程实例号；宿主重启后会变化。
    pub instance_id: String,
    /// 该实例内成功激活新目录后的修订号，从 1 开始。
    pub revision: u64,
}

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

/// 一份完整目录快照。SSE 首连、重连与每次目录变化都下发该结构。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionCatalogSnapshot {
    /// 生成这份快照的宿主进程实例号。
    pub instance_id: String,
    /// 该实例内的目录修订号。
    pub revision: u64,
    /// 按扩展名升序排列的已激活扩展。
    pub extensions: Vec<ExtensionSummary>,
}

impl ExtensionCatalogSnapshot {
    /// 本快照对应的目录版本。
    pub fn version(&self) -> CatalogVersion {
        CatalogVersion {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
        }
    }
}

/// 带目录版本的分页结果。翻页时携带首次拿到的版本，宿主会拒绝跨版本的请求。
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
    /// 本页所属的宿主进程实例号。
    pub instance_id: String,
    /// 本页所属的目录修订号。
    pub revision: u64,
}

impl<T> ExtensionCatalogPage<T> {
    /// 本页对应的目录版本。
    pub fn version(&self) -> CatalogVersion {
        CatalogVersion {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
        }
    }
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

/// 本地发布或重载的结果。成功返回时包已经落盘并激活。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PublishExtensionResult {
    /// 扩展清单里的 ID。
    pub name: String,
    /// 本次发布的版本号，没有时为 `None`。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 完整包内容的 SHA-256（小写十六进制），用于判断重复发布。
    pub content_hash: String,
    /// 发布/激活后的宿主进程实例号。
    pub instance_id: String,
    /// 发布/激活后的目录修订号；重复发布相同内容时保持不变。
    pub revision: u64,
    /// 本次调用是否真的改变了目录；相同内容重复发布为 `false`。
    pub changed: bool,
}

impl PublishExtensionResult {
    /// 本次结果对应的目录版本。
    pub fn version(&self) -> CatalogVersion {
        CatalogVersion {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
        }
    }
}

/// 重新扫描安装目录并激活磁盘版本的结果。
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ReloadExtensionsResult {
    /// 处理完成后的宿主进程实例号。
    pub instance_id: String,
    /// 处理完成后的目录修订号。
    pub revision: u64,
    /// 本次成功激活并改变目录的扩展；没有变化时为空。
    pub extensions: Vec<PublishExtensionResult>,
}

impl ReloadExtensionsResult {
    /// 处理完成后的目录版本。
    pub fn version(&self) -> CatalogVersion {
        CatalogVersion {
            instance_id: self.instance_id.clone(),
            revision: self.revision,
        }
    }
}

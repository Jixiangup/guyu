//! 官方扩展目录和安装结果。宿主验证远程产物，控制台展示已验证的选择。

use serde::{Deserialize, Serialize};

/// 官方目录中的扩展和可选版本。
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StoreExtension {
    /// 扩展清单内的 ID。
    pub name: String,
    /// 用于显示的名称。
    pub label: String,
    /// 官方目录提供的版本，按目录顺序排列。
    pub versions: Vec<StoreVersion>,
    /// 宿主已加载或已写入磁盘，尚待重启的扩展均视为已安装。
    #[serde(default)]
    pub installed: bool,
}

/// 正式发布的扩展版本及其完整性信息。
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StoreVersion {
    /// 不带 `v` 前缀的三段版本号。
    pub version: String,
    /// 扩展清单声明的 ABI。
    pub abi: String,
    /// 清单产物的大小与摘要。
    pub manifest: StoreArtifact,
    /// 组件产物的大小与摘要。
    pub wasm: StoreArtifact,
    /// 当前宿主声明支持此 ABI。安装时仍需验证实际组件。
    #[serde(default)]
    pub compatible: bool,
}

/// 需要在写入前验证的发布产物完整性信息。
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StoreArtifact {
    /// 产物完整字节数。
    pub size: u64,
    /// 64 位小写十六进制 SHA-256。
    pub sha256: String,
}

/// 扩展文件已写入宿主，运行时状态由 `restart_required` 指示。
#[derive(Debug, Deserialize, Serialize)]
pub struct InstallResult {
    /// 已安装的扩展 ID。
    pub name: String,
    /// 已安装的发布版本。
    pub version: String,
    /// 宿主重启后才能加载此版本。已成功激活时为 `false`。
    pub restart_required: bool,
    /// 文件已写入安装目录但内存激活失败时的原因。宿主重启或重新加载可再次尝试。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activation_error: Option<String>,
}

/// 从官方目录安装指定扩展版本的请求。
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRequest {
    /// 不带 `v` 前缀的三段发布版本号。
    pub version: String,
}

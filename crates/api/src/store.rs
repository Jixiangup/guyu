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
    /// 只有已激活的扩展视为已安装；磁盘上未被激活的目录不算安装完成。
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

/// 商店安装结果。成功返回时包已经落盘并激活；失败不会出现在该结构里。
#[derive(Debug, Deserialize, Serialize)]
pub struct InstallResult {
    /// 已安装的扩展 ID。
    pub name: String,
    /// 已安装并激活的发布版本。
    pub version: String,
    /// 安装激活后的宿主进程实例号。
    pub instance_id: String,
    /// 安装激活后的目录修订号。
    pub revision: u64,
}

/// 从官方目录安装指定扩展版本的请求。
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct InstallRequest {
    /// 不带 `v` 前缀的三段发布版本号。
    pub version: String,
}

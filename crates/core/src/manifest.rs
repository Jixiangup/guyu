//! 扩展 manifest（`manifest.yaml`）与扩展 kind 注册表。

use serde::{Deserialize, Serialize};

/// 扩展种类：决定宿主按哪个 WIT world 加载、在管线的哪个阶段调用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExtensionKind {
    Search,
    Validator,
    Decider,
    Transfer,
    Downloader,
    Publisher,
    Metadata,
    Notifier,
}

impl ExtensionKind {
    pub const ALL: [ExtensionKind; 8] = [
        ExtensionKind::Search,
        ExtensionKind::Validator,
        ExtensionKind::Decider,
        ExtensionKind::Transfer,
        ExtensionKind::Downloader,
        ExtensionKind::Publisher,
        ExtensionKind::Metadata,
        ExtensionKind::Notifier,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            ExtensionKind::Search => "search",
            ExtensionKind::Validator => "validator",
            ExtensionKind::Decider => "decider",
            ExtensionKind::Transfer => "transfer",
            ExtensionKind::Downloader => "downloader",
            ExtensionKind::Publisher => "publisher",
            ExtensionKind::Metadata => "metadata",
            ExtensionKind::Notifier => "notifier",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "search" => Some(ExtensionKind::Search),
            "validator" => Some(ExtensionKind::Validator),
            "decider" => Some(ExtensionKind::Decider),
            "transfer" => Some(ExtensionKind::Transfer),
            "downloader" => Some(ExtensionKind::Downloader),
            "publisher" => Some(ExtensionKind::Publisher),
            "metadata" => Some(ExtensionKind::Metadata),
            "notifier" => Some(ExtensionKind::Notifier),
            _ => None,
        }
    }

    /// 宿主管线调用扩展时的默认扩展名配置键（无显式指定时使用）
    pub fn default_config_key(&self) -> &'static str {
        match self {
            ExtensionKind::Search => "default_search",
            ExtensionKind::Validator => "default_validator",
            ExtensionKind::Decider => "default_decider",
            ExtensionKind::Transfer => "default_transfer",
            ExtensionKind::Downloader => "default_downloader",
            ExtensionKind::Publisher => "default_publisher",
            ExtensionKind::Metadata => "default_metadata",
            ExtensionKind::Notifier => "default_notifier",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExtensionConfig {
    /// 允许注入扩展的环境变量名（未声明的 env 对扩展不可见）
    #[serde(default)]
    pub env_keys: Vec<String>,
    /// http.fetch 域名白名单
    #[serde(default)]
    pub http_allowlist: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtensionManifest {
    pub name: String,
    pub kind: ExtensionKind,
    /// 如 guyu:abi@0.1.0；宿主加载时校验语义版本
    pub abi: String,
    /// 该 kind 下的默认扩展（未显式指定时使用）
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub config: ExtensionConfig,
}

impl ExtensionManifest {
    pub const ABI_REQUIRED: &'static str = "guyu:abi@0.1.0";

    pub fn check_abi(&self) -> Result<(), String> {
        if self.abi == Self::ABI_REQUIRED {
            Ok(())
        } else {
            Err(format!(
                "扩展 {} 声明 ABI {} 与宿主要求的 {} 不兼容",
                self.name,
                self.abi,
                Self::ABI_REQUIRED
            ))
        }
    }
}

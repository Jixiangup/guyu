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

/// 安装包的调度声明，以及宿主调用现有 ABI 适配器所用的种类。
#[derive(Debug, Clone)]
pub struct ExtensionManifest {
    pub declaration: crate::ExtensionDeclaration,
    pub kind: ExtensionKind,
    pub default: bool,
}

impl ExtensionManifest {
    /// 解析安装包的 manifest，并校验调度声明与 ABI 版本。
    pub fn parse(yaml: &str) -> anyhow::Result<Self> {
        let mut fields: serde_yaml::Mapping = serde_yaml::from_str(yaml)?;
        let kind = fields
            .remove("kind")
            .ok_or_else(|| anyhow::anyhow!("manifest 缺少 kind"))?;
        let default = fields
            .remove("default")
            .map(serde_yaml::from_value::<bool>)
            .transpose()?
            .unwrap_or(false);
        let declaration: crate::ExtensionDeclaration = serde_yaml::from_value(fields.into())?;
        declaration.check()?;
        Ok(Self {
            declaration,
            kind: serde_yaml::from_value(kind)?,
            default,
        })
    }
}

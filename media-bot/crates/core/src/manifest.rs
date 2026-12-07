//! 插件 manifest（`manifest.yaml`）与插件 kind 注册表。

use serde::{Deserialize, Serialize};

/// 插件种类：决定宿主按哪个 WIT world 加载、在管线的哪个阶段调用。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginKind {
    Search,
    Validator,
    Decider,
    Transfer,
    Downloader,
    Notifier,
    Frontend,
}

impl PluginKind {
    pub const ALL: [PluginKind; 7] = [
        PluginKind::Search,
        PluginKind::Validator,
        PluginKind::Decider,
        PluginKind::Transfer,
        PluginKind::Downloader,
        PluginKind::Notifier,
        PluginKind::Frontend,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            PluginKind::Search => "search",
            PluginKind::Validator => "validator",
            PluginKind::Decider => "decider",
            PluginKind::Transfer => "transfer",
            PluginKind::Downloader => "downloader",
            PluginKind::Notifier => "notifier",
            PluginKind::Frontend => "frontend",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "search" => Some(PluginKind::Search),
            "validator" => Some(PluginKind::Validator),
            "decider" => Some(PluginKind::Decider),
            "transfer" => Some(PluginKind::Transfer),
            "downloader" => Some(PluginKind::Downloader),
            "notifier" => Some(PluginKind::Notifier),
            "frontend" => Some(PluginKind::Frontend),
            _ => None,
        }
    }

    /// 宿主管线调用插件时的默认插件名配置键（无显式指定时使用）
    pub fn default_config_key(&self) -> &'static str {
        match self {
            PluginKind::Search => "default_search",
            PluginKind::Validator => "default_validator",
            PluginKind::Decider => "default_decider",
            PluginKind::Transfer => "default_transfer",
            PluginKind::Downloader => "default_downloader",
            PluginKind::Notifier => "default_notifier",
            PluginKind::Frontend => "default_frontend",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginConfig {
    /// 允许注入插件的环境变量名（未声明的 env 对插件不可见）
    #[serde(default)]
    pub env_keys: Vec<String>,
    /// http.fetch 域名白名单
    #[serde(default)]
    pub http_allowlist: Vec<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginManifest {
    pub name: String,
    pub kind: PluginKind,
    /// 如 media-bot:abi@0.1.0；宿主加载时校验语义版本
    pub abi: String,
    /// 该 kind 下的默认插件（未显式指定时使用）
    #[serde(default)]
    pub default: bool,
    #[serde(default)]
    pub config: PluginConfig,
}

impl PluginManifest {
    pub const ABI_REQUIRED: &'static str = "media-bot:abi@0.1.0";

    pub fn check_abi(&self) -> Result<(), String> {
        if self.abi == Self::ABI_REQUIRED {
            Ok(())
        } else {
            Err(format!(
                "插件 {} 声明 ABI {} 与宿主要求的 {} 不兼容",
                self.name,
                self.abi,
                Self::ABI_REQUIRED
            ))
        }
    }
}

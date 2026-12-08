//! 宿主配置：.env + 环境变量。
//!
//! 每个字段的对外名字是环境变量，`.env` 文件只是它们的来源之一；同名环境变量优先于 `.env`。
//! 逐项说明（默认值、是否必填）见各字段文档，用户向的说明在网站「配置参考」。

use std::{collections::HashMap, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result, bail};
use guyu_core::{ExtensionManifest, MediaKind};

/// 一次补全任务最多处理的缺集数的默认值。
pub const DEFAULT_COMPLETE_LIMIT: usize = 10;
/// `GUYU_COMPLETE_LIMIT` 允许的上限，防止一次任务把网盘和磁盘撑爆。
pub const MAX_COMPLETE_LIMIT: usize = 100;

/// 监听地址的默认值：只绑本机回环，管理接口默认不对外开放。
pub const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:8080";

#[derive(Debug, Clone)]
pub struct Config {
    /// 媒体库根。环境变量 `MEDIA_ROOT`；默认 `media`（容器内通常是 `/library`）；可选。
    pub media_root: PathBuf,
    /// 扩展安装目录。环境变量 `EXTENSIONS_DIR`；默认 `dist/extensions`；可选。
    pub extensions_dir: PathBuf,
    /// SQLite 状态目录。环境变量 `STATE_DIR`；默认 `state`；可选。
    pub state_dir: PathBuf,
    /// 下载暂存目录。环境变量 `STAGING_DIR`；默认 `staging`；可选。
    pub staging_dir: PathBuf,
    /// HTTP 服务监听地址，`host:port` 形式的 IP 地址。环境变量 `GUYU_LISTEN_ADDR`；
    /// 默认 [`DEFAULT_LISTEN_ADDR`]；可选。要让其他机器访问才改成 `0.0.0.0:8080`，
    /// 此时务必配好 `GUYU_API_TOKEN` 并放在反向代理或内网之后。
    pub listen_addr: SocketAddr,
    /// `/api/v1/*` 的 Bearer 鉴权令牌。环境变量 `GUYU_API_TOKEN`；无默认值；
    /// server 必填（缺失时拒绝启动），`guyu-cli on-demand` 也必须带同一个令牌；`doctor` 不强制。
    /// 建议至少 16 位随机字符。
    pub api_token: Option<String>,
    /// 全局 webhook 回调地址。环境变量 `GUYU_WEBHOOK_URL`；无默认值；可选，
    /// 配置时必须同时配置 `GUYU_WEBHOOK_SECRET`。
    pub webhook_url: Option<String>,
    /// webhook 签名密钥（HMAC-SHA256 的 key）。环境变量 `GUYU_WEBHOOK_SECRET`；无默认值；
    /// 仅在配置了 `GUYU_WEBHOOK_URL` 时必填。
    pub webhook_secret: Option<String>,
    /// 补全任务（不带集号的 tv/anime 任务）一次最多补多少集。环境变量 `GUYU_COMPLETE_LIMIT`；
    /// 默认 [`DEFAULT_COMPLETE_LIMIT`]；可选；取值 1 到 [`MAX_COMPLETE_LIMIT`]。每一集约 1 到 2 GB，
    /// 缺得多就多跑几次任务，而不是一次全拉。
    pub complete_limit: usize,
    /// 全部环境变量（按 manifest env_keys 注入扩展）
    pub envs: HashMap<String, String>,
}

impl Config {
    /// 读取 `.env` 与环境变量。
    ///
    /// # Errors
    ///
    /// `.env` 存在但无法解析，或 `GUYU_LISTEN_ADDR` 不是合法的 `ip:port` 时返回错误，并带上当前取值与示例。
    pub fn load() -> Result<Self> {
        match dotenvy::dotenv() {
            Ok(_) => {}
            Err(error) if error.not_found() => {}
            Err(error) => bail!(".env 解析失败:{error}"),
        }
        Self::from_envs(std::env::vars().collect())
    }

    /// 从给定的环境变量表构造配置，`load` 与测试共用。
    ///
    /// # Errors
    ///
    /// `GUYU_LISTEN_ADDR` 不是合法的 `ip:port` 时返回错误。
    pub fn from_envs(envs: HashMap<String, String>) -> Result<Self> {
        let dir = |k: &str, default: &str| -> PathBuf {
            envs.get(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(default))
        };
        let opt = |k: &str| -> Option<String> { envs.get(k).cloned().filter(|v| !v.is_empty()) };

        let listen_raw = opt("GUYU_LISTEN_ADDR").unwrap_or_else(|| DEFAULT_LISTEN_ADDR.to_string());
        let listen_addr = listen_raw.parse().with_context(|| {
            format!("GUYU_LISTEN_ADDR={listen_raw} 不是合法的 ip:port，例如 {DEFAULT_LISTEN_ADDR}")
        })?;

        let complete_limit = match opt("GUYU_COMPLETE_LIMIT") {
            None => DEFAULT_COMPLETE_LIMIT,
            Some(raw) => raw
                .parse::<usize>()
                .ok()
                .filter(|value| (1..=MAX_COMPLETE_LIMIT).contains(value))
                .with_context(|| {
                    format!(
                        "GUYU_COMPLETE_LIMIT={raw} 不合法，应是 1 到 {MAX_COMPLETE_LIMIT} 的整数，默认 {DEFAULT_COMPLETE_LIMIT}"
                    )
                })?,
        };

        Ok(Self {
            media_root: dir("MEDIA_ROOT", "media"),
            extensions_dir: dir("EXTENSIONS_DIR", "dist/extensions"),
            state_dir: dir("STATE_DIR", "state"),
            staging_dir: dir("STAGING_DIR", "staging"),
            listen_addr,
            api_token: opt("GUYU_API_TOKEN"),
            webhook_url: opt("GUYU_WEBHOOK_URL"),
            webhook_secret: opt("GUYU_WEBHOOK_SECRET"),
            complete_limit,
            envs,
        })
    }

    /// 取 `serve` 必需的 API 令牌。
    ///
    /// # Errors
    ///
    /// 未配置时返回错误：宁可拒绝启动，也不在没有鉴权的情况下对外提供接口。
    pub fn require_api_token(&self) -> Result<&str> {
        self.api_token.as_deref().with_context(|| {
            "缺少 GUYU_API_TOKEN：serve 要求所有 /api/v1 请求带 Bearer 令牌，拒绝在无鉴权下启动。\
             请在 .env 或环境变量里设置一个随机串，例如 GUYU_API_TOKEN=$(openssl rand -hex 24)"
        })
    }

    /// 建任务时省略 `kind` 的默认判定：片名在 `ANIME_TITLES` 里就是动画，其余按剧集处理。
    ///
    /// `ANIME_TITLES` 是逗号分隔的片名列表，按整串精确匹配，不做模糊或大小写归一。
    pub fn media_kind_for(&self, title: &str) -> MediaKind {
        let is_anime = self
            .envs
            .get("ANIME_TITLES")
            .is_some_and(|list| list.split(',').any(|entry| entry.trim() == title));
        if is_anime {
            MediaKind::Anime
        } else {
            MediaKind::Tv
        }
    }

    /// 取全局 webhook 目标 `(url, secret)`。
    ///
    /// # Errors
    ///
    /// 只配置了 URL 或只配置了密钥时返回错误：没有密钥就无法签名，对方也就无法验真。
    pub fn webhook_target(&self) -> Result<Option<(&str, &str)>> {
        match (self.webhook_url.as_deref(), self.webhook_secret.as_deref()) {
            (Some(url), Some(secret)) => Ok(Some((url, secret))),
            (None, None) => Ok(None),
            (Some(_), None) => {
                bail!("配置了 GUYU_WEBHOOK_URL 但缺少 GUYU_WEBHOOK_SECRET：webhook 必须签名")
            }
            (None, Some(_)) => bail!("配置了 GUYU_WEBHOOK_SECRET 但缺少 GUYU_WEBHOOK_URL"),
        }
    }

    /// manifest 声明的 env_keys 注入的配置 JSON（扩展 init/config 用）
    pub fn extension_config(&self, manifest: &ExtensionManifest) -> String {
        let map: HashMap<&str, &str> = manifest
            .config
            .env_keys
            .iter()
            .filter_map(|k| self.envs.get(k).map(|v| (k.as_str(), v.as_str())))
            .collect();
        serde_json::to_string(&map).unwrap_or_else(|_| "{}".into())
    }
}

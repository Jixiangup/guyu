//! 宿主配置：内置默认值 + SQLite 保存值 + `.env` + 环境变量。
//!
//! 优先级从高到低：**真实环境变量 > SQLite 保存值 > `.env` > 内置默认值**。
//! 默认情况下 `.env` 完全不需要：监听 `127.0.0.1:5266`、API Key 为 `guyu`，
//! 兼容配置可通过 `PATCH /api/v1/config` 保存到 SQLite 的 config 表。
//! 每个字段的对外名字是环境变量；逐项说明（默认值、是否必填）见各字段文档，
//! 用户向的说明在网站「配置参考」。

use std::{collections::HashMap, net::SocketAddr, path::PathBuf};

use anyhow::{Context, Result, bail};
use guyu_core::MediaKind;

/// 一次补全任务最多处理的缺集数的默认值。
pub const DEFAULT_COMPLETE_LIMIT: usize = 10;
/// `GUYU_COMPLETE_LIMIT` 允许的上限，防止一次任务把网盘和磁盘撑爆。
pub const MAX_COMPLETE_LIMIT: usize = 100;

/// 监听地址的默认值：只绑本机回环，管理接口默认不对外开放。
pub const DEFAULT_LISTEN_ADDR: &str = "127.0.0.1:5266";

/// `GUYU_API_KEY` 的默认值：只允许默认监听地址（本机回环）时使用。
/// 监听 `0.0.0.0` 或公网可达时启动会警告，请将 `GUYU_API_KEY` 设为随机长串。
pub const DEFAULT_API_KEY: &str = "guyu";

/// 允许通过配置接口写入并合并进宿主配置的键。路径与监听地址这类启动期
/// 配置通过 `.env` 或环境变量管理。
pub const SETTABLE_KEYS: &[&str] = &[
    "GUYU_API_KEY",
    "GUYU_WEBHOOK_URL",
    "GUYU_WEBHOOK_SECRET",
    "GUYU_COMPLETE_LIMIT",
    "ANIME_TITLES",
    "PANSOU_BASE_URL",
    "PANSOU_USER",
    "PANSOU_PASSWORD",
    "QUARK_COOKIE",
    "QUARK_STAGE_FID",
    "OPENLIST_URL",
    "OPENLIST_TOKEN",
    "OPENLIST_ROOT",
    "TMDB_API_KEY",
    "TMDB_BASE_URL",
    "TMDB_LANGUAGE",
    "PUBLISH_OPENLIST_ROOT",
    "JELLYFIN_URL",
    "JELLYFIN_API_KEY",
    "JELLYFIN_MEDIA_ROOT",
    "AI_BASE_URL",
    "AI_API_KEY",
    "AI_MODEL",
];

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
    /// 默认 [`DEFAULT_LISTEN_ADDR`]；可选。要让其他机器访问才改成 `0.0.0.0:5266`，
    /// 此时务必修改 `GUYU_API_KEY` 并放在反向代理或内网之后。
    pub listen_addr: SocketAddr,
    /// `/api/v1/*` 的 Bearer 鉴权密钥。环境变量 `GUYU_API_KEY`；也可通过 `PATCH /api/v1/config` 修改；
    /// 全部未配置时使用默认值 [`DEFAULT_API_KEY`]，只建议在默认监听地址（本机回环）下使用。
    pub api_key: Option<String>,
    /// 全局 webhook 回调地址。环境变量 `GUYU_WEBHOOK_URL`；无默认值；可选，
    /// 配置时必须同时配置 `GUYU_WEBHOOK_SECRET`。
    pub webhook_url: Option<String>,
    /// webhook 签名密钥（HMAC-SHA256 的 key）。环境变量 `GUYU_WEBHOOK_SECRET`；无默认值；
    /// 仅在配置了 `GUYU_WEBHOOK_URL` 时必填。
    pub webhook_secret: Option<String>,
    /// 开发监听开关。环境变量 `GUYU_DEV_WATCH`，`1`/`true` 开启，默认关闭；
    /// 只在启动期读取，可通过 [`SETTABLE_KEYS`] 之外的 `.env` 或环境变量设置。
    /// 开启后宿主轮询扩展目录里的 `.guyu-published` 标记并热激活构建产物。
    pub dev_watch: bool,
    /// 补全任务（不带集号的 tv/anime 任务）一次最多补多少集。环境变量 `GUYU_COMPLETE_LIMIT`；
    /// 默认 [`DEFAULT_COMPLETE_LIMIT`]；可选；取值 1 到 [`MAX_COMPLETE_LIMIT`]。每一集约 1 到 2 GB，
    /// 缺得多就多跑几次任务，而不是一次全拉。
    pub complete_limit: usize,
    /// 当前生效的环境变量与兼容配置。
    pub envs: HashMap<String, String>,
    base_envs: HashMap<String, String>,
    /// 加载 `.env` 之前就存在的环境变量：优先级最高，合并时不被 SQLite 保存值覆盖。
    env_overrides: HashMap<String, String>,
}

impl Config {
    /// 读取 `.env` 与环境变量，记录「加载 `.env` 前就存在的变量」用于后续优先级合并。
    ///
    /// # Errors
    ///
    /// `.env` 存在但无法解析，或 `GUYU_LISTEN_ADDR` 不是合法的 `ip:port` 时返回错误，
    /// 并带上当前取值与示例。
    pub fn load() -> Result<Self> {
        let env_overrides: HashMap<String, String> = std::env::vars().collect();
        match dotenvy::dotenv() {
            Ok(_) => {}
            Err(error) if error.not_found() => {}
            Err(error) => bail!(".env 解析失败:{error}"),
        }
        Self::from_envs_with_overrides(std::env::vars().collect(), env_overrides)
    }

    /// [`Config::load`] 与测试共用：同时提供「真实环境变量」表，
    /// 这些变量在合并 SQLite 保存值时保持最高优先级。
    #[doc(hidden)]
    pub fn from_envs_with_overrides(
        envs: HashMap<String, String>,
        env_overrides: HashMap<String, String>,
    ) -> Result<Self> {
        let mut config = Self::from_envs(envs)?;
        config.env_overrides = env_overrides;
        Ok(config)
    }

    /// 从给定的环境变量表构造配置，`load` 与测试共用。
    ///
    /// # Errors
    ///
    /// `GUYU_LISTEN_ADDR` 不是合法的 `ip:port`，或 `GUYU_COMPLETE_LIMIT` 超出 1 到
    /// [`MAX_COMPLETE_LIMIT`] 时返回错误。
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

        let dev_watch =
            opt("GUYU_DEV_WATCH").is_some_and(|raw| raw == "1" || raw.eq_ignore_ascii_case("true"));

        Ok(Self {
            media_root: dir("MEDIA_ROOT", "media"),
            extensions_dir: dir("EXTENSIONS_DIR", "dist/extensions"),
            state_dir: dir("STATE_DIR", "state"),
            staging_dir: dir("STAGING_DIR", "staging"),
            listen_addr,
            api_key: opt("GUYU_API_KEY"),
            webhook_url: opt("GUYU_WEBHOOK_URL"),
            webhook_secret: opt("GUYU_WEBHOOK_SECRET"),
            dev_watch,
            complete_limit,
            base_envs: envs.clone(),
            envs,
            env_overrides: HashMap::new(),
        })
    }

    /// 合并 SQLite 保存的配置并重建自身：`stored` 覆盖 `.env` 里的同名值，
    /// 但**不覆盖**真实环境变量（[`Config::load`] 记录的 `env_overrides`）。
    ///
    /// 只有 [`SETTABLE_KEYS`] 白名单内的键参与合并；保存值里的非法配置
    /// （如越界的 `GUYU_COMPLETE_LIMIT`）会像环境变量一样在启动时报错。
    ///
    /// # Errors
    ///
    /// 合并后的配置无法通过校验时返回错误（错误信息指向对应的环境变量名）。
    pub fn apply_stored(&mut self, stored: &HashMap<String, String>) -> Result<()> {
        let mut merged = self.base_envs.clone();
        for key in SETTABLE_KEYS {
            if let Some(value) = stored.get(*key)
                && !self.env_overrides.contains_key(*key)
            {
                if value.is_empty() {
                    merged.remove(*key);
                } else {
                    merged.insert((*key).to_string(), value.clone());
                }
            }
        }
        let mut next = Self::from_envs(merged)?;
        next.base_envs = self.base_envs.clone();
        next.env_overrides = self.env_overrides.clone();
        *self = next;
        Ok(())
    }

    /// 基于当前生效配置合并新的保存值，生成下一份生效配置（保留 [`Config::load`] 记录的
    /// 「真实环境变量」优先级表）。配置接口通过此方法热更新。
    ///
    /// # Errors
    ///
    /// 合并后的配置无法通过校验时返回错误。
    pub fn with_stored(&self, stored: &HashMap<String, String>) -> Result<Self> {
        let mut next = self.clone();
        next.apply_stored(stored)?;
        Ok(next)
    }

    /// 生效的 API Key：环境变量/SQLite 保存值，都没有时用 [`DEFAULT_API_KEY`]。
    pub fn effective_api_key(&self) -> &str {
        self.api_key.as_deref().unwrap_or(DEFAULT_API_KEY)
    }

    /// 取优先级最高的「真实环境变量」值（加载 `.env` 之前就存在的变量）；
    /// 没有时返回 `None`，调用方因此知道该键未被环境变量覆盖。
    pub fn env_override(&self, key: &str) -> Option<&str> {
        self.env_overrides.get(key).map(String::as_str)
    }

    /// 监听地址是否是回环地址（默认值保证只本机可达）。
    pub fn is_loopback(&self) -> bool {
        self.listen_addr.ip().is_loopback()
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
}

//! bot 配置：`.env` 与环境变量，同名环境变量优先。
//!
//! 默认情况下只需给 Telegram 的两个必填项：宿主地址默认 `127.0.0.1:5266`，
//! API Key 未配置时使用默认值 `guyu`。宿主配置了其他 Key 时，给 bot 设置相同的 `GUYU_API_KEY`。

use anyhow::{Context, Result, bail};

/// 宿主地址的默认值：bot 与宿主通常跑在同一台机器上。
pub const DEFAULT_HOST_URL: &str = "http://127.0.0.1:5266";

/// 与宿主的 [`crate::config`] 默认值一致的 API Key。
pub const DEFAULT_API_KEY: &str = "guyu";

#[derive(Debug, Clone)]
pub struct Config {
    /// Telegram bot 凭据，向 @BotFather 申请。环境变量 `TELEGRAM_BOT_TOKEN`。
    pub bot_token: String,
    /// 管理员数字用户 ID，bot 只响应该用户。环境变量 `TELEGRAM_ADMIN_ID`。
    pub admin_id: i64,
    /// 宿主 API 的 Bearer Key，必须与宿主一致。环境变量 `GUYU_API_KEY`；
    /// 未配置时用与宿主一致的默认值 [`DEFAULT_API_KEY`]。
    pub api_key: String,
    /// 宿主地址。环境变量 `GUYU_URL`；默认 [`DEFAULT_HOST_URL`]。
    pub host_url: String,
    /// 只用于访问 `api.telegram.org` 的代理。环境变量 `TELEGRAM_PROXY_URL`；可选。
    /// 访问宿主始终直连，不走代理。
    pub proxy_url: Option<String>,
}

impl Config {
    /// 读取 `.env` 与环境变量。
    ///
    /// # Errors
    ///
    /// `.env` 解析失败，或任一必填项缺失/不合法时返回错误，并说明该变量怎么配置。
    pub fn load() -> Result<Self> {
        match dotenvy::dotenv() {
            Ok(_) => {}
            Err(error) if error.not_found() => {}
            Err(error) => bail!(".env 解析失败:{error}"),
        }

        let value = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());

        let bot_token = value("TELEGRAM_BOT_TOKEN")
            .context("缺少 TELEGRAM_BOT_TOKEN：向 @BotFather 申请，形如 123456:ABC…")?;
        let admin_id = value("TELEGRAM_ADMIN_ID")
            .context("缺少 TELEGRAM_ADMIN_ID：bot 只响应这个数字用户 ID")?
            .parse::<i64>()
            .context("TELEGRAM_ADMIN_ID 必须是数字用户 ID")?;
        let api_key = value("GUYU_API_KEY").unwrap_or_else(|| DEFAULT_API_KEY.to_string());
        let host_url = value("GUYU_URL").unwrap_or_else(|| DEFAULT_HOST_URL.to_string());

        Ok(Self {
            bot_token,
            admin_id,
            api_key,
            host_url,
            proxy_url: value("TELEGRAM_PROXY_URL"),
        })
    }
}

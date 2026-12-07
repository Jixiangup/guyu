//! 宿主配置：.env + 环境变量。

use std::{collections::HashMap, path::PathBuf};

use anyhow::Result;
use guyu_core::ExtensionManifest;

#[derive(Debug, Clone)]
pub struct Config {
    /// 媒体库根（容器内 /library；本地默认 ./media）
    pub media_root: PathBuf,
    /// 扩展安装目录（容器内 /extensions；本地默认 ./dist/extensions）
    pub extensions_dir: PathBuf,
    /// SQLite 状态目录
    pub state_dir: PathBuf,
    /// 下载暂存目录
    pub staging_dir: PathBuf,
    pub telegram_bot_token: Option<String>,
    pub telegram_admin_id: Option<String>,
    pub telegram_proxy_url: Option<String>,
    /// 全部环境变量（按 manifest env_keys 注入扩展）
    pub envs: HashMap<String, String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        let _ = dotenvy::dotenv(); // .env 不存在时忽略
        let envs: HashMap<String, String> = std::env::vars().collect();
        let dir = |k: &str, default: &str| -> PathBuf {
            envs.get(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(default))
        };
        let opt = |k: &str| -> Option<String> {
            envs.get(k).cloned().filter(|v| !v.is_empty())
        };
        Ok(Self {
            media_root: dir("MEDIA_ROOT", "media"),
            extensions_dir: dir("EXTENSIONS_DIR", "dist/extensions"),
            state_dir: dir("STATE_DIR", "state"),
            staging_dir: dir("STAGING_DIR", "staging"),
            telegram_bot_token: opt("TELEGRAM_BOT_TOKEN"),
            telegram_admin_id: opt("TELEGRAM_ADMIN_ID"),
            telegram_proxy_url: opt("TELEGRAM_PROXY_URL"),
            envs,
        })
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

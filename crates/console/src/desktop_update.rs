//! 桌面控制台的发行版本检查。

use std::{sync::OnceLock, time::Duration};

use guyu_client::ClientError;
use serde::Deserialize;

pub(crate) async fn newer_desktop_release() -> Result<Option<String>, ClientError> {
    const LATEST_RELEASE: &str = "https://api.github.com/repos/Jixiangup/guyu/releases/latest";

    #[derive(Deserialize)]
    struct Release {
        tag_name: String,
    }

    fn stable_version(version: &str) -> Result<[u64; 3], ClientError> {
        let segments = version.trim_start_matches('v').split('.');
        segments
            .map(str::parse::<u64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()
            .and_then(|parts| parts.try_into().ok())
            .ok_or_else(|| ClientError::InvalidResponse(format!("无法识别发行版本 {version}")))
    }

    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("guyu-console")
        .timeout(Duration::from_secs(20))
        .build()
        .map_err(|error| ClientError::Setup(error.to_string()))?;
    let executor = executor()?;
    let latest = executor
        .spawn(async move {
            http.get(LATEST_RELEASE)
                .send()
                .await?
                .error_for_status()?
                .json::<Release>()
                .await
        })
        .await
        .map_err(|error| ClientError::Setup(format!("检查更新任务异常退出：{error}")))?
        .map_err(ClientError::Transport)?;
    let current = stable_version(env!("CARGO_PKG_VERSION"))?;
    Ok((stable_version(&latest.tag_name)? > current).then_some(latest.tag_name))
}

fn executor() -> Result<&'static tokio::runtime::Runtime, ClientError> {
    static EXECUTOR: OnceLock<std::io::Result<tokio::runtime::Runtime>> = OnceLock::new();
    EXECUTOR
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("guyu-console-update")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|error| ClientError::Setup(error.to_string()))
}

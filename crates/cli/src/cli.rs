//! guyu CLI —— 宿主的 HTTP 客户端，与 server 进程分开的运维与排查工具。
//!
//! 主体是 server：`cargo run -p guyu` 启动 HTTP 服务，接入方一律走 HTTP API。
//! 这里不启动引擎、也不直接跑流水线：`on-demand` 调 `POST /api/v1/tasks` 提交任务并跟踪到终态，
//! `doctor` 做本地配置与扩展加载自检。
//!
//! 使用：
//! ```sh
//! cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto
//! cargo run -p guyu-cli -- doctor
//! ```

use std::{net::SocketAddr, thread::sleep, time::Duration};

use anyhow::{Context, anyhow, bail};
use clap::{Parser, Subcommand};
use guyu_core::{MediaKind, TaskStage};
use guyu_host::Config;
use serde::Deserialize;

/// 任务查询的轮询间隔。进度由事件驱动，CLI 只是没有长连接时的兜底。
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// guyu-cli —— 宿主的命令行客户端
#[derive(Parser)]
#[command(name = "guyu-cli", version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 提交一次点播任务并跟踪到终态（需要先启动 server，且令牌一致）
    OnDemand {
        /// 剧名/片名
        title: String,
        /// 集号（缺省 = 补缺集，需要安装 metadata 插件）
        episode: Option<u32>,
        /// 决策策略（user-choice / auto / ai；缺省用默认 decider）
        #[arg(long)]
        strategy: Option<String>,
        /// 直接指定分享链接（跳过搜索）
        #[arg(long)]
        link: Option<String>,
        /// 媒体类型（tv / movie / anime；缺省由 server 按 ANIME_TITLES 判定）
        #[arg(long)]
        kind: Option<String>,
        /// server 地址，如 http://191.168.0.250:8080；缺省用 GUYU_LISTEN_ADDR
        #[arg(long)]
        url: Option<String>,
    },
    /// 配置与扩展加载自检
    Doctor,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "guyu=info".into()),
        )
        .init();

    match Cli::parse().command {
        Command::OnDemand {
            title,
            episode,
            strategy,
            link,
            kind,
            url,
        } => on_demand(
            &title,
            episode,
            strategy.as_deref(),
            link.as_deref(),
            kind.as_deref(),
            url.as_deref(),
        ),
        Command::Doctor => guyu_host::doctor(),
    }
}

/// server 返回的任务视图，只取 CLI 用得到的字段。
#[derive(Deserialize)]
struct TaskView {
    id: String,
    stage: TaskStage,
    progress: u8,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// 通过 HTTP 提交一次点播任务，然后轮询到终态。
///
/// 令牌与监听地址都从 `.env` 读取，与 server 共用同一份配置；跨机器时用 `--url` 指向 server。
fn on_demand(
    title: &str,
    episode: Option<u32>,
    strategy: Option<&str>,
    link: Option<&str>,
    kind: Option<&str>,
    url: Option<&str>,
) -> anyhow::Result<()> {
    let config = Config::load()?;
    let token = config
        .api_token
        .clone()
        .context("缺少 GUYU_API_TOKEN：CLI 通过 HTTP 调 server，令牌必须与 server 的配置一致")?;
    let base = match url {
        Some(url) => url.trim_end_matches('/').to_string(),
        None => format!("http://{}", client_addr(config.listen_addr)),
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .context("初始化 HTTP 客户端失败")?;

    let mut body = serde_json::json!({ "title": title });
    if let Some(episode) = episode {
        body["episode"] = episode.into();
    }
    if let Some(kind) = kind {
        body["kind"] = serde_json::to_value(parse_kind(kind)?).context("序列化 kind 失败")?;
    }
    if let Some(strategy) = strategy {
        body["decision_strategy"] = strategy.into();
    }
    if let Some(link) = link {
        body["share_url"] = link.into();
    }

    let task: TaskView = decode(
        &base,
        client
            .post(format!("{base}/api/v1/tasks"))
            .bearer_auth(&token)
            .json(&body)
            .send()
            .with_context(|| format!("连不上 server（{base}）：先用 `cargo run` 启动它"))?,
    )?;
    println!("任务 {} 已提交：{title}", task.id);

    let mut task = task;
    print_progress(&task);
    let mut last = (task.stage, task.progress);

    while !task.stage.is_terminal() {
        if task.stage == TaskStage::Deciding {
            println!("任务停在 deciding，等你选候选：用 HTTP 接口确认，或改用 --strategy auto");
            return Ok(());
        }

        sleep(POLL_INTERVAL);
        task = decode(
            &base,
            client
                .get(format!("{base}/api/v1/tasks/{}", task.id))
                .bearer_auth(&token)
                .send()
                .with_context(|| format!("查询任务 {} 失败", task.id))?,
        )?;

        let current = (task.stage, task.progress);
        if current != last {
            print_progress(&task);
            last = current;
        }
    }

    match task.stage {
        TaskStage::Done => {
            println!(
                "任务 {} 完成：{}",
                task.id,
                task.message.unwrap_or_default()
            );
            Ok(())
        }
        TaskStage::Failed => Err(anyhow!(
            "任务 {} 失败：{}",
            task.id,
            task.error.unwrap_or_else(|| "未知原因".into())
        )),
        other => bail!("任务 {} 结束在 {}", task.id, other.as_str()),
    }
}

fn print_progress(task: &TaskView) {
    println!(
        "  {} {}%{}",
        task.stage.as_str(),
        task.progress,
        task.message
            .as_deref()
            .filter(|message| !message.is_empty())
            .map(|message| format!("（{message}）"))
            .unwrap_or_default()
    );
}

/// 监听地址是 `0.0.0.0` 时，本机客户端要连回环地址。
fn client_addr(listen_addr: SocketAddr) -> SocketAddr {
    if listen_addr.ip().is_unspecified() {
        SocketAddr::from(([127, 0, 0, 1], listen_addr.port()))
    } else {
        listen_addr
    }
}

fn parse_kind(kind: &str) -> anyhow::Result<MediaKind> {
    match kind {
        "tv" => Ok(MediaKind::Tv),
        "movie" => Ok(MediaKind::Movie),
        "anime" => Ok(MediaKind::Anime),
        other => bail!("未知媒体类型:{other}（可选 tv / movie / anime）"),
    }
}

/// 解出 JSON 响应；非 2xx 时把 server 的统一错误结构翻成一句人话。
fn decode<T: serde::de::DeserializeOwned>(
    base: &str,
    response: reqwest::blocking::Response,
) -> anyhow::Result<T> {
    let status = response.status();
    let body = response.text().context("读取响应体失败")?;
    if !status.is_success() {
        return Err(failure(base, status, &body));
    }
    serde_json::from_str(&body)
        .with_context(|| format!("响应不是预期的 JSON：{}", truncate(&body, 200)))
}

/// 非 2xx：优先用 server 的错误结构；404 说明目标地址根本不是 guyu server。
fn failure(base: &str, status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    let message = serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|value| {
            value
                .get("error")
                .and_then(|error| error.get("message"))
                .and_then(|message| message.as_str())
                .map(str::to_string)
        });

    if status == reqwest::StatusCode::NOT_FOUND {
        return match message {
            Some(message) => anyhow!(
                "{base} 上没有 guyu 的接口（HTTP 404：{message}）：--url 或 GUYU_LISTEN_ADDR 指向的可能不是宿主端口"
            ),
            None => anyhow!(
                "{base} 上没有 guyu 的接口（HTTP 404，响应不是 guyu 的 JSON 错误结构）：--url 或 GUYU_LISTEN_ADDR 指向的可能不是宿主端口"
            ),
        };
    }

    tracing::debug!(%status, body = %truncate(body, 300), "响应不是 guyu 的 JSON 错误结构");

    match message {
        Some(message) => anyhow!("server 返回 {status}：{message}"),
        None => anyhow!(
            "server 返回 {status}，响应不是 guyu 的 JSON 错误结构：--url 或 GUYU_LISTEN_ADDR 指向的可能不是宿主端口"
        ),
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…")
}

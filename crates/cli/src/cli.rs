//! guyu CLI —— 宿主的 HTTP 客户端，与 server 进程分开的运维与排查工具。
//!
//! 主体是 server：`cargo run -p guyu` 启动 HTTP 服务，接入方一律走 HTTP API。
//! 这里不启动引擎、也不直接跑流水线：`on-demand` 调 `POST /api/v1/tasks/batch-create`
//! 提交任务（单集或 `1-5` 这样的区间）并跟踪到终态，`doctor` 做本地配置与扩展加载自检。
//!
//! 使用：
//! ```sh
//! cargo run -p guyu-cli -- on-demand "凡人修仙传" 203 --strategy auto
//! cargo run -p guyu-cli -- on-demand "凡人修仙传" 1-5
//! cargo run -p guyu-cli -- doctor
//! ```

use std::{collections::HashMap, net::SocketAddr, thread::sleep, time::Duration};

use anyhow::{Context, anyhow, bail};
use base64::Engine as _;
use clap::{Parser, Subcommand};
use guyu_core::{EpisodeSet, MediaKind, RunStatus};
use guyu_host::{Config, State};
use serde::Deserialize;

/// 任务查询的轮询间隔。进度由事件驱动，CLI 只是没有长连接时的兜底。
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// 列表轮询一次读取的任务数，与 `batch-create` 的单次上限（100 条）一致。
const LIST_LIMIT: usize = 100;

/// guyu-cli —— 宿主的命令行客户端
#[derive(Parser)]
#[command(name = "guyu-cli", version, about, arg_required_else_help = true)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 保存草稿、显式开始并跟踪到终态（需要先启动 server，且 Key 一致）
    OnDemand {
        /// 剧名/片名
        title: String,
        /// 集号或区间，如 203、1-5、1-3,7；缺省 = 补缺集（需要 metadata 扩展）
        episodes: Option<String>,
        /// 决策策略（user-choice / auto / ai；缺省用默认 decider）
        #[arg(long)]
        strategy: Option<String>,
        /// 直接指定分享链接（跳过搜索）
        #[arg(long)]
        link: Option<String>,
        /// 媒体类型（tv / movie / anime；缺省由 server 按 ANIME_TITLES 判定）
        #[arg(long)]
        kind: Option<String>,
        /// 强制重新下载并替换媒体库里已有的集（默认跳过已存在的集）
        #[arg(long)]
        force: bool,
        /// server 地址，如 http://191.168.0.250:5266；缺省用 GUYU_LISTEN_ADDR
        #[arg(long)]
        url: Option<String>,
    },
    /// 配置与扩展加载自检
    Doctor,
    /// 扩展维护：本地发布与重新加载
    #[command(subcommand)]
    Extension(ExtensionCommand),
}

#[derive(Subcommand)]
enum ExtensionCommand {
    /// 把本机构建好的完整扩展包显式发布到运行中的宿主。同名替换不需要重启宿主。
    Publish {
        /// 扩展名，同时是安装目录和包内 WASM 文件的默认名字
        name: String,
        /// 完整包目录，包含 manifest.yaml 和一个 .wasm；缺省为 dist/extensions/{name}
        #[arg(long)]
        dir: Option<String>,
        /// 版本号；只用于展示和排查，不参与 ABI 校验
        #[arg(long)]
        version: Option<String>,
        /// server 地址，如 http://127.0.0.1:5266；缺省用 GUYU_LISTEN_ADDR
        #[arg(long)]
        url: Option<String>,
    },
    /// 让宿主重新扫描安装目录并激活磁盘上的版本，用于发布后恢复或手动重试。
    Reload {
        /// server 地址，如 http://127.0.0.1:5266；缺省用 GUYU_LISTEN_ADDR
        #[arg(long)]
        url: Option<String>,
    },
}

fn main() -> anyhow::Result<()> {
    guyu_host::logging::init();

    match Cli::parse().command {
        Command::OnDemand {
            title,
            episodes,
            strategy,
            link,
            kind,
            force,
            url,
        } => on_demand(
            &title,
            episodes.as_deref(),
            strategy.as_deref(),
            link.as_deref(),
            kind.as_deref(),
            force,
            url.as_deref(),
        ),
        Command::Doctor => guyu_host::doctor(),
        Command::Extension(command) => match command {
            ExtensionCommand::Publish {
                name,
                dir,
                version,
                url,
            } => publish_extension(&name, dir.as_deref(), version.as_deref(), url.as_deref()),
            ExtensionCommand::Reload { url } => reload_extensions(url.as_deref()),
        },
    }
}

/// CLI 访问宿主所需的地址、密钥和阻塞 HTTP 客户端。
struct ServerClient {
    base: String,
    api_key: String,
    http: reqwest::blocking::Client,
}

impl ServerClient {
    fn new(url: Option<&str>) -> anyhow::Result<Self> {
        let mut config = Config::load()?;
        // 连本机 server 时，API Key 可能保存在设置页（SQLite）里：合并一次再取生效值。
        if config.api_key.is_none() && url.is_none() {
            let state = State::open(&config.state_dir).context("打开本地状态库失败")?;
            config.apply_stored(&state.config_all()?)?;
        }
        let base = match url {
            Some(url) => url.trim_end_matches('/').to_string(),
            None => format!("http://{}", client_addr(config.listen_addr)),
        };
        let http = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(120))
            .build()
            .context("初始化 HTTP 客户端失败")?;
        Ok(Self {
            base,
            api_key: config.effective_api_key().to_string(),
            http,
        })
    }
}

/// 发布/重载结果里 CLI 展示需要的字段。
#[derive(Debug, Deserialize)]
struct PublishResultView {
    name: String,
    #[serde(default)]
    version: Option<String>,
    content_hash: String,
    instance_id: String,
    revision: u64,
    changed: bool,
}

#[derive(Debug, Deserialize)]
struct ReloadResultView {
    instance_id: String,
    revision: u64,
    #[serde(default)]
    extensions: Vec<PublishResultView>,
}

/// 读取本地完整包目录：manifest.yaml 与唯一的 .wasm 文件。
fn read_package(dir: &std::path::Path) -> anyhow::Result<(String, Vec<u8>)> {
    let manifest_path = dir.join("manifest.yaml");
    let manifest = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("读取扩展清单失败：{}", manifest_path.display()))?;
    let mut wasm_files = Vec::new();
    for entry in
        std::fs::read_dir(dir).with_context(|| format!("读取扩展包目录失败：{}", dir.display()))?
    {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "wasm")
        {
            wasm_files.push(path);
        }
    }
    if wasm_files.len() != 1 {
        bail!(
            "扩展包目录 {} 必须恰好包含一个 .wasm 文件，实际找到 {} 个",
            dir.display(),
            wasm_files.len()
        );
    }
    let wasm = std::fs::read(&wasm_files[0])
        .with_context(|| format!("读取 WASM 组件失败：{}", wasm_files[0].display()))?;
    Ok((manifest, wasm))
}

/// `extension publish`：把本机构建好的完整包提交给运行中的宿主。
fn publish_extension(
    name: &str,
    dir: Option<&str>,
    version: Option<&str>,
    url: Option<&str>,
) -> anyhow::Result<()> {
    let server = ServerClient::new(url)?;
    let dir = dir
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("dist/extensions").join(name));
    let (manifest, wasm) = read_package(&dir)?;
    let body = serde_json::json!({
        "manifest": manifest,
        "wasm": base64::engine::general_purpose::STANDARD.encode(&wasm),
        "version": version,
    });
    let request = server
        .http
        .post(format!("{}/api/v1/extensions/publish", server.base))
        .bearer_auth(&server.api_key)
        .json(&body);
    let result: PublishResultView = decode(
        &server.base,
        request.send().with_context(|| {
            format!(
                "连不上 server（{}）：先用 `cargo run -p guyu` 启动它",
                server.base
            )
        })?,
    )?;
    println!(
        "{} {} 当前目录 {}#{}：{}",
        result.name,
        result
            .version
            .as_deref()
            .map(|version| format!("v{version}"))
            .unwrap_or_else(|| "无版本号".into()),
        result.instance_id,
        result.revision,
        if result.changed {
            "已发布并激活"
        } else {
            "内容未变化，未重新加载"
        }
    );
    println!("  内容摘要 {}", result.content_hash);
    Ok(())
}

/// `extension reload`：重扫安装目录并激活磁盘版本。
fn reload_extensions(url: Option<&str>) -> anyhow::Result<()> {
    let server = ServerClient::new(url)?;
    let request = server
        .http
        .post(format!("{}/api/v1/extensions/reload", server.base))
        .bearer_auth(&server.api_key);
    let result: ReloadResultView = decode(
        &server.base,
        request.send().with_context(|| {
            format!(
                "连不上 server（{}）：先用 `cargo run -p guyu` 启动它",
                server.base
            )
        })?,
    )?;
    println!("当前扩展目录 {}#{}", result.instance_id, result.revision);
    if result.extensions.is_empty() {
        println!("  没有需要激活的变化");
        return Ok(());
    }
    for extension in &result.extensions {
        println!(
            "  {} {} 目录 {}#{}：已激活",
            extension.name,
            extension
                .version
                .as_deref()
                .map(|version| format!("v{version}"))
                .unwrap_or_default(),
            extension.instance_id,
            extension.revision
        );
    }
    Ok(())
}

/// server 返回的任务视图，只取 CLI 用得到的字段；集号用创建时的区间信息，不读这里。
#[derive(Debug, Clone, Deserialize)]
struct TaskView {
    id: String,
    title: String,
    status: RunStatus,
    /// 方案里当前步骤的扩展名。
    #[serde(default)]
    step: Option<String>,
    #[serde(default)]
    step_label: Option<String>,
    progress: u8,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    error: Option<String>,
}

/// `GET /api/v1/tasks` 的游标分页结构，其余字段用不到。
#[derive(Deserialize)]
struct TaskPage {
    items: Vec<TaskView>,
}

/// `batch-create` 的单条结果。
#[derive(Debug, Deserialize)]
struct BatchItemView {
    #[serde(default)]
    id: Option<String>,
    status: u16,
    #[serde(default)]
    error: Option<ErrorObject>,
}

/// batch-create 的响应体。
#[derive(Deserialize)]
struct BatchCreateView {
    results: Vec<BatchItemView>,
}

/// 统一错误结构里用得到的字段。
#[derive(Debug, Deserialize)]
struct ErrorObject {
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    message: Option<String>,
}

/// 通过 HTTP 提交一次点播任务（单集或区间），然后跟踪到终态。
///
/// 地址从 `GUYU_LISTEN_ADDR` 或 `--url` 读取。API Key 从进程环境变量或 `.env` 读取。
/// 未指定地址或 Key 时会尝试读取本地 SQLite 保存的 Key，最后使用内置默认值。
fn on_demand(
    title: &str,
    episodes: Option<&str>,
    strategy: Option<&str>,
    link: Option<&str>,
    kind: Option<&str>,
    force: bool,
    url: Option<&str>,
) -> anyhow::Result<()> {
    let mut config = Config::load()?;
    // 连本机 server 时，API Key 可能保存在设置页（SQLite）里：合并一次再取生效值。
    if config.api_key.is_none() && url.is_none() {
        let state = State::open(&config.state_dir).context("打开本地状态库失败")?;
        config.apply_stored(&state.config_all()?)?;
    }
    let api_key = config.effective_api_key().to_string();
    let base = match url {
        Some(url) => url.trim_end_matches('/').to_string(),
        None => format!("http://{}", client_addr(config.listen_addr)),
    };
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
        .context("初始化 HTTP 客户端失败")?;

    let episodes = episodes
        .map(|raw| EpisodeSet::parse(raw).context("集数区间无效"))
        .transpose()?;
    let kind = kind.map(parse_kind).transpose()?;

    let build_item = |episodes: Option<&[u32]>| -> anyhow::Result<serde_json::Value> {
        let mut item = serde_json::json!({ "title": title });
        if let Some(episodes) = episodes {
            if episodes.len() == 1 {
                item["episode"] = episodes[0].into();
            } else {
                item["episodes"] = serde_json::json!(episodes);
            }
        }
        if let Some(kind) = kind {
            item["kind"] = serde_json::to_value(kind).context("序列化 kind 失败")?;
        }
        if let Some(strategy) = strategy {
            item["decision_strategy"] = strategy.into();
        }
        if let Some(link) = link {
            item["share_url"] = link.into();
        }
        if force {
            item["force"] = true.into();
        }
        Ok(item)
    };

    let items = vec![build_item(episodes.as_ref().map(|set| set.episodes()))?];

    let created: BatchCreateView = decode(
        &base,
        client
            .post(format!("{base}/api/v1/tasks/batch-create"))
            .bearer_auth(&api_key)
            .json(&serde_json::json!({ "items": items }))
            .send()
            .with_context(|| format!("连不上 server（{base}）：先用 `cargo run` 启动它"))?,
    )?;

    // 任务 id 按提交顺序递增，集号升序，两者一一对应。
    let mut created_ids = Vec::new();
    for (index, result) in created.results.iter().enumerate() {
        let episode = episodes.as_ref().and_then(|set| {
            let numbers = set.episodes();
            if numbers.len() == 1 {
                numbers.first().copied()
            } else {
                None
            }
        });
        match (&result.id, &result.error) {
            (Some(id), _) => created_ids.push((episode, id.clone())),
            (None, Some(error)) => {
                eprintln!("第 {} 项创建失败：{}", index + 1, describe_error(error));
            }
            (None, None) => {
                eprintln!("第 {} 项创建失败：server 返回 {}", index + 1, result.status);
            }
        }
    }
    if created_ids.is_empty() {
        bail!("没有任务创建成功");
    }

    // 新契约：创建只产生草稿。显式开始后才入队；开始失败时草稿保留，把 ID 告诉用户。
    let mut started = Vec::new();
    for (episode, id) in created_ids {
        match start_task(&base, &client, &api_key, &id) {
            Ok(view) => started.push((episode, view)),
            Err(error) => eprintln!(
                "任务 {id} 开始失败：{error}；草稿已保存，可在控制台任务 {id} 里修正后重新开始"
            ),
        }
    }
    if started.is_empty() {
        bail!("没有任务成功入队；草稿已保存，可在控制台继续编辑");
    }

    let by_id = fetch_page(&base, &client, &api_key)?;
    let mut tasks = Vec::new();
    for (episode, view) in started {
        match by_id.get(&view.id) {
            Some(fresh) => tasks.push((episode, fresh.clone())),
            None => tasks.push((episode, view)),
        }
    }
    println!("已开始 {} 个任务：{title}", tasks.len());

    track(&base, &client, &api_key, tasks)
}

/// 跟踪一组任务直到各自到达终态；进入 `deciding` 的任务打印提示后不再跟踪。
///
/// 全部到达 `done` 或停在 `deciding` 时退出码为 0，有任务 `failed` 时为 1。
fn track(
    base: &str,
    client: &reqwest::blocking::Client,
    api_key: &str,
    mut tasks: Vec<(Option<u32>, TaskView)>,
) -> anyhow::Result<()> {
    for (episode, task) in &tasks {
        print_line(episode, task);
    }

    let mut done = 0usize;
    let mut cancelled = 0usize;
    let mut deciding = 0usize;
    let mut failed: Vec<(Option<u32>, TaskView)> = Vec::new();

    while !tasks.is_empty() {
        sleep(POLL_INTERVAL);
        let by_id = fetch_page(base, client, api_key)?;

        let mut remaining = Vec::new();
        for (episode, mut task) in tasks.drain(..) {
            let Some(fresh) = by_id.get(&task.id) else {
                eprintln!("任务 {} 不在任务列表里（可能已被删除）", task.id);
                continue;
            };
            if fresh.status != task.status
                || fresh.step != task.step
                || fresh.step_label != task.step_label
                || fresh.progress != task.progress
                || fresh.message != task.message
            {
                print_line(&episode, fresh);
            }
            task = fresh.clone();

            match fresh.status {
                RunStatus::Draft => {
                    eprintln!("任务 {} 仍是草稿，没有入队", fresh.id);
                }
                RunStatus::Parked => {
                    println!(
                        "任务 {} 停在等待选择，用 HTTP 接口确认，或改用 --strategy auto",
                        fresh.id
                    );
                    deciding += 1;
                }
                RunStatus::Done => done += 1,
                RunStatus::Partial | RunStatus::Failed => failed.push((episode, task)),
                RunStatus::Cancelled => cancelled += 1,
                RunStatus::Queued | RunStatus::Running => remaining.push((episode, task)),
            }
        }
        tasks = remaining;
    }

    for (episode, task) in &failed {
        eprintln!(
            "任务 {}《{}》{}{}失败：{}",
            task.id,
            task.title,
            episode_label(*episode),
            if episode.is_some() { " " } else { "" },
            task.error.clone().unwrap_or_else(|| "未知原因".into())
        );
    }
    println!(
        "结束：{done} 完成，{cancelled} 取消，{} 失败，{deciding} 停在 deciding 等待选择",
        failed.len()
    );
    if !failed.is_empty() {
        bail!("{} 个任务失败", failed.len());
    }
    Ok(())
}

/// 显式开始一条草稿任务。
fn start_task(
    base: &str,
    client: &reqwest::blocking::Client,
    api_key: &str,
    id: &str,
) -> anyhow::Result<TaskView> {
    decode(
        base,
        client
            .post(format!("{base}/api/v1/tasks/{id}/start"))
            .bearer_auth(api_key)
            .send()
            .with_context(|| format!("开始任务 {id} 失败"))?,
    )
}

/// 读最近一页任务列表，按 id 建索引。
fn fetch_page(
    base: &str,
    client: &reqwest::blocking::Client,
    api_key: &str,
) -> anyhow::Result<HashMap<String, TaskView>> {
    let page: TaskPage = decode(
        base,
        client
            .get(format!("{base}/api/v1/tasks?limit={LIST_LIMIT}"))
            .bearer_auth(api_key)
            .send()
            .with_context(|| "查询任务列表失败")?,
    )?;
    Ok(page
        .items
        .into_iter()
        .map(|task| (task.id.clone(), task))
        .collect())
}

fn print_line(episode: &Option<u32>, task: &TaskView) {
    println!(
        "  任务 {}《{}》{}{} {} {}%{}",
        task.id,
        task.title,
        episode_label(*episode),
        if episode.is_some() { " " } else { "" },
        fresh_label(task),
        task.progress,
        task.message
            .as_deref()
            .filter(|message| !message.is_empty())
            .map(|message| format!("（{message}）"))
            .unwrap_or_default()
    );
}

fn fresh_label(task: &TaskView) -> &str {
    if let Some(step) = task
        .step_label
        .as_deref()
        .or(task.step.as_deref())
        .filter(|step| !step.is_empty())
    {
        return step;
    }
    task.status.as_str()
}

fn episode_label(episode: Option<u32>) -> String {
    episode
        .map(|episode| format!("E{episode}"))
        .unwrap_or_default()
}

/// 批量创建里单条失败的原因，直接展示给用户。
fn describe_error(error: &ErrorObject) -> String {
    match (&error.message, &error.code) {
        (Some(message), _) if !message.is_empty() => message.clone(),
        (_, Some(code)) => format!("server 返回错误 code:{code}"),
        _ => "未知原因".into(),
    }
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
    MediaKind::parse(kind)
        .with_context(|| format!("未知媒体类型:{kind}（可选 tv / movie / anime）"))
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

/// 非 2xx：优先用 server 的错误结构；拿不到结构化错误时说明目标可能不是宿主。
fn failure(base: &str, status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    let field = |pointer: &str| {
        parsed
            .as_ref()
            .and_then(|value| value.pointer(pointer))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };

    tracing::debug!(%status, body = %truncate(body, 300), "响应不是 guyu 的 JSON 错误结构");

    match field("/error/message") {
        Some(message) => match field("/error/trace_id") {
            Some(trace_id) => anyhow!("server 返回 {status}：{message}（trace_id: {trace_id}）"),
            None => anyhow!("server 返回 {status}：{message}"),
        },
        None => {
            anyhow!("server 返回 {status}：响应不是 guyu 的 JSON 错误结构，{base} 可能不是宿主端口")
        }
    }
}

fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let clipped: String = text.chars().take(limit).collect();
    format!("{clipped}…")
}

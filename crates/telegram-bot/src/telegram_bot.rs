//! guyu 的官方 Telegram bot：宿主的 HTTP 客户端，与 server 分开的独立进程。
//!
//! bot 只持有 Telegram 凭据与宿主 API Key，业务全部走宿主的 HTTP API：用 `/xz 剧名 [集数或区间]`
//! 经 `batch-create` 一次提交整个区间，后台每几秒轮询一次任务列表，把状态变化编辑成同一条
//! Telegram 消息。任务默认用 `decision_strategy: auto` **自动选择候选**——指定集数时
//! validator 会先剔除不含该集的候选，decider-auto 直接选排序第一的候选；
//! 进行中的任务带「取消」按钮，失败的任务带「重试」按钮。
//!
//! 交互只面向 `TELEGRAM_ADMIN_ID` 指定的管理员，其余消息一律忽略。Telegram 更新用
//! [jingzhe](https://docs.rs/jingzhe) 的长轮询接收；访问宿主始终直连，
//! `TELEGRAM_PROXY_URL` 只作用于 `api.telegram.org`。
//!
//! # Examples
//!
//! ```rust,no_run
//! # async fn example() -> anyhow::Result<()> {
//! telegram_bot::run().await
//! # }
//! ```

pub mod config;
pub mod host;
pub mod tracker;

use std::sync::{Arc, LazyLock};

use anyhow::{Context as _, Result};
use guyu_core::{EpisodeSet, MediaKind};
use jingzhe::{AnswerCallbackQuery, ApiClient, Bot, BotConfig, Callback, Context, command};
use regex::Regex;

use crate::{
    config::Config,
    host::{CreateTask, HostClient},
    tracker::{Action, POLL_INTERVAL, Tracker},
};

/// bot 的共享状态：jingzhe 经 `Arc` 共享给所有处理器，后台轮询任务也克隆一份自己用。
#[derive(Clone)]
pub struct AppState {
    /// 管理员数字用户 ID，命令与回调都只响应这个人。
    pub admin_id: i64,
    /// 宿主的 HTTP 客户端。
    pub host: HostClient,
    /// 发消息用的 Telegram 客户端，与 Bot 共享连接池。
    pub telegram: ApiClient,
    /// 任务状态与按钮 token 的内存跟踪器。
    pub tracker: Arc<Tracker>,
}

/// 启动 bot：读配置、注册处理器、拉起后台轮询，然后进入 Telegram 长轮询。
pub async fn run() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "telegram_bot=info,jingzhe=info".into()),
        )
        .init();

    let config = Config::load()?;

    let mut bot_config = BotConfig::new(config.bot_token.clone());
    if let Some(proxy) = &config.proxy_url {
        bot_config = bot_config.proxy_url(proxy);
    }
    let bot = Bot::new(bot_config).context("初始化 Telegram 客户端失败")?;

    let state = AppState {
        admin_id: config.admin_id,
        host: HostClient::new(config.host_url.clone(), config.api_key.clone()),
        telegram: bot.client().clone(),
        tracker: Arc::new(Tracker::new()),
    };
    tokio::spawn(poll_loop(state.clone()));

    let bot = register_handlers(bot, state);
    bot.run_polling().await?;
    Ok(())
}

/// 注册全部处理器（命令、回调、普通消息兜底），不联网；`run` 用它组装，
/// 测试用它做本地注册校验。`state` 必须先于任何处理器安装。
pub fn register_handlers(bot: Bot, state: AppState) -> Bot<AppState> {
    bot.state(state)
        .command(download)
        .command(show_tasks)
        .command(show_help)
        .callback::<Action>(handle_action)
        .on_callback(handle_stale_callback)
        .on_message(handle_message)
}

/// 后台轮询宿主任务列表，把状态变化推给管理员聊天。单轮失败只记日志，下一轮继续。
async fn poll_loop(state: AppState) {
    loop {
        if let Err(error) = state.tracker.refresh(&state.host, &state.telegram).await {
            tracing::warn!("任务轮询失败：{error:#}");
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

// ---------- /xz ----------

/// `/xz` 的解析结果。
#[derive(Debug, Clone, PartialEq)]
pub struct XzRequest {
    pub title: String,
    /// 缺省 = 补全缺集（交给宿主与 metadata 插件）。
    pub episodes: Option<EpisodeSet>,
    pub kind: Option<MediaKind>,
    /// 强制重新下载并替换媒体库里已有的集。
    pub force: bool,
    /// 直接指定的分享链接（跳过搜索）。
    pub link: Option<String>,
}

/// 用法提示，解析失败与 `/help` 共用。
pub const USAGE: &str =
    "用法：/xz 剧名 [集数或区间] [tv|movie|anime] [force] [分享链接]\n例如：/xz 凡人修仙传 1-5";

/// 解析 `/xz 剧名 [集数或区间] [tv|movie|anime] [force] [分享链接]`。
///
/// 从末尾依次剥离已知修饰词：分享链接 / 媒体类型 / force / 集数区间，任意顺序组合都可以；
/// 只剩一个词时停手——那个词一定是剧名（`/xz 1917` 里的 1917 不会被误当成集数）。
///
/// # Errors
///
/// 命令不完整、区间非法（反序、越界、过多）时返回可直接展示的中文说明。
pub fn parse_xz(text: &str) -> std::result::Result<XzRequest, String> {
    let mut words = text.split_whitespace();
    let command = words.next().unwrap_or_default();
    if command.split('@').next() != Some("/xz") {
        return Err("不是 /xz 命令".to_string());
    }

    let mut args: Vec<&str> = words.collect();
    if args.is_empty() {
        return Err(USAGE.to_string());
    }

    let mut kind = None;
    let mut force = false;
    let mut episodes = None;
    let mut link = None;
    loop {
        if args.len() > 1
            && args
                .last()
                .is_some_and(|word| word.starts_with("http://") || word.starts_with("https://"))
        {
            link = args.pop().map(str::to_string);
            continue;
        }
        if args.len() > 1
            && args
                .last()
                .is_some_and(|word| MediaKind::parse(word).is_some())
        {
            kind = MediaKind::parse(args.pop().unwrap_or_default());
            continue;
        }
        if args.len() > 1 && args.last() == Some(&"force") {
            args.pop();
            force = true;
            continue;
        }
        if args.len() > 1 && args.last().is_some_and(|word| looks_like_episodes(word)) {
            let raw = args.pop().unwrap_or_default();
            episodes = Some(EpisodeSet::parse(raw).map_err(|error| error.to_string())?);
            continue;
        }
        break;
    }

    let title = args.join(" ");
    if title.is_empty() {
        return Err(USAGE.to_string());
    }
    Ok(XzRequest {
        title,
        episodes,
        kind,
        force,
        link,
    })
}

/// 长得像 `1-5` / `10` / `1-3,7` 的词才按区间解析；解析失败要把原因报给用户，
/// 而不是静默并进剧名。
fn looks_like_episodes(word: &str) -> bool {
    static SPEC: LazyLock<Result<Regex, regex::Error>> =
        LazyLock::new(|| Regex::new(r"^\d+(?:-\d+)?(?:,\d+(?:-\d+)?)*$"));
    SPEC.as_ref().is_ok_and(|regex| regex.is_match(word))
}

#[command(name = "xz", description = "下载：/xz 剧名 [集数或区间]")]
async fn download(context: Context<AppState>) -> anyhow::Result<()> {
    if !sender_is_admin(&context) {
        return Ok(());
    }
    let text = context
        .message()
        .and_then(|message| message.text.as_deref())
        .unwrap_or_default();
    match parse_xz(text) {
        Ok(request) => create_range(&context, request).await?,
        Err(error) => reply(&context, &format!("{error}\n\n{USAGE}")).await,
    }
    Ok(())
}

/// 把区间展开成批量创建请求，回复摘要，并立刻推一轮任务状态让消息马上出现。
async fn create_range(context: &Context<AppState>, request: XzRequest) -> anyhow::Result<()> {
    let state = context.state();
    let Some(chat) = context.chat() else {
        return Ok(());
    };
    let update_id = context.event().update_id;
    let items = build_items(&request);

    match state
        .host
        .batch_create(items, Some(&format!("tg-{update_id}")))
        .await
    {
        Ok(outcome) => {
            state.tracker.set_chat(chat.id);
            let mut lines = vec![format!(
                "已创建 {} 个任务：{}",
                outcome.created.len(),
                describe_request(&request)
            )];
            lines.extend(outcome.failures);
            reply(context, &lines.join("\n")).await;

            if let Err(error) = state.tracker.refresh(&state.host, &state.telegram).await {
                tracing::warn!("创建后立即刷新任务状态失败：{error:#}");
            }
        }
        Err(error) => reply(context, &format!("提交失败：{error:#}")).await,
    }
    Ok(())
}

fn build_items(request: &XzRequest) -> Vec<CreateTask> {
    // 默认自动选择：候选已由 validator 过滤与排序（指定集数时不含该集的会被剔除），
    // decider-auto 直接选第一条，不用等点选或超时。
    let strategy = Some("auto".to_string());
    let force = request.force.then_some(true);
    match &request.episodes {
        Some(set) => set
            .episodes()
            .iter()
            .map(|episode| CreateTask {
                title: request.title.clone(),
                episode: Some(*episode),
                kind: request.kind,
                decision_strategy: strategy.clone(),
                force,
                share_url: request.link.clone(),
            })
            .collect(),
        None => vec![CreateTask {
            title: request.title.clone(),
            episode: None,
            kind: request.kind,
            decision_strategy: strategy,
            force,
            share_url: request.link.clone(),
        }],
    }
}

fn describe_request(request: &XzRequest) -> String {
    match &request.episodes {
        Some(set) => format!("《{}》{}", request.title, set.display()),
        None => format!("《{}》", request.title),
    }
}

// ---------- /list /help ----------

#[command(name = "list", description = "查看最近任务")]
async fn show_tasks(context: Context<AppState>) -> anyhow::Result<()> {
    if !sender_is_admin(&context) {
        return Ok(());
    }
    match context.state().host.list_tasks().await {
        Ok(tasks) => {
            let text = if tasks.is_empty() {
                "没有任务记录".to_string()
            } else {
                tasks
                    .iter()
                    .take(20)
                    .map(|task| tracker::task_text(task))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            reply(&context, &text).await;
        }
        Err(error) => reply(&context, &format!("查询失败：{error:#}")).await,
    }
    Ok(())
}

#[command(name = "help", description = "使用说明")]
async fn show_help(context: Context<AppState>) -> anyhow::Result<()> {
    if !sender_is_admin(&context) {
        return Ok(());
    }
    reply(&context, HELP_TEXT).await;
    Ok(())
}

/// `/help` 的正文。
pub const HELP_TEXT: &str = "\
谷雨点播机器人

/xz 剧名 [集数或区间] [tv|movie|anime] [force] [分享链接] —— 下载
    例如 /xz 凡人修仙传 1-5（一次最多 100 集）
    不带集数 = 补全缺集
    末尾加 force = 强制重新下载替换已有集
    附分享链接 = 跳过搜索，直接处理该链接
/list —— 查看最近任务

候选自动选择：指定集数时不含该集的候选会被自动剔除，
由 decider-auto 直接选排序第一的候选，无需点选；
媒体库里已有的集默认跳过，不重复下载

示例：
/xz 凡人修仙传 1-5
/xz 凡人修仙传 203
/xz 凡人修仙传 203 force
/xz 凡人修仙传 203 https://pan.quark.cn/s/abc123
/xz 1917 movie";

// ---------- 按钮回调 ----------

async fn handle_action(
    context: Context<AppState>,
    callback: Callback<Action>,
) -> anyhow::Result<()> {
    if !sender_is_admin(&context) {
        if let Err(error) = callback
            .answer_with(AnswerCallbackQuery::new(&callback.query().id))
            .await
        {
            tracing::warn!("answerCallbackQuery 失败：{error}");
        }
        return Ok(());
    }

    let text = match callback.data().clone() {
        Action::Pick(token) => pick(&context, &token).await,
        Action::Cancel(token) => cancel(&context, &token).await,
        Action::Retry(token) => retry(&context, &token).await,
    };
    if let Err(error) = callback.answer(text).await {
        tracing::warn!("answerCallbackQuery 失败：{error}");
    }
    Ok(())
}

/// 确认候选：取出 token 指向的目标并调宿主 confirm 接口。
async fn pick(context: &Context<AppState>, token: &str) -> String {
    let Some(target) = context.state().tracker.take(token) else {
        return "按钮已过期，请用 /list 查看最新状态".to_string();
    };
    let Some(candidate_id) = target.candidate_id else {
        return "按钮已过期，请用 /list 查看最新状态".to_string();
    };
    match context
        .state()
        .host
        .confirm(&target.task_id, &candidate_id)
        .await
    {
        Ok(()) => "已确认，继续处理".to_string(),
        Err(error) => format!("{error:#}"),
    }
}

async fn cancel(context: &Context<AppState>, token: &str) -> String {
    let Some(target) = context.state().tracker.take(token) else {
        return "按钮已过期，请用 /list 查看最新状态".to_string();
    };
    match context.state().host.cancel(&target.task_id).await {
        Ok(()) => "已取消任务".to_string(),
        Err(error) => format!("{error:#}"),
    }
}

async fn retry(context: &Context<AppState>, token: &str) -> String {
    let Some(target) = context.state().tracker.take(token) else {
        return "按钮已过期，请用 /list 查看最新状态".to_string();
    };
    match context.state().host.retry(&target.task_id).await {
        Ok(()) => "已重新排队".to_string(),
        Err(error) => format!("{error:#}"),
    }
}

/// 未匹配、损坏或过期的回调数据统一提示。
async fn handle_stale_callback(
    context: Context<AppState>,
    callback: Callback<Option<String>>,
) -> anyhow::Result<()> {
    if sender_is_admin(&context)
        && let Err(error) = callback.answer("按钮已失效，请用 /list 查看最新状态").await
    {
        tracing::warn!("answerCallbackQuery 失败：{error}");
    }
    Ok(())
}

// ---------- 普通消息 ----------

/// 未被命令消费的普通消息：管理员收到用法提示，其他人直接忽略。
async fn handle_message(context: Context<AppState>) -> anyhow::Result<()> {
    if !sender_is_admin(&context) {
        return Ok(());
    }
    if context
        .message()
        .is_some_and(|message| message.text.is_some())
    {
        reply(&context, "用 /xz 下载剧集，/list 查看任务，/help 查看说明").await;
    }
    Ok(())
}

// ---------- 公共小工具 ----------

/// 只响应管理员：命令与回调都先过这里。`callback_data` 只是路由信息，不是授权。
fn sender_is_admin(context: &Context<AppState>) -> bool {
    context
        .sender()
        .is_some_and(|user| user.id == context.state().admin_id)
}

/// 不引用原消息地回复；文本超长按 Telegram 的 4096 字符上限截断，失败只记日志。
async fn reply(context: &Context<AppState>, text: &str) {
    let text = tracker::truncate_chars(text, 4000);
    if let Err(error) = context.reply_with(text, None).await {
        tracing::warn!("回复失败：{error}");
    }
}

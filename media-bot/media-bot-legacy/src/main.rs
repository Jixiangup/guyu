mod episodes;
mod jellyfin;
mod openlist;
mod quark;
mod queue;
mod remote;

use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, anyhow, ensure};
use episodes::{Request, local_episodes};
use jellyfin::Jellyfin;
use jingzhe::{
    ApiClient, Bot, BotConfig, CommandMenuPolicy, Context, DeleteMessage, EditMessageText, GetMe,
    LinkPreviewOptions, Message, SendMessage, command,
};
use openlist::OpenList;
use quark::{CloudFile, DownloadSizeLimit, Quark, UnavailableShare, UnsupportedAgent, share_url};
use queue::{Job, Queue, now};
use remote::RemoteMedia;
use reqwest::{Client, Url};
use serde_json::Value;
use tokio::sync::{Mutex, oneshot};
use tracing::{info, warn};

struct App {
    admin: i64,
    source_bot: String,
    pending: Mutex<Option<SourceQuery>>,
    pansou: Option<Url>,
    pansou_token: Option<String>,
    http: Client,
    backend: DownloadBackend,
    jellyfin: Jellyfin,
    media: PathBuf,
    remote_media: Option<RemoteMedia>,
    staging: PathBuf,
    anime_titles: BTreeSet<String>,
    queue: Queue,
    progress: Mutex<WorkerProgress>,
    authorization: Mutex<Option<Authorization>>,
    interval: u64,
}

enum DownloadBackend {
    OpenList(OpenList),
    Quark(Quark),
}

#[derive(Default)]
struct WorkerProgress {
    active: Option<ActiveJob>,
    last_report: Option<String>,
}

struct ActiveJob {
    request: Request,
    revision: i64,
    phase: String,
    download: Option<DownloadSpeed>,
}

struct DownloadSpeed {
    bytes: u64,
    sampled_at: Instant,
    bytes_per_second: Option<f64>,
}

impl DownloadSpeed {
    fn record(&mut self, bytes: u64) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.sampled_at).as_secs_f64();
        if bytes > self.bytes && elapsed > 0.0 {
            self.bytes_per_second = Some((bytes - self.bytes) as f64 / elapsed);
            self.bytes = bytes;
            self.sampled_at = now;
        }
    }

    fn display(&self) -> String {
        match self.bytes_per_second {
            Some(speed) if self.sampled_at.elapsed() <= Duration::from_secs(15) => {
                format_speed(speed)
            }
            _ => "等待读取速度".to_owned(),
        }
    }
}

fn format_speed(speed: f64) -> String {
    const UNITS: [&str; 4] = ["B/s", "KB/s", "MB/s", "GB/s"];
    let mut value = speed;
    let mut unit = 0;
    while value >= 1_000.0 && unit + 1 < UNITS.len() {
        value /= 1_000.0;
        unit += 1;
    }
    let value = (value * 100.0).floor() / 100.0;
    format!("{value:.2} {}", UNITS[unit])
}

struct SourceQuery {
    title: String,
    started: u64,
    reply: oneshot::Sender<Vec<Url>>,
}

type BotState = Option<Arc<App>>;

struct Authorization {
    code: Option<oneshot::Sender<String>>,
    link_sent: Arc<AtomicBool>,
}

#[command(description = "补指定一集，省略集数则补缺集并追更")]
async fn b(context: Context<BotState>) -> Result<()> {
    if !can_use_commands(&context) {
        return Ok(());
    }
    let Some(text) = context
        .message()
        .and_then(|message| message.text.as_deref())
    else {
        return Ok(());
    };
    let args = text
        .split_once(char::is_whitespace)
        .map_or("", |(_, args)| args);
    let (request, link) = match Request::parse(args) {
        Ok(request) => request,
        Err(error) => {
            context.reply_with(error.to_string(), None).await?;
            return Ok(());
        }
    };
    let link = if let Some(link) = link {
        let Some(url) = share_url(&link) else {
            context
                .reply_with("请提供有效的夸克分享链接。", None)
                .await?;
            return Ok(());
        };
        Some(url.to_string())
    } else {
        None
    };
    let reply = match (context.state().is_some(), request.episode) {
        (true, Some(number)) => format!("已排队检查《{}》第 {number} 集。", request.title),
        (true, None) => format!("已订阅《{}》，开始检查缺集。", request.title),
        (false, Some(number)) => {
            format!("预览模式已识别《{}》累计第 {number} 集。", request.title)
        }
        (false, None) => format!("预览模式已识别《{}》的补缺集和追更指令。", request.title),
    };
    let _submission = if let Some(app) = context.state() {
        // A worker must wait until the command has sent its queue acknowledgement.
        let submission = app.queue.submission.lock().await;
        app.queue.submit(request, link, context.event().update_id)?;
        Some(submission)
    } else {
        None
    };
    context.reply_with(reply, None).await?;
    Ok(())
}

#[command(description = "停止指定剧集的定时追更")]
async fn stop(context: Context<BotState>) -> Result<()> {
    if !can_use_commands(&context) {
        return Ok(());
    }
    let title = context
        .message()
        .and_then(|message| message.text.as_deref())
        .and_then(|text| text.split_once(char::is_whitespace))
        .map_or("", |(_, args)| args);
    let title = match Request::parse(title) {
        Ok((
            Request {
                title,
                episode: None,
            },
            None,
        )) => title,
        _ => {
            context.reply_with("用法 /stop 凡人修仙传", None).await?;
            return Ok(());
        }
    };
    let reply = if let Some(app) = context.state() {
        app.queue.unfollow(&Request {
            title,
            episode: None,
        })?;
        "已停止这部剧的定时追更。"
    } else {
        "预览模式已识别停止追更指令。"
    };
    context.reply_with(reply, None).await?;
    Ok(())
}

#[command(description = "查看自己的 Telegram 数字 ID")]
async fn id(context: Context<BotState>) -> Result<()> {
    if let Some(user_id) = private_user_id(&context) {
        context
            .reply_with(format!("你的 Telegram 数字 ID 是 {user_id}。"), None)
            .await?;
    }
    Ok(())
}

const HELP_TEXT: &str = "/b 凡人修仙传 201  补累计第 201 集\n\
/b 凡人修仙传  补缺集并开启追更\n\
/stop 凡人修仙传  停止追更\n\
/status  查看当前进度和上次处理结果\n\
/login  检查网盘连接或发起授权\n\
/help  查看指令\n\
也可以在 /b 指令末尾加一个夸克分享链接。";
const PREVIEW_STATUS: &str =
    "当前是配置模式，只验证指令和回复。使用 --preview 启动真实下载并查看进度。";

#[command(description = "查看可用指令")]
async fn help(context: Context<BotState>) -> Result<()> {
    if can_use_commands(&context) {
        let mut reply = HELP_TEXT.to_owned();
        if context.state().is_none() {
            reply.push_str("\n/id  获取自己的 Telegram 数字 ID");
        }
        if let Some(app) = context.state()
            && let DownloadBackend::OpenList(openlist) = &app.backend
        {
            reply.push_str(&format!(
                "\n当前使用 OpenList。把剧集存到 {}/剧名。缺少文件时会返回找到的分享链接。",
                openlist.root
            ));
        }
        context.reply_with(reply, None).await?;
    }
    Ok(())
}

#[command(description = "查看下载和入库进度")]
async fn status(context: Context<BotState>) -> Result<()> {
    if can_use_commands(&context) {
        let reply = match context.state() {
            Some(app) => app.status_text().await?,
            None => PREVIEW_STATUS.to_owned(),
        };
        context.reply_with(reply, None).await?;
    }
    Ok(())
}

#[command(description = "检查网盘连接或发起授权")]
async fn login(context: Context<BotState>) -> Result<()> {
    if !can_use_commands(&context) {
        return Ok(());
    }
    let Some(app) = context.state() else {
        context
            .reply_with("请先用 --preview 启动真实下载模式，再发送 /login。", None)
            .await?;
        return Ok(());
    };
    let message = context.message().context("找不到 Telegram 命令消息")?;
    if let DownloadBackend::OpenList(openlist) = &app.backend {
        let reply = match openlist.check().await {
            Ok(()) => format!("OpenList 已连通，可读取 {}。", openlist.root),
            Err(error) => format!("{error}。夸克扫码授权在 OpenList 管理后台完成。"),
        };
        context.reply_with(reply, None).await?;
        return Ok(());
    }
    let code = message
        .text
        .as_deref()
        .and_then(|text| text.split_once(char::is_whitespace))
        .map(|(_, text)| text.trim())
        .filter(|text| !text.is_empty());
    if let Some(code) = code {
        if context
            .request(DeleteMessage::new(app.admin, message.id))
            .await
            .is_err()
        {
            warn!("无法删除管理员发来的夸克授权码消息");
        }
        let accepted = (1..=512).contains(&code.len())
            && code
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte))
            && app
                .authorization
                .lock()
                .await
                .as_mut()
                .filter(|session| session.link_sent.load(Ordering::Acquire))
                .and_then(|session| session.code.take())
                .is_some_and(|sender| sender.send(code.to_owned()).is_ok());
        let reply = if accepted {
            "已收到，正在完成夸克授权。"
        } else {
            "没有可接收此授权码的会话。请发送 /login 重新获取授权链接。"
        };
        context.reply_with(reply, None).await?;
        return Ok(());
    }
    let mut session = app.authorization.lock().await;
    if session.is_some() {
        drop(session);
        context
            .reply_with("夸克授权正在进行，请使用这次授权的链接。", None)
            .await?;
        return Ok(());
    }
    let (sender, receiver) = oneshot::channel();
    let link_sent = Arc::new(AtomicBool::new(false));
    *session = Some(Authorization {
        code: Some(sender),
        link_sent: link_sent.clone(),
    });
    drop(session);
    let app = app.clone();
    tokio::spawn(app.authorize_quark(context.clone(), receiver, link_sent));
    context
        .reply_with("正在联系夸克。需要你确认时，我会发授权链接。", None)
        .await?;
    Ok(())
}

fn private_user_id(context: &Context<BotState>) -> Option<i64> {
    let message = context.event().message.as_ref()?;
    let sender = message.from.as_ref()?;
    (message.chat.kind == "private" && !sender.is_bot && message.chat.id == sender.id)
        .then_some(sender.id)
}

fn can_use_commands(context: &Context<BotState>) -> bool {
    private_user_id(context).is_some_and(|sender| {
        context
            .state()
            .as_ref()
            .is_none_or(|app| sender == app.admin)
    })
}

async fn source_message(context: Context<BotState>) -> Result<()> {
    let Some(app) = context.state() else {
        return Ok(());
    };
    let Some(message) = context.message() else {
        return Ok(());
    };
    if message.chat.kind != "private"
        || !message.from.as_ref().is_some_and(|sender| {
            sender.is_bot
                && sender.id == message.chat.id
                && sender
                    .username
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(&app.source_bot))
        })
    {
        return Ok(());
    }
    let mut pending = app.pending.lock().await;
    let Some(query) = pending.as_ref() else {
        return Ok(());
    };
    let text = message.text.as_deref().unwrap_or_default();
    if (message.date as u64) < query.started || !matches_title(text, &query.title) {
        return Ok(());
    }
    let links = telegram_links(message, &query.title);
    if !links.is_empty()
        && let Some(query) = pending.take()
        && query.reply.send(links).is_err()
    {
        info!("资源机器人回复超过等待时间");
    }
    Ok(())
}

fn matches_title(text: &str, title: &str) -> bool {
    let normal = |value: &str| {
        value
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    normal(text).contains(&normal(title))
}

fn telegram_links(message: &Message, title: &str) -> Vec<Url> {
    let text = message.text.as_deref().unwrap_or_default();
    let utf16: Vec<_> = text.encode_utf16().collect();
    let from_entities = message.entities.iter().filter_map(|entity| {
        let end = entity.offset.checked_add(entity.length)?;
        let label = String::from_utf16(utf16.get(entity.offset..end)?).ok()?;
        if entity.kind == "text_link" && matches_title(&label, title) {
            share_url(entity.url.as_deref()?)
        } else if entity.kind == "url" {
            share_url(&label)
        } else {
            None
        }
    });
    let plain = text
        .lines()
        .filter(|line| matches_title(line, title))
        .filter_map(|line| line.split_once("https://"))
        .filter_map(|(_, link)| {
            let url = link.split([')', ' ', '·']).next()?;
            share_url(&format!("https://{url}"))
        });
    let mut unique = BTreeSet::new();
    from_entities
        .chain(plain)
        .filter(|url| unique.insert(url.to_string()))
        .collect()
}

impl App {
    async fn authorize_quark(
        self: Arc<Self>,
        context: Context<BotState>,
        mut code: oneshot::Receiver<String>,
        link_sent: Arc<AtomicBool>,
    ) {
        let DownloadBackend::Quark(quark) = &self.backend else {
            return;
        };
        let result = tokio::time::timeout(Duration::from_secs(300), async {
            let initial = quark.authorize(None, |url| {
                let context = context.clone();
                let link_sent = link_sent.clone();
                async move {
                    let text = format!("请在浏览器打开夸克授权页面并确认。\n{url}\n如果页面只给你授权码，请把它通过 /login 授权码 发到此私聊。");
                    link_sent.store(true, Ordering::Release);
                    let Some(chat) = context.chat() else {
                        link_sent.store(false, Ordering::Release);
                        return;
                    };
                    if context.request(SendMessage::new(chat.id, text)
                        .link_preview_options(LinkPreviewOptions::new().is_disabled(true))).await.is_err() {
                        link_sent.store(false, Ordering::Release);
                        warn!("发送夸克授权链接失败");
                    }
                }
            });
            let manual = tokio::select! {
                manual = &mut code => manual,
                result = initial => {
                    if result.is_ok() || !link_sent.load(Ordering::Acquire) {
                        return result;
                    }
                    code.await
                }
            }.context("夸克授权会话已关闭")?;
            quark.authorize(Some(&manual), |_| async {}).await
        }).await;
        *self.authorization.lock().await = None;
        let reply = match result {
            Ok(Ok(())) => "夸克网盘已授权。现在可以发送 /b 开始补集。".to_owned(),
            Ok(Err(error)) if error.is::<UnsupportedAgent>() => {
                format!("{error}，本次没有生成授权链接。自动转存和下载需要官方支持的运行环境。")
            }
            Ok(Err(error)) => format!("{error}。请发送 /login 重试。"),
            Err(_) => "夸克授权已超时。请发送 /login 重新发起。".to_owned(),
        };
        if context.reply_with(reply, None).await.is_err() {
            warn!("发送夸克授权结果失败");
        }
    }

    async fn status_text(&self) -> Result<String> {
        let progress = self.progress.lock().await;
        let active = progress.active.as_ref();
        let (ready, scheduled) = self
            .queue
            .backlog(active.map(|job| (&job.request, job.revision)))?;
        let mut reply = match active {
            Some(job) => format!("《{}》{}", job.request.title, job.phase),
            None => "当前没有正在处理的任务。".to_owned(),
        };
        if let Some(download) = active.and_then(|job| job.download.as_ref()) {
            reply.push_str(&format!("\n下载速度 {}", download.display()));
        }
        reply.push_str(&format!(
            "\n排队 {ready} 项，等待定时检查或重试 {scheduled} 项。"
        ));
        if let Some(report) = &progress.last_report {
            reply.push_str("\n\n上次处理结果\n");
            reply.push_str(report);
        }
        Ok(reply)
    }

    async fn set_phase(&self, phase: impl Into<String>) {
        if let Some(active) = self.progress.lock().await.active.as_mut() {
            active.phase = phase.into();
            active.download = None;
        }
    }

    async fn start_download(&self, episode: u16, position: usize, total: usize) {
        if let Some(job) = self.progress.lock().await.active.as_mut() {
            job.phase = format!("正在下载第 {episode} 集（第 {position} 项，共 {total} 项）。");
            job.download = Some(DownloadSpeed {
                bytes: 0,
                sampled_at: Instant::now(),
                bytes_per_second: None,
            });
        }
    }

    async fn record_download(&self, bytes: u64) {
        if let Some(download) = self
            .progress
            .lock()
            .await
            .active
            .as_mut()
            .and_then(|job| job.download.as_mut())
        {
            download.record(bytes);
        }
    }

    async fn install_episode(
        &self,
        title: &str,
        episode: u16,
        source: &Path,
        extension: &str,
        size: u64,
    ) -> Result<PathBuf> {
        self.set_phase(format!("正在核对第 {episode} 集文件并写入媒体库。"))
            .await;
        match &self.remote_media {
            Some(remote) => {
                self.set_phase(format!("正在通过 SFTP 上传第 {episode} 集。"))
                    .await;
                remote
                    .install(&self.media, title, episode, source, extension, size)
                    .await
            }
            None => episodes::install(&self.media, title, episode, source, extension, size),
        }
    }

    async fn discover(&self, client: &ApiClient, title: &str) -> Result<Vec<Url>> {
        let mut unavailable = "未配置 Telegram 搜索机器人";
        if !self.source_bot.is_empty() {
            let (reply, answer) = oneshot::channel();
            *self.pending.lock().await = Some(SourceQuery {
                title: title.to_owned(),
                started: now(),
                reply,
            });
            let request = SendMessage::new(format!("@{}", self.source_bot), format!("/s {title}"));
            unavailable = match client.request(request).await {
                Ok(_) => {
                    if let Ok(Ok(links)) =
                        tokio::time::timeout(Duration::from_secs(25), answer).await
                    {
                        return Ok(links);
                    }
                    "资源机器人未在 25 秒内返回可用的夸克链接"
                }
                Err(jingzhe::Error::Telegram(error))
                    if error.description.contains("USER_BOT_TO_BOT_DISABLED") =>
                {
                    "Telegram 拒绝机器人私聊，请确认双方都开启 Bot-to-Bot Communication Mode"
                }
                Err(_) => "Telegram 未能将搜索指令发送给资源机器人",
            };
            self.pending.lock().await.take();
            warn!(reason = unavailable, "Telegram 资源搜索失败");
        }
        let base = self.pansou.as_ref().with_context(|| {
            format!("{unavailable}。当前未配置 PanSou，可在 /b 指令末尾附夸克链接。")
        })?;
        let mut request = self.http.get(base.join("api/search")?).query(&[
            ("kw", title),
            ("res", "merge"),
            ("src", "tg"),
        ]);
        if let Some(token) = &self.pansou_token {
            request = request.bearer_auth(token);
        }
        let response = request
            .send()
            .await
            .map_err(|_| anyhow!("无法连接 PanSou"))?;
        ensure!(
            response.status().is_success(),
            "PanSou 查询失败（{}）",
            response.status().as_u16()
        );
        let result: Value = response
            .json()
            .await
            .map_err(|_| anyhow!("PanSou 结果格式错误"))?;
        Ok(pansou_links(&result, title))
    }

    async fn execute(&self, client: &ApiClient, job: &Job) -> Result<String> {
        let title = &job.request.title;
        let requested = job.request.episode;
        let local = match &self.remote_media {
            Some(remote) => {
                self.jellyfin.check_tv_library().await?;
                remote.check().await?;
                remote.episodes(&self.media, title).await?
            }
            None => local_episodes(&self.media, title)?,
        };
        if let Some(episode) = requested
            && let Some(path) = local.get(&episode)
        {
            self.set_phase(format!("正在确认第 {episode} 集是否已在 Jellyfin 入库。"))
                .await;
            let verified = match self.verified(title, &[(episode, path.clone())]).await {
                Ok(verified) => verified,
                Err(error) => {
                    return Ok(format!(
                        "《{title}》第 {episode} 集已在磁盘，Jellyfin 待确认。{error}"
                    ));
                }
            };
            return if verified.contains(&episode) {
                Ok(format!("《{title}》第 {episode} 集已在 Jellyfin。"))
            } else {
                Ok(format!(
                    "《{title}》第 {episode} 集已在磁盘，Jellyfin 扫描待确认。"
                ))
            };
        }
        let quark = match &self.backend {
            DownloadBackend::OpenList(openlist) => {
                return self.execute_openlist(openlist, client, job, &local).await;
            }
            DownloadBackend::Quark(quark) => quark,
        };
        self.set_phase("正在查找夸克分享。").await;
        let links = match &job.link {
            Some(link) => vec![share_url(link).context("订阅记录中的夸克分享链接无效")?],
            None => self.discover(client, title).await?,
        };
        self.set_phase("正在检查分享里的剧集。").await;
        let mut found = BTreeMap::<u16, Vec<(Url, CloudFile, String)>>::new();
        let mut checked = 0;
        let mut unavailable = 0;
        let mut last_error = None;
        for link in links.into_iter().take(12) {
            match quark.list_share(&link).await {
                Ok(files) => {
                    checked += 1;
                    for file in files {
                        if let Some((number, extension)) = file.episode()
                            && requested.is_none_or(|target| target == number)
                            && !local.contains_key(&number)
                        {
                            let candidates = found.entry(number).or_default();
                            if candidates.len() < 3
                                && !candidates.iter().any(|(_, other, _)| other.fid == file.fid)
                            {
                                candidates.push((link.clone(), file, extension));
                            }
                        }
                    }
                    if requested.is_some() && found.values().any(|candidates| candidates.len() >= 3)
                    {
                        break;
                    }
                }
                Err(error) if error.is::<UnavailableShare>() => {
                    if job.link.is_some() {
                        return Err(error);
                    }
                    unavailable += 1;
                }
                Err(error) if error.is::<UnsupportedAgent>() => return Err(error),
                Err(error) => last_error = Some(error),
            }
        }
        if checked == 0
            && let Some(error) = last_error
        {
            return Err(error);
        }
        if checked == 0 && unavailable > 0 {
            anyhow::bail!(
                "搜索返回的 {unavailable} 个夸克分享均已失效或被取消。请在 /b 指令末尾附一个可打开的夸克分享链接。"
            );
        }
        if found.is_empty()
            && let Some(number) = requested
        {
            return Ok(format!(
                "《{title}》本次可读的夸克分享里未找到第 {number} 集。"
            ));
        }
        let highest = found
            .last_key_value()
            .map(|(number, _)| *number)
            .into_iter()
            .chain(local.last_key_value().map(|(number, _)| *number))
            .max()
            .unwrap_or_default();
        let staging = &self.staging;
        let stage = fs::symlink_metadata(staging).context("找不到媒体盘下载暂存目录")?;
        ensure!(stage.file_type().is_dir(), "下载暂存路径不是普通目录");
        let mut installed = BTreeMap::new();
        let mut failure = None;
        let total = found.len();
        let category = if self.anime_titles.contains(title)
            || found.values().flatten().any(|(_, file, _)| {
                ["动画", "动漫", "国漫", "番剧"]
                    .iter()
                    .any(|marker| file.filename.contains(marker))
            }) {
            "动画"
        } else {
            "电视剧"
        };
        let mut announced = BTreeSet::new();
        let mut download_quark = None;
        'episodes: for (index, (episode, candidates)) in found.into_iter().enumerate() {
            let mut size_rejection = None;
            for (url, file, extension) in candidates {
                if size_rejection
                    .as_ref()
                    .is_some_and(|(max_size, _)| file.size > *max_size)
                {
                    continue;
                }
                if announced.insert(url.clone()) {
                    let message = SendMessage::new(
                        self.admin,
                        format!("《{title}》第 {episode} 集选用的夸克分享\n{url}"),
                    )
                    .link_preview_options(LinkPreviewOptions::new().is_disabled(true));
                    client
                        .request(message)
                        .await
                        .map_err(|_| anyhow!("无法发送选定的夸克分享链接"))?;
                }
                let quark = match &download_quark {
                    Some(quark) => quark,
                    None => {
                        self.set_phase(format!("正在准备夸克网盘的{category}中转目录。"))
                            .await;
                        download_quark.insert(quark.series_staging(category, title).await?)
                    }
                };
                let alternate;
                let quark = if size_rejection.is_some() {
                    alternate = quark.alternate_staging(file.size).await?;
                    &alternate
                } else {
                    quark
                };
                let work = tempfile::tempdir_in(staging)?;
                let position = index + 1;
                self.set_phase(format!(
                    "正在准备夸克转存第 {episode} 集（第 {position} 项，共 {total} 项）。"
                ))
                .await;
                let download = quark
                    .download(
                        &url,
                        &file,
                        work.path(),
                        async || self.start_download(episode, position, total).await,
                        async |bytes| self.record_download(bytes).await,
                    )
                    .await;
                let result = match download {
                    Ok(source) => {
                        self.install_episode(title, episode, &source, &extension, file.size)
                            .await
                    }
                    Err(error) => {
                        if let Some(limit) = error.downcast_ref::<DownloadSizeLimit>() {
                            let smaller_than_rejected = file.size.saturating_sub(1);
                            let max_size = limit.bytes.map_or(smaller_than_rejected, |bytes| {
                                bytes.min(smaller_than_rejected)
                            });
                            let rejected_mib = file.size as f64 / (1024.0 * 1024.0);
                            size_rejection = Some((
                                max_size,
                                format!(
                                    "第 {episode} 集选中的文件大小为 {rejected_mib:.1} MiB。{error}。"
                                ),
                            ));
                            continue;
                        }
                        Err(error)
                    }
                };
                match result {
                    Ok(path) => {
                        installed.insert(episode, path);
                        continue 'episodes;
                    }
                    Err(error) => {
                        failure = Some(format!("第 {episode} 集处理失败，{error}。"));
                        break 'episodes;
                    }
                }
            }
            if let Some((_, message)) = size_rejection {
                failure = Some(format!("{message} 本次没有找到可用的较小版本。"));
                break;
            }
        }
        Ok(self
            .import_report(title, requested, &local, &installed, highest, failure)
            .await)
    }

    async fn execute_openlist(
        &self,
        openlist: &OpenList,
        client: &ApiClient,
        job: &Job,
        local: &BTreeMap<u16, PathBuf>,
    ) -> Result<String> {
        let title = &job.request.title;
        let requested = job.request.episode;
        self.set_phase("正在检查 OpenList 的剧集目录。").await;
        let mut found = openlist.episodes(title).await?;
        let highest = found
            .keys()
            .chain(local.keys())
            .copied()
            .max()
            .unwrap_or_default();
        found.retain(|episode, _| {
            !local.contains_key(episode) && requested.is_none_or(|target| target == *episode)
        });
        let needs_share = requested.is_some() && found.is_empty()
            || requested.is_none()
                && (highest == 0
                    || (1..=highest).any(|number| {
                        !found.contains_key(&number) && !local.contains_key(&number)
                    }));
        let total = found.len();
        let mut installed = BTreeMap::new();
        let mut failure = None;
        if total > 0 {
            let file = requested.and_then(|episode| found.get(&episode));
            let source = openlist.page(title, file);
            client
                .request(
                    SendMessage::new(
                        self.admin,
                        format!("《{title}》本次使用的 OpenList 来源\n{source}"),
                    )
                    .link_preview_options(LinkPreviewOptions::new().is_disabled(true)),
                )
                .await
                .map_err(|_| anyhow!("无法发送 OpenList 文件来源"))?;
            let stage = fs::symlink_metadata(&self.staging).context("找不到下载暂存目录")?;
            ensure!(stage.file_type().is_dir(), "下载暂存路径无效");
        }
        for (index, (episode, file)) in found.into_iter().enumerate() {
            let work = tempfile::tempdir_in(&self.staging)?;
            let source = work.path().join("transfer");
            self.start_download(episode, index + 1, total).await;
            let result = async {
                openlist
                    .download(&file, &source, async |bytes| {
                        self.record_download(bytes).await
                    })
                    .await?;
                self.install_episode(title, episode, &source, &file.extension, file.size)
                    .await
            }
            .await;
            match result {
                Ok(path) => {
                    installed.insert(episode, path);
                }
                Err(error) => {
                    failure = Some(format!("第 {episode} 集处理失败，{error}。"));
                    break;
                }
            }
        }
        if needs_share && total == 0 && requested.is_some() {
            return Ok(format!(
                "《{title}》\n{}",
                self.openlist_share_help(openlist, client, job).await
            ));
        }
        let mut report = self
            .import_report(title, requested, local, &installed, highest, failure)
            .await;
        if needs_share {
            report.push('\n');
            report.push_str(&self.openlist_share_help(openlist, client, job).await);
        } else if requested.is_none() && total == 0 {
            report.push_str("\n追更将定时检查 OpenList 剧集目录。");
        }
        Ok(report)
    }

    async fn openlist_share_help(
        &self,
        openlist: &OpenList,
        client: &ApiClient,
        job: &Job,
    ) -> String {
        let title = &job.request.title;
        self.set_phase("正在搜索可转存的夸克分享。").await;
        let mut reply = match job.request.episode {
            Some(episode) => format!("OpenList 未找到第 {episode} 集。"),
            None => "OpenList 中缺少剧集。".to_owned(),
        };
        reply.push_str(&format!(
            "请在夸克网盘把所需视频存入 OpenList 对应的 {}/{title} 目录，再发 /b 或等待订阅检查。",
            openlist.root
        ));
        let links = match &job.link {
            Some(link) => share_url(link).into_iter().collect(),
            None => match self.discover(client, title).await {
                Ok(links) => links,
                Err(error) => {
                    reply.push_str(&format!("\n{error}"));
                    return reply;
                }
            },
        };
        if links.is_empty() {
            reply.push_str("\n本次没有搜到夸克分享。");
        } else {
            reply.push_str("\n请打开下方分享核对集数。");
            for link in links.into_iter().take(3) {
                reply.push('\n');
                reply.push_str(link.as_str());
            }
        }
        reply
    }

    async fn import_report(
        &self,
        title: &str,
        requested: Option<u16>,
        local: &BTreeMap<u16, PathBuf>,
        installed: &BTreeMap<u16, PathBuf>,
        highest: u16,
        failure: Option<String>,
    ) -> String {
        let mut lines = vec![];
        let files_to_check: Vec<_> = if requested.is_none() {
            local
                .iter()
                .chain(installed.iter())
                .map(|(&number, path)| (number, path.clone()))
                .collect()
        } else {
            installed
                .iter()
                .map(|(&number, path)| (number, path.clone()))
                .collect()
        };
        if !files_to_check.is_empty() {
            self.set_phase("正在等待 Jellyfin 确认入库。").await;
            match self.verified(title, &files_to_check).await {
                Ok(verified) => {
                    let imported: BTreeSet<_> = installed
                        .keys()
                        .copied()
                        .filter(|episode| verified.contains(episode))
                        .collect();
                    if !imported.is_empty() {
                        lines.push(format!(
                            "已入库 {} 集（{}）",
                            imported.len(),
                            episode_summary(imported.into_iter())
                        ));
                    }
                    let unverified: Vec<_> = files_to_check
                        .iter()
                        .map(|(episode, _)| *episode)
                        .filter(|episode| !verified.contains(episode))
                        .collect();
                    if !unverified.is_empty() {
                        lines.push(format!(
                            "已落盘，等待 Jellyfin 确认（{}）",
                            episode_summary(unverified.into_iter())
                        ));
                    }
                }
                Err(error) => lines.push(format!(
                    "磁盘上有 {} 集，Jellyfin 待确认。{error}",
                    files_to_check.len()
                )),
            }
        }
        if let Some(failure) = failure {
            lines.push(failure);
        }
        if requested.is_none() {
            let missing: Vec<_> = (1..=highest)
                .filter(|number| !local.contains_key(number) && !installed.contains_key(number))
                .collect();
            if !missing.is_empty() {
                lines.push(format!(
                    "核对到第 {highest} 集，仍缺 {} 集（{}）",
                    missing.len(),
                    episode_summary(missing.into_iter())
                ));
            }
        }
        if lines.is_empty() {
            return format!("《{title}》本次检查没有找到可补的缺集。");
        }
        format!("《{title}》\n{}", lines.join("\n"))
    }

    async fn verified(&self, title: &str, items: &[(u16, PathBuf)]) -> Result<BTreeSet<u16>> {
        let paths: Vec<_> = items.iter().map(|(_, path)| path.clone()).collect();
        let indexed = self.jellyfin.verify(&self.media, title, &paths).await?;
        let mut verified = BTreeSet::new();
        for (episode, path) in items {
            if indexed.contains(&self.jellyfin.library_path(&self.media, path)?) {
                verified.insert(*episode);
            }
        }
        Ok(verified)
    }

    async fn publish_progress(
        &self,
        client: &ApiClient,
        job: &Job,
        mut done: oneshot::Receiver<()>,
    ) -> Option<i64> {
        let mut ticker = tokio::time::interval(Duration::from_secs(2));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut message_id = None;
        let mut last_phase = String::new();
        loop {
            tokio::select! {
                biased;
                _ = &mut done => return message_id,
                _ = ticker.tick() => {}
            }
            let phase = self.progress.lock().await.active.as_ref()?.phase.clone();
            if phase == last_phase
                || (message_id.is_none()
                    && job.last_report.is_some()
                    && !phase.starts_with("正在下载"))
            {
                continue;
            }
            let text = format!("《{}》{phase}", job.request.title);
            let limit = Duration::from_secs(4);
            if let Some(existing_message) = message_id {
                let edit = client.request(EditMessageText::new(self.admin, existing_message, text));
                if !matches!(tokio::time::timeout(limit, edit).await, Ok(Ok(_))) {
                    continue;
                }
            } else {
                let send = client.request(SendMessage::new(self.admin, text));
                let Ok(Ok(message)) = tokio::time::timeout(limit, send).await else {
                    continue;
                };
                message_id = Some(message.id);
            }
            last_phase = phase;
        }
    }
}

fn pansou_links(response: &Value, title: &str) -> Vec<Url> {
    let entries = response["data"]["merged_by_type"]["quark"]
        .as_array()
        .or_else(|| response["merged_by_type"]["quark"].as_array());
    entries
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            if !matches_title(entry["note"].as_str()?, title) {
                return None;
            }
            let mut url = share_url(entry["url"].as_str()?)?;
            if let Some(password) = entry["password"].as_str().filter(|s| !s.is_empty())
                && !url.query_pairs().any(|(field, _)| field == "pwd")
            {
                url.query_pairs_mut().append_pair("pwd", password);
            }
            Some(url)
        })
        .collect()
}

fn episode_summary(episodes: impl Iterator<Item = u16>) -> String {
    let collected: Vec<_> = episodes.take(21).collect();
    let mut summary = collected
        .iter()
        .take(20)
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join("、");
    if collected.len() > 20 {
        summary.push('…');
    }
    summary
}

async fn worker(app: Arc<App>, client: ApiClient) -> Result<()> {
    loop {
        let next_job = {
            let _submission = app.queue.submission.lock().await;
            app.queue.next()?
        };
        let Some(job) = next_job else {
            app.queue.changed.notified().await;
            continue;
        };
        if job.due > now() {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(job.due.saturating_sub(now()))) => {},
                _ = app.queue.changed.notified() => {},
            }
            continue;
        }
        let phase = match job.request.episode {
            Some(episode) => format!("正在核对本地是否有第 {episode} 集。"),
            None => "正在检查本地缺集。".to_owned(),
        };
        app.progress.lock().await.active = Some(ActiveJob {
            request: job.request.clone(),
            revision: job.revision,
            phase,
            download: None,
        });
        let (done, progress_done) = oneshot::channel();
        let execute = async {
            let result = app.execute(&client, &job).await;
            let _ = done.send(());
            result
        };
        let (result, progress_message) =
            tokio::join!(execute, app.publish_progress(&client, &job, progress_done));
        let report = match result {
            Ok(report) => report,
            Err(error) => format!("《{}》处理失败。{error}", job.request.title),
        };
        let next = job
            .request
            .episode
            .is_none()
            .then(|| now().saturating_add(app.interval));
        let previous = job.last_report.as_deref();
        app.set_phase("正在发送任务结果。").await;
        let edited = if let Some(message_id) = progress_message {
            client
                .request(
                    EditMessageText::new(app.admin, message_id, report.clone())
                        .link_preview_options(LinkPreviewOptions::new().is_disabled(true)),
                )
                .await
                .is_ok()
        } else {
            false
        };
        let report_needed = progress_message.is_some()
            || (previous != Some(&report)
                && (previous.is_none() || !report.ends_with("本次检查没有找到可补的缺集。")));
        let notify_failed = !edited
            && report_needed
            && client
                .request(
                    SendMessage::new(app.admin, report.clone())
                        .link_preview_options(LinkPreviewOptions::new().is_disabled(true)),
                )
                .await
                .is_err();
        let mut progress = app.progress.lock().await;
        if notify_failed {
            warn!("发送 Telegram 任务结果失败");
            app.queue
                .finish(&job, Some(now() + 60), job.last_report.clone())?;
        } else {
            app.queue.finish(&job, next, Some(report.clone()))?;
        }
        progress.active = None;
        progress.last_report = Some(report);
    }
}

struct Settings(BTreeMap<String, String>);

impl Settings {
    fn load() -> Result<Self> {
        let entries = match dotenvy::from_path_iter(".env") {
            Ok(entries) => entries,
            Err(dotenvy::Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self(BTreeMap::new()));
            }
            Err(_) => anyhow::bail!("无法打开当前目录的 .env"),
        };
        // dotenvy parse errors may contain the original line, including a secret.
        let values = entries
            .collect::<dotenvy::Result<_>>()
            .map_err(|_| anyhow!("无法解析当前目录的 .env，请检查 KEY=VALUE 格式和 UTF-8 编码"))?;
        Ok(Self(values))
    }

    fn get(&self, name: &str) -> Option<String> {
        env::var(name).ok().or_else(|| self.0.get(name).cloned())
    }

    fn optional(&self, name: &str) -> Option<String> {
        self.get(name).filter(|value| !value.trim().is_empty())
    }

    fn required(&self, name: &str) -> Result<String> {
        self.optional(name)
            .with_context(|| format!("缺少配置 {name}"))
    }

    fn quark_script(&self) -> Result<PathBuf> {
        let path = match self.optional("QUARK_CLI_SCRIPT") {
            Some(path) => PathBuf::from(path),
            None => PathBuf::from(
                env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                    .context("请设置 QUARK_CLI_SCRIPT")?,
            )
            .join(".quarkclouddrive/skills/quarkclouddrive/scripts/quark-drive.cjs"),
        };
        fs::canonicalize(path).context("找不到官方夸克 CLI 脚本，请先安装或配置 QUARK_CLI_SCRIPT")
    }

    fn openlist(&self, client: Client) -> Result<Option<OpenList>> {
        let Some(url) = self.optional("OPENLIST_URL") else {
            return Ok(None);
        };
        Ok(Some(OpenList::new(
            client,
            base_url("OPENLIST_URL", &url)?,
            &self.required("OPENLIST_TOKEN")?,
            self.optional("OPENLIST_ROOT")
                .unwrap_or_else(|| "/quark-tv".to_owned()),
        )?))
    }

    fn jellyfin(&self, client: Client) -> Result<Jellyfin> {
        Ok(Jellyfin {
            url: base_url("JELLYFIN_URL", &self.required("JELLYFIN_URL")?)?,
            key: self.required("JELLYFIN_API_KEY")?,
            media_root: self
                .optional("JELLYFIN_MEDIA_ROOT")
                .unwrap_or_else(|| "/media".to_owned()),
            client,
        })
    }

    fn remote_media(&self) -> Result<Option<RemoteMedia>> {
        self.optional("MEDIA_SSH_TARGET")
            .map(|target| {
                RemoteMedia::new(
                    target,
                    self.optional("MEDIA_REMOTE_ROOT")
                        .unwrap_or_else(|| "/opt/media/jellyfin".to_owned()),
                    self.optional("MEDIA_SSH_PASSWORD"),
                )
            })
            .transpose()
    }
}

fn base_url(name: &str, value: &str) -> Result<Url> {
    let url = Url::parse(&format!("{}/", value.trim_end_matches('/')))
        .ok()
        .filter(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        });
    url.with_context(|| format!("{name} 不是可用的 HTTP 服务地址"))
}

fn preview_bot(config: BotConfig) -> Result<Bot<BotState>> {
    Ok(
        Bot::new(config.command_menu_policy(CommandMenuPolicy::Disabled))?
            .state(BotState::None)
            .command(b)
            .command(stop)
            .command(help)
            .command(status)
            .command(login)
            .command(id),
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    if let Ok(password) = env::var(remote::ASKPASS_PASSWORD) {
        let prompt = env::args().nth(1).unwrap_or_default();
        ensure!(
            prompt
                .trim_end()
                .to_ascii_lowercase()
                .ends_with("password:"),
            "SSH 请求了不支持的凭据"
        );
        use io::Write;
        writeln!(io::stdout().lock(), "{password}")?;
        return Ok(());
    }
    tracing_subscriber::fmt().with_target(false).init();
    let mut args = env::args().skip(1);
    let mode = args.next();
    ensure!(
        matches!(
            mode.as_deref(),
            None | Some("--preview" | "--setup" | "--login" | "--check-preview")
        ) && args.next().is_none(),
        "用法 media-bot [--preview | --setup | --login | --check-preview]"
    );
    let settings = Settings::load()?;
    let http = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    if mode.as_deref() == Some("--check-preview") {
        if let Some(openlist) = settings.openlist(http.clone())? {
            openlist.check().await?;
            info!("OpenList 挂载目录已验证");
        }
        settings.jellyfin(http)?.check_tv_library().await?;
        info!("Jellyfin API 和电视剧媒体库已验证");
        let remote = settings
            .remote_media()?
            .context("缺少配置 MEDIA_SSH_TARGET")?;
        remote.check().await?;
        remote.check_sftp().await?;
        info!("SSH 和 SFTP 已验证");
        return Ok(());
    }
    if mode.as_deref() == Some("--login") {
        if let Some(openlist) = settings.openlist(http)? {
            openlist.check().await?;
            info!("OpenList 挂载目录已验证");
            return Ok(());
        }
        let result = tokio::process::Command::new("node")
            .arg(settings.quark_script()?)
            .arg("login")
            .env_remove("TELEGRAM_BOT_TOKEN")
            .env_remove("JELLYFIN_API_KEY")
            .env_remove("PANSOU_TOKEN")
            .env_remove("OPENLIST_TOKEN")
            .env_remove("MEDIA_SSH_PASSWORD")
            .kill_on_drop(true)
            .status()
            .await
            .context("无法启动夸克登录，请检查 Node.js")?;
        ensure!(result.success(), "夸克授权未完成，请查看 CLI 提示");
        return Ok(());
    }
    let mut config = BotConfig::new(settings.required("TELEGRAM_BOT_TOKEN")?);
    if let Some(proxy) = settings.optional("TELEGRAM_PROXY_URL") {
        config = config.proxy_url(proxy);
    }
    if mode.as_deref() == Some("--setup") {
        let bot = preview_bot(config)?;
        let me = bot.request(GetMe::new()).await.map_err(|error| {
            let reason = match error {
                jingzhe::Error::Telegram(error)
                    if error.error_code == 401 || error.error_code == 404 =>
                {
                    "请核对 BotFather 提供的 Bot Token"
                }
                _ => "请检查电脑能否连接 Telegram，或设置 TELEGRAM_PROXY_URL",
            };
            anyhow!("Telegram 预览启动失败。{reason}。")
        })?;
        info!(
            bot = me.username.as_deref().unwrap_or_default(),
            "Telegram 配置模式已启动"
        );
        return bot
            .run_polling_until(shutdown())
            .await
            .map_err(|_| anyhow!("Telegram 预览轮询已停止"));
    }
    let admin = settings
        .required("TELEGRAM_ADMIN_ID")?
        .parse::<i64>()
        .context("管理员 ID 必须是整数")?;
    ensure!(admin > 0, "管理员 ID 必须为正数");
    let preview = mode.as_deref() == Some("--preview");
    let remote_media = settings.remote_media()?;
    let state = PathBuf::from(
        settings
            .optional("STATE_DIR")
            .unwrap_or_else(|| if preview { "state/preview" } else { "state" }.to_owned()),
    );
    fs::create_dir_all(&state)?;
    let (media, staging) = if remote_media.is_some() {
        (
            PathBuf::from("library"),
            fs::canonicalize(&state)?.join("downloads"),
        )
    } else {
        if preview && cfg!(windows) && settings.optional("MEDIA_ROOT").is_none() {
            anyhow::bail!("缺少配置 MEDIA_SSH_TARGET，请填写软路由 SSH 主机别名");
        }
        let media = PathBuf::from(settings.required("MEDIA_ROOT")?);
        ensure!(media.join("tv").is_dir(), "MEDIA_ROOT 下未找到 tv 目录");
        let staging = media.join(".media-bot");
        (media, staging)
    };
    fs::create_dir_all(&staging).context("无法创建下载暂存目录")?;
    let interval: u64 = settings
        .optional("POLL_INTERVAL_SECONDS")
        .map_or(Ok(21600), |value| value.parse())
        .context("POLL_INTERVAL_SECONDS 必须是整数")?;
    ensure!(
        (60..=604800).contains(&interval),
        "追更间隔必须在 60 至 604800 秒之间"
    );
    let backend = match settings.openlist(http.clone())? {
        Some(openlist) => DownloadBackend::OpenList(openlist),
        None => DownloadBackend::Quark(Quark {
            script: settings.quark_script()?,
            work_dir: fs::canonicalize(&state)?,
            staging_fid: settings.optional("QUARK_STAGE_FID").unwrap_or_default(),
        }),
    };
    let app = Arc::new(App {
        admin,
        source_bot: settings
            .get("TELEGRAM_SOURCE_BOT")
            .unwrap_or_else(|| "kejiqubot".to_owned())
            .trim()
            .trim_start_matches('@')
            .to_owned(),
        pending: Mutex::new(None),
        pansou: settings
            .optional("PANSOU_URL")
            .map(|url| base_url("PANSOU_URL", &url))
            .transpose()?,
        pansou_token: settings.optional("PANSOU_TOKEN"),
        backend,
        jellyfin: settings.jellyfin(http.clone())?,
        media,
        remote_media,
        staging,
        anime_titles: settings
            .optional("ANIME_TITLES")
            .unwrap_or_else(|| "凡人修仙传".to_owned())
            .split(',')
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
            .collect(),
        http,
        queue: Queue::open(state.join("jobs.json"))?,
        progress: Mutex::default(),
        authorization: Mutex::default(),
        interval,
    });
    let bot = Bot::new(config)?
        .state(Some(app.clone()))
        .command(b)
        .command(stop)
        .command(help)
        .command(status)
        .command(login)
        .on_message(source_message);
    if preview {
        let me = bot
            .request(GetMe::new())
            .await
            .map_err(|_| anyhow!("无法连接 Telegram 或验证 Bot Token"))?;
        info!(
            bot = me.username.as_deref().unwrap_or_default(),
            "真实下载预览已启动，补集结果会写入配置的 Jellyfin 媒体目录"
        );
    }
    let client = bot.client().clone();
    tokio::select! {
        result = bot.run_polling_until(shutdown()) => result.map_err(|_| anyhow!("Telegram 轮询已停止，请检查网络及机器人配置")),
        result = worker(app, client) => result,
    }
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! {
            _ = term.recv() => {},
            _ = tokio::signal::ctrl_c() => {},
        }
        return;
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::{
        Mock, MockServer, Request as HttpRequest, ResponseTemplate,
        matchers::{body_json, header, method, path},
    };

    #[tokio::test]
    async fn preview_replies_to_commands_without_app_state() -> Result<()> {
        let server = MockServer::start().await;
        let bot = preview_bot(BotConfig::new("123456:TEST_TOKEN").api_url(server.uri()))?;
        let chat = json!({"id": 42, "type": "private"});
        let preview_help = format!("{HELP_TEXT}\n/id  获取自己的 Telegram 数字 ID");
        for (index, (input, reply)) in [
            (
                "/b 凡人修仙传 201",
                "预览模式已识别《凡人修仙传》累计第 201 集。",
            ),
            ("/id", "你的 Telegram 数字 ID 是 42。"),
            ("/status", PREVIEW_STATUS),
            ("/help", preview_help.as_str()),
        ]
        .into_iter()
        .enumerate()
        {
            Mock::given(path("/bot123456:TEST_TOKEN/sendMessage"))
                .and(body_json(json!({"chat_id": 42, "text": reply})))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "ok": true,
                    "result": {"message_id": 9, "date": 1, "chat": chat}
                })))
                .expect(1)
                .mount(&server)
                .await;
            bot.process_update(serde_json::from_value(json!({
                "update_id": index + 1,
                "message": {
                    "message_id": index + 1, "date": 1, "chat": chat,
                    "from": {"id": 42, "is_bot": false, "first_name": "Tester"},
                    "text": input,
                    "entities": [{
                        "type": "bot_command", "offset": 0,
                        "length": input.split_whitespace().next().map(str::len)
                    }]
                }
            }))?)
            .await?;
        }
        server.verify().await;
        Ok(())
    }

    #[test]
    fn filters_quark_search_results_by_title_and_host() -> Result<()> {
        let message: Message = serde_json::from_value(json!({
            "message_id": 1, "date": 1, "chat": {"id": 34, "type": "private"},
            "text": "🔍凡人修仙传\n凡人修仙传",
            "entities": [
                {"type":"text_link","offset":2,"length":5,"url":"https://pan.quark.cn/s/first"},
                {"type":"text_link","offset":8,"length":5,"url":"https://pan.baidu.com/s/second"}
            ],
        }))?;
        let links = telegram_links(&message, "凡人修仙传");
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].path(), "/s/first");
        let output = pansou_links(
            &json!({"data":{"merged_by_type":{"quark":[
                {"url":"https://pan.quark.cn/s/good","note":"凡人修仙传 4K","password":"test"},
                {"url":"https://pan.quark.cn/s/other","note":"其他动漫"},
                {"url":"https://pan.baidu.com/s/bad","note":"凡人修仙传 4K"}
            ]}}}),
            "凡人修仙传",
        );
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].query(), Some("pwd=test"));
        Ok(())
    }

    #[tokio::test]
    async fn reports_live_download_progress_and_finishes_after_indexing() -> Result<()> {
        let server = MockServer::start().await;
        let disk = tempfile::tempdir()?;
        let media = disk.path().join("library");
        let title = "凡人修仙传";
        let library = episodes::season_dir(&media, title);
        fs::create_dir_all(&library)?;
        fs::create_dir(media.join(".media-bot"))?;
        fs::write(library.join("凡人修仙传 S01E202.mkv"), b"existing")?;
        let expected = "/media/tv/凡人修仙传/Season 01/凡人修仙传 S01E201.mkv";
        let telegram_message = json!({
            "ok": true,
            "result": {"message_id": 21, "date": 1, "chat": {"id": 1, "type": "private"}}
        });
        let selected_source = disk.path().join("selected-source");
        let source_marker = selected_source.clone();
        Mock::given(path("/bot123:test-token/sendMessage"))
            .respond_with(move |request: &HttpRequest| {
                let body = request.body_json::<Value>().unwrap_or_default();
                if body["text"].as_str().is_some_and(|text| {
                    text.contains("第 201 集选用的夸克分享")
                        && text.ends_with("https://pan.quark.cn/s/example")
                }) && fs::write(&source_marker, []).is_err()
                {
                    return ResponseTemplate::new(500);
                }
                ResponseTemplate::new(200).set_body_json(&telegram_message)
            })
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(path("/bot123:test-token/editMessageText"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "ok": true,
                "result": {"message_id": 21, "date": 1, "chat": {"id": 1, "type": "private"}}
            })))
            .mount(&server)
            .await;
        let refreshed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        Mock::given(method("GET"))
            .and(path("/Items"))
            .and(header("Authorization", "MediaBrowser Token=\"test-key\""))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Items": [{"Id":"series-id","Path":"/media/tv/凡人修仙传"}]
            })))
            .mount(&server)
            .await;
        let refreshed_after_post = refreshed.clone();
        Mock::given(method("POST"))
            .and(path("/Library/Media/Updated"))
            .and(header("Authorization", "MediaBrowser Token=\"test-key\""))
            .respond_with(move |request: &HttpRequest| {
                let expected_update = json!({"Updates":[{"Path":expected,"UpdateType":"Created"}]});
                if request.body_json::<Value>().ok().as_ref() != Some(&expected_update) {
                    return ResponseTemplate::new(400);
                }
                refreshed_after_post.store(true, std::sync::atomic::Ordering::SeqCst);
                ResponseTemplate::new(204)
            })
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/Shows/series-id/Episodes"))
            .respond_with(move |_: &HttpRequest| {
                let items = if refreshed.load(std::sync::atomic::Ordering::SeqCst) {
                    json!([{"Id":"episode-id","Path":expected}])
                } else {
                    json!([])
                };
                ResponseTemplate::new(200).set_body_json(json!({"Items": items}))
            })
            .mount(&server)
            .await;
        let script = disk.path().join("quark.cjs");
        fs::write(
            &script,
            r#"
const fs = require('node:fs');
const path = require('node:path');
const [action, ...args] = process.argv.slice(2);
const filename = '201.mkv';
const file = { fid: 'source-file', filename, size: 7, file_type: '1' };
const oversized = { ...file, fid: 'oversized-file', size: 60 * 1024 * 1024 };
const stillOversized = { ...file, fid: 'still-oversized-file', size: 55 * 1024 * 1024 };
let data = {};
switch (action) {
    case 'share-detail':
        data = { files: [oversized, stillOversized, file] };
        break;
    case 'create-folder': {
        const parent = args[args.indexOf('--parent-fid') + 1];
        const name = args[args.indexOf('--dir-path') + 1];
        if (parent === 'test-folder' && name === '动画') data.fid = 'animation';
        else if (parent === 'animation' && name === '凡人修仙传') data.fid = 'series';
        else if (parent === 'series' && name === '备选-7') data.fid = 'alternate';
        else process.exit(2);
        break;
    }
    case 'browse': {
        const parent = args[args.indexOf('--parent-fid') + 1];
        if (parent !== 'series' && parent !== 'alternate') process.exit(2);
        data.file_path = path.join(args[args.indexOf('--task-dir') + 1], 'files.jsonl');
        const staged = parent === 'series'
            ? { ...oversized, fid: 'download-oversized' }
            : { ...file, fid: 'download-file' };
        fs.writeFileSync(data.file_path, fs.existsSync('saved-' + parent) ? JSON.stringify(staged) : '');
        break;
    }
    case 'saveas': {
        if (!fs.existsSync('selected-source')) process.exit(2);
        const parent = args[args.indexOf('--to-pdir-fid') + 1];
        if (parent === 'series' && !args.includes('oversized-file')) process.exit(2);
        if (parent === 'alternate' && !args.includes('source-file')) process.exit(2);
        if (parent !== 'series' && parent !== 'alternate') process.exit(2);
        fs.writeFileSync('saved-' + parent, '');
        break;
    }
    case 'download':
        if (args.includes('download-oversized')) {
            console.log(JSON.stringify({type:'result', code:23018, msg:'download file size limit[52428800]'}));
            process.exitCode = 1;
            return;
        }
        if (!args.includes('download-file')) process.exit(2);
        data.filePath = path.join(args[args.indexOf('--output-dir') + 1], filename);
        console.log(JSON.stringify({ type: 'progress', action: 'download', data: { current: 3, total: 7 } }));
        setTimeout(() => {
            fs.writeFileSync(data.filePath, 'example');
            console.log(JSON.stringify({ type: 'result', code: 0, data }));
        }, 2300);
        return;
    default:
        process.exit(2);
}
console.log(JSON.stringify({ type: 'result', code: 0, data }));
"#,
        )?;
        let http = Client::new();
        let app = Arc::new(App {
            admin: 1,
            source_bot: String::new(),
            pending: Mutex::new(None),
            pansou: None,
            pansou_token: None,
            backend: DownloadBackend::Quark(Quark {
                script: script.clone(),
                work_dir: disk.path().to_owned(),
                staging_fid: "test-folder".to_owned(),
            }),
            jellyfin: Jellyfin {
                url: Url::parse(&server.uri())?,
                key: "test-key".to_owned(),
                media_root: "/media".to_owned(),
                client: http.clone(),
            },
            http,
            staging: media.join(".media-bot"),
            media,
            remote_media: None,
            anime_titles: BTreeSet::from([title.to_owned()]),
            queue: Queue::open(disk.path().join("jobs.json"))?,
            progress: Mutex::default(),
            authorization: Mutex::default(),
            interval: 21600,
        });
        let request = Request::parse("凡人修仙传 201")?.0;
        let job = Job {
            request,
            link: Some("https://pan.quark.cn/s/example".to_owned()),
            due: 0,
            revision: 1,
            last_report: None,
        };
        let bot = Bot::new(BotConfig::new("123:test-token").api_url(server.uri()))?;
        app.queue
            .submit(job.request.clone(), job.link.clone(), job.revision)?;
        let done = async {
            let mut saw_speed = false;
            loop {
                let status_reply = app.status_text().await?;
                saw_speed |= status_reply
                    .lines()
                    .any(|line| line.starts_with("下载速度 ") && line.ends_with("B/s"));
                if app.progress.lock().await.last_report.is_some() {
                    return Ok::<_, anyhow::Error>(saw_speed);
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            result = worker(app.clone(), bot.client().clone()) => {
                result?;
                anyhow::bail!("下载 worker 提前退出");
            }
            result = tokio::time::timeout(Duration::from_secs(12), done) => assert!(result??),
        }
        assert!(selected_source.is_file());
        assert_eq!(format_speed(999.0), "999.00 B/s");
        assert_eq!(format_speed(1_000.0), "1.00 KB/s");
        assert_eq!(format_speed(1_000_000.0), "1.00 MB/s");
        assert_eq!(format_speed(1_000_000_000.0), "1.00 GB/s");
        let edits = server
            .received_requests()
            .await
            .context("无法读取模拟请求")?
            .into_iter()
            .filter(|request| request.url.path().ends_with("/editMessageText"))
            .map(|request| request.body_json::<Value>())
            .collect::<std::result::Result<Vec<_>, _>>()?;
        assert!(edits.iter().any(|edit| {
            edit["message_id"] == 21
                && edit["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("正在下载第 201 集"))
        }));
        assert!(edits.last().is_some_and(|edit| {
            edit["message_id"] == 21
                && edit["text"]
                    .as_str()
                    .is_some_and(|text| text.contains("已入库 1 集（201）"))
        }));
        assert_eq!(
            fs::read(library.join("凡人修仙传 S01E201.mkv"))?,
            b"example"
        );
        assert_eq!(
            fs::read(library.join("凡人修仙传 S01E202.mkv"))?,
            b"existing"
        );

        // An existing episode still works even if the downloader is unavailable.
        fs::remove_file(script)?;
        let result = app.execute(bot.client(), &job).await?;
        assert!(result.contains("第 201 集已在 Jellyfin"), "{result}");
        server.verify().await;
        Ok(())
    }
}

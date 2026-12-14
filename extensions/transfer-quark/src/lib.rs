//! transfer-quark：夸克网盘授权转存扩展（纯 HTTP，无 Node / CLI / 本机进程依赖）。
//!
//! 授权分两步完成：`开始授权` 取授权页 URL 并把待完成会话存进扩展自己的 KV，
//! 用户在浏览器确认后 `完成授权` 再用 page code 换一次性授权码，最后换出整套凭据。
//! 之后的转存直接使用 access token 调 `/open/v1`，收到 access token 过期错误时用
//! refresh token 轮换并重试；轮换由宿主命名锁串行化。
//!
//! 凭据只存在扩展 KV（`quark.credentials`），不会出现在配置、动作结果或日志里。
//! 协议按官方 Skill 1.0.26 的请求/响应核对，接口域名是 `open-api-drive.quark.cn`。

pub mod credentials;
pub mod host;
pub mod quark;

use guyu_extension_api as guyu;

use guyu::abi::types::{Category, CloudFile, MediaKind, StepOutput};
use guyu::{CallContext, StepInput, StepResult};
use serde_json::Value;

use crate::credentials::{
    AuthStatus, Credentials, auth_status, finish_auth, load_credentials, refresh_credentials,
    start_auth,
};
use crate::host::{Clock, KeyValue, LockHost, Transport, WasmHost, log_info, log_warn};
use crate::quark::{
    DirEntry, ErrorKind, QuarkClient, QuarkError, ShareDetail, ShareFile, TaskState,
};

/// 分享条目
#[derive(Clone, Debug)]
pub struct ShareEntry {
    pub fid: String,
    pub name: String,
    pub size: u64,
    pub dir: bool,
    pub token: String,
}

struct Component;

/// 中文数字（只覆盖 1-99 会用到的字符）。
fn chinese_digit(character: char) -> Option<u32> {
    match character {
        '零' | '〇' => Some(0),
        '一' => Some(1),
        '二' | '两' => Some(2),
        '三' => Some(3),
        '四' => Some(4),
        '五' => Some(5),
        '六' => Some(6),
        '七' => Some(7),
        '八' => Some(8),
        '九' => Some(9),
        _ => None,
    }
}

fn chinese_number(text: &str) -> Option<u32> {
    if let Ok(number) = text.parse::<u32>() {
        return (number > 0).then_some(number);
    }

    let mut total = 0u32;
    let mut pending: Option<u32> = None;
    for character in text.chars() {
        if character == '十' {
            let tens = pending.take().unwrap_or(1);
            total = total.checked_add(tens.checked_mul(10)?)?;
            continue;
        }
        if pending.is_some() {
            return None;
        }
        pending = Some(chinese_digit(character)?);
    }

    total
        .checked_add(pending.unwrap_or(0))
        .filter(|number| *number > 0)
}

fn ascii_digits_end(text: &str, start: usize) -> Option<usize> {
    let end = text
        .get(start..)?
        .bytes()
        .take_while(u8::is_ascii_digit)
        .count();
    (end > 0).then_some(start + end)
}

/// 季标记 `第X季` 或独立的 `S07`（不含集号部分），返回季号与标记之后的文本。
fn split_season_marker(stem: &str) -> (Option<u32>, &str) {
    for (start, _) in stem.match_indices('第') {
        let after = start + '第'.len_utf8();
        let rest = stem[after..].trim_start();
        let digits_end = rest
            .char_indices()
            .take_while(|(_, character)| {
                character.is_ascii_digit()
                    || *character == '十'
                    || chinese_digit(*character).is_some()
            })
            .map(|(index, character)| index + character.len_utf8())
            .last()
            .unwrap_or(0);
        if digits_end == 0 || !rest[digits_end..].starts_with('季') {
            continue;
        }
        let Some(season) = chinese_number(&rest[..digits_end]) else {
            continue;
        };
        let end = after + (stem[after..].len() - rest.len()) + digits_end + '季'.len_utf8();
        return (Some(season), &stem[end..]);
    }

    let lower = stem.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for index in 0..bytes.len() {
        if bytes[index] != b's' {
            continue;
        }
        if index > 0 && bytes[index - 1].is_ascii_alphanumeric() {
            continue;
        }
        let Some(end) = ascii_digits_end(&lower, index + 1) else {
            continue;
        };
        if end - (index + 1) > 3
            || bytes
                .get(end)
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
        {
            continue;
        }
        let Ok(season) = lower[index + 1..end].parse::<u32>() else {
            continue;
        };
        if (1..=99).contains(&season) {
            return (Some(season), &stem[end..]);
        }
    }
    (None, stem)
}

/// `S07E03` / `S7E3` / `S07.E03` 这种把季和集写在一起的命名。
fn combined_season_episode(lower: &str) -> Option<(u32, u32)> {
    let bytes = lower.as_bytes();
    for index in 0..bytes.len() {
        if bytes[index] != b's' {
            continue;
        }
        if index > 0 && bytes[index - 1].is_ascii_alphanumeric() {
            continue;
        }
        let Some(season_end) = ascii_digits_end(lower, index + 1) else {
            continue;
        };
        if season_end - (index + 1) > 3 {
            continue;
        }
        let Ok(season) = lower[index + 1..season_end].parse::<u32>() else {
            continue;
        };
        let mut cursor = season_end;
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'.' | b'_' | b'-') {
            cursor += 1;
        }
        if bytes.get(cursor) != Some(&b'e') {
            continue;
        }
        let Some(episode_end) = ascii_digits_end(lower, cursor + 1) else {
            continue;
        };
        if episode_end - (cursor + 1) > 4
            || bytes
                .get(episode_end)
                .is_some_and(|byte| byte.is_ascii_alphanumeric())
        {
            continue;
        }
        let Ok(episode) = lower[cursor + 1..episode_end].parse::<u32>() else {
            continue;
        };
        if episode > 0 {
            return Some((season, episode));
        }
    }
    None
}

/// 多集文件（`E01-E02`、`E01E02`、`第1-2集`）没法只取一集，一律不认。
fn is_multi_episode(stem: &str) -> bool {
    is_ascii_episode_range(&stem.to_ascii_lowercase()) || is_chinese_episode_range(stem)
}

fn is_ascii_episode_range(lower: &str) -> bool {
    let bytes = lower.as_bytes();
    for index in 0..bytes.len() {
        if bytes[index] != b'e' {
            continue;
        }
        let Some(after_first) = ascii_digits_end(lower, index + 1) else {
            continue;
        };
        if bytes.get(after_first) == Some(&b'e')
            && ascii_digits_end(lower, after_first + 1).is_some()
        {
            return true;
        }

        let mut cursor = after_first;
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'.' | b'_') {
            cursor += 1;
        }
        let Some(&connector) = bytes.get(cursor) else {
            continue;
        };
        if connector != b'-' && connector != b'~' && !lower[cursor..].starts_with('至') {
            continue;
        }
        cursor += if lower[cursor..].starts_with('至') {
            '至'.len_utf8()
        } else {
            1
        };
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'.' | b'_' | b'-') {
            cursor += 1;
        }
        if bytes.get(cursor) == Some(&b's') {
            let Some(after_season) = ascii_digits_end(lower, cursor + 1) else {
                continue;
            };
            let mut probe = after_season;
            while probe < bytes.len() && matches!(bytes[probe], b' ' | b'.' | b'_' | b'-') {
                probe += 1;
            }
            if bytes.get(probe) != Some(&b'e') {
                continue;
            }
            cursor = probe + 1;
        } else if bytes.get(cursor) == Some(&b'e') {
            cursor += 1;
        }
        while cursor < bytes.len() && matches!(bytes[cursor], b' ' | b'.' | b'_' | b'-') {
            cursor += 1;
        }
        if ascii_digits_end(lower, cursor).is_some() {
            return true;
        }
    }
    false
}

fn is_chinese_episode_range(stem: &str) -> bool {
    for (start, _) in stem.match_indices('第') {
        let Some(first_end) = ascii_digits_end(stem, start + '第'.len_utf8()) else {
            continue;
        };
        let mut cursor = first_end;
        while cursor < stem.len() && matches!(stem.as_bytes()[cursor], b' ' | b'.' | b'_') {
            cursor += 1;
        }
        let Some(connector) = stem[cursor..].chars().next() else {
            continue;
        };
        if connector != '-' && connector != '~' && connector != '至' {
            continue;
        }
        cursor += connector.len_utf8();
        while cursor < stem.len() && matches!(stem.as_bytes()[cursor], b' ' | b'.' | b'_' | b'-') {
            cursor += 1;
        }
        let Some(second_end) = ascii_digits_end(stem, cursor) else {
            continue;
        };
        let unit = stem[second_end..].trim_start().chars().next();
        if matches!(unit, Some('集' | '话' | '話')) {
            return true;
        }
    }
    false
}

fn ep_prefixed_episode(text: &str) -> Option<u32> {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    for index in 0..bytes.len().saturating_sub(1) {
        if &bytes[index..index + 2] != b"ep" {
            continue;
        }
        if index > 0 && bytes[index - 1].is_ascii_alphanumeric() {
            continue;
        }
        let Some(end) = ascii_digits_end(&lower, index + 2) else {
            continue;
        };
        let Ok(episode) = lower[index + 2..end].parse::<u32>() else {
            continue;
        };
        if episode > 0 && episode != 1080 && episode != 2160 {
            return Some(episode);
        }
    }
    None
}

fn labelled_episode(text: &str) -> Option<u32> {
    for (start, _) in text.match_indices('第') {
        let rest = text[start + '第'.len_utf8()..].trim_start();
        let Some(end) = ascii_digits_end(rest, 0) else {
            continue;
        };
        let Ok(episode) = rest[..end].parse::<u32>() else {
            continue;
        };
        if episode > 0 {
            return Some(episode);
        }
    }
    None
}

fn bare_episode(text: &str) -> Option<u32> {
    let text = text.trim_start();
    let end = text.bytes().take_while(u8::is_ascii_digit).count();
    if end == 0 {
        return None;
    }
    if text
        .as_bytes()
        .get(end)
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
    {
        return None;
    }
    text[..end]
        .parse::<u32>()
        .ok()
        .filter(|episode| *episode > 0 && *episode != 1080 && *episode != 2160)
}

fn episode_in(text: &str) -> Option<u32> {
    ep_prefixed_episode(text)
        .or_else(|| labelled_episode(text))
        .or_else(|| bare_episode(text))
}

/// 文件名里的 `(季, 集)`：季可以没有标记（None）。
///
/// 带季标记时季号必须被核对：第七季的第 3 集不能当成第一季的第 3 集。
/// 多集文件与 sample/trailer/预告/花絮/特别篇/番外 一律返回 None。
pub fn parse_episode(name: &str) -> Option<(Option<u32>, u32)> {
    let stem = std::path::Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name);
    let lower = stem.to_ascii_lowercase();
    if lower.contains("sample")
        || lower.contains("trailer")
        || stem.contains("预告")
        || stem.contains("花絮")
        || stem.contains("特别篇")
        || stem.contains("番外")
        || is_multi_episode(stem)
    {
        return None;
    }
    if let Some((season, episode)) = combined_season_episode(&lower) {
        return Some((Some(season), episode));
    }
    let (season, remainder) = split_season_marker(stem);
    // 集号可能写在季标记前面（`第3集 S07`），季标记之后找不到时再整名找一次。
    let episode = episode_in(remainder).or_else(|| season.and_then(|_| episode_in(stem)))?;
    Some((season, episode))
}

/// 文件是否命中 `(季, 集)`：没有季标记的文件按任意季处理，带季标记的必须季相符。
fn matches_target(name: &str, season: u32, episode: u32) -> bool {
    parse_episode(name).is_some_and(|(file_season, file_episode)| {
        file_episode == episode && file_season.is_none_or(|file_season| file_season == season)
    })
}

pub fn is_video(name: &str) -> bool {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    // zip 是单集压缩包：宿主整理阶段会解压出视频再入库
    matches!(
        ext.as_str(),
        "mkv" | "mp4" | "m4v" | "avi" | "mov" | "ts" | "m2ts" | "webm" | "zip"
    )
}

/// 解析夸克分享链接 → (share_id, passcode)
pub fn parse_share(url: &str) -> Result<(String, String), String> {
    let url = url
        .trim()
        .trim_end_matches(['/', ')', ']', '。', '，', '>']);
    let parsed = url::Url::parse(url).map_err(|_| "分享链接格式错误".to_string())?;
    if parsed.host_str() != Some("pan.quark.cn") {
        return Err("不是夸克分享链接(需要 https://pan.quark.cn/s/xxx)".into());
    }
    let id = parsed
        .path()
        .strip_prefix("/s/")
        .or_else(|| parsed.path().strip_prefix("/s%2F"))
        .ok_or("不是夸克分享链接(需要 https://pan.quark.cn/s/xxx)")?;
    if id.is_empty() {
        return Err("分享链接缺少分享 id".into());
    }
    let pwd = parsed
        .query_pairs()
        .find(|(key, _)| key == "pwd")
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default();
    Ok((id.to_string(), pwd))
}

/// 中转目录的分类名。
///
/// 电影与剧集是结构，动画与综艺是题材；题材优先，因为用户按题材找文件，
/// 动画的剧集和真人剧集放在一起会很难翻。
pub fn category_name(kind: &str, categories: &[String]) -> &'static str {
    if kind == "movie" {
        return "电影";
    }
    if categories.iter().any(|category| category == "animation") {
        return "动画";
    }
    if categories.iter().any(|category| category == "variety") {
        return "综艺";
    }
    "电视剧"
}

/// 选择要转存的条目。
///
/// 指定了 `(季, 集)` 时只会返回对应的文件，找不到就返回空：宁可失败，也不整夹转存，
/// 否则一个不含目标集的分享会把几十 GB 的无关内容存进用户网盘。带季标记但季不符的
/// 文件不算命中，避免把第七季的第 3 集当成第一季的第 3 集。
pub fn select(
    share: &[ShareEntry],
    season: u32,
    episode: Option<u32>,
    wanted: &[String],
) -> Vec<ShareEntry> {
    if !wanted.is_empty() {
        let matched: Vec<ShareEntry> = share
            .iter()
            .filter(|entry| !entry.dir && wanted.iter().any(|wanted| wanted == &entry.name))
            .cloned()
            .collect();
        if !matched.is_empty() || episode.is_none() {
            return matched;
        }
    }

    let Some(episode) = episode else {
        return share.to_vec();
    };

    let mut best: Option<&ShareEntry> = None;
    for file in share
        .iter()
        .filter(|entry| !entry.dir && is_video(&entry.name))
    {
        if matches_target(&file.name, season, episode) {
            best = match best {
                Some(current) if file.size <= current.size => Some(current),
                _ => Some(file),
            };
        }
    }
    best.cloned().into_iter().collect()
}

/// 一次选中多集。每一集沿用 [`select`] 的规则，结果按请求顺序拼接，同一文件不重复。
pub fn select_episodes(share: &[ShareEntry], season: u32, episodes: &[u32]) -> Vec<ShareEntry> {
    let mut picked = Vec::new();
    for episode in episodes {
        for file in select(share, season, Some(*episode), &[]) {
            if picked
                .iter()
                .any(|existing: &ShareEntry| existing.fid == file.fid)
            {
                continue;
            }
            picked.push(file);
        }
    }
    picked
}

/// 一次转存需要的全部输入。
pub struct TransferRequest {
    pub share_url: String,
    pub title: String,
    /// 任务目标季；未指定时为第 1 季。
    pub season: u32,
    pub files: Vec<String>,
    pub episodes: Vec<u32>,
    pub kind: String,
    /// 作品分类，例如 `animation`；决定中转目录归类。
    pub categories: Vec<String>,
    pub dest: String,
}

impl ShareEntry {
    fn from_share_file(file: ShareFile) -> Self {
        Self {
            fid: file.fid,
            name: file.name,
            size: file.size,
            dir: file.dir,
            token: file.token,
        }
    }
}

/// 一次转存里的授权会话。access token 过期时只轮换一次并重试当前请求。
struct Session<'a, T: Transport, C: Clock, K: KeyValue, L: LockHost> {
    client: QuarkClient<'a, T, C>,
    store: &'a K,
    lock: &'a L,
    credentials: Credentials,
}

impl<'a, T: Transport, C: Clock, K: KeyValue, L: LockHost> Session<'a, T, C, K, L> {
    fn open(transport: &'a T, clock: &'a C, store: &'a K, lock: &'a L) -> Result<Self, QuarkError> {
        let credentials = load_credentials(store)?.ok_or_else(|| {
            QuarkError::unauthorized("读取凭据", "尚未完成夸克授权，请先在扩展页面完成授权")
        })?;
        Ok(Self {
            client: QuarkClient::new(transport, clock),
            store,
            lock,
            credentials,
        })
    }

    fn call<R, F>(&mut self, mut request: F) -> Result<R, QuarkError>
    where
        F: FnMut(&QuarkClient<'a, T, C>, &str, &str) -> Result<R, QuarkError>,
    {
        match request(
            &self.client,
            &self.credentials.access_token,
            &self.credentials.device_id,
        ) {
            Err(error) if error.kind == ErrorKind::AccessTokenExpired => {
                self.credentials =
                    refresh_credentials(&self.client, self.store, self.lock, &self.credentials)?;
                match request(
                    &self.client,
                    &self.credentials.access_token,
                    &self.credentials.device_id,
                ) {
                    Err(retry) if retry.kind == ErrorKind::AccessTokenExpired => {
                        Err(QuarkError::unauthorized(
                            retry.stage,
                            "access token 刷新后仍被拒绝，请重新授权",
                        ))
                    }
                    result => result,
                }
            }
            result => result,
        }
    }

    fn share_detail(
        &mut self,
        pwd_id: &str,
        passcode: &str,
        page: usize,
    ) -> Result<ShareDetail, QuarkError> {
        let pwd_id = pwd_id.to_string();
        let passcode = passcode.to_string();
        self.call(move |client, access_token, device_id| {
            client.share_detail(access_token, device_id, &pwd_id, &passcode, page)
        })
    }

    fn share_page(
        &mut self,
        pwd_id: &str,
        stoken: &str,
        pdir_fid: &str,
        page: usize,
    ) -> Result<Vec<ShareFile>, QuarkError> {
        let pwd_id = pwd_id.to_string();
        let stoken = stoken.to_string();
        let pdir_fid = pdir_fid.to_string();
        self.call(move |client, access_token, device_id| {
            client.share_page(access_token, device_id, &pwd_id, &stoken, &pdir_fid, page)
        })
    }

    fn list_dir(&mut self, parent_fid: &str) -> Result<Vec<DirEntry>, QuarkError> {
        let parent_fid = parent_fid.to_string();
        self.call(move |client, access_token, device_id| {
            client.list_dir(access_token, device_id, &parent_fid)
        })
    }

    fn create_dir(&mut self, parent_fid: &str, name: &str) -> Result<String, QuarkError> {
        let parent_fid = parent_fid.to_string();
        let name = name.to_string();
        self.call(move |client, access_token, device_id| {
            client.create_dir(access_token, device_id, &parent_fid, &name)
        })
    }

    fn dir_path(&mut self, fid: &str) -> Result<String, QuarkError> {
        let fid = fid.to_string();
        self.call(move |client, access_token, device_id| {
            client.directory_path(access_token, device_id, &fid)
        })
    }

    fn save_as(
        &mut self,
        pwd_id: &str,
        stoken: &str,
        to_pdir_fid: &str,
        files: &[ShareEntry],
    ) -> Result<String, QuarkError> {
        let pwd_id = pwd_id.to_string();
        let stoken = stoken.to_string();
        let to_pdir_fid = to_pdir_fid.to_string();
        let files: Vec<ShareFile> = files.iter().map(share_file).collect();
        self.call(move |client, access_token, device_id| {
            client.save_as(
                access_token,
                device_id,
                &pwd_id,
                &stoken,
                &to_pdir_fid,
                &files,
            )
        })
    }

    fn query_task(&mut self, task_id: &str) -> Result<(TaskState, Option<Value>), QuarkError> {
        let task_id = task_id.to_string();
        self.call(move |client, access_token, device_id| {
            client.query_task(access_token, device_id, &task_id)
        })
    }
}

fn share_file(entry: &ShareEntry) -> ShareFile {
    ShareFile {
        fid: entry.fid.clone(),
        name: entry.name.clone(),
        size: entry.size,
        dir: entry.dir,
        token: entry.token.clone(),
    }
}

/// 目录嵌套的最大层数与最多发出的列目录请求数，防止巨大的分享拖垮一次转存。
const MAX_DIR_DEPTH: usize = 3;
const MAX_DIR_LISTINGS: usize = 20;

/// 顶层没有目标集时，逐层进入子目录查找，返回命中的文件。
fn find_in_directories<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    session: &mut Session<'_, T, C, K, L>,
    pwd_id: &str,
    stoken: &str,
    top: &[ShareEntry],
    season: u32,
    episode: Option<u32>,
    wanted: &[String],
) -> Result<Vec<ShareEntry>, QuarkError> {
    let mut level: Vec<ShareEntry> = top.iter().filter(|entry| entry.dir).cloned().collect();
    let mut listings = 0;

    for _ in 0..MAX_DIR_DEPTH {
        let mut next = Vec::new();
        for dir in &level {
            if listings >= MAX_DIR_LISTINGS {
                return Ok(Vec::new());
            }
            listings += 1;

            let entries = list_share_dir(session, pwd_id, stoken, &dir.fid)?;
            let found: Vec<ShareEntry> = if episode.is_some() || !wanted.is_empty() {
                select(&entries, season, episode, wanted)
                    .into_iter()
                    .filter(|entry| !entry.dir)
                    .collect()
            } else {
                entries
                    .iter()
                    .filter(|entry| !entry.dir && is_video(&entry.name))
                    .cloned()
                    .collect()
            };
            if !found.is_empty() {
                return Ok(found);
            }
            next.extend(entries.into_iter().filter(|entry| entry.dir));
        }
        level = next;
    }
    Ok(Vec::new())
}

fn list_share_dir<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    session: &mut Session<'_, T, C, K, L>,
    pwd_id: &str,
    stoken: &str,
    pdir_fid: &str,
) -> Result<Vec<ShareEntry>, QuarkError> {
    let mut entries = Vec::new();
    for page in 1..=10 {
        let files = session.share_page(pwd_id, stoken, pdir_fid, page)?;
        let count = files.len();
        entries.extend(files.into_iter().map(ShareEntry::from_share_file));
        if count < 50 {
            break;
        }
    }
    Ok(entries)
}

/// 查找或创建目录，返回 fid。
fn resolve_dir<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    session: &mut Session<'_, T, C, K, L>,
    parent_fid: &str,
    name: &str,
) -> Result<(String, String), QuarkError> {
    for entry in session.list_dir(parent_fid)? {
        if entry.dir && entry.name == name {
            return Ok((entry.fid, name.to_string()));
        }
    }
    let fid = session.create_dir(parent_fid, name)?;
    Ok((fid, name.to_string()))
}

/// 已经在中转目录里的文件名。重复保存会在网盘里堆出「xxx(1).mp4」。
fn existing_names<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    session: &mut Session<'_, T, C, K, L>,
    parent_fid: &str,
) -> Result<Vec<String>, QuarkError> {
    Ok(session
        .list_dir(parent_fid)?
        .into_iter()
        .filter(|entry| !entry.dir)
        .map(|entry| entry.name)
        .collect())
}

/// 转存任务的最大查询次数。扩展里没有 sleep，每次查询自身的网络耗时就是间隔，
/// 任务通常在几秒内结束，所以给足次数而不是只查 3 次。
const MAX_TASK_POLLS: usize = 40;

/// 轮询转存任务直到完成或失败。单次临时网络错误不立刻放弃。
fn wait_task<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    session: &mut Session<'_, T, C, K, L>,
    task_id: &str,
) -> Result<(), QuarkError> {
    let mut consecutive_failures = 0;
    for _ in 0..MAX_TASK_POLLS {
        match session.query_task(task_id) {
            Ok((TaskState::Done, _)) => return Ok(()),
            Ok((TaskState::Failed, _)) => {
                return Err(QuarkError::failed(
                    "等待转存任务",
                    format!("夸克转存任务失败(task_id={task_id})"),
                ));
            }
            Ok((TaskState::Running, _)) => consecutive_failures = 0,
            Err(error) if error.is_temporary() => {
                consecutive_failures += 1;
                if consecutive_failures >= 3 {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
    }
    Err(QuarkError::failed(
        "等待转存任务",
        "夸克转存任务超时未完成，请稍后在网盘中确认",
    ))
}

fn requested_episodes(params: &Value) -> Vec<u32> {
    if let Some(list) = params.get("episodes").and_then(Value::as_array) {
        let episodes: Vec<u32> = list
            .iter()
            .filter_map(Value::as_u64)
            .map(|number| number as u32)
            .collect();
        if !episodes.is_empty() {
            return episodes;
        }
    }
    params
        .get("episode")
        .and_then(Value::as_u64)
        .map(|number| number as u32)
        .into_iter()
        .collect()
}

/// 用一组宿主能力执行转存，返回网盘内路径。测试通过它注入模拟 HTTP。
pub fn transfer_with<T: Transport, C: Clock, K: KeyValue, L: LockHost>(
    transport: &T,
    clock: &C,
    store: &K,
    lock: &L,
    request: TransferRequest,
) -> Result<Vec<String>, QuarkError> {
    log_info(&format!(
        "transfer-quark:转存 {} 第 {} 季，集数:{:?}",
        request.title, request.season, request.episodes
    ));

    let (pwd_id, passcode) = parse_share(&request.share_url)
        .map_err(|message| QuarkError::failed("解析分享链接", message))?;
    let mut session = Session::open(transport, clock, store, lock)?;

    let mut first = session.share_detail(&pwd_id, &passcode, 1)?;
    let stoken = first.stoken.clone();
    let mut share: Vec<ShareEntry> = first
        .files
        .drain(..)
        .map(ShareEntry::from_share_file)
        .collect();
    for page in 2..=10 {
        if !share.len().is_multiple_of(200) {
            break;
        }
        let next = session.share_detail(&pwd_id, &passcode, page)?;
        let count = next.files.len();
        share.extend(next.files.into_iter().map(ShareEntry::from_share_file));
        if count < 200 {
            break;
        }
    }
    if share.is_empty() {
        return Err(QuarkError::failed(
            "读取分享详情",
            "夸克分享内没有文件（分享可能已失效或被取消）",
        ));
    }
    log_info(&format!("transfer-quark:分享内 {} 个条目", share.len()));

    let mut selection = if request.episodes.is_empty() {
        select(&share, request.season, None, &request.files)
    } else if request.episodes.len() == 1 {
        select(
            &share,
            request.season,
            Some(request.episodes[0]),
            &request.files,
        )
    } else {
        select_episodes(&share, request.season, &request.episodes)
    };
    if selection.is_empty() {
        for episode in &request.episodes {
            selection.extend(find_in_directories(
                &mut session,
                &pwd_id,
                &stoken,
                &share,
                request.season,
                Some(*episode),
                &request.files,
            )?);
        }
    }
    if selection.is_empty() && request.episodes.is_empty() {
        selection = find_in_directories(
            &mut session,
            &pwd_id,
            &stoken,
            &share,
            request.season,
            None,
            &request.files,
        )?;
    }
    if selection.is_empty() {
        return Err(if request.episodes.is_empty() {
            QuarkError::failed("选择文件", "没有可转存的文件")
        } else {
            QuarkError::failed(
                "选择文件",
                format!("分享内没有第 {:?} 集，已放弃转存", request.episodes),
            )
        });
    }
    let missing: Vec<u32> = request
        .episodes
        .iter()
        .copied()
        .filter(|episode| {
            !selection.iter().any(|file| {
                matches_target(&file.name, request.season, *episode)
                    || request.files.contains(&file.name)
            })
        })
        .collect();
    if !missing.is_empty() && missing.len() == request.episodes.len() {
        return Err(QuarkError::failed(
            "选择文件",
            format!("分享内没有第 {missing:?} 集，已放弃转存"),
        ));
    }
    if !missing.is_empty() {
        log_warn(&format!(
            "transfer-quark:分享里缺第 {missing:?} 集，其余集继续转存"
        ));
    }

    // 中转目录：staging 根（用 dest fid 或查找/创建 guyu-staging）→ 分类 → 剧名。
    // dest 是一个 fid，返回给下载端的路径必须用它在网盘里的真实名字和层级，
    // 不能假定它叫 "staging"，否则 OpenList 会按不存在的路径去列目录。
    let (stage_fid, stage_path) = if request.dest.is_empty() {
        resolve_dir(&mut session, "0", "guyu-staging")?
    } else {
        (request.dest.clone(), session.dir_path(&request.dest)?)
    };
    let (category_fid, category) = resolve_dir(
        &mut session,
        &stage_fid,
        category_name(&request.kind, &request.categories),
    )?;
    let (title_fid, _) = resolve_dir(&mut session, &category_fid, &request.title)?;

    let existing = existing_names(&mut session, &title_fid)?;
    let pending: Vec<ShareEntry> = selection
        .iter()
        .filter(|entry| entry.dir || !existing.contains(&entry.name))
        .cloned()
        .collect();
    let task_id = if pending.is_empty() {
        log_info("transfer-quark:目标文件已在网盘中转目录，跳过保存");
        String::new()
    } else {
        match session.save_as(&pwd_id, &stoken, &title_fid, &pending) {
            Ok(task_id) => {
                wait_task(&mut session, &task_id)?;
                task_id
            }
            // 提交结果未知（超时/连接中断）时不能直接重试：先看远端目录里目标文件
            // 是否已经出现。已出现说明请求其实生效了，按成功处理，避免重复转存。
            Err(error) if error.is_temporary() => {
                log_warn(&format!(
                    "transfer-quark:转存提交结果未知（{error}），先核对远端目录"
                ));
                let existing = existing_names(&mut session, &title_fid)?;
                let landed = pending
                    .iter()
                    .all(|entry| entry.dir || existing.contains(&entry.name));
                if landed {
                    log_info("transfer-quark:远端已出现目标文件，按转存成功处理");
                    String::new()
                } else {
                    return Err(error);
                }
            }
            Err(error) => return Err(error),
        }
    };

    let paths: Vec<String> = selection
        .iter()
        .map(|entry| format!("/{stage_path}/{category}/{}/{}", request.title, entry.name))
        .collect();
    log_info(&format!(
        "transfer-quark:转存完成 {} 个条目，目录 {title_fid}，任务 {task_id}",
        paths.len()
    ));
    Ok(paths)
}

impl guyu::Extension for Component {
    fn new() -> Self {
        Self
    }

    fn run(&mut self, input: StepInput, ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Choice(chosen) = input else {
            return Ok(StepResult::Failed("transfer-quark 只接受 choice".into()));
        };
        let config: Value = serde_json::from_str(&ctx.config_json).unwrap_or(Value::Null);
        let dest = config
            .get("QUARK_STAGE_FID")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let params: Value = serde_json::from_str(&chosen.query.params).unwrap_or(Value::Null);
        let title = params
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or(&chosen.candidate.title)
            .to_string();
        let kind = match chosen.query.kind {
            MediaKind::Movie => "movie",
            MediaKind::Series => "series",
        }
        .to_string();
        let categories: Vec<String> = chosen
            .query
            .categories
            .iter()
            .map(|category| match category {
                Category::Animation => "animation",
                Category::Variety => "variety",
            })
            .map(str::to_owned)
            .collect();
        let mut episodes = requested_episodes(&params);
        if episodes.is_empty() {
            episodes = ctx.episodes.clone();
        }
        if episodes.is_empty() {
            episodes.extend(chosen.query.episode);
        }

        let request = TransferRequest {
            share_url: chosen.candidate.share_url,
            title,
            season: chosen.query.season.unwrap_or(1),
            files: chosen.candidate.files,
            episodes,
            kind,
            categories,
            dest,
        };
        match transfer_with(&WasmHost, &WasmHost, &WasmHost, &WasmHost, request) {
            Ok(paths) => {
                let files = paths
                    .into_iter()
                    .map(|path| CloudFile {
                        id: path.clone(),
                        name: path,
                        size: None,
                    })
                    .collect();
                Ok(StepResult::Done(StepOutput::RemoteFiles(files)))
            }
            Err(error) => {
                let mut message = error.to_string();
                if error.is_temporary() {
                    message.push_str("（临时网络错误，凭据仍然保留，稍后重试即可）");
                }
                log_warn(&format!("transfer-quark:转存失败:{message}"));
                Ok(StepResult::Failed(message))
            }
        }
    }

    fn act(&mut self, name: String, _ctx: CallContext) -> Result<String, String> {
        let client = QuarkClient::new(&WasmHost, &WasmHost);
        match name.as_str() {
            "auth-start" => {
                let url = start_auth(&client, &WasmHost, &WasmHost)
                    .map_err(|error| error.to_string())?;
                Ok(format!(
                    "请在浏览器打开以下地址完成授权：\n{url}\n\n在浏览器确认后，回到扩展页面点击「完成授权」。"
                ))
            }
            "auth-finish" => {
                finish_auth(&client, &WasmHost, &WasmHost)
                    .map_err(|error| error.to_string())?;
                Ok("授权完成，夸克凭据已保存在扩展内。".to_string())
            }
            "auth-status" => match auth_status(&WasmHost).map_err(|error| error.to_string())? {
                AuthStatus::Authorized => Ok("已授权，可以直接开始转存。".to_string()),
                AuthStatus::Pending => Ok(
                    "等待浏览器确认。确认后请点击「完成授权」；如果授权页已关闭，请重新点击「开始授权」。"
                        .to_string(),
                ),
                AuthStatus::NotAuthorized => {
                    Ok("未授权。请点击「开始授权」，在浏览器中确认后点击「完成授权」。".to_string())
                }
            },
            other => Err(format!("transfer-quark 不支持操作 {other}")),
        }
    }
}

guyu::register_extension!(Component);

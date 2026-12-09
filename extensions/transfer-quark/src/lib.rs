//! transfer-quark：夸克网盘 Cookie 转存扩展（HTTP API，无进程依赖）。
//!
//! 流程：解析分享链接 → sharepage/token 拿 stoken → 列出分享文件（分页）
//! → 选择目标文件/目录（按集号匹配）→ 解析/创建中转目录（staging/分类/剧名）
//! → sharepage/save 转存 → 轮询 task 状态 → 返回网盘内路径。
//!
//! 凭证：kv env/QUARK_COOKIE（Chrome 登录 pan.quark.cn 后 F12 复制完整 Cookie）。
//! 接口域名 drive-h.quark.cn 已在 manifest http_allowlist 内。

wit_bindgen::generate!({ path: "../../wit", world: "extension" });

use guyu::abi::types::{Candidate, CloudFile, StepOutput};

use guyu::abi::{http, kv, log};
use serde_json::{Value, json};

const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const API: &str = "https://drive-h.quark.cn";

/// 分享条目
#[derive(Clone, Debug)]
pub struct ShareEntry {
    pub fid: String,
    pub name: String,
    pub size: u64,
    pub dir: bool,
    pub token: String,
}

impl ShareEntry {
    fn from_value(v: &Value) -> Option<Self> {
        let fid = v.get("fid")?.as_str()?.to_string();
        let name = v
            .get("file_name")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string();
        let size = v.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
        let dir = v.get("dir").and_then(|d| d.as_bool()).unwrap_or(false);
        let token = v
            .get("share_fid_token")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string();
        Some(Self {
            fid,
            name,
            size,
            dir,
            token,
        })
    }
}

struct Component;

/// 简化集号识别（支持 S01E201、EP201、第201集、201.mkv；返回累计集号）
pub fn episode_number(name: &str) -> Option<u32> {
    let stem = std::path::Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
        .to_ascii_lowercase();
    if stem.contains("sample")
        || stem.contains("trailer")
        || stem.contains("预告")
        || stem.contains("花絮")
    {
        return None;
    }
    // S01E201
    if let Some(pos) = stem.find("s01e") {
        let rest = &stem[pos + 4..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            if n > 0 {
                return Some(n);
            }
        }
    }
    // EP201
    if let Some(pos) = stem.find("ep") {
        let rest = &stem[pos + 2..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            if n > 0 && n != 1080 && n != 2160 {
                return Some(n);
            }
        }
    }
    // 第201集/话
    if let Some(pos) = stem.find('第') {
        let rest = &stem[pos + '第'.len_utf8()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u32>() {
            if n > 0 {
                return Some(n);
            }
        }
    }
    // 201.mkv(裸数字开头)
    let digits: String = stem.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits
        .parse::<u32>()
        .ok()
        .filter(|n| *n > 0 && *n != 1080 && *n != 2160)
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

fn encode_query(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

/// 夸克网页端接口必带 `pr=ucpro&fr=pc`，缺了会被当成未知客户端。
fn with_client_params(url: &str) -> String {
    let separator = if url.contains('?') { '&' } else { '?' };
    format!("{url}{separator}pr=ucpro&fr=pc")
}

/// 发 JSON 请求（带夸克 Cookie）
fn http_json(method: &str, url: &str, cookie: &str, body: Option<Value>) -> Result<Value, String> {
    let url = &with_client_params(url);
    let mut headers = vec![
        ("Content-Type".to_string(), "application/json".to_string()),
        ("Referer".to_string(), "https://pan.quark.cn/".to_string()),
        ("Origin".to_string(), "https://pan.quark.cn".to_string()),
        ("User-Agent".to_string(), UA.to_string()),
    ];
    if !cookie.is_empty() {
        headers.push(("Cookie".to_string(), cookie.to_string()));
    }
    let req = http::HttpRequest {
        method: method.to_string(),
        url: url.to_string(),
        headers,
        body: body.map(|b| serde_json::to_vec(&b).unwrap_or_default()),
        timeout_ms: Some(30_000),
    };
    let resp = http::fetch(&req).map_err(|e| format!("HTTP 请求失败:{e:?}"))?;
    if resp.status != 200 {
        // 401/403 基本都是登录态失效：分享接口本身匿名可用，带过期 Cookie 才会被风控拒绝。
        let hint = if resp.status == 401 || resp.status == 403 {
            "（Cookie 可能已过期，请重新登录 pan.quark.cn 更新 QUARK_COOKIE）"
        } else {
            ""
        };
        return Err(format!("夸克接口 HTTP {}{hint}:{}", resp.status, url));
    }
    let v: Value =
        serde_json::from_slice(&resp.body).map_err(|e| format!("夸克响应解析失败:{e}"))?;
    // 业务状态:status 或 code 为 0/200 表示成功
    let status_ok = v
        .get("status")
        .and_then(|s| s.as_i64())
        .map(|s| s == 0 || s == 200)
        .unwrap_or(true);
    let code = v.get("code").and_then(|c| c.as_i64()).unwrap_or(0);
    if !status_ok || code == -1408 || code == 401 {
        return Err(format!(
            "夸克接口拒绝(code={code}):{}(Cookie 可能已过期)",
            v.get("message")
                .or(v.get("msg"))
                .and_then(|m| m.as_str())
                .unwrap_or("")
        ));
    }
    if v.get("status").and_then(|s| s.as_i64()) == Some(500) || code != 0 && code != 200 {
        // 有的接口成功时 code 为 0、status 为 200;share/detail 常返回 status 200 + data
        if code != 0 && v.get("data").is_none() {
            return Err(format!("夸克接口错误(code={code})"));
        }
    }
    Ok(v)
}

fn get_data<'a>(v: &'a Value) -> &'a Value {
    v.get("data").unwrap_or(v)
}

/// 拿分享 token
fn share_token(cookie: &str, pwd_id: &str, passcode: &str) -> Result<String, String> {
    let v = http_json(
        "POST",
        &format!("{API}/1/clouddrive/share/sharepage/token"),
        cookie,
        Some(json!({ "pwd_id": pwd_id, "passcode": passcode })),
    )?;
    get_data(&v)
        .get("stoken")
        .and_then(|s| s.as_str())
        .map(str::to_string)
        .ok_or_else(|| "夸克未返回分享 token(分享可能已失效)".to_string())
}

/// 列出分享文件(分页)
fn list_share(
    cookie: &str,
    pwd_id: &str,
    stoken: &str,
    pdir_fid: &str,
) -> Result<Vec<ShareEntry>, String> {
    let mut out = Vec::new();
    let stoken_query = encode_query(stoken);
    for page in 1..=10u32 {
        let url = format!(
            "{API}/1/clouddrive/share/sharepage/detail?pwd_id={pwd_id}&stoken={stoken_query}&pdir_fid={pdir_fid}&force=0&_page={page}&_size=50&_fetch_banner=0&_fetch_share=0&_fetch_total=0&sort=file_type:asc,updated_at:desc"
        );
        let v = http_json("GET", &url, cookie, None)?;
        let data = get_data(&v);
        let list = data
            .get("list")
            .or_else(|| data.get("files"))
            .and_then(|l| l.as_array());
        let Some(list) = list else { break };
        if list.is_empty() {
            break;
        }
        for item in list {
            if let Some(e) = ShareEntry::from_value(item) {
                out.push(e);
            }
        }
        if list.len() < 50 {
            break;
        }
    }
    Ok(out)
}

/// 网盘目录:列出子项
fn list_dir(cookie: &str, pdir_fid: &str) -> Result<Vec<(String, String, bool)>, String> {
    let url = format!(
        "{API}/1/clouddrive/file/sort?pdir_fid={pdir_fid}&_page=1&_size=200&_fetch_total=false&_sort=file_type:asc,updated_at:desc"
    );
    let v = http_json("GET", &url, cookie, None)?;
    let data = get_data(&v);
    let mut out = Vec::new();
    if let Some(list) = data.get("list").and_then(|l| l.as_array()) {
        for item in list {
            let fid = item
                .get("fid")
                .and_then(|f| f.as_str())
                .unwrap_or_default()
                .to_string();
            let name = item
                .get("file_name")
                .and_then(|n| n.as_str())
                .unwrap_or_default()
                .to_string();
            let dir = item.get("dir").and_then(|d| d.as_bool()).unwrap_or(false);
            if !fid.is_empty() {
                out.push((fid, name, dir));
            }
        }
    }
    Ok(out)
}

/// 查找或创建目录,返回 (fid, 目录名)
fn resolve_dir(cookie: &str, parent_fid: &str, name: &str) -> Result<(String, String), String> {
    for (fid, existing, dir) in list_dir(cookie, parent_fid)? {
        if dir && existing == name {
            return Ok((fid, name.to_string()));
        }
    }
    let v = http_json(
        "POST",
        &format!("{API}/1/clouddrive/file"),
        cookie,
        Some(json!({
            "pdir_fid": parent_fid,
            "file_name": name,
            "dir_path": "",
            "dir_init_lock": false
        })),
    )?;
    let fid = get_data(&v)
        .get("fid")
        .and_then(|f| f.as_str())
        .filter(|f| !f.is_empty() && *f != "0")
        .map(str::to_string)
        .ok_or_else(|| format!("夸克创建目录 {name} 失败"))?;
    Ok((fid, name.to_string()))
}

pub fn category_name(kind: &str) -> &'static str {
    match kind {
        "movie" => "电影",
        "anime" => "动画",
        _ => "电视剧",
    }
}

/// 选择要转存的条目。
///
/// 指定了集号时只会返回对应的文件，找不到就返回空：宁可失败，也不整夹转存，
/// 否则一个不含目标集的分享会把几十 GB 的无关内容存进用户网盘。
pub fn select(share: &[ShareEntry], episode: Option<u32>, wanted: &[String]) -> Vec<ShareEntry> {
    let Some(ep) = episode else {
        return share.to_vec();
    };

    if !wanted.is_empty() {
        for f in share.iter().filter(|e| !e.dir) {
            if wanted.iter().any(|w| w == &f.name) {
                return vec![f.clone()];
            }
        }
    }

    let mut best: Option<&ShareEntry> = None;
    for f in share.iter().filter(|e| !e.dir && is_video(&e.name)) {
        if episode_number(&f.name) == Some(ep) {
            best = match best {
                Some(b) if f.size <= b.size => Some(b),
                _ => Some(f),
            };
        }
    }
    best.cloned().into_iter().collect()
}

/// 一次选中多集。每一集沿用 [`select`] 的规则，结果按请求顺序拼接，同一文件不重复。
pub fn select_episodes(share: &[ShareEntry], episodes: &[u32]) -> Vec<ShareEntry> {
    let mut picked = Vec::new();
    for episode in episodes {
        for file in select(share, Some(*episode), &[]) {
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

/// 目录嵌套的最大层数与最多发出的列目录请求数，防止巨大的分享拖垮一次转存。
const MAX_DIR_DEPTH: usize = 3;
const MAX_DIR_LISTINGS: usize = 20;

/// 顶层没有目标集时，逐层进入子目录查找，返回命中的文件。
fn find_in_directories(
    cookie: &str,
    pwd_id: &str,
    stoken: &str,
    top: &[ShareEntry],
    episode: u32,
) -> Result<Vec<ShareEntry>, String> {
    let mut level: Vec<ShareEntry> = top.iter().filter(|e| e.dir).cloned().collect();
    let mut listings = 0;

    for _ in 0..MAX_DIR_DEPTH {
        let mut next = Vec::new();
        for dir in &level {
            if listings >= MAX_DIR_LISTINGS {
                return Ok(Vec::new());
            }
            listings += 1;

            let entries = list_share(cookie, pwd_id, stoken, &dir.fid)?;
            let found = select(&entries, Some(episode), &[]);
            if !found.is_empty() {
                return Ok(found);
            }
            next.extend(entries.into_iter().filter(|e| e.dir));
        }
        level = next;
    }
    Ok(Vec::new())
}

/// 转存
fn save(
    cookie: &str,
    pwd_id: &str,
    stoken: &str,
    entries: &[ShareEntry],
    to_pdir_fid: &str,
) -> Result<String, String> {
    let fid_list: Vec<String> = entries.iter().map(|e| e.fid.clone()).collect();
    let token_list: Vec<String> = entries.iter().map(|e| e.token.clone()).collect();
    let v = http_json(
        "POST",
        &format!("{API}/1/clouddrive/share/sharepage/save"),
        cookie,
        Some(json!({
            "fid_list": fid_list,
            "fid_token_list": token_list,
            "to_pdir_fid": to_pdir_fid,
            "pwd_id": pwd_id,
            "stoken": stoken,
            "pdir_fid": "0",
            "scene": "link"
        })),
    )?;
    get_data(&v)
        .get("task_id")
        .and_then(|t| t.as_str())
        .map(str::to_string)
        .ok_or_else(|| "夸克转存未返回 task_id".to_string())
}

/// 转存任务的最大查询次数。扩展里没有 sleep，每次查询自身的网络耗时就是间隔，
/// 任务通常在几秒内结束，所以给足次数而不是只查 3 次。
const MAX_TASK_POLLS: usize = 40;

/// 轮询转存任务直到完成或失败。
fn wait_task(cookie: &str, task_id: &str) -> Result<(), String> {
    for attempt in 0..MAX_TASK_POLLS {
        let url = format!("{API}/1/clouddrive/task?task_id={task_id}&retry_index={attempt}");
        let v = http_json("GET", &url, cookie, None)?;
        let status = get_data(&v)
            .get("status")
            .and_then(|s| s.as_i64())
            .unwrap_or(-1);
        match status {
            2 => return Ok(()),
            3 => return Err(format!("夸克转存任务失败(task_id={task_id})")),
            _ if attempt + 1 == MAX_TASK_POLLS => return Err("夸克转存任务超时未完成".to_string()),
            _ => {}
        }
    }
    Err("夸克转存任务未确认".to_string())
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

fn transfer(c: Candidate, dest: String, params: String) -> Result<Vec<String>, String> {
    let cookie = kv::get("env/QUARK_COOKIE")
        .filter(|v| !v.is_empty())
        .ok_or("未配置 QUARK_COOKIE(夸克登录 Cookie)")?;
    let params_v: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
    let episodes = requested_episodes(&params_v);
    let title = params_v
        .get("title")
        .and_then(|t| t.as_str())
        .unwrap_or(&c.title)
        .to_string();
    let kind = params_v
        .get("kind")
        .and_then(|k| k.as_str())
        .unwrap_or("tv")
        .to_string();

    log::info(&format!(
        "transfer-quark:转存 {} 集数:{:?} → {}",
        title, episodes, c.share_url
    ));

    let (pwd_id, passcode) = parse_share(&c.share_url)?;
    let stoken = share_token(&cookie, &pwd_id, &passcode)?;
    let share = list_share(&cookie, &pwd_id, &stoken, "0")?;
    if share.is_empty() {
        return Err("夸克分享内没有文件(分享可能已失效或被取消)".into());
    }
    log::info(&format!("transfer-quark:分享内 {} 个条目", share.len()));

    let mut selection = if episodes.is_empty() {
        select(&share, None, &c.files)
    } else if episodes.len() == 1 {
        select(&share, Some(episodes[0]), &c.files)
    } else {
        select_episodes(&share, &episodes)
    };
    if selection.is_empty() {
        for episode in &episodes {
            selection.extend(find_in_directories(
                &cookie, &pwd_id, &stoken, &share, *episode,
            )?);
        }
    }
    if selection.is_empty() {
        return Err(if episodes.is_empty() {
            "没有可转存的文件".to_string()
        } else {
            format!("分享内没有第 {episodes:?} 集，已放弃转存")
        });
    }
    let missing: Vec<u32> = episodes
        .iter()
        .copied()
        .filter(|episode| {
            !selection
                .iter()
                .any(|file| episode_number(&file.name) == Some(*episode))
        })
        .collect();
    if !missing.is_empty() && missing.len() == episodes.len() {
        return Err(format!("分享内没有第 {missing:?} 集，已放弃转存"));
    }
    if !missing.is_empty() {
        log::warn(&format!(
            "transfer-quark:分享里缺第 {missing:?} 集，其余集继续转存"
        ));
    }

    // 中转目录:staging 根(用 dest fid 或查找/创建 guyu-staging)→ 分类 → 剧名
    let (stage_fid, stage_name) = if !dest.is_empty() {
        (dest.clone(), "staging".to_string())
    } else {
        resolve_dir(&cookie, "0", "guyu-staging")?
    };
    let (category_fid, category) = resolve_dir(&cookie, &stage_fid, category_name(&kind))?;
    let (title_fid, _) = resolve_dir(&cookie, &category_fid, &title)?;

    // 目标文件已经在中转目录里就不再保存：重复保存会在网盘里堆出「xxx(1).mp4」，白占空间。
    let existing: Vec<String> = list_dir(&cookie, &title_fid)?
        .into_iter()
        .filter(|(_, _, dir)| !dir)
        .map(|(_, name, _)| name)
        .collect();
    let pending: Vec<ShareEntry> = selection
        .iter()
        .filter(|e| e.dir || !existing.contains(&e.name))
        .cloned()
        .collect();
    let task_id = if pending.is_empty() {
        log::info("transfer-quark:目标文件已在网盘中转目录，跳过保存");
        String::new()
    } else {
        let task_id = save(&cookie, &pwd_id, &stoken, &pending, &title_fid)?;
        wait_task(&cookie, &task_id)?;
        task_id
    };

    let paths: Vec<String> = selection
        .iter()
        .map(|e| format!("/{stage_name}/{category}/{title}/{}", e.name))
        .collect();
    log::info(&format!(
        "transfer-quark:转存完成 {} 个条目，目录 {title_fid}，任务 {task_id}",
        paths.len()
    ));
    Ok(paths)
}

impl Guest for Component {
    fn run(input: StepInput, ctx: CallContext) -> Result<StepResult, String> {
        let StepInput::Choice(chosen) = input else {
            return Ok(StepResult::Failed("transfer-quark 只接受 choice".into()));
        };
        let config: serde_json::Value =
            serde_json::from_str(&ctx.config_json).unwrap_or(serde_json::Value::Null);
        let dest = config
            .get("QUARK_STAGE_FID")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .to_string();
        match transfer(chosen.candidate, dest, chosen.query.params) {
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
            Err(message) => Ok(StepResult::Failed(message)),
        }
    }

    fn act(name: String, _ctx: CallContext) -> Result<String, String> {
        Err(format!("transfer-quark 没有动作 {name}"))
    }
}

export!(Component);

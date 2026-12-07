//! transfer-quark：夸克网盘 Cookie 转存插件（HTTP API，无进程依赖）。
//!
//! 流程：解析分享链接 → sharepage/token 拿 stoken → 列出分享文件（分页）
//! → 选择目标文件/目录（按集号匹配）→ 解析/创建中转目录（staging/分类/剧名）
//! → sharepage/save 转存 → 轮询 task 状态 → 返回网盘内路径。
//!
//! 凭证：kv env/QUARK_COOKIE（Chrome 登录 pan.quark.cn 后 F12 复制完整 Cookie）。
//! 接口域名 drive-h.quark.cn 已在 manifest http_allowlist 内。

wit_bindgen::generate!({ path: "../../wit", world: "transfer-plugin" });

use media_bot::abi::{http, kv, log};
use serde_json::{Value, json};

const UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
const API: &str = "https://drive-h.quark.cn";

/// 分享条目
#[derive(Clone, Debug)]
struct ShareEntry {
    fid: String,
    name: String,
    size: u64,
    dir: bool,
    token: String,
}

impl ShareEntry {
    fn from_value(v: &Value) -> Option<Self> {
        let fid = v.get("fid")?.as_str()?.to_string();
        let name = v.get("file_name").and_then(|s| s.as_str()).unwrap_or_default().to_string();
        let size = v.get("size").and_then(|s| s.as_u64()).unwrap_or(0);
        let dir = v.get("dir").and_then(|d| d.as_bool()).unwrap_or(false);
        let token = v
            .get("share_fid_token")
            .and_then(|s| s.as_str())
            .unwrap_or_default()
            .to_string();
        Some(Self { fid, name, size, dir, token })
    }
}

struct Component;

/// 简化集号识别（支持 S01E201、EP201、第201集、201.mkv；返回累计集号）
fn episode_number(name: &str) -> Option<u32> {
    let stem = std::path::Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(name)
        .to_ascii_lowercase();
    if stem.contains("sample") || stem.contains("trailer") || stem.contains("预告") || stem.contains("花絮") {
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
    digits.parse::<u32>().ok().filter(|n| *n > 0 && *n != 1080 && *n != 2160)
}

fn is_video(name: &str) -> bool {
    let ext = std::path::Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    matches!(ext.as_str(), "mkv" | "mp4" | "m4v" | "avi" | "mov" | "ts" | "m2ts" | "webm")
}

/// 解析夸克分享链接 → (share_id, passcode)
fn parse_share(url: &str) -> Result<(String, String), String> {
    let url = url.trim();
    let after_scheme = url.split("://").nth(1).ok_or("分享链接格式错误")?;
    let path_and_query = after_scheme.split('/').nth(1).ok_or("分享链接格式错误")?;
    let (path, query) = match path_and_query.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (path_and_query, None),
    };
    let id = path
        .strip_prefix("s/")
        .or_else(|| path.strip_prefix("s%2F"))
        .ok_or("不是夸克分享链接(需要 https://pan.quark.cn/s/xxx)")?;
    let id = id.trim_end_matches(['/', ')', ']', '。', '，', '>']);
    if id.is_empty() {
        return Err("分享链接缺少分享 id".into());
    }
    let mut pwd = String::new();
    if let Some(q) = query {
        for part in q.split('&') {
            if let Some(v) = part.strip_prefix("pwd=") {
                pwd = v.to_string();
            }
        }
    }
    Ok((id.to_string(), pwd))
}

/// 发 JSON 请求（带夸克 Cookie）
fn http_json(method: &str, url: &str, cookie: &str, body: Option<Value>) -> Result<Value, String> {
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
        return Err(format!("夸克接口 HTTP {}:{}", resp.status, url));
    }
    let v: Value = serde_json::from_slice(&resp.body).map_err(|e| format!("夸克响应解析失败:{e}"))?;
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
            v.get("message").or(v.get("msg")).and_then(|m| m.as_str()).unwrap_or("")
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
        &format!("{API}/1/cloudfile/share/sharepage/token"),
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
fn list_share(cookie: &str, pwd_id: &str, stoken: &str) -> Result<Vec<ShareEntry>, String> {
    let mut out = Vec::new();
    for page in 1..=10u32 {
        let url = format!(
            "{API}/1/cloudfile/share/sharepage/detail?pwd_id={pwd_id}&stoken={stoken}&pdir_fid=0&force=0&_page={page}&_size=50&_fetch_banner=0&_fetch_share=0&_fetch_total=0&sort=file_type:asc,updated_at:desc"
        );
        let v = http_json("GET", &url, cookie, None)?;
        let data = get_data(&v);
        let list = data.get("list").or_else(|| data.get("files")).and_then(|l| l.as_array());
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
    if out.is_empty() {
        return Err("夸克分享内没有文件(分享可能已失效或被取消)".into());
    }
    Ok(out)
}

/// 网盘目录:列出子项
fn list_dir(cookie: &str, pdir_fid: &str) -> Result<Vec<(String, String, bool)>, String> {
    let url = format!(
        "{API}/1/cloudfile/file/list?pdir_fid={pdir_fid}&_page=1&_size=200&_sort=file_type:asc,updated_at:desc"
    );
    let v = http_json("GET", &url, cookie, None)?;
    let data = get_data(&v);
    let mut out = Vec::new();
    if let Some(list) = data.get("list").and_then(|l| l.as_array()) {
        for item in list {
            let fid = item.get("fid").and_then(|f| f.as_str()).unwrap_or_default().to_string();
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
        &format!("{API}/1/cloudfile/file"),
        cookie,
        Some(json!({ "pdir_fid": parent_fid, "file_name": name, "dir": true })),
    )?;
    let fid = get_data(&v)
        .get("fid")
        .and_then(|f| f.as_str())
        .filter(|f| !f.is_empty() && *f != "0")
        .map(str::to_string)
        .ok_or_else(|| format!("夸克创建目录 {name} 失败"))?;
    Ok((fid, name.to_string()))
}

fn category_name(kind: &str) -> &'static str {
    match kind {
        "movie" => "电影",
        "anime" => "动画",
        _ => "电视剧",
    }
}

/// 选择要转存的条目
fn select(share: &[ShareEntry], episode: Option<u32>, wanted: &[String]) -> Vec<ShareEntry> {
    // 指定集:优先文件级匹配
    if let Some(ep) = episode {
        if !wanted.is_empty() {
            for f in share.iter().filter(|e| !e.dir) {
                if wanted.iter().any(|w| w == &f.name) {
                    return vec![f.clone()];
                }
            }
        }
        // 按集号找文件
        let mut best: Option<&ShareEntry> = None;
        for f in share.iter().filter(|e| !e.dir && is_video(&e.name)) {
            if episode_number(&f.name) == Some(ep) {
                best = match best {
                    Some(b) if f.size <= b.size => Some(b),
                    _ => Some(f),
                };
            }
        }
        if let Some(f) = best {
            return vec![f.clone()];
        }
        // 打包目录:转存第一个目录
        if let Some(d) = share.iter().find(|e| e.dir) {
            return vec![d.clone()];
        }
    }
    // 未指定集:转存整个分享(文件 + 顶层目录)
    share.to_vec()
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
        &format!("{API}/1/cloudfile/share/sharepage/save"),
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

/// 轮询转存任务(秒传,通常立即完成;连查 3 次)
fn wait_task(cookie: &str, task_id: &str) -> Result<(), String> {
    for attempt in 0..3 {
        let url = format!("{API}/1/cloudfile/task?task_id={task_id}&retry_index=0");
        let v = http_json("GET", &url, cookie, None)?;
        let status = get_data(&v).get("status").and_then(|s| s.as_i64()).unwrap_or(-1);
        match status {
            2 => return Ok(()),
            3 => return Err(format!("夸克转存任务失败(task_id={task_id})")),
            _ if attempt == 2 => return Err("夸克转存任务超时未完成".to_string()),
            _ => {}
        }
    }
    Err("夸克转存任务未确认".to_string())
}

impl Guest for Component {
    fn transfer(c: Candidate, dest: String, params: String) -> Result<TransferResult, String> {
        let cookie = kv::get("env/QUARK_COOKIE")
            .filter(|v| !v.is_empty())
            .ok_or("未配置 QUARK_COOKIE(夸克登录 Cookie)")?;
        let params_v: Value = serde_json::from_str(&params).unwrap_or(Value::Null);
        let episode = params_v.get("episode").and_then(|e| e.as_u64()).map(|e| e as u32);
        let title = params_v
            .get("title")
            .and_then(|t| t.as_str())
            .unwrap_or(&c.title)
            .to_string();
        let kind = params_v.get("kind").and_then(|k| k.as_str()).unwrap_or("tv").to_string();

        log::info(&format!(
            "transfer-quark:转存 {} 集数:{:?} → {}",
            title, episode, c.share_url
        ));

        let (pwd_id, passcode) = parse_share(&c.share_url)?;
        let stoken = share_token(&cookie, &pwd_id, &passcode)?;
        let share = list_share(&cookie, &pwd_id, &stoken)?;
        log::info(&format!("transfer-quark:分享内 {} 个条目", share.len()));

        // 中转目录:staging 根(用 dest fid 或查找/创建 media-bot-staging)→ 分类 → 剧名
        let (stage_fid, stage_name) = if !dest.is_empty() {
            (dest.clone(), "staging".to_string())
        } else {
            resolve_dir(&cookie, "0", "media-bot-staging")?
        };
        let (category_fid, category) = resolve_dir(&cookie, &stage_fid, category_name(&kind))?;
        let (title_fid, _) = resolve_dir(&cookie, &category_fid, &title)?;

        let selection = select(&share, episode, &c.files);
        if selection.is_empty() {
            return Err("没有可转存的文件".into());
        }
        let task_id = save(&cookie, &pwd_id, &stoken, &selection, &title_fid)?;
        wait_task(&cookie, &task_id)?;

        let paths: Vec<String> = selection
            .iter()
            .map(|e| format!("/{stage_name}/{category}/{title}/{}", e.name))
            .collect();
        log::info(&format!("transfer-quark:转存完成 {} 个条目", paths.len()));
        Ok(TransferResult {
            paths,
            meta: json!({
                "stage_fid": stage_fid,
                "title_fid": title_fid,
                "task_id": task_id,
            })
            .to_string(),
        })
    }
}

export!(Component);

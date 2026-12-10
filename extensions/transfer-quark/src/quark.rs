//! 夸克开放接口的 HTTP 协议层。
//!
//! 全部请求走 `https://open-api-drive.quark.cn`，使用官方 1.0.26 的第三方 agent
//! 客户端身份签名：`x-pan-token = sha256("METHOD&path&毫秒时间戳&sign_key")`。
//! 授权接口、网盘接口、任务轮询都在这里，扩展其余部分不直接拼 HTTP。

use std::fmt;

use guyu::abi::http::{HttpError, HttpRequest};
use guyu_extension_api as guyu;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::host::{Clock, Transport};

/// 官方 1.0.26 使用的第三方 agent 客户端身份。它不是用户凭据，随客户端分发。
const CLIENT_ID: &str = "third_party_agent";
const SIGN_KEY: &str = "cf134812e2de4032bd1cb7c3727e84b3";
const SCOPE: &str = "clouddrive.base clouddrive.netdisk";
const AGENT_ID: &str = "guyu";
const WORK_DIR: &str = "guyu";
const DEVICE_NAME: &str = "Guyu";
pub const API_BASE: &str = "https://open-api-drive.quark.cn";
/// 分享详情由夸克网盘 Web 接口提供，官方 SDK 会把 `/open/v1/share/detail` 代理到这里。
pub const PAN_BASE: &str = "https://drive-pc.quark.cn";

const REQUEST_TIMEOUT_MS: u32 = 30_000;

/// 一次协议错误的性质，决定调用方是续期、重试还是要求重新授权。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// access token 过期，换新后重试同一请求。
    AccessTokenExpired,
    /// refresh token 或授权本身失效，必须重新授权。
    Unauthorized,
    /// 网络、限流或服务端临时故障，保留凭据稍后重试。
    Temporary,
    /// 请求或响应不符合协议，按失败处理。
    Failed,
}

/// 带阶段和业务码的协议错误。消息已脱敏，可以展示给用户。
#[derive(Debug, Clone)]
pub struct QuarkError {
    pub kind: ErrorKind,
    pub code: Option<i64>,
    pub stage: &'static str,
    pub message: String,
}

impl QuarkError {
    pub fn failed(stage: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Failed,
            code: None,
            stage,
            message: message.into(),
        }
    }

    fn with_code(stage: &'static str, kind: ErrorKind, code: i64, message: String) -> Self {
        Self {
            kind,
            code: Some(code),
            stage,
            message,
        }
    }

    pub fn unauthorized(stage: &'static str, message: impl Into<String>) -> Self {
        Self {
            kind: ErrorKind::Unauthorized,
            code: None,
            stage,
            message: message.into(),
        }
    }

    pub fn is_temporary(&self) -> bool {
        self.kind == ErrorKind::Temporary
    }
}

impl fmt::Display for QuarkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.code, self.kind) {
            (Some(code), ErrorKind::Unauthorized) => write!(
                formatter,
                "{}失败（errno={code}），授权已失效，请重新授权：{}",
                self.stage, self.message
            ),
            (Some(code), _) => write!(
                formatter,
                "{}失败（errno={code}）：{}",
                self.stage, self.message
            ),
            (None, _) => write!(formatter, "{}失败：{}", self.stage, self.message),
        }
    }
}

/// 授权页信息。
pub struct AuthorizePage {
    pub url: String,
    pub page_code: String,
    pub server_device_id: String,
}

/// 授权码换取结果。
#[derive(Debug, Clone, Deserialize)]
pub struct TokenBundle {
    #[serde(default)]
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: String,
    #[serde(default)]
    pub access_token_expires_at: Option<Value>,
    #[serde(default)]
    pub refresh_token_expires_at: Option<Value>,
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub user_id: String,
}

/// 分享里的一个条目。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareFile {
    pub fid: String,
    pub name: String,
    pub size: u64,
    pub dir: bool,
    pub token: String,
}

/// 分享详情：stoken 与当前页的文件。
pub struct ShareDetail {
    pub stoken: String,
    pub files: Vec<ShareFile>,
}

/// 网盘目录条目。
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub fid: String,
    pub name: String,
    pub dir: bool,
}

/// 转存任务终态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Running,
    Done,
    Failed,
}

/// 带签名的夸克 HTTP 客户端。
pub struct QuarkClient<'a, T: Transport, C: Clock> {
    transport: &'a T,
    clock: &'a C,
}

impl<'a, T: Transport, C: Clock> QuarkClient<'a, T, C> {
    pub fn new(transport: &'a T, clock: &'a C) -> Self {
        Self { transport, clock }
    }

    /// 当前 Unix 毫秒时间，供需要时间熵的调用方使用。
    pub fn now_ms(&self) -> u64 {
        self.clock.now_ms()
    }

    /// 请求授权页，返回待打开的 URL 和服务端下发的一次性 page code。
    pub fn authorize_page(&self, client_device_id: &str) -> Result<AuthorizePage, QuarkError> {
        let body = json!({
            "client_device_id": client_device_id,
            "device_name": DEVICE_NAME,
            "agent_id": AGENT_ID,
            "client_id": CLIENT_ID,
            "work_dir": WORK_DIR,
            "is_cloud_agent": "false",
            "is_unsure_agent": "false",
        });
        let value = self.send(
            "POST",
            "/agent/v1/get_authorize_page_url",
            &[],
            Some(&body),
            None,
            "获取授权页",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("获取授权页", "服务端未返回授权页数据"))?;
        let url = data
            .get("authorize_page_url")
            .and_then(Value::as_str)
            .filter(|url| !url.is_empty())
            .ok_or_else(|| QuarkError::failed("获取授权页", "服务端未返回授权 URL"))?;
        let page_code = data
            .get("page_code")
            .and_then(Value::as_str)
            .filter(|code| !code.is_empty())
            .ok_or_else(|| QuarkError::failed("获取授权页", "服务端未返回 page_code"))?;
        let server_device_id = data
            .get("device_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        Ok(AuthorizePage {
            url: expand_authorize_url(url, &server_device_id, client_device_id),
            page_code: page_code.to_string(),
            server_device_id,
        })
    }

    /// 用 page code 查询一次性授权码。用户还没在浏览器确认时返回 `Ok(None)`。
    pub fn poll_auth_code(&self, page_code: &str) -> Result<Option<String>, QuarkError> {
        let value = self.send(
            "GET",
            "/agent/v1/oauth/get_aac_by_pagecode",
            &[("page_code", page_code.to_string())],
            None,
            None,
            "查询授权码",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("查询授权码", "服务端未返回授权状态"))?;
        let status = data.get("status").and_then(Value::as_str).unwrap_or("");
        let code = data
            .get("agent_auth_code")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match status {
            "success" if !code.is_empty() => Ok(Some(code.to_string())),
            "expired" => Err(QuarkError::unauthorized(
                "查询授权码",
                "授权页已过期，请重新开始授权",
            )),
            _ => Ok(None),
        }
    }

    /// 用一次性授权码换 access token、refresh token 和服务端设备标识。
    pub fn exchange_auth_code(
        &self,
        auth_code: &str,
        client_device_id: &str,
    ) -> Result<TokenBundle, QuarkError> {
        let value = self.send(
            "GET",
            "/agent/v1/oauth/agent_auth_code",
            &[
                ("agent_auth_code", auth_code.to_string()),
                ("client_device_id", client_device_id.to_string()),
                ("device_name", DEVICE_NAME.to_string()),
                ("agent_id", AGENT_ID.to_string()),
                ("work_dir", WORK_DIR.to_string()),
            ],
            None,
            None,
            "换取授权凭据",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("换取授权凭据", "服务端未返回凭据数据"))?;
        let status = data.get("status").and_then(Value::as_str).unwrap_or("");
        if status == "expired" {
            return Err(QuarkError::unauthorized(
                "换取授权凭据",
                "授权码已过期，请重新开始授权",
            ));
        }
        if status == "second_confirmed" {
            return Err(QuarkError::unauthorized(
                "换取授权凭据",
                "该账号已在另一台设备授权，请先重新开始授权",
            ));
        }
        let bundle = parse_token_bundle(data)?;
        if bundle.access_token.is_empty() {
            return Err(QuarkError::unauthorized(
                "换取授权凭据",
                "授权码尚未确认，或服务端未返回 access token",
            ));
        }
        if bundle.refresh_token.is_empty() {
            return Err(QuarkError::failed(
                "换取授权凭据",
                "服务端未返回 refresh token",
            ));
        }
        Ok(bundle)
    }

    /// 用 refresh token 轮换一整套凭据。
    pub fn rotate(
        &self,
        refresh_token: &str,
        device_id: &str,
        access_token: Option<&str>,
    ) -> Result<TokenBundle, QuarkError> {
        let body = json!({
            "refresh_token": refresh_token,
            "device_id": device_id,
        });
        let value = self.send(
            "POST",
            "/agent/v1/oauth/access_token/rotate",
            &[],
            Some(&body),
            access_token,
            "轮换凭据",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("轮换凭据", "服务端未返回新的凭据"))?;
        let bundle = parse_token_bundle(data)?;
        if bundle.access_token.is_empty() || bundle.refresh_token.is_empty() {
            return Err(QuarkError::unauthorized(
                "轮换凭据",
                "服务端未返回完整的新凭据，请重新授权",
            ));
        }
        Ok(bundle)
    }

    /// 分享详情（第一页也用来获取 stoken）。
    pub fn share_detail(
        &self,
        access_token: &str,
        device_id: &str,
        pwd_id: &str,
        passcode: &str,
        page: usize,
    ) -> Result<ShareDetail, QuarkError> {
        let body = json!({
            "pwd_id": pwd_id,
            "passcode": passcode,
            "page": page,
            "size": 200,
            "force": 0,
        });
        let value = self.send_pan(
            "POST",
            "/1/clouddrive/share/sharepage/v2/detail",
            &[
                ("access_token", access_token.to_string()),
                ("device_id", device_id.to_string()),
                ("pr", "ucpro".to_string()),
                ("fr", "third".to_string()),
            ],
            Some(&body),
            Some(access_token),
            "读取分享详情",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("读取分享详情", "服务端未返回分享数据"))?;
        let stoken = data
            .get("token_info")
            .and_then(|info| info.get("stoken"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if stoken.is_empty() && page == 1 {
            return Err(QuarkError::failed(
                "读取分享详情",
                "分享详情里没有 stoken，分享可能已失效",
            ));
        }
        let files = parse_share_files(data.get("detail_info").and_then(|info| info.get("list")));
        Ok(ShareDetail { stoken, files })
    }

    /// 分享内子目录的文件列表。
    pub fn share_page(
        &self,
        access_token: &str,
        device_id: &str,
        pwd_id: &str,
        stoken: &str,
        pdir_fid: &str,
        page: usize,
    ) -> Result<Vec<ShareFile>, QuarkError> {
        let value = self.send_pan(
            "GET",
            "/1/clouddrive/share/sharepage/detail",
            &[
                ("access_token", access_token.to_string()),
                ("device_id", device_id.to_string()),
                ("pwd_id", pwd_id.to_string()),
                ("stoken", stoken.to_string()),
                ("pdir_fid", pdir_fid.to_string()),
                ("_page", page.to_string()),
                ("_size", "50".to_string()),
                ("_fetch_total", "0".to_string()),
                ("_fetch_share", "0".to_string()),
                ("pr", "ucpro".to_string()),
                ("fr", "third".to_string()),
            ],
            None,
            Some(access_token),
            "读取分享目录",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("读取分享目录", "服务端未返回目录数据"))?;
        Ok(parse_share_files(data.get("list")))
    }

    /// 读取单个目录/文件的基础信息。
    pub fn file_info(
        &self,
        access_token: &str,
        device_id: &str,
        fid: &str,
    ) -> Result<(String, String), QuarkError> {
        let value = self.send(
            "GET",
            "/open/v1/file/info",
            &[
                ("access_token", access_token.to_string()),
                ("device_id", device_id.to_string()),
                ("fid", fid.to_string()),
            ],
            None,
            Some(access_token),
            "读取网盘目录信息",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("读取网盘目录信息", "服务端未返回目录信息"))?;
        let name = data
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let parent_fid = data
            .get("parent_fid")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if name.is_empty() {
            return Err(QuarkError::failed(
                "读取网盘目录信息",
                format!("目录 {fid} 没有文件名"),
            ));
        }
        Ok((name, parent_fid))
    }

    /// 从根目录到 `fid` 的挂载路径（不含开头的 `/`）。
    pub fn directory_path(
        &self,
        access_token: &str,
        device_id: &str,
        fid: &str,
    ) -> Result<String, QuarkError> {
        const MAX_DEPTH: usize = 16;

        let mut segments = Vec::new();
        let mut current = fid.to_string();
        for _ in 0..MAX_DEPTH {
            let (name, parent_fid) = self.file_info(access_token, device_id, &current)?;
            segments.push(name);
            if parent_fid.is_empty() || parent_fid == "0" {
                segments.reverse();
                return Ok(segments.join("/"));
            }
            current = parent_fid;
        }
        Err(QuarkError::failed(
            "读取网盘目录路径",
            "目录层级过深或存在循环，请检查中转目录 ID",
        ))
    }

    /// 列网盘目录。`parent_fid` 为 `0` 表示根目录。
    pub fn list_dir(
        &self,
        access_token: &str,
        device_id: &str,
        parent_fid: &str,
    ) -> Result<Vec<DirEntry>, QuarkError> {
        let mut entries = Vec::new();
        let mut cursor = String::new();
        for _ in 0..10 {
            let mut body = json!({
                "parent_fid": parent_fid,
                "sort": "updated_at:desc",
                "size": 100,
            });
            if !cursor.is_empty() {
                body["query_cursor"] = Value::String(cursor.clone());
            }
            let value = self.send(
                "POST",
                "/open/v1/file/list",
                &[
                    ("access_token", access_token.to_string()),
                    ("device_id", device_id.to_string()),
                ],
                Some(&body),
                Some(access_token),
                "读取网盘目录",
            )?;
            let data = get_data(&value)
                .ok_or_else(|| QuarkError::failed("读取网盘目录", "服务端未返回目录数据"))?;
            if let Some(list) = data.get("file_list").and_then(Value::as_array) {
                for item in list {
                    let fid = item
                        .get("fid")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    if fid.is_empty() {
                        continue;
                    }
                    entries.push(DirEntry {
                        fid,
                        name: item
                            .get("file_name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string(),
                        dir: item.get("dir").and_then(Value::as_bool).unwrap_or(false),
                    });
                }
            }
            let last_page = data
                .get("last_page")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            cursor = data
                .get("query_cursor")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            if last_page || cursor.is_empty() {
                break;
            }
        }
        Ok(entries)
    }

    /// 创建目录，返回新目录 fid。
    pub fn create_dir(
        &self,
        access_token: &str,
        device_id: &str,
        parent_fid: &str,
        name: &str,
    ) -> Result<String, QuarkError> {
        let body = json!({
            "dir_path": name,
            "pdir_fid": parent_fid,
        });
        let value = self.send(
            "POST",
            "/open/v1/dir",
            &[
                ("access_token", access_token.to_string()),
                ("device_id", device_id.to_string()),
            ],
            Some(&body),
            Some(access_token),
            "创建网盘目录",
        )?;
        get_data(&value)
            .and_then(|data| data.get("fid"))
            .and_then(Value::as_str)
            .filter(|fid| !fid.is_empty() && *fid != "0")
            .map(str::to_string)
            .ok_or_else(|| {
                QuarkError::failed("创建网盘目录", format!("服务端未返回目录 {name} 的 fid"))
            })
    }

    /// 提交指定文件的转存任务，返回 task_id。
    pub fn save_as(
        &self,
        access_token: &str,
        device_id: &str,
        pwd_id: &str,
        stoken: &str,
        to_pdir_fid: &str,
        files: &[ShareFile],
    ) -> Result<String, QuarkError> {
        let fid_list: Vec<&str> = files.iter().map(|file| file.fid.as_str()).collect();
        let tokens: Option<Vec<&str>> = files
            .iter()
            .map(|file| (!file.token.is_empty()).then_some(file.token.as_str()))
            .collect();
        let mut body = json!({
            "pwd_id": pwd_id,
            "stoken": stoken,
            "to_pdir_fid": to_pdir_fid,
            "fid_list": fid_list,
        });
        if let Some(tokens) = tokens {
            body["fid_token_list"] = json!(tokens);
        }
        let value = self.send(
            "POST",
            "/open/v1/share/saveas",
            &[
                ("access_token", access_token.to_string()),
                ("device_id", device_id.to_string()),
            ],
            Some(&body),
            Some(access_token),
            "提交转存任务",
        )?;
        get_data(&value)
            .and_then(|data| data.get("task_id"))
            .and_then(Value::as_str)
            .filter(|task_id| !task_id.is_empty())
            .map(str::to_string)
            .ok_or_else(|| QuarkError::failed("提交转存任务", "服务端未返回 task_id"))
    }

    /// 查询任务终态。未结束返回 [`TaskState::Running`]。
    pub fn query_task(
        &self,
        access_token: &str,
        device_id: &str,
        task_id: &str,
    ) -> Result<(TaskState, Option<Value>), QuarkError> {
        let body = json!({ "task_id": task_id });
        let value = self.send(
            "POST",
            "/open/v1/task/query",
            &[
                ("access_token", access_token.to_string()),
                ("device_id", device_id.to_string()),
            ],
            Some(&body),
            Some(access_token),
            "查询转存任务",
        )?;
        let data = get_data(&value)
            .ok_or_else(|| QuarkError::failed("查询转存任务", "服务端未返回任务数据"))?;
        let status = data.get("status").and_then(Value::as_i64).unwrap_or(-1);
        let state = match status {
            2 => TaskState::Done,
            3 | 4 => TaskState::Failed,
            _ => TaskState::Running,
        };
        Ok((state, data.get("save_as").cloned()))
    }

    /// 网盘 Web 接口（分享详情）不签名，凭 Authorization 访问。
    #[allow(clippy::too_many_arguments)]
    fn send_pan(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        access_token: Option<&str>,
        stage: &'static str,
    ) -> Result<Value, QuarkError> {
        self.send_to(
            PAN_BASE,
            false,
            method,
            path,
            query,
            body,
            access_token,
            stage,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn send(
        &self,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        access_token: Option<&str>,
        stage: &'static str,
    ) -> Result<Value, QuarkError> {
        self.send_to(
            API_BASE,
            true,
            method,
            path,
            query,
            body,
            access_token,
            stage,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn send_to(
        &self,
        base: &str,
        signed: bool,
        method: &str,
        path: &str,
        query: &[(&str, String)],
        body: Option<&Value>,
        access_token: Option<&str>,
        stage: &'static str,
    ) -> Result<Value, QuarkError> {
        let now_ms = self.clock.now_ms();
        let mut url = url::Url::parse(&format!("{base}{path}"))
            .map_err(|error| QuarkError::failed(stage, format!("接口地址无效：{error}")))?;
        {
            let mut pairs = url.query_pairs_mut();
            pairs.append_pair("req_id", &request_id(now_ms));
            for (key, value) in query {
                pairs.append_pair(key, value);
            }
        }

        let mut headers = vec![
            ("Content-Type".to_string(), "application/json".to_string()),
            ("Accept".to_string(), "application/json".to_string()),
            ("X-Agent-ID".to_string(), AGENT_ID.to_string()),
        ];
        if signed {
            headers.push(("x-pan-client-id".to_string(), CLIENT_ID.to_string()));
            headers.push(("x-pan-tm".to_string(), now_ms.to_string()));
            headers.push(("x-pan-token".to_string(), signature(method, path, now_ms)));
        }
        if let Some(token) = access_token {
            headers.push(("Authorization".to_string(), format!("Bearer {token}")));
        }
        let request = HttpRequest {
            method: method.to_string(),
            url: url.to_string(),
            headers,
            body: body
                .map(serde_json::to_vec)
                .transpose()
                .map_err(|error| QuarkError::failed(stage, format!("请求体序列化失败：{error}")))?,
            timeout_ms: Some(REQUEST_TIMEOUT_MS),
        };
        let response = self.transport.fetch(request).map_err(|error| match error {
            HttpError::Timeout => QuarkError::with_code(
                stage,
                ErrorKind::Temporary,
                0,
                "请求超时，请稍后重试".to_string(),
            ),
            HttpError::Denied(reason) => QuarkError::failed(stage, format!("域名未授权：{reason}")),
            HttpError::Transport(_) => QuarkError::with_code(
                stage,
                ErrorKind::Temporary,
                0,
                "网络连接失败，请稍后重试".to_string(),
            ),
        })?;
        let payload: Value = serde_json::from_slice(&response.body).map_err(|_| {
            QuarkError::failed(
                stage,
                format!("服务端返回 HTTP {}，响应不是 JSON", response.status),
            )
        })?;
        interpret_response(stage, response.status, &payload)
    }
}

/// 把服务端返回的授权页补成可直接交给浏览器的完整地址。
fn expand_authorize_url(raw: &str, server_device_id: &str, client_device_id: &str) -> String {
    let Ok(mut url) = url::Url::parse(raw) else {
        return raw.to_string();
    };
    let replaced = [
        "client_id",
        "scope",
        "device_id",
        "client_device_id",
        "device_name",
        "agent_id",
    ];
    let existing: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(key, _)| !replaced.contains(&key.as_ref()))
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect();
    {
        let mut pairs = url.query_pairs_mut();
        pairs.clear();
        for (key, value) in &existing {
            pairs.append_pair(key, value);
        }
        pairs.append_pair("client_id", CLIENT_ID);
        pairs.append_pair("scope", SCOPE);
        if !server_device_id.is_empty() {
            pairs.append_pair("device_id", server_device_id);
        }
        pairs.append_pair("client_device_id", client_device_id);
        pairs.append_pair("device_name", DEVICE_NAME);
        pairs.append_pair("agent_id", AGENT_ID);
        if !existing.iter().any(|(key, _)| key == "redirect_uri") {
            pairs.append_pair("redirect_uri", "");
        }
    }
    url.to_string()
}

fn request_id(now_ms: u64) -> String {
    format!("{now_ms}{:04}", fastrand::u32(0..10_000))
}

fn signature(method: &str, path: &str, now_ms: u64) -> String {
    use sha2::{Digest, Sha256};

    let mut hasher = Sha256::new();
    hasher.update(format!(
        "{}&{}&{}&{}",
        method.to_uppercase(),
        path,
        now_ms,
        SIGN_KEY
    ));
    hex::encode(hasher.finalize())
}

fn get_data(value: &Value) -> Option<&Value> {
    value.get("data").filter(|data| data.is_object())
}

fn parse_share_files(value: Option<&Value>) -> Vec<ShareFile> {
    let Some(list) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let fid = item.get("fid").and_then(Value::as_str)?;
            if fid.is_empty() {
                return None;
            }
            Some(ShareFile {
                fid: fid.to_string(),
                name: item
                    .get("file_name")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                size: item.get("size").and_then(Value::as_u64).unwrap_or(0),
                dir: item.get("dir").and_then(Value::as_bool).unwrap_or(false),
                token: item
                    .get("share_fid_token")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            })
        })
        .collect()
}

fn parse_token_bundle(data: &Value) -> Result<TokenBundle, QuarkError> {
    serde_json::from_value(data.clone())
        .map_err(|error| QuarkError::failed("解析授权凭据", format!("凭据字段格式异常：{error}")))
}

/// 判断响应是否成功，并把业务错误码映射为调用方要采取的动作。
fn interpret_response(
    stage: &'static str,
    http_status: u16,
    payload: &Value,
) -> Result<Value, QuarkError> {
    let status = payload.get("status").and_then(Value::as_i64);
    let pan_style = status.is_some_and(|status| status >= 100) && payload.get("code").is_some();
    let errno = payload.get("errno").and_then(Value::as_i64).unwrap_or(0);
    let code = payload.get("code").and_then(Value::as_i64).unwrap_or(0);
    let business_code = if pan_style {
        code
    } else if errno != 0 {
        errno
    } else if status.is_some_and(|status| status != 0) {
        status.unwrap_or(0)
    } else {
        code
    };
    let has_error_message = payload.get("error_info").is_some()
        || payload.get("agent_msg").is_some()
        || payload.get("message").is_some()
        || payload.get("msg").is_some();
    let success = if pan_style {
        (200..300).contains(&http_status) && business_code == 0
    } else {
        (200..300).contains(&http_status)
            && business_code == 0
            && (status == Some(0)
                || (status.is_none() && payload.get("data").is_some())
                || (status.is_none() && !has_error_message && payload.get("data").is_none()))
    };
    if success {
        return Ok(payload.clone());
    }

    let message = redact(
        payload
            .get("error_info")
            .or_else(|| payload.get("agent_msg"))
            .or_else(|| payload.get("message"))
            .or_else(|| payload.get("msg"))
            .and_then(Value::as_str)
            .unwrap_or("服务端未返回错误信息"),
    );
    let code = if business_code != 0 {
        business_code
    } else {
        i64::from(http_status)
    };
    if business_code == 11001 {
        return Err(QuarkError::with_code(
            stage,
            ErrorKind::AccessTokenExpired,
            code,
            message,
        ));
    }
    // 只有 401 才算授权问题。网盘接口对「分享者封禁」「链接受限」也用 403，
    // 那属于分享不可用，不能让用户白白重新授权。
    if http_status == 401 {
        return Err(QuarkError::with_code(
            stage,
            ErrorKind::Unauthorized,
            code,
            message,
        ));
    }
    if matches!(business_code, -1408 | 11000 | 11017 | 12001 | 12002) {
        return Err(QuarkError::with_code(
            stage,
            ErrorKind::Unauthorized,
            code,
            message,
        ));
    }
    if http_status == 429 || http_status >= 500 {
        return Err(QuarkError::with_code(
            stage,
            ErrorKind::Temporary,
            code,
            message,
        ));
    }
    Err(QuarkError::with_code(
        stage,
        ErrorKind::Failed,
        code,
        message,
    ))
}

/// 去掉错误消息里可能出现的 URL、查询参数和 Bearer 令牌。
fn redact(message: &str) -> String {
    let mut result = message
        .replace('\n', " ")
        .split_whitespace()
        .map(|part| {
            if part.starts_with("http://") || part.starts_with("https://") {
                "[链接已隐藏]"
            } else {
                part
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    for key in [
        "access_token",
        "refresh_token",
        "page_code",
        "agent_auth_code",
        "authorization",
    ] {
        result = mask_query_value(&result, key);
    }
    result.chars().take(300).collect()
}

/// 把 `key=value` 或 `"key":"value"` 里的值替换成占位符。
fn mask_query_value(input: &str, key: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut rest = input;
    let patterns = [format!("{key}="), format!("\"{key}\":")];
    loop {
        let next = patterns
            .iter()
            .filter_map(|pattern| {
                rest.find(pattern.as_str())
                    .map(|index| (index, pattern.len()))
            })
            .min_by_key(|(index, _)| *index);
        let Some((index, length)) = next else {
            output.push_str(rest);
            break;
        };
        output.push_str(&rest[..index]);
        output.push_str(&rest[index..index + length]);
        output.push_str("[已隐藏]");
        let value = &rest[index + length..];
        let end = value
            .find(|character: char| {
                character.is_whitespace()
                    || character == '&'
                    || character == ','
                    || character == '}'
            })
            .unwrap_or(value.len());
        rest = &value[end..];
    }
    output
}

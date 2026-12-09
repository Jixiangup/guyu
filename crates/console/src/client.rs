//! Guyu 控制台共用的 HTTP 客户端与 API 视图。

use std::{collections::BTreeMap, fmt, pin::Pin, time::Duration};

use eventsource_stream::{EventStreamError, Eventsource};
use futures_util::{Stream, StreamExt};
use reqwest::{Method, RequestBuilder, Response, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value};
#[cfg(not(target_arch = "wasm32"))]
use url::Host;
use url::Url;

pub use guyu_core::{
    Candidate, ExtensionDeclaration, Grant, InstallResult, MediaKind, Profile, RunStatus,
    StoreExtension, TaskEvent,
};

const TASKS_PATH: &str = "/api/v1/tasks";
const EVENTS_PATH: &str = "/api/v1/events/stream";
const EXTENSIONS_PATH: &str = "/api/v1/extensions";
const STORE_EXTENSIONS_PATH: &str = "/api/v1/store-extensions";
const PROFILE_PATH: &str = "/api/v1/profile";
const CONFIG_PATH: &str = "/api/v1/config";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const STORE_LIST_TIMEOUT: Duration = Duration::from_secs(75);
const STORE_INSTALL_TIMEOUT: Duration = Duration::from_secs(210);
#[cfg(not(target_arch = "wasm32"))]
const SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 2 * 1024 * 1024;

/// 单条任务资源中控制台列表和候选确认使用的字段。
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct TaskRow {
    /// 宿主分配的任务 ID。
    pub id: String,
    /// 任务标题。
    pub title: String,
    /// 指定的单集集号。
    pub episode: Option<u32>,
    /// 任务包含的集号。没有指定集号时宿主可省略此字段。
    #[serde(default)]
    pub episodes: Vec<u32>,
    /// 宿主判定的媒体类型。
    pub kind: MediaKind,
    /// 宿主汇总的任务状态。
    pub status: RunStatus,
    /// 宿主报告的百分比，范围为 0 到 100。
    pub progress: u8,
    /// 宿主提供的任务说明。
    pub message: Option<String>,
    /// 当前可选择的资源候选。宿主在没有候选时省略此字段。
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    /// 已确认候选的 ID。
    pub chosen: Option<String>,
    /// 任务错误原因。
    pub error: Option<String>,
    /// 当前步骤的扩展名称。
    pub step: Option<String>,
    /// 当前步骤的显示名称。
    pub step_label: Option<String>,
    /// 创建时间，Unix epoch 毫秒。
    pub created_at: i64,
    /// 最近更新时间，Unix epoch 毫秒。
    pub updated_at: i64,
}

impl TaskRow {
    /// 按任务 ID 合并状态事件。忽略其他任务和时间更早的事件，返回是否应用。
    /// 同毫秒的事件以连接内的到达顺序应用。
    pub fn apply_event(&mut self, event: &TaskEvent) -> bool {
        if self.id != event.task_id || event.at < self.updated_at {
            return false;
        }
        self.status = event.status;
        self.progress = event.progress;
        self.updated_at = event.at;
        self.message.clone_from(&event.message);
        self.candidates.clone_from(&event.candidates);
        self.chosen.clone_from(&event.chosen);
        self.error.clone_from(&event.error);
        self.step.clone_from(&event.step);
        self.step_label.clone_from(&event.step_label);
        true
    }
}

/// Guyu API 的游标分页结果。
#[derive(Debug, Deserialize)]
pub struct Page<T> {
    /// 本页资源。
    pub items: Vec<T>,
    /// 服务端实际应用的页大小上限。
    pub limit: usize,
    /// 当前页面的游标。第一页为 `None`。
    pub cursor: Option<String>,
    /// 下一页的游标。最后一页为 `None`。
    pub next_cursor: Option<String>,
}

/// 扩展的非秘密生效值和秘密字段的设置状态。
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct ExtensionConfigStatus {
    /// 非秘密的生效值，按声明的字段名索引。
    pub values: Map<String, Value>,
    /// 秘密字段是否已设置，包含来自默认或兼容配置来源的生效状态。
    pub configured_secrets: BTreeMap<String, bool>,
}

/// 以扩展声明的能力 ID 为键，保存对应的批准记录。
pub type ExtensionGrants = BTreeMap<String, Grant>;

/// 宿主全局配置的各个来源。值可能包含凭据，只供受认证的配置流程使用。
#[derive(Clone, Deserialize)]
pub struct ConfigView {
    /// 数据库中保存的值。
    pub stored: BTreeMap<String, String>,
    /// 真实环境变量提供的覆盖值。
    pub env_overrides: BTreeMap<String, String>,
    /// 内置默认值。
    pub defaults: BTreeMap<String, String>,
}

#[derive(Serialize)]
struct ConfigPatch<'a> {
    values: &'a BTreeMap<String, String>,
}

#[derive(Serialize)]
struct InstallRequest<'a> {
    version: &'a str,
}

#[derive(Deserialize)]
struct ActionResult {
    result: String,
}

#[derive(Serialize)]
struct CreateTask<'a> {
    title: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    episode: Option<u32>,
}

/// Guyu API 错误对象。反向代理返回其他错误格式时，仍可读取 HTTP 状态码。
#[derive(Debug, Deserialize)]
pub struct ApiError {
    /// 稳定的错误代码。
    pub code: String,
    /// 宿主给出的错误说明。
    pub message: String,
    /// 宿主给出的字段级错误。
    pub details: Option<serde_json::Value>,
    /// 可用于查询服务端日志的请求 ID。
    pub trace_id: Option<String>,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ApiError,
}

/// 连接、HTTP 响应和事件流的失败原因。
#[derive(Debug)]
pub enum ClientError {
    /// 地址不符合当前平台的连接策略。
    InvalidUrl,
    /// Bearer 密钥为空或不能作为请求头发送。
    InvalidApiKey,
    /// 幂等键不符合宿主的请求头约束。
    InvalidIdempotencyKey,
    /// 任务 ID 为空或不能作为单个接口路径段。
    InvalidTaskId,
    /// 候选 ID 为空或不能作为单个接口路径段。
    InvalidCandidateId,
    /// 扩展 ID 为空或不能作为单个接口路径段。
    InvalidExtensionId,
    /// 动作 ID 为空或不能作为单个接口路径段。
    InvalidActionId,
    /// HTTP 客户端或工作线程初始化失败。
    Setup(String),
    /// 网络或 TLS 请求失败。
    Transport(reqwest::Error),
    /// 宿主或反向代理返回非成功状态。
    Http {
        /// HTTP 状态码。
        status: u16,
        /// 响应中的 Guyu 错误对象。
        error: Option<ApiError>,
        /// `Retry-After` 声明的等待秒数。
        retry_after: Option<u64>,
    },
    /// 成功响应不符合接口契约。
    InvalidResponse(String),
    /// SSE 流中有损坏或超限的事件。
    InvalidEvent(String),
    /// 等待任务事件流握手或心跳超时。
    StreamTimeout,
    /// SSE 流结束。重新订阅会收到宿主的新快照。
    StreamClosed,
}

impl fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidUrl => {
                #[cfg(not(target_arch = "wasm32"))]
                return formatter.write_str("请输入 HTTPS 服务器地址，本机回环地址可使用 HTTP");
                #[cfg(target_arch = "wasm32")]
                return formatter.write_str("浏览器控制台只能连接当前页面的 HTTP 或 HTTPS 来源");
            }
            Self::InvalidApiKey => formatter.write_str("API Key 不能为空且须为可见 ASCII 字符"),
            Self::InvalidIdempotencyKey => {
                formatter.write_str("幂等键须由 1 到 255 个可见 ASCII 字符组成")
            }
            Self::InvalidTaskId => formatter.write_str("任务 ID 无法用作请求路径"),
            Self::InvalidCandidateId => formatter.write_str("候选 ID 无法用作请求路径"),
            Self::InvalidExtensionId => formatter.write_str("扩展 ID 无法用作请求路径"),
            Self::InvalidActionId => formatter.write_str("扩展动作 ID 无法用作请求路径"),
            Self::Setup(error) => write!(formatter, "无法启动 Guyu 客户端：{error}"),
            Self::Transport(error) if error.is_timeout() => {
                formatter.write_str("请求 Guyu 超时，请检查连接后重试")
            }
            Self::Transport(error) => write!(formatter, "连接 Guyu 失败：{error}"),
            Self::Http { status, error, .. } => {
                write!(formatter, "Guyu 返回 HTTP {status}")?;
                if let Some(error) = error {
                    write!(formatter, "：{}", error.message)?;
                    if let Some(trace_id) = &error.trace_id {
                        write!(formatter, "（请求 ID {trace_id}）")?;
                    }
                }
                Ok(())
            }
            Self::InvalidResponse(error) => write!(formatter, "无法读取 Guyu 响应：{error}"),
            Self::InvalidEvent(error) => write!(formatter, "无法读取 Guyu 任务事件：{error}"),
            Self::StreamTimeout => formatter.write_str("连接 Guyu 任务事件流超时"),
            Self::StreamClosed => formatter.write_str("Guyu 任务事件连接已断开"),
        }
    }
}

impl std::error::Error for ClientError {}

/// 已配置目标地址和 Bearer 认证的客户端。克隆会复用 HTTP 连接配置。
#[derive(Clone)]
pub struct Client {
    server_url: Url,
    http: reqwest::Client,
    authorization: header::HeaderValue,
}

impl Client {
    /// 创建客户端并在内存中保留 API Key。`server_url` 须是无路径的 HTTP 来源。
    /// 桌面允许本机回环的 HTTP 和 HTTPS 地址，浏览器须传入当前页面的来源。
    ///
    /// # Errors
    /// 地址、密钥不合法或 HTTP 客户端初始化失败时返回错误。
    pub fn new(server_url: &str, api_key: &str) -> Result<Self, ClientError> {
        let server_url = server_origin(server_url)?;
        if api_key.is_empty() || !api_key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ClientError::InvalidApiKey);
        }
        let mut authorization = header::HeaderValue::from_str(&format!("Bearer {api_key}"))
            .map_err(|_| ClientError::InvalidApiKey)?;
        authorization.set_sensitive(true);

        let builder = reqwest::Client::builder();
        #[cfg(not(target_arch = "wasm32"))]
        let builder = builder
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8));
        let http = builder
            .build()
            .map_err(|error| ClientError::Setup(error.to_string()))?;
        Ok(Self {
            server_url,
            http,
            authorization,
        })
    }

    /// 读取服务端默认排序下的前 20 条任务。
    ///
    /// # Errors
    /// 请求失败、HTTP 状态异常或响应无法解析时返回错误。
    pub async fn list_tasks(&self) -> Result<Vec<TaskRow>, ClientError> {
        let request = self
            .request(Method::GET, self.url(TASKS_PATH))
            .query(&[("limit", 20)]);
        let response: Page<TaskRow> = request_json(request).await?;
        Ok(response.items)
    }

    /// 按 ID 读取一个任务。收到本地列表中没有的任务事件时，可以用它补齐标题等字段。
    ///
    /// # Errors
    /// ID 不合法、任务不存在或请求失败时返回错误。
    pub async fn get_task(&self, id: &str) -> Result<TaskRow, ClientError> {
        let url = self.task_url(id, &[])?;
        request_json(self.request(Method::GET, url)).await
    }

    /// 取消任务并返回更新后的任务资源。
    ///
    /// # Errors
    /// 任务不可取消、ID 不合法或请求失败时返回错误。
    pub async fn cancel_task(&self, id: &str) -> Result<TaskRow, ClientError> {
        let url = self.task_url(id, &["cancel"])?;
        request_json(self.request(Method::POST, url)).await
    }

    /// 重新排队失败的任务或分集，并返回更新后的任务资源。
    ///
    /// # Errors
    /// 任务不接受重试、ID 不合法或请求失败时返回错误。
    pub async fn retry_task(&self, id: &str) -> Result<TaskRow, ClientError> {
        let url = self.task_url(id, &["retry"])?;
        request_json(self.request(Method::POST, url)).await
    }

    /// 确认等待选择的任务的一个候选，并返回更新后的任务资源。
    ///
    /// # Errors
    /// 候选不可选、ID 不合法或请求失败时返回错误。
    pub async fn confirm_candidate(
        &self,
        id: &str,
        candidate_id: &str,
    ) -> Result<TaskRow, ClientError> {
        if !valid_segment(candidate_id) {
            return Err(ClientError::InvalidCandidateId);
        }
        let url = self.task_url(id, &["candidates", candidate_id, "confirm"])?;
        request_json(self.request(Method::POST, url)).await
    }

    /// 创建任务，由宿主判断媒体类型。`episode` 缺省时不发送。
    /// 需要重试同一个提交时，沿用同一 `idempotency_key` 和相同字段。
    ///
    /// # Errors
    /// 幂等键无效、宿主拒绝请求或响应无法解析时返回错误。超时后可用相同的幂等键重试。
    pub async fn create_task(
        &self,
        title: &str,
        episode: Option<u32>,
        idempotency_key: Option<&str>,
    ) -> Result<TaskRow, ClientError> {
        let mut request = self
            .request(Method::POST, self.url(TASKS_PATH))
            .json(&CreateTask { title, episode });
        if let Some(key) = idempotency_key {
            if key.is_empty() || key.len() > 255 || !key.bytes().all(|byte| byte.is_ascii_graphic())
            {
                return Err(ClientError::InvalidIdempotencyKey);
            }
            request = request.header("Idempotency-Key", key);
        }
        request_json(request).await
    }

    /// 打开 SSE 订阅。服务端先发送任务状态快照，再发送实时事件。
    ///
    /// # Errors
    /// 握手失败、HTTP 状态异常或响应媒体类型不符时返回错误。
    pub async fn subscribe_tasks(&self) -> Result<TaskSubscription, ClientError> {
        let request = self
            .request(Method::GET, self.url(EVENTS_PATH))
            .header(header::ACCEPT, "text/event-stream");
        open_subscription(request).await
    }

    /// 读取按扩展名升序排列的一页已加载扩展。`cursor` 使用上一页返回的游标。
    ///
    /// # Errors
    /// 页大小或游标不合法、请求失败或响应无法解析时返回错误。
    pub async fn list_extensions(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Page<ExtensionDeclaration>, ClientError> {
        self.list_page(EXTENSIONS_PATH, limit, cursor, REQUEST_TIMEOUT)
            .await
    }

    /// 读取一页官方商店扩展，以及各版本与当前宿主的兼容状态。
    ///
    /// # Errors
    /// 游标或页大小不合法、官方目录不可用或请求失败时返回错误。
    pub async fn list_store_extensions(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Page<StoreExtension>, ClientError> {
        self.list_page(STORE_EXTENSIONS_PATH, limit, cursor, STORE_LIST_TIMEOUT)
            .await
    }

    /// 让宿主下载、校验并安装商店中指定的扩展版本。
    ///
    /// # Errors
    /// 扩展 ID 或版本不合法、版本不可用、扩展已安装或宿主安装失败时返回错误。
    pub async fn install_store_extension(
        &self,
        id: &str,
        version: &str,
    ) -> Result<InstallResult, ClientError> {
        let url = self.resource_url(
            STORE_EXTENSIONS_PATH,
            id,
            &["install"],
            ClientError::InvalidExtensionId,
        )?;
        let request = self
            .request(Method::POST, url)
            .json(&InstallRequest { version });
        request_json_with_timeout(request, STORE_INSTALL_TIMEOUT).await
    }

    async fn list_page<T: DeserializeOwned + Send + 'static>(
        &self,
        path: &str,
        limit: usize,
        cursor: Option<&str>,
        timeout: Duration,
    ) -> Result<Page<T>, ClientError> {
        let mut request = self
            .request(Method::GET, self.url(path))
            .query(&[("limit", limit)]);
        if let Some(cursor) = cursor {
            request = request.query(&[("cursor", cursor)]);
        }
        request_json_with_timeout(request, timeout).await
    }

    /// 读取扩展声明和当前可以批准的能力范围。
    ///
    /// # Errors
    /// 扩展 ID 无效、扩展未加载或请求失败时返回错误。
    pub async fn get_extension(&self, id: &str) -> Result<ExtensionDeclaration, ClientError> {
        let url = self.extension_url(id, &[])?;
        request_json(self.request(Method::GET, url)).await
    }

    /// 读取扩展的非秘密生效值与秘密字段的设置状态。
    ///
    /// # Errors
    /// 扩展 ID 无效、扩展未加载或请求失败时返回错误。
    pub async fn get_extension_config(
        &self,
        id: &str,
    ) -> Result<ExtensionConfigStatus, ClientError> {
        let url = self.extension_url(id, &["config-status"])?;
        request_json(self.request(Method::GET, url)).await
    }

    /// 局部更新扩展配置。缺省字段保留原值，`null` 删除保存值，恢复默认值或兼容配置来源。
    ///
    /// # Errors
    /// 扩展未加载、字段校验未通过或请求失败时返回错误。字段校验失败时宿主不会保存修改。
    pub async fn patch_extension_config(
        &self,
        id: &str,
        values: &Map<String, Value>,
    ) -> Result<ExtensionConfigStatus, ClientError> {
        let url = self.extension_url(id, &["config"])?;
        request_json(self.request(Method::PATCH, url).json(values)).await
    }

    /// 读取扩展已保存的能力批准。
    ///
    /// # Errors
    /// 扩展 ID 无效、扩展未加载或请求失败时返回错误。
    pub async fn get_extension_grants(&self, id: &str) -> Result<ExtensionGrants, ClientError> {
        let url = self.extension_url(id, &["grants"])?;
        request_json(self.request(Method::GET, url)).await
    }

    /// 整体替换扩展的能力批准。未包含的项目将撤销，空映射撤销全部批准。
    ///
    /// # Errors
    /// 扩展未加载、批准超出当前可申请的范围，或请求失败时返回错误。
    pub async fn put_extension_grants(
        &self,
        id: &str,
        grants: &ExtensionGrants,
    ) -> Result<ExtensionGrants, ClientError> {
        let url = self.extension_url(id, &["grants"])?;
        request_json(self.request(Method::PUT, url).json(grants)).await
    }

    /// 执行扩展声明的动作，返回扩展提供的结果文本。
    ///
    /// # Errors
    /// 动作 ID 无效、扩展或动作不存在、动作执行失败或请求失败时返回错误。
    pub async fn run_extension_action(
        &self,
        id: &str,
        action_id: &str,
    ) -> Result<String, ClientError> {
        if !valid_segment(action_id) {
            return Err(ClientError::InvalidActionId);
        }
        let url = self.extension_url(id, &["actions", action_id])?;
        let response: ActionResult = request_json(self.request(Method::POST, url)).await?;
        Ok(response.result)
    }

    /// 读取宿主当前默认方案。
    ///
    /// # Errors
    /// 宿主未保存默认方案、请求失败或响应无法解析时返回错误。
    pub async fn get_profile(&self) -> Result<Profile, ClientError> {
        request_json(self.request(Method::GET, self.url(PROFILE_PATH))).await
    }

    /// 整体替换宿主的默认方案。宿主校验扩展是否存在以及各步骤是否兼容。
    ///
    /// # Errors
    /// 方案校验失败、请求失败或响应无法解析时返回错误。
    pub async fn put_profile(&self, profile: &Profile) -> Result<Profile, ClientError> {
        request_json(
            self.request(Method::PUT, self.url(PROFILE_PATH))
                .json(profile),
        )
        .await
    }

    /// 读取全局配置各来源的值。调用方应将结果作为含有凭据的数据处理。
    ///
    /// # Errors
    /// 请求失败或响应无法解析时返回错误。
    pub async fn get_config(&self) -> Result<ConfigView, ClientError> {
        request_json(self.request(Method::GET, self.url(CONFIG_PATH))).await
    }

    /// 局部修改全局配置。省略字段保留原值，空字符串删除保存值。
    /// 更新 `GUYU_API_KEY` 成功后，调用方需以新生效密钥重建客户端。
    ///
    /// # Errors
    /// 更新为空、字段校验未通过或请求失败时返回错误。
    pub async fn patch_config(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<ConfigView, ClientError> {
        let request = self
            .request(Method::PATCH, self.url(CONFIG_PATH))
            .json(&ConfigPatch { values });
        request_json(request).await
    }

    fn extension_url(&self, id: &str, tail: &[&str]) -> Result<Url, ClientError> {
        self.resource_url(EXTENSIONS_PATH, id, tail, ClientError::InvalidExtensionId)
    }

    fn task_url(&self, id: &str, tail: &[&str]) -> Result<Url, ClientError> {
        self.resource_url(TASKS_PATH, id, tail, ClientError::InvalidTaskId)
    }

    fn resource_url(
        &self,
        path: &str,
        id: &str,
        tail: &[&str],
        invalid_id: ClientError,
    ) -> Result<Url, ClientError> {
        if !valid_segment(id) {
            return Err(invalid_id);
        }
        let mut url = self.url(path);
        url.path_segments_mut()
            .map_err(|_| invalid_id)?
            .push(id)
            .extend(tail.iter().copied());
        Ok(url)
    }

    fn url(&self, path: &str) -> Url {
        let mut url = self.server_url.clone();
        url.set_path(path);
        url
    }

    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        let request = self
            .http
            .request(method, url)
            .header(header::AUTHORIZATION, self.authorization.clone());
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_credentials_omit().fetch_cache_no_store();
        request
    }
}

fn valid_segment(value: &str) -> bool {
    !value.is_empty() && !matches!(value, "." | "..")
}

fn server_origin(input: &str) -> Result<Url, ClientError> {
    let url = Url::parse(input.trim()).map_err(|_| ClientError::InvalidUrl)?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.has_host()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(ClientError::InvalidUrl);
    }

    #[cfg(not(target_arch = "wasm32"))]
    if url.scheme() == "http" {
        let loopback = match url.host() {
            Some(Host::Domain(domain)) => domain == "localhost",
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        };
        if !loopback {
            return Err(ClientError::InvalidUrl);
        }
    }

    #[cfg(target_arch = "wasm32")]
    {
        let origin = web_sys::window()
            .and_then(|window| window.location().origin().ok())
            .ok_or(ClientError::InvalidUrl)?;
        if origin != url.origin().ascii_serialization() {
            return Err(ClientError::InvalidUrl);
        }
    }
    Ok(url)
}

async fn send(request: RequestBuilder) -> Result<Response, ClientError> {
    let (client, request) = request.build_split();
    let request = request.map_err(ClientError::Transport)?;
    let origin = request.url().origin();
    let response = client
        .execute(request)
        .await
        .map_err(ClientError::Transport)?;
    if response.url().origin() != origin {
        return Err(ClientError::InvalidResponse(
            "响应跳转到了其他来源".to_owned(),
        ));
    }
    if response.status().is_success() {
        return Ok(response);
    }

    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok());
    let error = read_json::<ErrorEnvelope>(response)
        .await
        .ok()
        .map(|body| body.error);
    Err(ClientError::Http {
        status,
        error,
        retry_after,
    })
}

async fn read_json<T: DeserializeOwned>(response: Response) -> Result<T, ClientError> {
    let mut body = Vec::new();
    let mut chunks = Box::pin(response.bytes_stream());
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(ClientError::Transport)?;
        if chunk.len() > MAX_JSON_BYTES - body.len() {
            return Err(ClientError::InvalidResponse(
                "JSON 响应超过大小限制".to_owned(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|error| ClientError::InvalidResponse(error.to_string()))
}

async fn request_json<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
) -> Result<T, ClientError> {
    request_json_with_timeout(request, REQUEST_TIMEOUT).await
}

async fn request_json_with_timeout<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
    timeout: Duration,
) -> Result<T, ClientError> {
    let work = async move { read_json(send(request.timeout(timeout)).await?).await };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut worker = Worker(runtime()?.spawn(work));
        (&mut worker.0).await.map_err(worker_error)?
    }
    #[cfg(target_arch = "wasm32")]
    work.await
}

#[cfg(not(target_arch = "wasm32"))]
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
        .build()
        .map_err(|error| ClientError::Setup(error.to_string()))?;
    let latest: Release = request_json(http.get(LATEST_RELEASE)).await?;
    let current = stable_version(env!("CARGO_PKG_VERSION"))?;
    Ok((stable_version(&latest.tag_name)? > current).then_some(latest.tag_name))
}

#[cfg(not(target_arch = "wasm32"))]
type EventStream = Pin<Box<dyn Stream<Item = Result<TaskEvent, ClientError>> + Send>>;
#[cfg(target_arch = "wasm32")]
type EventStream = Pin<Box<dyn Stream<Item = Result<TaskEvent, ClientError>>>>;

async fn parse_events(request: RequestBuilder) -> Result<EventStream, ClientError> {
    let response = send(request).await?;
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    if !content_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream")) {
        return Err(ClientError::InvalidResponse("未收到任务事件流".to_owned()));
    }

    let stream = response
        .bytes_stream()
        .map(|chunk| chunk.map_err(ClientError::Transport));
    #[cfg(not(target_arch = "wasm32"))]
    let stream = with_idle_timeout(stream);

    let mut budget = EventBudget::default();
    let stream = stream.map(move |chunk| {
        let chunk = chunk?;
        budget.add(&chunk)?;
        Ok(chunk)
    });
    Ok(Box::pin(stream.eventsource().filter_map(
        |item| async move {
            match item {
                Ok(event) if event.event == "task" => Some(
                    serde_json::from_str(&event.data)
                        .map_err(|error| ClientError::InvalidEvent(error.to_string())),
                ),
                Ok(_) => None,
                Err(EventStreamError::Transport(error)) => Some(Err(error)),
                Err(error) => Some(Err(ClientError::InvalidEvent(error.to_string()))),
            }
        },
    )))
}

#[cfg(not(target_arch = "wasm32"))]
fn with_idle_timeout<T>(
    stream: impl Stream<Item = Result<T, ClientError>>,
) -> impl Stream<Item = Result<T, ClientError>> {
    futures_util::stream::unfold(Some(Box::pin(stream)), |stream| async {
        let mut stream = stream?;
        match tokio::time::timeout(SSE_IDLE_TIMEOUT, stream.next()).await {
            Ok(Some(item)) => Some((item, Some(stream))),
            Ok(None) => None,
            Err(_) => Some((Err(ClientError::StreamTimeout), None)),
        }
    })
}

#[derive(Default)]
struct EventBudget {
    bytes: usize,
    line_has_data: bool,
    after_cr: bool,
}

impl EventBudget {
    fn add(&mut self, chunk: &[u8]) -> Result<(), ClientError> {
        // 检查尚未出现空行的字节数，避免 SSE 解析器一直积攒不完整的事件。
        for &byte in chunk {
            if byte == b'\n' && self.after_cr {
                self.after_cr = false;
                continue;
            }
            self.after_cr = byte == b'\r';
            self.bytes += 1;
            if self.bytes > MAX_EVENT_BYTES {
                return Err(ClientError::InvalidEvent("事件超过大小限制".to_owned()));
            }
            if matches!(byte, b'\n' | b'\r') {
                if !self.line_has_data {
                    self.bytes = 0;
                }
                self.line_has_data = false;
            } else {
                self.line_has_data = true;
            }
        }
        Ok(())
    }
}

/// 一条任务事件订阅。丢弃后关闭流。在桌面端同时取消对应的工作任务。
#[must_use = "丢弃订阅会关闭任务事件流"]
pub struct TaskSubscription {
    #[cfg(not(target_arch = "wasm32"))]
    events: tokio::sync::mpsc::Receiver<Result<TaskEvent, ClientError>>,
    #[cfg(not(target_arch = "wasm32"))]
    _worker: Worker<()>,
    #[cfg(target_arch = "wasm32")]
    events: Option<EventStream>,
    #[cfg(not(target_arch = "wasm32"))]
    closed: bool,
}

impl TaskSubscription {
    /// 等待下一条任务事件。忽略心跳和其他事件类型。
    ///
    /// # Errors
    /// 读取失败或流结束时返回错误，调用方可以重新订阅获取新快照。
    pub async fn next(&mut self) -> Result<TaskEvent, ClientError> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if self.closed {
                return Err(ClientError::StreamClosed);
            }
            let result = self
                .events
                .recv()
                .await
                .unwrap_or(Err(ClientError::StreamClosed));
            self.closed = result.is_err();
            result
        }
        #[cfg(target_arch = "wasm32")]
        {
            let stream = self.events.as_mut().ok_or(ClientError::StreamClosed)?;
            let result = stream
                .next()
                .await
                .unwrap_or(Err(ClientError::StreamClosed));
            if result.is_err() {
                self.events = None;
            }
            result
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn open_subscription(request: RequestBuilder) -> Result<TaskSubscription, ClientError> {
    Ok(TaskSubscription {
        events: Some(parse_events(request).await?),
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn open_subscription(request: RequestBuilder) -> Result<TaskSubscription, ClientError> {
    let runtime = runtime()?;
    let mut handshake = Worker(runtime.spawn(async move {
        tokio::time::timeout(REQUEST_TIMEOUT, parse_events(request))
            .await
            .map_err(|_| ClientError::StreamTimeout)?
    }));
    let mut stream = (&mut handshake.0).await.map_err(worker_error)??;

    let (sender, events) = tokio::sync::mpsc::channel(16);
    let worker = Worker(runtime.spawn(async move {
        while let Some(item) = stream.next().await {
            let failed = item.is_err();
            if sender.send(item).await.is_err() || failed {
                break;
            }
        }
    }));
    Ok(TaskSubscription {
        events,
        _worker: worker,
        closed: false,
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn runtime() -> Result<&'static tokio::runtime::Runtime, ClientError> {
    use std::sync::OnceLock;

    static RUNTIME: OnceLock<std::io::Result<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("guyu-console-net")
                .enable_all()
                .build()
        })
        .as_ref()
        .map_err(|error| ClientError::Setup(error.to_string()))
}

#[cfg(not(target_arch = "wasm32"))]
fn worker_error(error: tokio::task::JoinError) -> ClientError {
    ClientError::Setup(format!("网络任务异常退出：{error}"))
}

#[cfg(not(target_arch = "wasm32"))]
struct Worker<T>(tokio::task::JoinHandle<T>);

#[cfg(not(target_arch = "wasm32"))]
impl<T> Drop for Worker<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

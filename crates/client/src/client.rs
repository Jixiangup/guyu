//! Guyu 的异步 HTTP 和 SSE 客户端。应用调用 [`Client`]，响应类型由 [`guyu_api`]
//! 提供。原生客户端自带网络执行器，浏览器版本使用 Fetch。
//!
//! 任务事件流用 [`Client::subscribe_tasks`] 订阅；扩展目录用
//! [`Client::subscribe_extension_catalog`] 订阅，每次都收到完整快照，调用方按
//! `(instance_id, revision)` 去重。两者断开后都需要调用方重新订阅。
//!
//! # Examples
//!
//! ```rust
//! use guyu_client::{Client, ClientError};
//!
//! async fn read_tasks(api_key: &str) -> Result<usize, ClientError> {
//!     let client = Client::new("https://guyu.example.com", api_key)?;
//!     Ok(client.list_tasks().await?.len())
//! }
//! ```

#![deny(missing_docs)]

use std::{collections::BTreeMap, fmt, pin::Pin, time::Duration};

use base64::{Engine, engine::general_purpose::STANDARD};
use eventsource_stream::{EventStreamError, Eventsource};
use futures_util::{Stream, StreamExt};
use reqwest::{Method, RequestBuilder, Response, header};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
#[cfg(not(target_arch = "wasm32"))]
use url::Host;
use url::Url;

use guyu_api::{
    ActionResult, ConfigPatch, CreateTaskRequest, ErrorEnvelope, InstallRequest,
    PublishExtensionRequest, UpdateTaskRequest,
};
pub use guyu_api::{
    AddMediaRequest, ArtifactKind, Candidate, CapabilityRequest, CatalogVersion, ConfigField,
    ConfigOption, ConfigValueType, ConfigView, ErrorObject as ApiError, ExtensionCatalogPage,
    ExtensionCatalogSnapshot, ExtensionConfigStatus, ExtensionDeclaration, ExtensionGrants,
    ExtensionSummary, Grant, InstallResult, MediaFound, MediaKind, MediaRecord, MediaRef,
    MediaSource, MetadataStatus, Page, Profile, PublishExtensionResult, ReloadExtensionsResult,
    RunStatus, StoreExtension, TaskActions, TaskEvent, TaskMetadata, TaskRow,
};

const MEDIA_PATH: &str = "/api/v1/media";
const MEDIA_SEARCH_PATH: &str = "/api/v1/media/search";
const INSTALL_PACKAGE_PATH: &str = "/api/v1/extensions/install-package";
const TASKS_PATH: &str = "/api/v1/tasks";
const EVENTS_PATH: &str = "/api/v1/events/stream";
const EXTENSIONS_PATH: &str = "/api/v1/extensions";
const EXTENSION_EVENTS_PATH: &str = "/api/v1/extensions/events/stream";
const PUBLISH_EXTENSION_PATH: &str = "/api/v1/extensions/publish";
const RELOAD_EXTENSIONS_PATH: &str = "/api/v1/extensions/reload";
const STORE_EXTENSIONS_PATH: &str = "/api/v1/store-extensions";
const PROFILE_PATH: &str = "/api/v1/profile";
const CONFIG_PATH: &str = "/api/v1/config";
const TASK_EVENT: &str = "task";
const CATALOG_EVENT: &str = "catalog";
const CATALOG_INSTANCE_HEADER: &str = "x-guyu-catalog-instance";
const CATALOG_REVISION_HEADER: &str = "x-guyu-catalog-revision";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const PUBLISH_TIMEOUT: Duration = Duration::from_secs(60);
const STORE_LIST_TIMEOUT: Duration = Duration::from_secs(75);
const STORE_INSTALL_TIMEOUT: Duration = Duration::from_secs(210);
#[cfg(not(target_arch = "wasm32"))]
const SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_EVENT_BYTES: usize = 2 * 1024 * 1024;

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
    /// 等待事件流握手或心跳超时。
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
                return formatter.write_str("浏览器客户端只能连接当前页面的 HTTP 或 HTTPS 来源");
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
            Self::InvalidEvent(error) => write!(formatter, "无法读取 Guyu 事件流：{error}"),
            Self::StreamTimeout => formatter.write_str("连接 Guyu 事件流超时"),
            Self::StreamClosed => formatter.write_str("Guyu 事件流连接已断开"),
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
    /// 原生端允许 HTTPS 及本机回环 HTTP，浏览器端须传入当前页面的来源。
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

    /// 读取片库。
    ///
    /// 媒体由宿主持有，客户端不保存媒体副本；界面需要最新集数时重新调用。
    ///
    /// # Errors
    /// 请求失败、HTTP 状态异常或响应无法解析时返回错误。
    pub async fn list_media(&self) -> Result<Vec<MediaRecord>, ClientError> {
        Ok(self.list_media_page(100, None).await?.items)
    }

    /// 读取一页片库，`cursor` 使用上一页返回的 `next_cursor`。
    ///
    /// # Errors
    /// `cursor` 失效、请求失败或响应无法解析时返回错误。
    pub async fn list_media_page(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Page<MediaRecord>, ClientError> {
        self.list_page(MEDIA_PATH, limit, cursor, REQUEST_TIMEOUT)
            .await
    }

    /// 在数据源里按片名搜索作品，`media_id` 表示该作品已在库。
    ///
    /// # Errors
    /// `query` 为空、数据源不可用、请求失败或响应无法解析时返回错误。
    pub async fn search_media(&self, query: &str) -> Result<Page<MediaFound>, ClientError> {
        self.search_media_page(query, None, None).await
    }

    /// 搜索作品并指定结构类型与翻页游标，`cursor` 用上一页的 `next_cursor`。
    ///
    /// # Errors
    /// `query` 为空、游标失效、数据源不可用、请求失败或响应无法解析时返回错误。
    pub async fn search_media_page(
        &self,
        query: &str,
        kind: Option<MediaKind>,
        cursor: Option<&str>,
    ) -> Result<Page<MediaFound>, ClientError> {
        let mut request = self
            .request(Method::GET, self.url(MEDIA_SEARCH_PATH))
            .query(&[("query", query)]);
        if let Some(kind) = kind {
            request = request.query(&[("kind", kind.as_str())]);
        }
        if let Some(cursor) = cursor {
            request = request.query(&[("cursor", cursor)]);
        }
        request_json_with_timeout(request, REQUEST_TIMEOUT).await
    }

    /// 读取数据源里一部作品的详情，含全部分季。
    ///
    /// # Errors
    /// 类型不合法、数据源不可用、请求失败或响应无法解析时返回错误。
    pub async fn media_source(&self, reference: &MediaRef) -> Result<MediaSource, ClientError> {
        let url = format!(
            "{MEDIA_PATH}/sources/{}/{}/{}",
            reference.source,
            reference.kind.as_str(),
            reference.external_id
        );
        request_json(self.request(Method::GET, self.url(&url))).await
    }

    /// 把数据源里的一部作品加入媒体库；重复加入返回已有媒体。
    ///
    /// # Errors
    /// 数据源不可用、请求失败或响应无法解析时返回错误。
    pub async fn add_media(&self, request: &AddMediaRequest) -> Result<MediaRecord, ClientError> {
        request_json(
            self.request(Method::POST, self.url(MEDIA_PATH))
                .json(request),
        )
        .await
    }

    /// 读取一部媒体。
    ///
    /// # Errors
    /// 媒体 ID 不合法、媒体不存在或请求失败时返回错误。
    pub async fn get_media(&self, media_id: &str) -> Result<MediaRecord, ClientError> {
        if !valid_segment(media_id) {
            return Err(ClientError::InvalidTaskId);
        }
        request_json(self.request(Method::GET, self.url(&format!("{MEDIA_PATH}/{media_id}")))).await
    }

    /// 离线安装：上传一个扩展压缩包（zip 字节）。
    ///
    /// 解压、校验与激活都在宿主完成，客户端只负责传输原始字节，
    /// 避免两边对包结构各有一套理解。
    ///
    /// # Errors
    /// 包损坏、缺少 manifest 或 wasm、目录版本冲突或请求失败时返回错误。
    pub async fn install_package(
        &self,
        bytes: Vec<u8>,
    ) -> Result<PublishExtensionResult, ClientError> {
        if bytes.is_empty() {
            return Err(ClientError::InvalidResponse("压缩包是空的".to_owned()));
        }
        request_json(
            self.request(Method::POST, self.url(INSTALL_PACKAGE_PATH))
                .header(header::CONTENT_TYPE, "application/octet-stream")
                .body(bytes),
        )
        .await
    }

    /// 读取服务端默认排序下的前 20 条任务。
    ///
    /// 只需要确认连接可用时使用；需要翻页时用 [`Client::list_tasks_page`]。
    ///
    /// # Errors
    /// 请求失败、HTTP 状态异常或响应无法解析时返回错误。
    pub async fn list_tasks(&self) -> Result<Vec<TaskRow>, ClientError> {
        Ok(self.list_tasks_page(20, None).await?.items)
    }

    /// 读取一页任务，`cursor` 使用上一页返回的 `next_cursor`。
    ///
    /// # Errors
    /// `cursor` 失效、请求失败、HTTP 状态异常或响应无法解析时返回错误。
    pub async fn list_tasks_page(
        &self,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Page<TaskRow>, ClientError> {
        self.list_page(TASKS_PATH, limit, cursor, REQUEST_TIMEOUT)
            .await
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

    /// 删除任务记录。未结束的任务会先被取消；已经下载或发布的文件不会被删除。
    ///
    /// # Errors
    /// ID 不合法、任务不存在或请求失败时返回错误。
    pub async fn delete_task(&self, id: &str) -> Result<(), ClientError> {
        let url = self.task_url(id, &[])?;
        request_empty(self.request(Method::DELETE, url)).await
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

    /// 创建草稿。新建任务一律是草稿，不会立即入队；需要执行时再调用 [`Client::start_task`]。
    ///
    /// 需要重试同一个提交时，沿用同一 `idempotency_key` 和相同字段。
    ///
    /// # Errors
    /// 幂等键无效、宿主拒绝请求或响应无法解析时返回错误。超时后可用相同的幂等键重试。
    pub async fn create_task(
        &self,
        request: &CreateTaskRequest,
        idempotency_key: Option<&str>,
    ) -> Result<TaskRow, ClientError> {
        let mut builder = self
            .request(Method::POST, self.url(TASKS_PATH))
            .json(request);
        if let Some(key) = idempotency_key {
            if key.is_empty() || key.len() > 255 || !key.bytes().all(|byte| byte.is_ascii_graphic())
            {
                return Err(ClientError::InvalidIdempotencyKey);
            }
            builder = builder.header("Idempotency-Key", key);
        }
        request_json(builder).await
    }

    /// 编辑草稿的执行参数。入队后宿主返回 409 `task_not_draft`。
    ///
    /// # Errors
    /// 任务不存在、不是草稿或字段校验失败时返回错误。
    pub async fn update_task(
        &self,
        id: &str,
        patch: &UpdateTaskRequest,
    ) -> Result<TaskRow, ClientError> {
        request_json(
            self.request(Method::PATCH, self.url(&format!("{TASKS_PATH}/{id}")))
                .json(patch),
        )
        .await
    }

    /// 显式开始草稿；重复调用同一条草稿只会入队一次。
    ///
    /// # Errors
    /// 校验失败、任务不存在或状态不允许开始时返回错误，草稿仍会保留。
    pub async fn start_task(&self, id: &str) -> Result<TaskRow, ClientError> {
        request_json(
            self.request(Method::POST, self.url(&format!("{TASKS_PATH}/{id}/start")))
                .body(Vec::new()),
        )
        .await
    }

    /// 取消从未被领取的排队任务；成功后可以转回草稿。
    pub async fn unqueue_task(&self, id: &str) -> Result<TaskRow, ClientError> {
        request_json(
            self.request(
                Method::POST,
                self.url(&format!("{TASKS_PATH}/{id}/unqueue")),
            )
            .body(Vec::new()),
        )
        .await
    }

    /// 把取消排队的任务转回草稿，沿用原任务 ID。
    pub async fn revert_to_draft(&self, id: &str) -> Result<TaskRow, ClientError> {
        request_json(
            self.request(
                Method::POST,
                self.url(&format!("{TASKS_PATH}/{id}/revert-to-draft")),
            )
            .body(Vec::new()),
        )
        .await
    }

    /// 复制任务的可编辑输入成新草稿，原任务保持不变。
    pub async fn copy_task(&self, id: &str) -> Result<TaskRow, ClientError> {
        request_json(
            self.request(Method::POST, self.url(&format!("{TASKS_PATH}/{id}/copy")))
                .body(Vec::new()),
        )
        .await
    }

    /// 重新查询任务的展示元数据。
    pub async fn refresh_metadata(&self, id: &str) -> Result<TaskRow, ClientError> {
        request_json(
            self.request(
                Method::POST,
                self.url(&format!("{TASKS_PATH}/{id}/metadata/refresh")),
            )
            .body(Vec::new()),
        )
        .await
    }

    /// 打开 SSE 订阅。服务端先发送任务状态快照，再发送实时事件。
    ///
    /// # Errors
    /// 握手失败、HTTP 状态异常或响应媒体类型不符时返回错误。
    pub async fn subscribe_tasks(&self) -> Result<TaskSubscription, ClientError> {
        let request = self
            .request(Method::GET, self.url(EVENTS_PATH))
            .header(header::ACCEPT, "text/event-stream");
        Ok(TaskSubscription {
            events: open_subscription(request, TASK_EVENT, "未收到任务事件流").await?,
        })
    }

    /// 打开扩展目录的 SSE 订阅。宿主在首连、重连和每次目录变化时都下发完整快照，
    /// 调用方按 `(instance_id, revision)` 去重：同一实例内只接受更新的修订号，
    /// `instance_id` 变化说明宿主已重启，必须接受新实例的快照，不能用旧实例的修订号拒绝。
    /// 订阅建立后，可以用快照里的 [`CatalogVersion`] 调用
    /// [`Client::list_catalog_extensions`] 拉取同一版本的完整声明列表。
    ///
    /// # Errors
    /// 握手失败、HTTP 状态异常或响应媒体类型不符时返回错误。断开后须重新订阅。
    pub async fn subscribe_extension_catalog(
        &self,
    ) -> Result<ExtensionCatalogSubscription, ClientError> {
        let request = self
            .request(Method::GET, self.url(EXTENSION_EVENTS_PATH))
            .header(header::ACCEPT, "text/event-stream");
        Ok(ExtensionCatalogSubscription {
            events: open_subscription(request, CATALOG_EVENT, "未收到扩展目录事件流").await?,
        })
    }

    /// 读取按扩展名升序排列的一页已加载扩展，不检查目录版本。`cursor` 使用上一页返回的
    /// 游标。需要与目录快照保持一致时用 [`Client::list_catalog_extensions`]。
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

    /// 读取一页扩展声明以及该页所属的目录版本。`cursor` 使用上一页返回的游标；
    /// `version` 提供时以查询参数 `instance` 与 `revision` 要求宿主返回同一版本的目录，
    /// 避免翻页期间混入两份快照。两个查询参数总是同时发送。
    ///
    /// # Errors
    /// 页大小或游标不合法、宿主返回 409（目录已变化）、请求失败或响应无法解析时返回错误。
    /// 409 以 [`ClientError::Http`] 原样返回，`error.details` 含新的 `instance_id` 与
    /// `revision`，调用方应重新读取目录。
    pub async fn list_catalog_extensions(
        &self,
        limit: usize,
        cursor: Option<&str>,
        version: Option<&CatalogVersion>,
    ) -> Result<ExtensionCatalogPage<ExtensionDeclaration>, ClientError> {
        let mut query = vec![("limit", limit.to_string())];
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor.to_owned()));
        }
        if let Some(version) = version {
            query.push(("instance", version.instance_id.clone()));
            query.push(("revision", version.revision.to_string()));
        }
        let request = self
            .request(Method::GET, self.url(EXTENSIONS_PATH))
            .query(&query);
        request_json(request).await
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

    /// 让宿主下载、校验并安装商店中指定的扩展版本。`catalog` 提供时把两个目录版本
    /// 请求头一起发送，宿主发现目录已变化时返回 409，不会按旧目录安装。
    ///
    /// # Errors
    /// 扩展 ID 或版本不合法、版本不可用、扩展已安装、目录已变化（409）或宿主安装失败时
    /// 返回错误。成功返回的 [`InstallResult`] 带安装后的目录版本。
    pub async fn install_store_extension(
        &self,
        id: &str,
        version: &str,
        catalog: Option<&CatalogVersion>,
    ) -> Result<InstallResult, ClientError> {
        let url = self.resource_url(
            STORE_EXTENSIONS_PATH,
            id,
            &["install"],
            ClientError::InvalidExtensionId,
        )?;
        let request = self.request(Method::POST, url).json(&InstallRequest {
            version: version.to_owned(),
        });
        let request = match catalog {
            Some(catalog) => with_catalog_version(request, catalog),
            None => request,
        };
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

    /// 读取扩展声明和当前可以批准的能力范围，不检查目录版本。
    /// 需要与目录快照保持一致时用 [`Client::get_extension_at`]。
    ///
    /// # Errors
    /// 扩展 ID 无效、扩展未加载或请求失败时返回错误。
    pub async fn get_extension(&self, id: &str) -> Result<ExtensionDeclaration, ClientError> {
        let url = self.extension_url(id, &[])?;
        request_json(self.request(Method::GET, url)).await
    }

    /// 读取扩展声明，并返回产生该声明的目录版本。`version` 提供时以查询参数 `instance`
    /// 与 `revision` 要求宿主返回同一版本的声明，避免读到更新后的目录。
    ///
    /// # Errors
    /// 扩展 ID 无效、宿主返回 409（目录已变化）、扩展未加载、请求失败、响应无法解析或
    /// 缺少任一目录版本响应头时返回 [`ClientError::InvalidResponse`]。
    pub async fn get_extension_at(
        &self,
        id: &str,
        version: Option<&CatalogVersion>,
    ) -> Result<(ExtensionDeclaration, CatalogVersion), ClientError> {
        let mut url = self.extension_url(id, &[])?;
        if let Some(version) = version {
            url.query_pairs_mut()
                .append_pair("instance", &version.instance_id)
                .append_pair("revision", &version.revision.to_string());
        }
        let (declaration, headers) =
            request_json_with_headers(self.request(Method::GET, url), REQUEST_TIMEOUT).await?;
        Ok((declaration, catalog_version_from_headers(&headers)?))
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

    /// 在指定目录版本下局部更新扩展配置。宿主发现当前目录版本已经变化时拒绝写入，
    /// 调用方应重新读取目录后再提交。两个版本请求头总是同时发送。
    ///
    /// # Errors
    /// 扩展未加载、字段校验未通过、目录已变化（409）或请求失败时返回错误。
    /// 409 以 [`ClientError::Http`] 原样返回。
    pub async fn patch_extension_config_at(
        &self,
        id: &str,
        values: &Map<String, Value>,
        version: &CatalogVersion,
    ) -> Result<ExtensionConfigStatus, ClientError> {
        let url = self.extension_url(id, &["config"])?;
        let request = with_catalog_version(self.request(Method::PATCH, url), version).json(values);
        request_json(request).await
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

    /// 在指定目录版本下整体替换扩展的能力批准。未包含的项目将撤销。
    /// 两个版本请求头总是同时发送。
    ///
    /// # Errors
    /// 扩展未加载、批准超出当前可申请的范围、目录已变化（409）或请求失败时返回错误。
    /// 409 以 [`ClientError::Http`] 原样返回。
    pub async fn put_extension_grants_at(
        &self,
        id: &str,
        grants: &ExtensionGrants,
        version: &CatalogVersion,
    ) -> Result<ExtensionGrants, ClientError> {
        let url = self.extension_url(id, &["grants"])?;
        let request = with_catalog_version(self.request(Method::PUT, url), version).json(grants);
        request_json(request).await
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

    /// 在指定目录版本下执行扩展动作。宿主会固定使用该版本的扩展快照。
    /// 两个版本请求头总是同时发送。
    ///
    /// # Errors
    /// 动作 ID 无效、扩展或动作不存在、目录已变化（409）、动作执行失败或请求失败时
    /// 返回错误。409 以 [`ClientError::Http`] 原样返回。
    pub async fn run_extension_action_at(
        &self,
        id: &str,
        action_id: &str,
        version: &CatalogVersion,
    ) -> Result<String, ClientError> {
        if !valid_segment(action_id) {
            return Err(ClientError::InvalidActionId);
        }
        let url = self.extension_url(id, &["actions", action_id])?;
        let request = with_catalog_version(self.request(Method::POST, url), version);
        let response: ActionResult = request_json(request).await?;
        Ok(response.result)
    }

    /// 把本机构建好的完整扩展包提交给宿主，由宿主预检并原子发布，返回发布结果。
    /// 清单是 `manifest.yaml` 的完整文本，组件字节在请求里进行标准 base64 编码。
    /// `catalog` 提供时把两个目录版本请求头一起发送，宿主发现目录已变化时返回 409，
    /// 不会按旧目录发布。
    ///
    /// # Errors
    /// 预检拒绝（422 或 409）、宿主不可用或请求失败时返回错误。失败时磁盘已回滚到上一版；
    /// 成功返回的 [`PublishExtensionResult`] 带发布后的目录版本与 `changed`。
    pub async fn publish_extension(
        &self,
        manifest: &str,
        wasm: &[u8],
        version: Option<&str>,
        catalog: Option<&CatalogVersion>,
    ) -> Result<PublishExtensionResult, ClientError> {
        let request = self
            .request(Method::POST, self.url(PUBLISH_EXTENSION_PATH))
            .json(&PublishExtensionRequest {
                manifest: manifest.to_owned(),
                wasm: STANDARD.encode(wasm),
                version: version.map(str::to_owned),
            });
        let request = match catalog {
            Some(catalog) => with_catalog_version(request, catalog),
            None => request,
        };
        request_json_with_timeout(request, PUBLISH_TIMEOUT).await
    }

    /// 让宿主重新扫描安装目录并激活磁盘上的扩展，返回本次发生变化的扩展。
    /// 没有变化时结果里的 `extensions` 为空且目录版本不变。`catalog` 提供时把两个目录
    /// 版本请求头一起发送，目录已变化时返回 409。
    ///
    /// # Errors
    /// 宿主重载失败、目录已变化（409）或请求失败时返回错误。
    pub async fn reload_extensions(
        &self,
        catalog: Option<&CatalogVersion>,
    ) -> Result<ReloadExtensionsResult, ClientError> {
        let request = self.request(Method::POST, self.url(RELOAD_EXTENSIONS_PATH));
        let request = match catalog {
            Some(catalog) => with_catalog_version(request, catalog),
            None => request,
        };
        // 重新激活可能要编译多个 WASM 组件，用和发布相同的超时，避免正常重载被 20 秒截断。
        request_json_with_timeout(request, PUBLISH_TIMEOUT).await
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
            .json(&ConfigPatch {
                values: values.clone(),
            });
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

/// 给写请求同时加上目录版本的两个请求头；两者必须成对出现。
fn with_catalog_version(request: RequestBuilder, version: &CatalogVersion) -> RequestBuilder {
    request
        .header(CATALOG_INSTANCE_HEADER, version.instance_id.as_str())
        .header(CATALOG_REVISION_HEADER, version.revision.to_string())
}

/// 从响应头读取目录版本；实例号与修订号缺任一都按不符合契约处理。
fn catalog_version_from_headers(
    headers: &header::HeaderMap,
) -> Result<CatalogVersion, ClientError> {
    let instance_id = headers
        .get(CATALOG_INSTANCE_HEADER)
        .ok_or_else(|| ClientError::InvalidResponse("扩展响应缺少目录实例号".to_owned()))?
        .to_str()
        .map_err(|_| ClientError::InvalidResponse("目录实例号不是可见 ASCII".to_owned()))?
        .trim();
    if instance_id.is_empty() {
        return Err(ClientError::InvalidResponse("目录实例号为空".to_owned()));
    }
    let revision = headers
        .get(CATALOG_REVISION_HEADER)
        .ok_or_else(|| ClientError::InvalidResponse("扩展响应缺少目录修订号".to_owned()))?
        .to_str()
        .map_err(|_| ClientError::InvalidResponse("目录修订号不是可见 ASCII".to_owned()))?
        .trim()
        .parse()
        .map_err(|_| ClientError::InvalidResponse("目录修订号不是整数".to_owned()))?;
    Ok(CatalogVersion {
        instance_id: instance_id.to_owned(),
        revision,
    })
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

async fn request_empty(request: RequestBuilder) -> Result<(), ClientError> {
    let work = async move {
        send(request.timeout(REQUEST_TIMEOUT)).await?;
        Ok(())
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut worker = Worker(runtime()?.spawn(work));
        (&mut worker.0).await.map_err(worker_error)?
    }
    #[cfg(target_arch = "wasm32")]
    {
        work.await
    }
}

async fn request_json_with_timeout<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
    timeout: Duration,
) -> Result<T, ClientError> {
    request_json_with_headers(request, timeout)
        .await
        .map(|(value, _)| value)
}

async fn request_json_with_headers<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
    timeout: Duration,
) -> Result<(T, header::HeaderMap), ClientError> {
    let work = async move {
        let response = send(request.timeout(timeout)).await?;
        let headers = response.headers().clone();
        let value = read_json(response).await?;
        Ok((value, headers))
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let mut worker = Worker(runtime()?.spawn(work));
        (&mut worker.0).await.map_err(worker_error)?
    }
    #[cfg(target_arch = "wasm32")]
    work.await
}

#[cfg(not(target_arch = "wasm32"))]
type EventStream<T> = Pin<Box<dyn Stream<Item = Result<T, ClientError>> + Send>>;
#[cfg(target_arch = "wasm32")]
type EventStream<T> = Pin<Box<dyn Stream<Item = Result<T, ClientError>>>>;

async fn parse_events<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
    event_name: &'static str,
    missing_stream: &'static str,
) -> Result<EventStream<T>, ClientError> {
    let response = send(request).await?;
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next());
    if !content_type.is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream")) {
        return Err(ClientError::InvalidResponse(missing_stream.to_owned()));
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
        move |item| async move {
            match item {
                Ok(event) if event.event == event_name => Some(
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

struct EventSubscription<T> {
    #[cfg(not(target_arch = "wasm32"))]
    events: tokio::sync::mpsc::Receiver<Result<T, ClientError>>,
    #[cfg(not(target_arch = "wasm32"))]
    _worker: Worker<()>,
    #[cfg(target_arch = "wasm32")]
    events: Option<EventStream<T>>,
    #[cfg(not(target_arch = "wasm32"))]
    closed: bool,
}

impl<T: DeserializeOwned + Send + 'static> EventSubscription<T> {
    async fn next(&mut self) -> Result<T, ClientError> {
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
async fn open_subscription<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
    event_name: &'static str,
    missing_stream: &'static str,
) -> Result<EventSubscription<T>, ClientError> {
    Ok(EventSubscription {
        events: Some(parse_events(request, event_name, missing_stream).await?),
    })
}

#[cfg(not(target_arch = "wasm32"))]
async fn open_subscription<T: DeserializeOwned + Send + 'static>(
    request: RequestBuilder,
    event_name: &'static str,
    missing_stream: &'static str,
) -> Result<EventSubscription<T>, ClientError> {
    let runtime = runtime()?;
    let mut handshake = Worker(runtime.spawn(async move {
        tokio::time::timeout(
            REQUEST_TIMEOUT,
            parse_events(request, event_name, missing_stream),
        )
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
    Ok(EventSubscription {
        events,
        _worker: worker,
        closed: false,
    })
}

/// 一条任务事件订阅。丢弃后关闭流。在桌面端同时取消对应的工作任务。
#[must_use = "丢弃订阅会关闭任务事件流"]
pub struct TaskSubscription {
    events: EventSubscription<TaskEvent>,
}

impl TaskSubscription {
    /// 等待下一条任务事件。忽略心跳和其他事件类型。
    ///
    /// # Errors
    /// 读取失败或流结束时返回错误，调用方可以重新订阅获取新快照。
    pub async fn next(&mut self) -> Result<TaskEvent, ClientError> {
        self.events.next().await
    }
}

/// 一条扩展目录订阅。丢弃后关闭流。在桌面端同时取消对应的工作任务。
#[must_use = "丢弃订阅会关闭扩展目录事件流"]
pub struct ExtensionCatalogSubscription {
    events: EventSubscription<ExtensionCatalogSnapshot>,
}

impl ExtensionCatalogSubscription {
    /// 等待下一份完整目录快照。忽略心跳和其他事件类型；同一实例内新快照的修订号可能相同，
    /// 调用方按 `(instance_id, revision)` 自行去重。
    ///
    /// # Errors
    /// 读取失败或流结束时返回错误，调用方可以重新订阅以获取新的完整快照。
    pub async fn next(&mut self) -> Result<ExtensionCatalogSnapshot, ClientError> {
        self.events.next().await
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn runtime() -> Result<&'static tokio::runtime::Runtime, ClientError> {
    use std::sync::OnceLock;

    static RUNTIME: OnceLock<std::io::Result<tokio::runtime::Runtime>> = OnceLock::new();
    RUNTIME
        .get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .thread_name("guyu-client-net")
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

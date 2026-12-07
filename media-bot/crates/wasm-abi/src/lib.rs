//! WIT（media-bot:abi）宿主绑定与本地类型转换。
//!
//! 每个插件 kind 对应一个 world（见 `../../wit/worlds.wit`），由
//! `wasmtime::component::bindgen!` 从共享 WIT 生成宿主绑定；
//! 插件端（plugins/*）用 cargo-component + wit-bindgen 生成 guest 绑定，
//! 两端共享同一份 WIT，保证 ABI 一致。

/// 搜索插件 world
pub mod search {
    wasmtime::component::bindgen!({ path: "../../wit", world: "search-plugin" });
}

/// 校验插件 world
pub mod validator {
    wasmtime::component::bindgen!({ path: "../../wit", world: "validator-plugin" });
}

/// 决策策略插件 world
pub mod decider {
    wasmtime::component::bindgen!({ path: "../../wit", world: "decider-plugin" });
}

/// 转存插件 world
pub mod transfer {
    wasmtime::component::bindgen!({ path: "../../wit", world: "transfer-plugin" });
}

/// 下载插件 world
pub mod downloader {
    wasmtime::component::bindgen!({ path: "../../wit", world: "downloader-plugin" });
}

/// 媒体库通知插件 world
pub mod notifier {
    wasmtime::component::bindgen!({ path: "../../wit", world: "notifier-plugin" });
}

/// 聊天前端插件 world
pub mod frontend {
    wasmtime::component::bindgen!({ path: "../../wit", world: "frontend-plugin" });
}

/// 为每个 world 的生成类型与 media_bot_core 本地类型建立双向转换。
///
/// bindgen! 为每个 world 重复生成 `media_bot::abi::*` 类型（各模块互不相同），
/// 因此用宏为 7 个 world 各展开一份 From 实现。
macro_rules! define_conversions {
    ($m:ident) => {
        impl From<media_bot_core::MediaKind> for $m::media_bot::abi::types::MediaKind {
            fn from(v: media_bot_core::MediaKind) -> Self {
                match v {
                    media_bot_core::MediaKind::Tv => Self::Tv,
                    media_bot_core::MediaKind::Movie => Self::Movie,
                    media_bot_core::MediaKind::Anime => Self::Anime,
                }
            }
        }
        impl From<$m::media_bot::abi::types::MediaKind> for media_bot_core::MediaKind {
            fn from(v: $m::media_bot::abi::types::MediaKind) -> Self {
                match v {
                    $m::media_bot::abi::types::MediaKind::Tv => Self::Tv,
                    $m::media_bot::abi::types::MediaKind::Movie => Self::Movie,
                    $m::media_bot::abi::types::MediaKind::Anime => Self::Anime,
                }
            }
        }

        impl From<media_bot_core::SearchQuery> for $m::media_bot::abi::types::SearchQuery {
            fn from(v: media_bot_core::SearchQuery) -> Self {
                Self {
                    title: v.title,
                    episode: v.episode,
                    season: v.season,
                    kind: v.kind.into(),
                    params: v.params,
                }
            }
        }
        impl From<$m::media_bot::abi::types::SearchQuery> for media_bot_core::SearchQuery {
            fn from(v: $m::media_bot::abi::types::SearchQuery) -> Self {
                Self {
                    title: v.title,
                    episode: v.episode,
                    season: v.season,
                    kind: v.kind.into(),
                    params: v.params,
                }
            }
        }

        impl From<media_bot_core::Candidate> for $m::media_bot::abi::types::Candidate {
            fn from(v: media_bot_core::Candidate) -> Self {
                Self {
                    id: v.id,
                    title: v.title,
                    share_url: v.share_url,
                    source: v.source,
                    size: v.size,
                    files: v.files,
                    meta: v.meta,
                }
            }
        }
        impl From<$m::media_bot::abi::types::Candidate> for media_bot_core::Candidate {
            fn from(v: $m::media_bot::abi::types::Candidate) -> Self {
                Self {
                    id: v.id,
                    title: v.title,
                    share_url: v.share_url,
                    source: v.source,
                    size: v.size,
                    files: v.files,
                    meta: v.meta,
                }
            }
        }

        impl From<media_bot_core::TaskRequest> for $m::media_bot::abi::types::TaskRequest {
            fn from(v: media_bot_core::TaskRequest) -> Self {
                Self {
                    title: v.title,
                    episode: v.episode,
                    kind: v.kind.into(),
                    decision_strategy: v.decision_strategy,
                    share_url: v.share_url,
                    decision_params: v.decision_params,
                }
            }
        }
        impl From<$m::media_bot::abi::types::TaskRequest> for media_bot_core::TaskRequest {
            fn from(v: $m::media_bot::abi::types::TaskRequest) -> Self {
                Self {
                    title: v.title,
                    episode: v.episode,
                    kind: v.kind.into(),
                    decision_strategy: v.decision_strategy,
                    share_url: v.share_url,
                    decision_params: v.decision_params,
                }
            }
        }

        impl From<media_bot_core::TaskStage> for $m::media_bot::abi::types::TaskStage {
            fn from(v: media_bot_core::TaskStage) -> Self {
                match v {
                    media_bot_core::TaskStage::Queued => Self::Queued,
                    media_bot_core::TaskStage::Searching => Self::Searching,
                    media_bot_core::TaskStage::Validating => Self::Validating,
                    media_bot_core::TaskStage::Deciding => Self::Deciding,
                    media_bot_core::TaskStage::Transferring => Self::Transferring,
                    media_bot_core::TaskStage::Downloading => Self::Downloading,
                    media_bot_core::TaskStage::Organizing => Self::Organizing,
                    media_bot_core::TaskStage::Notifying => Self::Notifying,
                    media_bot_core::TaskStage::Done => Self::Done,
                    media_bot_core::TaskStage::Failed => Self::Failed,
                    media_bot_core::TaskStage::Cancelled => Self::Cancelled,
                }
            }
        }
        impl From<$m::media_bot::abi::types::TaskStage> for media_bot_core::TaskStage {
            fn from(v: $m::media_bot::abi::types::TaskStage) -> Self {
                match v {
                    $m::media_bot::abi::types::TaskStage::Queued => Self::Queued,
                    $m::media_bot::abi::types::TaskStage::Searching => Self::Searching,
                    $m::media_bot::abi::types::TaskStage::Validating => Self::Validating,
                    $m::media_bot::abi::types::TaskStage::Deciding => Self::Deciding,
                    $m::media_bot::abi::types::TaskStage::Transferring => Self::Transferring,
                    $m::media_bot::abi::types::TaskStage::Downloading => Self::Downloading,
                    $m::media_bot::abi::types::TaskStage::Organizing => Self::Organizing,
                    $m::media_bot::abi::types::TaskStage::Notifying => Self::Notifying,
                    $m::media_bot::abi::types::TaskStage::Done => Self::Done,
                    $m::media_bot::abi::types::TaskStage::Failed => Self::Failed,
                    $m::media_bot::abi::types::TaskStage::Cancelled => Self::Cancelled,
                }
            }
        }

        impl From<media_bot_core::TaskStatus> for $m::media_bot::abi::types::TaskStatus {
            fn from(v: media_bot_core::TaskStatus) -> Self {
                Self {
                    id: v.id,
                    stage: v.stage.into(),
                    progress: v.progress,
                    message: v.message,
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    chosen: v.chosen,
                    error: v.error,
                }
            }
        }
        impl From<$m::media_bot::abi::types::TaskStatus> for media_bot_core::TaskStatus {
            fn from(v: $m::media_bot::abi::types::TaskStatus) -> Self {
                Self {
                    id: v.id,
                    stage: v.stage.into(),
                    progress: v.progress,
                    message: v.message,
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    chosen: v.chosen,
                    error: v.error,
                }
            }
        }

        impl From<media_bot_core::TaskEvent> for $m::media_bot::abi::types::TaskEvent {
            fn from(v: media_bot_core::TaskEvent) -> Self {
                Self {
                    task_id: v.task_id,
                    stage: v.stage.into(),
                    progress: v.progress,
                    message: v.message,
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    chosen: v.chosen,
                    error: v.error,
                }
            }
        }
        impl From<$m::media_bot::abi::types::TaskEvent> for media_bot_core::TaskEvent {
            fn from(v: $m::media_bot::abi::types::TaskEvent) -> Self {
                Self {
                    task_id: v.task_id,
                    stage: v.stage.into(),
                    progress: v.progress,
                    message: v.message,
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    chosen: v.chosen,
                    error: v.error,
                }
            }
        }

        impl From<media_bot_core::MessageEvent> for $m::media_bot::abi::types::MessageEvent {
            fn from(v: media_bot_core::MessageEvent) -> Self {
                Self {
                    chat_id: v.chat_id,
                    sender_id: v.sender_id,
                    text: v.text,
                    is_callback: v.is_callback,
                    callback_data: v.callback_data,
                }
            }
        }
        impl From<$m::media_bot::abi::types::MessageEvent> for media_bot_core::MessageEvent {
            fn from(v: $m::media_bot::abi::types::MessageEvent) -> Self {
                Self {
                    chat_id: v.chat_id,
                    sender_id: v.sender_id,
                    text: v.text,
                    is_callback: v.is_callback,
                    callback_data: v.callback_data,
                }
            }
        }

        impl From<media_bot_core::Decision> for $m::media_bot::abi::types::Decision {
            fn from(v: media_bot_core::Decision) -> Self {
                match v {
                    media_bot_core::Decision::Pick(id) => Self::Pick(id),
                    media_bot_core::Decision::AwaitUser => Self::AwaitUser,
                    media_bot_core::Decision::RejectAll(reason) => Self::RejectAll(reason),
                }
            }
        }
        impl From<$m::media_bot::abi::types::Decision> for media_bot_core::Decision {
            fn from(v: $m::media_bot::abi::types::Decision) -> Self {
                match v {
                    $m::media_bot::abi::types::Decision::Pick(id) => Self::Pick(id),
                    $m::media_bot::abi::types::Decision::AwaitUser => Self::AwaitUser,
                    $m::media_bot::abi::types::Decision::RejectAll(reason) => Self::RejectAll(reason),
                }
            }
        }

        impl From<media_bot_core::DecisionContext> for $m::media_bot::abi::types::DecisionContext {
            fn from(v: media_bot_core::DecisionContext) -> Self {
                Self {
                    task: v.task.into(),
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    params: v.params,
                }
            }
        }
        impl From<$m::media_bot::abi::types::DecisionContext> for media_bot_core::DecisionContext {
            fn from(v: $m::media_bot::abi::types::DecisionContext) -> Self {
                Self {
                    task: v.task.into(),
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    params: v.params,
                }
            }
        }

        impl From<media_bot_core::TransferResult> for $m::media_bot::abi::types::TransferResult {
            fn from(v: media_bot_core::TransferResult) -> Self {
                Self {
                    paths: v.paths,
                    meta: v.meta,
                }
            }
        }
        impl From<$m::media_bot::abi::types::TransferResult> for media_bot_core::TransferResult {
            fn from(v: $m::media_bot::abi::types::TransferResult) -> Self {
                Self {
                    paths: v.paths,
                    meta: v.meta,
                }
            }
        }

        impl From<media_bot_core::CloudFile> for $m::media_bot::abi::types::CloudFile {
            fn from(v: media_bot_core::CloudFile) -> Self {
                Self {
                    id: v.id,
                    name: v.name,
                    size: v.size,
                }
            }
        }
        impl From<$m::media_bot::abi::types::CloudFile> for media_bot_core::CloudFile {
            fn from(v: $m::media_bot::abi::types::CloudFile) -> Self {
                Self {
                    id: v.id,
                    name: v.name,
                    size: v.size,
                }
            }
        }

        impl From<media_bot_core::DownloadedFile> for $m::media_bot::abi::types::DownloadedFile {
            fn from(v: media_bot_core::DownloadedFile) -> Self {
                Self {
                    path: v.path,
                    size: v.size,
                }
            }
        }
        impl From<$m::media_bot::abi::types::DownloadedFile> for media_bot_core::DownloadedFile {
            fn from(v: $m::media_bot::abi::types::DownloadedFile) -> Self {
                Self {
                    path: v.path,
                    size: v.size,
                }
            }
        }

        impl From<media_bot_core::Action> for $m::media_bot::abi::types::Action {
            fn from(v: media_bot_core::Action) -> Self {
                use $m::media_bot::abi::types as wit;
                match v {
                    media_bot_core::Action::SendMessage {
                        text,
                        parse_mode,
                        reply_markup,
                    } => Self::SendMessage(wit::MessageAction {
                        text,
                        parse_mode,
                        reply_markup,
                    }),
                    media_bot_core::Action::EditMessage {
                        text,
                        reply_markup,
                    } => Self::EditMessage(wit::EditAction {
                        text,
                        reply_markup,
                    }),
                    media_bot_core::Action::AnswerCallback { text } => Self::AnswerCallback(text),
                    media_bot_core::Action::StartTask(req) => Self::StartTask(req.into()),
                    media_bot_core::Action::ConfirmCandidate {
                        task_id,
                        candidate_id,
                    } => Self::ConfirmCandidate(wit::ConfirmAction {
                        task_id,
                        candidate_id,
                    }),
                    media_bot_core::Action::CancelTask { task_id } => Self::CancelTask(task_id),
                    media_bot_core::Action::Noop => Self::Noop,
                }
            }
        }
        impl From<$m::media_bot::abi::types::Action> for media_bot_core::Action {
            fn from(v: $m::media_bot::abi::types::Action) -> Self {
                match v {
                    $m::media_bot::abi::types::Action::SendMessage(ma) => Self::SendMessage {
                        text: ma.text,
                        parse_mode: ma.parse_mode,
                        reply_markup: ma.reply_markup,
                    },
                    $m::media_bot::abi::types::Action::EditMessage(ea) => Self::EditMessage {
                        text: ea.text,
                        reply_markup: ea.reply_markup,
                    },
                    $m::media_bot::abi::types::Action::AnswerCallback(text) => {
                        Self::AnswerCallback { text }
                    }
                    $m::media_bot::abi::types::Action::StartTask(req) => Self::StartTask(req.into()),
                    $m::media_bot::abi::types::Action::ConfirmCandidate(ca) => {
                        Self::ConfirmCandidate {
                            task_id: ca.task_id,
                            candidate_id: ca.candidate_id,
                        }
                    }
                    $m::media_bot::abi::types::Action::CancelTask(task_id) => {
                        Self::CancelTask { task_id }
                    }
                    $m::media_bot::abi::types::Action::Noop => Self::Noop,
                }
            }
        }
    };
}

// 顶层展开 7 份（模块名是 crate 根可见的 pub mod）
define_conversions!(search);
define_conversions!(validator);
define_conversions!(decider);
define_conversions!(transfer);
define_conversions!(downloader);
define_conversions!(notifier);
define_conversions!(frontend);


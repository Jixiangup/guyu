//! WIT（guyu:abi）宿主绑定与本地类型转换。
//!
//! 每个扩展 kind 对应一个 world（见 `../../wit/worlds.wit`），由
//! `wasmtime::component::bindgen!` 从共享 WIT 生成宿主绑定；
//! 扩展端（extensions/*）用 wit-bindgen 生成 guest 绑定，
//! 两端共享同一份 WIT，保证 ABI 一致。

/// 搜索扩展 world
pub mod search {
    wasmtime::component::bindgen!({ path: "../../wit", world: "search-extension" });
}

/// 校验扩展 world
pub mod validator {
    wasmtime::component::bindgen!({ path: "../../wit", world: "validator-extension" });
}

/// 决策策略扩展 world
pub mod decider {
    wasmtime::component::bindgen!({ path: "../../wit", world: "decider-extension" });
}

/// 转存扩展 world
pub mod transfer {
    wasmtime::component::bindgen!({ path: "../../wit", world: "transfer-extension" });
}

/// 下载扩展 world
pub mod downloader {
    wasmtime::component::bindgen!({ path: "../../wit", world: "downloader-extension" });
}

/// 媒体库通知扩展 world
pub mod notifier {
    wasmtime::component::bindgen!({ path: "../../wit", world: "notifier-extension" });
}

/// 聊天前端扩展 world
pub mod frontend {
    wasmtime::component::bindgen!({ path: "../../wit", world: "frontend-extension" });
}

/// 为每个 world 的生成类型与 guyu_core 本地类型建立双向转换。
///
/// bindgen! 为每个 world 重复生成 `guyu::abi::*` 类型（各模块互不相同），
/// 因此用宏为 7 个 world 各展开一份 From 实现。
macro_rules! define_conversions {
    ($m:ident) => {
        impl From<guyu_core::MediaKind> for $m::guyu::abi::types::MediaKind {
            fn from(v: guyu_core::MediaKind) -> Self {
                match v {
                    guyu_core::MediaKind::Tv => Self::Tv,
                    guyu_core::MediaKind::Movie => Self::Movie,
                    guyu_core::MediaKind::Anime => Self::Anime,
                }
            }
        }
        impl From<$m::guyu::abi::types::MediaKind> for guyu_core::MediaKind {
            fn from(v: $m::guyu::abi::types::MediaKind) -> Self {
                match v {
                    $m::guyu::abi::types::MediaKind::Tv => Self::Tv,
                    $m::guyu::abi::types::MediaKind::Movie => Self::Movie,
                    $m::guyu::abi::types::MediaKind::Anime => Self::Anime,
                }
            }
        }

        impl From<guyu_core::SearchQuery> for $m::guyu::abi::types::SearchQuery {
            fn from(v: guyu_core::SearchQuery) -> Self {
                Self {
                    title: v.title,
                    episode: v.episode,
                    season: v.season,
                    kind: v.kind.into(),
                    params: v.params,
                }
            }
        }
        impl From<$m::guyu::abi::types::SearchQuery> for guyu_core::SearchQuery {
            fn from(v: $m::guyu::abi::types::SearchQuery) -> Self {
                Self {
                    title: v.title,
                    episode: v.episode,
                    season: v.season,
                    kind: v.kind.into(),
                    params: v.params,
                }
            }
        }

        impl From<guyu_core::Candidate> for $m::guyu::abi::types::Candidate {
            fn from(v: guyu_core::Candidate) -> Self {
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
        impl From<$m::guyu::abi::types::Candidate> for guyu_core::Candidate {
            fn from(v: $m::guyu::abi::types::Candidate) -> Self {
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

        impl From<guyu_core::TaskRequest> for $m::guyu::abi::types::TaskRequest {
            fn from(v: guyu_core::TaskRequest) -> Self {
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
        impl From<$m::guyu::abi::types::TaskRequest> for guyu_core::TaskRequest {
            fn from(v: $m::guyu::abi::types::TaskRequest) -> Self {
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

        impl From<guyu_core::TaskStage> for $m::guyu::abi::types::TaskStage {
            fn from(v: guyu_core::TaskStage) -> Self {
                match v {
                    guyu_core::TaskStage::Queued => Self::Queued,
                    guyu_core::TaskStage::Searching => Self::Searching,
                    guyu_core::TaskStage::Validating => Self::Validating,
                    guyu_core::TaskStage::Deciding => Self::Deciding,
                    guyu_core::TaskStage::Transferring => Self::Transferring,
                    guyu_core::TaskStage::Downloading => Self::Downloading,
                    guyu_core::TaskStage::Organizing => Self::Organizing,
                    guyu_core::TaskStage::Notifying => Self::Notifying,
                    guyu_core::TaskStage::Done => Self::Done,
                    guyu_core::TaskStage::Failed => Self::Failed,
                    guyu_core::TaskStage::Cancelled => Self::Cancelled,
                }
            }
        }
        impl From<$m::guyu::abi::types::TaskStage> for guyu_core::TaskStage {
            fn from(v: $m::guyu::abi::types::TaskStage) -> Self {
                match v {
                    $m::guyu::abi::types::TaskStage::Queued => Self::Queued,
                    $m::guyu::abi::types::TaskStage::Searching => Self::Searching,
                    $m::guyu::abi::types::TaskStage::Validating => Self::Validating,
                    $m::guyu::abi::types::TaskStage::Deciding => Self::Deciding,
                    $m::guyu::abi::types::TaskStage::Transferring => Self::Transferring,
                    $m::guyu::abi::types::TaskStage::Downloading => Self::Downloading,
                    $m::guyu::abi::types::TaskStage::Organizing => Self::Organizing,
                    $m::guyu::abi::types::TaskStage::Notifying => Self::Notifying,
                    $m::guyu::abi::types::TaskStage::Done => Self::Done,
                    $m::guyu::abi::types::TaskStage::Failed => Self::Failed,
                    $m::guyu::abi::types::TaskStage::Cancelled => Self::Cancelled,
                }
            }
        }

        impl From<guyu_core::TaskStatus> for $m::guyu::abi::types::TaskStatus {
            fn from(v: guyu_core::TaskStatus) -> Self {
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
        impl From<$m::guyu::abi::types::TaskStatus> for guyu_core::TaskStatus {
            fn from(v: $m::guyu::abi::types::TaskStatus) -> Self {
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

        impl From<guyu_core::TaskEvent> for $m::guyu::abi::types::TaskEvent {
            fn from(v: guyu_core::TaskEvent) -> Self {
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
        impl From<$m::guyu::abi::types::TaskEvent> for guyu_core::TaskEvent {
            fn from(v: $m::guyu::abi::types::TaskEvent) -> Self {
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

        impl From<guyu_core::MessageEvent> for $m::guyu::abi::types::MessageEvent {
            fn from(v: guyu_core::MessageEvent) -> Self {
                Self {
                    chat_id: v.chat_id,
                    sender_id: v.sender_id,
                    text: v.text,
                    is_callback: v.is_callback,
                    callback_data: v.callback_data,
                }
            }
        }
        impl From<$m::guyu::abi::types::MessageEvent> for guyu_core::MessageEvent {
            fn from(v: $m::guyu::abi::types::MessageEvent) -> Self {
                Self {
                    chat_id: v.chat_id,
                    sender_id: v.sender_id,
                    text: v.text,
                    is_callback: v.is_callback,
                    callback_data: v.callback_data,
                }
            }
        }

        impl From<guyu_core::Decision> for $m::guyu::abi::types::Decision {
            fn from(v: guyu_core::Decision) -> Self {
                match v {
                    guyu_core::Decision::Pick(id) => Self::Pick(id),
                    guyu_core::Decision::AwaitUser => Self::AwaitUser,
                    guyu_core::Decision::RejectAll(reason) => Self::RejectAll(reason),
                }
            }
        }
        impl From<$m::guyu::abi::types::Decision> for guyu_core::Decision {
            fn from(v: $m::guyu::abi::types::Decision) -> Self {
                match v {
                    $m::guyu::abi::types::Decision::Pick(id) => Self::Pick(id),
                    $m::guyu::abi::types::Decision::AwaitUser => Self::AwaitUser,
                    $m::guyu::abi::types::Decision::RejectAll(reason) => Self::RejectAll(reason),
                }
            }
        }

        impl From<guyu_core::DecisionContext> for $m::guyu::abi::types::DecisionContext {
            fn from(v: guyu_core::DecisionContext) -> Self {
                Self {
                    task: v.task.into(),
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    params: v.params,
                }
            }
        }
        impl From<$m::guyu::abi::types::DecisionContext> for guyu_core::DecisionContext {
            fn from(v: $m::guyu::abi::types::DecisionContext) -> Self {
                Self {
                    task: v.task.into(),
                    candidates: v.candidates.into_iter().map(Into::into).collect(),
                    params: v.params,
                }
            }
        }

        impl From<guyu_core::TransferResult> for $m::guyu::abi::types::TransferResult {
            fn from(v: guyu_core::TransferResult) -> Self {
                Self {
                    paths: v.paths,
                    meta: v.meta,
                }
            }
        }
        impl From<$m::guyu::abi::types::TransferResult> for guyu_core::TransferResult {
            fn from(v: $m::guyu::abi::types::TransferResult) -> Self {
                Self {
                    paths: v.paths,
                    meta: v.meta,
                }
            }
        }

        impl From<guyu_core::CloudFile> for $m::guyu::abi::types::CloudFile {
            fn from(v: guyu_core::CloudFile) -> Self {
                Self {
                    id: v.id,
                    name: v.name,
                    size: v.size,
                }
            }
        }
        impl From<$m::guyu::abi::types::CloudFile> for guyu_core::CloudFile {
            fn from(v: $m::guyu::abi::types::CloudFile) -> Self {
                Self {
                    id: v.id,
                    name: v.name,
                    size: v.size,
                }
            }
        }

        impl From<guyu_core::DownloadedFile> for $m::guyu::abi::types::DownloadedFile {
            fn from(v: guyu_core::DownloadedFile) -> Self {
                Self {
                    path: v.path,
                    size: v.size,
                }
            }
        }
        impl From<$m::guyu::abi::types::DownloadedFile> for guyu_core::DownloadedFile {
            fn from(v: $m::guyu::abi::types::DownloadedFile) -> Self {
                Self {
                    path: v.path,
                    size: v.size,
                }
            }
        }

        impl From<guyu_core::Action> for $m::guyu::abi::types::Action {
            fn from(v: guyu_core::Action) -> Self {
                use $m::guyu::abi::types as wit;
                match v {
                    guyu_core::Action::SendMessage {
                        text,
                        parse_mode,
                        reply_markup,
                    } => Self::SendMessage(wit::MessageAction {
                        text,
                        parse_mode,
                        reply_markup,
                    }),
                    guyu_core::Action::EditMessage {
                        text,
                        reply_markup,
                    } => Self::EditMessage(wit::EditAction {
                        text,
                        reply_markup,
                    }),
                    guyu_core::Action::AnswerCallback { text } => Self::AnswerCallback(text),
                    guyu_core::Action::StartTask(req) => Self::StartTask(req.into()),
                    guyu_core::Action::ConfirmCandidate {
                        task_id,
                        candidate_id,
                    } => Self::ConfirmCandidate(wit::ConfirmAction {
                        task_id,
                        candidate_id,
                    }),
                    guyu_core::Action::CancelTask { task_id } => Self::CancelTask(task_id),
                    guyu_core::Action::Noop => Self::Noop,
                }
            }
        }
        impl From<$m::guyu::abi::types::Action> for guyu_core::Action {
            fn from(v: $m::guyu::abi::types::Action) -> Self {
                match v {
                    $m::guyu::abi::types::Action::SendMessage(ma) => Self::SendMessage {
                        text: ma.text,
                        parse_mode: ma.parse_mode,
                        reply_markup: ma.reply_markup,
                    },
                    $m::guyu::abi::types::Action::EditMessage(ea) => Self::EditMessage {
                        text: ea.text,
                        reply_markup: ea.reply_markup,
                    },
                    $m::guyu::abi::types::Action::AnswerCallback(text) => {
                        Self::AnswerCallback { text }
                    }
                    $m::guyu::abi::types::Action::StartTask(req) => Self::StartTask(req.into()),
                    $m::guyu::abi::types::Action::ConfirmCandidate(ca) => {
                        Self::ConfirmCandidate {
                            task_id: ca.task_id,
                            candidate_id: ca.candidate_id,
                        }
                    }
                    $m::guyu::abi::types::Action::CancelTask(task_id) => {
                        Self::CancelTask { task_id }
                    }
                    $m::guyu::abi::types::Action::Noop => Self::Noop,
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


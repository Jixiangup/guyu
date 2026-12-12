//! WIT（guyu:abi）宿主绑定与本地类型转换。
//!
//! 所有扩展共用一个 world（见 `guyu-extension-api` 的 `wit/worlds.wit`），由
//! `wasmtime::component::bindgen!` 从共享 WIT 生成宿主绑定；
//! 扩展端（extensions/*）用 wit-bindgen 生成 guest 绑定，
//! 两端共享同一份 WIT，保证 ABI 一致。

/// 扩展 world。所有扩展都实现这一个入口。
pub mod extension {
    wasmtime::component::bindgen!({ path: "../extension-api/wit", world: "extension" });
}

/// 把生成类型与 guyu_core 本地类型对齐。
macro_rules! define_conversions {
    ($m:ident) => {
        impl From<guyu_core::MediaKind> for $m::guyu::abi::types::MediaKind {
            fn from(v: guyu_core::MediaKind) -> Self {
                match v {
                    guyu_core::MediaKind::Tv => Self::Tv,
                    guyu_core::MediaKind::Movie => Self::Movie,
                    guyu_core::MediaKind::Anime => Self::Anime,
                    guyu_core::MediaKind::Variety => Self::Variety,
                }
            }
        }
        impl From<$m::guyu::abi::types::MediaKind> for guyu_core::MediaKind {
            fn from(v: $m::guyu::abi::types::MediaKind) -> Self {
                match v {
                    $m::guyu::abi::types::MediaKind::Tv => Self::Tv,
                    $m::guyu::abi::types::MediaKind::Movie => Self::Movie,
                    $m::guyu::abi::types::MediaKind::Anime => Self::Anime,
                    $m::guyu::abi::types::MediaKind::Variety => Self::Variety,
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
                    episodes: v.episodes,
                    season: v.season,
                    kind: v.kind.into(),
                    decision_strategy: v.decision_strategy,
                    share_url: v.share_url,
                    decision_params: v.decision_params,
                    force: v.force,
                }
            }
        }
        impl From<$m::guyu::abi::types::TaskRequest> for guyu_core::TaskRequest {
            fn from(v: $m::guyu::abi::types::TaskRequest) -> Self {
                Self {
                    title: v.title,
                    episodes: v.episodes,
                    season: v.season,
                    kind: v.kind.into(),
                    decision_strategy: v.decision_strategy,
                    share_url: v.share_url,
                    decision_params: v.decision_params,
                    force: v.force,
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

        impl From<guyu_core::LookupStatus> for $m::guyu::abi::types::LookupStatus {
            fn from(v: guyu_core::LookupStatus) -> Self {
                match v {
                    guyu_core::LookupStatus::Matched => Self::Matched,
                    guyu_core::LookupStatus::NoMatch => Self::NoMatch,
                }
            }
        }
        impl From<$m::guyu::abi::types::LookupStatus> for guyu_core::LookupStatus {
            fn from(v: $m::guyu::abi::types::LookupStatus) -> Self {
                match v {
                    $m::guyu::abi::types::LookupStatus::Matched => Self::Matched,
                    $m::guyu::abi::types::LookupStatus::NoMatch => Self::NoMatch,
                }
            }
        }

        impl From<guyu_core::MediaInfo> for $m::guyu::abi::types::MediaInfo {
            fn from(v: guyu_core::MediaInfo) -> Self {
                Self {
                    status: v.status.into(),
                    source: v.source,
                    media_id: v.media_id,
                    title: v.title,
                    year: v.year,
                    overview: v.overview,
                    poster_url: v.poster_url,
                    season: v.season,
                    latest_aired: v.latest_aired,
                    aired: v.aired,
                }
            }
        }
        impl From<$m::guyu::abi::types::MediaInfo> for guyu_core::MediaInfo {
            fn from(v: $m::guyu::abi::types::MediaInfo) -> Self {
                Self {
                    status: v.status.into(),
                    source: v.source,
                    media_id: v.media_id,
                    title: v.title,
                    year: v.year,
                    overview: v.overview,
                    poster_url: v.poster_url,
                    season: v.season,
                    latest_aired: v.latest_aired,
                    aired: v.aired,
                }
            }
        }

        impl From<guyu_core::PublishedFile> for $m::guyu::abi::types::PublishedFile {
            fn from(v: guyu_core::PublishedFile) -> Self {
                Self {
                    source: v.source,
                    target: v.target,
                    size: v.size,
                }
            }
        }
        impl From<$m::guyu::abi::types::PublishedFile> for guyu_core::PublishedFile {
            fn from(v: $m::guyu::abi::types::PublishedFile) -> Self {
                Self {
                    source: v.source,
                    target: v.target,
                    size: v.size,
                }
            }
        }
    };
}

define_conversions!(extension);

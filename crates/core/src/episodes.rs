//! 集数区间解析：把 `1-5`、`3`、`1-3,7,9-10` 这类客户端输入展开成有序、去重的集号列表。
//!
//! 官方客户端（`guyu-cli` 与 `guyu-telegram-bot`）都用 [`EpisodeSet`] 把区间展开后交给宿主的
//! `POST /api/v1/tasks/batch-create` 批量建任务，共享同一套语法、上限与错误文案。

use std::{collections::BTreeSet, fmt};

/// 一次区间请求最多展开的集数，与宿主 `batch-create` 的单次上限（100 条）对齐。
/// 更大的范围由客户端提示用户拆开，而不是静默分批。
pub const MAX_RANGE_EPISODES: usize = 100;

/// 单集号的上限，与宿主的 `episode` 字段校验上限（9999）一致。
pub const MAX_EPISODE: u32 = 9999;

/// 解析后的集数集合：升序、去重。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeSet {
    episodes: Vec<u32>,
}

impl EpisodeSet {
    /// 解析集数区间。片段用逗号分隔，每个片段是单集 `N` 或闭区间 `N-M`。
    ///
    /// 输出按集号升序并去重：`3,1-2` 与 `1-3` 得到同一份结果。
    ///
    /// # Errors
    ///
    /// 输入为空、片段不是数字、区间反序（`5-1`）、集号为 0 或超过 [`MAX_EPISODE`]、
    /// 总数超过 [`MAX_RANGE_EPISODES`] 时返回 [`EpisodeSetError`]。
    pub fn parse(input: &str) -> Result<Self, EpisodeSetError> {
        let mut set = BTreeSet::new();
        for fragment in input.split(',') {
            let fragment = fragment.trim();
            if fragment.is_empty() {
                return Err(EpisodeSetError::invalid(fragment));
            }

            if let Some((start, end)) = fragment.split_once('-') {
                let (start, end) = (start.trim(), end.trim());
                let start =
                    parse_episode(start).ok_or_else(|| EpisodeSetError::invalid(fragment))?;
                let end = parse_episode(end).ok_or_else(|| EpisodeSetError::invalid(fragment))?;
                validate_episode(start)?;
                validate_episode(end)?;
                if start > end {
                    return Err(EpisodeSetError::Reversed { start, end });
                }
                set.extend(start..=end);
            } else {
                let episode =
                    parse_episode(fragment).ok_or_else(|| EpisodeSetError::invalid(fragment))?;
                validate_episode(episode)?;
                set.insert(episode);
            }

            if set.len() > MAX_RANGE_EPISODES {
                return Err(EpisodeSetError::TooMany);
            }
        }

        Ok(Self {
            episodes: set.into_iter().collect(),
        })
    }

    /// 展开后的集号，升序、无重复。
    pub fn episodes(&self) -> &[u32] {
        &self.episodes
    }

    /// 集数数量。
    pub fn len(&self) -> usize {
        self.episodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.episodes.is_empty()
    }

    /// 紧凑展示，连续集号合并成区间，如 `1-5`、`1-3、7`（沿用整理规则的顿号风格）。
    pub fn display(&self) -> String {
        crate::organizer::format_episode_ranges(&self.episodes)
    }
}

/// 把单个片段解析成集号；不是十进制非负整数时返回 `None`。
fn parse_episode(raw: &str) -> Option<u32> {
    raw.parse().ok()
}

/// 集号必须在 1 到 [`MAX_EPISODE`] 之间；0 单独归类，提示更准确。
fn validate_episode(episode: u32) -> Result<(), EpisodeSetError> {
    if episode == 0 {
        return Err(EpisodeSetError::Zero);
    }
    if episode > MAX_EPISODE {
        return Err(EpisodeSetError::OutOfRange(episode));
    }
    Ok(())
}

/// 区间解析失败的原因，`Display` 输出可直接展示给用户的中文文案。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EpisodeSetError {
    /// 片段为空或不是 `N` / `N-M` 形式。
    InvalidFragment(String),
    /// 集号为 0。
    Zero,
    /// 集号超过 [`MAX_EPISODE`]。
    OutOfRange(u32),
    /// 区间起点大于终点，如 `5-1`。
    Reversed { start: u32, end: u32 },
    /// 展开后总数超过 [`MAX_RANGE_EPISODES`]。
    TooMany,
}

impl EpisodeSetError {
    fn invalid(fragment: &str) -> Self {
        EpisodeSetError::InvalidFragment(fragment.to_string())
    }
}

impl fmt::Display for EpisodeSetError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EpisodeSetError::InvalidFragment(fragment) => {
                write!(formatter, "无法解析集数片段「{fragment}」")
            }
            EpisodeSetError::Zero => {
                write!(formatter, "集号必须是 1 到 {MAX_EPISODE} 之间的整数")
            }
            EpisodeSetError::OutOfRange(episode) => {
                write!(formatter, "集号 {episode} 超出范围（1 到 {MAX_EPISODE}）")
            }
            EpisodeSetError::Reversed { start, end } => {
                write!(formatter, "区间起点 {start} 大于终点 {end}")
            }
            EpisodeSetError::TooMany => write!(
                formatter,
                "一次最多 {MAX_RANGE_EPISODES} 集，请拆成多个区间"
            ),
        }
    }
}

impl std::error::Error for EpisodeSetError {}

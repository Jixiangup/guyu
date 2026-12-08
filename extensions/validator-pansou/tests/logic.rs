//! validator-pansou 的纯逻辑测试：集号识别、噪声过滤、全集判定、排序键、去重。

use std::cmp::Reverse;

use guyu_validator_pansou::guyu::abi::types::Candidate;
use guyu_validator_pansou::{
    candidate_episodes, contains_full_keyword, dedup, episode_number, is_full, is_noise, rank,
};

fn candidate(
    id: &str,
    title: &str,
    url: &str,
    size: Option<u64>,
    files: &[&str],
    meta: &str,
) -> Candidate {
    Candidate {
        id: id.to_string(),
        title: title.to_string(),
        share_url: url.to_string(),
        source: "pansou".to_string(),
        size,
        files: files.iter().map(|f| (*f).to_string()).collect(),
        meta: meta.to_string(),
    }
}

#[test]
fn episode_number_reads_common_forms() {
    assert_eq!(episode_number("凡人修仙传.S01E203.mkv"), Some(203));
    assert_eq!(episode_number("凡人修仙传 EP203.mp4"), Some(203));
    assert_eq!(episode_number("凡人修仙传 第203集.mkv"), Some(203));
    assert_eq!(episode_number("203.mkv"), Some(203));
}

#[test]
fn episode_number_rejects_noise() {
    assert_eq!(episode_number("sample.mkv"), None);
    assert_eq!(episode_number("预告 203.mkv"), None);
    assert_eq!(episode_number("凡人修仙传 特别篇.mkv"), None);
}

#[test]
fn episode_number_rejects_bare_resolution_like_numbers() {
    // 裸数字更像分辨率：1080/2160 直接放弃识别，避免把 "1080p" 当成第 1080 集
    assert_eq!(episode_number("1080.mp4"), None);
    assert_eq!(episode_number("2160.mp4"), None);
    // 带 EP 前缀时按集号处理（长剧集确实会有 EP1080）
    assert_eq!(episode_number("EP1080.mp4"), Some(1080));
}

#[test]
fn is_noise_flags_samples_and_trailers() {
    assert!(is_noise("sample.mkv"));
    assert!(is_noise("Trailer.mp4"));
    assert!(is_noise("凡人修仙传 预告.mkv"));
    assert!(!is_noise("凡人修仙传.S01E203.mkv"));
}

#[test]
fn contains_full_keyword_matches_chinese_and_english() {
    assert!(contains_full_keyword("全集合集"));
    assert!(contains_full_keyword("FULL SEASON"));
    assert!(!contains_full_keyword("第 12 集"));
}

#[test]
fn is_full_prefers_meta_flag_then_title() {
    let flagged = candidate(
        "c1",
        "凡人修仙传",
        "https://pan.quark.cn/s/a",
        None,
        &[],
        r#"{"full":true}"#,
    );
    assert!(is_full(&flagged));

    let by_title = candidate(
        "c2",
        "凡人修仙传 全季",
        "https://pan.quark.cn/s/b",
        None,
        &[],
        "{}",
    );
    assert!(is_full(&by_title));

    let single = candidate(
        "c3",
        "凡人修仙传 S01E203",
        "https://pan.quark.cn/s/c",
        None,
        &[],
        "{}",
    );
    assert!(!is_full(&single));
}

#[test]
fn candidate_episodes_collects_and_sorts_files() {
    let c = candidate(
        "c1",
        "凡人修仙传",
        "https://pan.quark.cn/s/a",
        None,
        &[
            "凡人修仙传.S01E203.mkv",
            "凡人修仙传.S01E201.mkv",
            "凡人修仙传.S01E203.1080p.mkv",
        ],
        "{}",
    );
    assert_eq!(candidate_episodes(&c), vec![201, 203]);
}

#[test]
fn candidate_episodes_falls_back_to_title() {
    let c = candidate(
        "c1",
        "凡人修仙传 第 12 集",
        "https://pan.quark.cn/s/a",
        None,
        &[],
        "{}",
    );
    assert_eq!(candidate_episodes(&c), vec![12]);
}

#[test]
fn rank_puts_episode_match_first() {
    let matched = candidate(
        "a",
        "S01E203",
        "u1",
        Some(100),
        &["凡人修仙传.S01E203.mkv"],
        "{}",
    );
    let unmatched = candidate(
        "b",
        "全集",
        "u2",
        Some(100),
        &["凡人修仙传.S01E201.mkv"],
        "{}",
    );

    let key_matched = rank(&matched, Some(203));
    let key_unmatched = rank(&unmatched, Some(203));
    assert!(key_matched < key_unmatched, "命中目标集的候选应排在前面");
}

#[test]
fn rank_prefers_larger_size_when_otherwise_equal() {
    let small = candidate(
        "a",
        "凡人修仙传.S01E203",
        "u1",
        Some(100),
        &["凡人修仙传.S01E203.mkv"],
        "{}",
    );
    let large = candidate(
        "b",
        "凡人修仙传.S01E203",
        "u2",
        Some(999),
        &["凡人修仙传.S01E203.mkv"],
        "{}",
    );

    let key_small = rank(&small, Some(203));
    let key_large = rank(&large, Some(203));
    assert!(key_large < key_small, "集数相同、大小更大者优先");
}

#[test]
fn rank_uses_reverse_for_size_ordering() {
    let c = candidate(
        "a",
        "S01E203",
        "u1",
        Some(100),
        &["凡人修仙传.S01E203.mkv"],
        "{}",
    );
    let key = rank(&c, Some(203));
    assert_eq!(key.3, Reverse(100));
}

#[test]
fn dedup_keeps_first_of_same_share_url() {
    let first = candidate("a", "一", "https://pan.quark.cn/s/same", None, &[], "{}");
    let second = candidate("b", "二", "https://pan.quark.cn/s/same", None, &[], "{}");
    let other = candidate("c", "三", "https://pan.quark.cn/s/other", None, &[], "{}");

    let kept = dedup(vec![first, second, other]);
    assert_eq!(kept.len(), 2);
    assert_eq!(kept[0].id, "a");
    assert_eq!(kept[1].id, "c");
}

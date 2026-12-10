//! validator-pansou 的纯逻辑测试：集号识别、噪声过滤、全集判定、排序键、去重。

use std::cmp::Reverse;

use guyu_extension_api as guyu;

use guyu::abi::types::Candidate;
use guyu_validator_pansou::{
    Targets, candidate_episodes, contains_full_keyword, dedup, episode_number, is_full, is_noise,
    local_episode_filter, parse_quark_share, rank, share_identity,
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
fn dedup_merges_only_same_share_and_same_passcode() {
    let first = candidate("a", "一", "https://pan.quark.cn/s/same", None, &[], "{}");
    let second = candidate("b", "二", "https://pan.quark.cn/s/same", None, &[], "{}");
    let other = candidate("c", "三", "https://pan.quark.cn/s/other", None, &[], "{}");
    // 同一分享、不同提取码：可能是不同内容，不能合并。
    let other_passcode = candidate(
        "d",
        "四",
        "https://pan.quark.cn/s/same?pwd=abcd",
        None,
        &[],
        "{}",
    );

    let kept = dedup(vec![first, second, other, other_passcode]);
    assert_eq!(kept.len(), 3);
    assert_eq!(kept[0].id, "a");
    assert_eq!(kept[1].id, "c");
    assert_eq!(kept[2].id, "d");
    assert_ne!(
        share_identity("https://pan.quark.cn/s/same"),
        share_identity("https://pan.quark.cn/s/same?pwd=abcd")
    );
}

#[test]
fn parse_quark_share_extracts_id_and_passcode() {
    assert_eq!(
        parse_quark_share("https://pan.quark.cn/s/2cdf0158c11f"),
        Some(("2cdf0158c11f".to_string(), String::new()))
    );
    assert_eq!(
        parse_quark_share("https://pan.quark.cn/s/abc123?pwd=x9Z1"),
        Some(("abc123".to_string(), "x9Z1".to_string()))
    );
}

#[test]
fn parse_quark_share_rejects_other_links() {
    assert_eq!(parse_quark_share("https://115cdn.com/s/abc"), None);
    assert_eq!(parse_quark_share("https://pan.quark.cn/other/abc"), None);
    assert_eq!(parse_quark_share("https://pan.quark.cn/s/"), None);
    assert_eq!(parse_quark_share("not a url"), None);
}

#[test]
fn local_filter_drops_non_quark_and_wrong_episode_candidates() {
    use guyu_validator_pansou::local_episode_filter;

    let quark_201 = candidate(
        "c1",
        "凡人修仙传",
        "https://pan.quark.cn/s/aaa",
        None,
        &["凡人修仙传.S01E201.mkv"],
        "{}",
    );
    let quark_200 = candidate(
        "c2",
        "凡人修仙传",
        "https://pan.quark.cn/s/bbb",
        None,
        &["凡人修仙传.S01E200.mkv"],
        "{}",
    );
    let non_quark = candidate(
        "c3",
        "凡人修仙传(115网盘)",
        "https://115cdn.com/s/abc",
        None,
        &[],
        "{}",
    );
    let full_pack = candidate(
        "c4",
        "凡人修仙传 全集合集",
        "https://pan.quark.cn/s/ddd",
        None,
        &[],
        r#"{"full":true}"#,
    );
    let title_episode = candidate(
        "c5",
        "凡人修仙传 第201集",
        "https://pan.quark.cn/s/eee",
        None,
        &[],
        "{}",
    );

    let kept = local_episode_filter(
        vec![
            quark_201.clone(),
            quark_200.clone(),
            non_quark.clone(),
            full_pack.clone(),
            title_episode.clone(),
        ],
        &Targets::Episodes(vec![201]),
    );
    let ids: Vec<String> = kept.iter().map(|c| c.id.clone()).collect();
    assert_eq!(
        ids,
        vec!["c1", "c4", "c5"],
        "保留含 201 集与无法判断的全集包；剔除 200 集与非夸克候选"
    );
}

//! validator-pansou 的纯逻辑测试：季/集识别、噪声过滤、全集判定、排序键、去重、本地过滤。

use std::cmp::Reverse;

use guyu_extension_api as guyu;

use guyu::abi::types::Candidate;
use guyu_validator_pansou::{
    Targets, candidate_episodes, candidate_title_season, contains_full_keyword, dedup,
    format_episode_ranges, is_full, is_noise, local_episode_filter, local_year_filter,
    parse_episode, parse_quark_share, rank, share_identity,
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
fn parse_episode_reads_season_and_episode_from_common_forms() {
    assert_eq!(parse_episode("凡人修仙传.S07E03.mkv"), Some((Some(7), 3)));
    assert_eq!(parse_episode("凡人修仙传.S7E3.mkv"), Some((Some(7), 3)));
    assert_eq!(parse_episode("凡人修仙传.S07.E03.mkv"), Some((Some(7), 3)));
    assert_eq!(
        parse_episode("凡人修仙传 第7季 第3集.mkv"),
        Some((Some(7), 3))
    );
    assert_eq!(
        parse_episode("凡人修仙传 第七季 03.mkv"),
        Some((Some(7), 3))
    );
    assert_eq!(
        parse_episode("凡人修仙传 S07 第3集.mkv"),
        Some((Some(7), 3))
    );
    assert_eq!(
        parse_episode("凡人修仙传 第3集 S07.mkv"),
        Some((Some(7), 3))
    );
    assert_eq!(parse_episode("凡人修仙传 第3集.mkv"), Some((None, 3)));
    assert_eq!(parse_episode("凡人修仙传 EP3.mp4"), Some((None, 3)));
    assert_eq!(parse_episode("03.mkv"), Some((None, 3)));
    // 综艺按「期」编号；有上下两集时，第 10 期上/下对应连续的第 19/20 集。
    assert_eq!(
        parse_episode("现在就出发 第四季 第10期上：出发.mp4"),
        Some((Some(4), 19))
    );
    assert_eq!(
        parse_episode("现在就出发 第10期下：出发.mp4"),
        Some((None, 20))
    );
    assert_eq!(parse_episode("现在就出发 第20期.mp4"), Some((None, 20)));
}

#[test]
fn parse_episode_rejects_noise_and_multi_episode_files() {
    assert_eq!(parse_episode("sample.mkv"), None);
    assert_eq!(parse_episode("预告 203.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传 特别篇.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传 番外 03.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传.S01E01-E02.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传 第1-2集.mkv"), None);
}

#[test]
fn parse_episode_rejects_bare_resolution_like_numbers() {
    // 裸数字更像分辨率：1080/2160 直接放弃识别，避免把 "1080p" 当成第 1080 集
    assert_eq!(parse_episode("1080.mp4"), None);
    assert_eq!(parse_episode("2160.mp4"), None);
    // 带 EP 前缀时按集号处理（长剧集确实会有 EP1080）
    assert_eq!(parse_episode("EP1080.mp4"), Some((None, 1080)));
}

#[test]
fn is_noise_flags_samples_and_trailers() {
    assert!(is_noise("sample.mkv"));
    assert!(is_noise("Trailer.mp4"));
    assert!(is_noise("凡人修仙传 预告.mkv"));
    assert!(!is_noise("凡人修仙传.S07E203.mkv"));
}

#[test]
fn contains_full_keyword_matches_chinese_and_english() {
    assert!(contains_full_keyword("全集合集"));
    assert!(contains_full_keyword("FULL SEASON"));
    assert!(!contains_full_keyword("第 12 集"));
}

#[test]
fn format_episode_ranges_collapses_consecutive_numbers() {
    assert_eq!(format_episode_ranges(&[1, 2, 3, 7, 9, 10]), "1-3、7、9-10");
    assert_eq!(format_episode_ranges(&[5]), "5");
    assert_eq!(format_episode_ranges(&[3, 1, 2, 2]), "1-3");
    assert_eq!(format_episode_ranges(&[]), "");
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
fn candidate_episodes_filters_by_target_season() {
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
    assert_eq!(candidate_episodes(&c, 1), vec![201, 203]);
    assert!(
        candidate_episodes(&c, 2).is_empty(),
        "第一季的文件不能算进第二季"
    );
}

#[test]
fn candidate_episodes_treats_unmarked_files_as_any_season() {
    let c = candidate(
        "c1",
        "凡人修仙传",
        "https://pan.quark.cn/s/a",
        None,
        &["凡人修仙传 第203集.mkv"],
        "{}",
    );
    assert_eq!(candidate_episodes(&c, 1), vec![203]);
    assert_eq!(candidate_episodes(&c, 7), vec![203]);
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
    assert_eq!(candidate_episodes(&c, 1), vec![12]);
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

    let key_matched = rank(&matched, Some((1, 203)));
    let key_unmatched = rank(&unmatched, Some((1, 203)));
    assert!(key_matched < key_unmatched, "命中目标集的候选应排在前面");
}

#[test]
fn rank_ignores_a_same_episode_from_another_season() {
    let wrong_season = candidate(
        "a",
        "S07E203",
        "u1",
        Some(100),
        &["凡人修仙传.S07E203.mkv"],
        "{}",
    );
    let matched = candidate(
        "b",
        "S01E203",
        "u2",
        Some(100),
        &["凡人修仙传.S01E203.mkv"],
        "{}",
    );

    let key_wrong = rank(&wrong_season, Some((1, 203)));
    let key_matched = rank(&matched, Some((1, 203)));
    assert!(key_matched < key_wrong, "季不符的同集号不算命中");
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

    let key_small = rank(&small, Some((1, 203)));
    let key_large = rank(&large, Some((1, 203)));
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
    let key = rank(&c, Some((1, 203)));
    assert_eq!(key.6, Reverse(100));
}

#[test]
fn rank_prefers_a_named_season_over_a_generic_full_archive_for_one_episode() {
    let archive = candidate(
        "c4",
        "武动乾坤剧集4K全集超高清在线观看资源",
        "https://pan.quark.cn/s/archive",
        None,
        &["05.zip"],
        r#"{"coverage":"complete","covered_episodes":[5]}"#,
    );
    let named = candidate(
        "c3",
        "武动乾坤 第七季",
        "https://pan.quark.cn/s/named",
        None,
        &["S07E05(正式版).2160p.WEB-DL.mp4"],
        r#"{"coverage":"complete","covered_episodes":[5]}"#,
    );

    let archive_key = rank(&archive, Some((7, 5)));
    let named_key = rank(&named, Some((7, 5)));
    assert!(
        named_key < archive_key,
        "明确写着目标季的直出视频应排在只有『全集』字样的通用压缩包前面"
    );
}

#[test]
fn rank_prefers_a_single_verified_video_over_duplicate_variants() {
    let single = candidate(
        "c17",
        "武动乾坤 第七季 (2026)",
        "https://pan.quark.cn/s/single",
        None,
        &["05.mkv"],
        r#"{"coverage":"complete","covered_episodes":[5]}"#,
    );
    let variants = candidate(
        "c3",
        "武动乾坤 第七季 (2026)",
        "https://pan.quark.cn/s/variants",
        None,
        &["S07E05.2160p.mp4", "S07E05.mp4"],
        r#"{"coverage":"complete","covered_episodes":[5]}"#,
    );

    assert!(
        rank(&single, Some((7, 5))) < rank(&variants, Some((7, 5))),
        "同一集有多个备选版本时，优先选只有一个明确文件的候选，避免重复下载同一集"
    );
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
        &Targets::Episodes {
            season: 1,
            episodes: vec![201],
        },
    );
    let ids: Vec<String> = kept.iter().map(|c| c.id.clone()).collect();
    assert_eq!(
        ids,
        vec!["c1", "c4", "c5"],
        "保留含 201 集与无法判断的全集包；剔除 200 集与非夸克候选"
    );
}

#[test]
fn candidate_title_season_reads_digit_and_chinese_markers() {
    let chinese = candidate(
        "c1",
        "现在就出发 第二季",
        "https://pan.quark.cn/s/a",
        None,
        &[],
        "{}",
    );
    assert_eq!(candidate_title_season(&chinese), Some(2));

    let digits = candidate(
        "c2",
        "现在就出发 第4季",
        "https://pan.quark.cn/s/b",
        None,
        &[],
        "{}",
    );
    assert_eq!(candidate_title_season(&digits), Some(4));

    let unknown = candidate(
        "c3",
        "现在就出发 全季",
        "https://pan.quark.cn/s/c",
        None,
        &[],
        "{}",
    );
    assert_eq!(candidate_title_season(&unknown), None);
}

#[test]
fn local_filter_drops_titles_from_another_season_before_inspection() {
    let targets = Targets::Episodes {
        season: 4,
        episodes: vec![20],
    };
    let candidates = vec![
        candidate(
            "s2",
            "现在就出发 第二季",
            "https://pan.quark.cn/s/a",
            None,
            &[],
            "{}",
        ),
        candidate(
            "s4",
            "现在就出发 第四季",
            "https://pan.quark.cn/s/b",
            None,
            &[],
            "{}",
        ),
        candidate(
            "unknown",
            "现在就出发",
            "https://pan.quark.cn/s/c",
            None,
            &[],
            "{}",
        ),
    ];

    let kept = local_episode_filter(candidates, &targets);
    let ids: Vec<&str> = kept.iter().map(|candidate| candidate.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["s4", "unknown"],
        "标题写明别的季的候选应在盘点前剔除"
    );
}

#[test]
fn year_filter_rejects_remakes_of_other_years() {
    let candidates = vec![
        candidate(
            "c1",
            "悲惨世界 Les Misérables (2019)",
            "https://pan.quark.cn/s/a",
            None,
            &["Les.Miserables.2019.mp4"],
            "{}",
        ),
        candidate(
            "c2",
            "悲惨世界",
            "https://pan.quark.cn/s/b",
            None,
            &["Les.Miserables.2012.2160p.mkv"],
            "{}",
        ),
        candidate(
            "c3",
            "悲惨世界",
            "https://pan.quark.cn/s/c",
            None,
            &["Les.Miserables.2026.WEB-DL.mp4"],
            "{}",
        ),
        candidate(
            "c4",
            "悲惨世界",
            "https://pan.quark.cn/s/d",
            None,
            &["Les.Miserables.1080p.mp4"],
            "{}",
        ),
    ];
    let (kept, rejected) = local_year_filter(candidates, Some(2026));
    let ids: Vec<&str> = kept.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, vec!["c3", "c4"]);
    assert_eq!(rejected.into_iter().collect::<Vec<_>>(), vec![2012, 2019]);
}

#[test]
fn local_filter_drops_candidates_from_another_season() {
    let season_seven = candidate(
        "c1",
        "凡人修仙传 第七季",
        "https://pan.quark.cn/s/aaa",
        None,
        &["凡人修仙传.S07E201.mkv"],
        "{}",
    );
    let unknown = candidate(
        "c2",
        "凡人修仙传 全集合集",
        "https://pan.quark.cn/s/bbb",
        None,
        &[],
        "{}",
    );

    let kept = local_episode_filter(
        vec![season_seven.clone(), unknown.clone()],
        &Targets::Episodes {
            season: 1,
            episodes: vec![201],
        },
    );
    let ids: Vec<String> = kept.iter().map(|c| c.id.clone()).collect();
    assert_eq!(
        ids,
        vec!["c2"],
        "只带第七季集号的候选明显不含第一季目标，应被剔除；无法判断的全集包保留"
    );
}

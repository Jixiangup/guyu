//! transfer-quark 的纯逻辑测试：季/集识别、视频判定、分享链接解析、按季转存选择。
//!
//! 这些函数不碰网络与宿主能力，可以在宿主上直接跑，不需要 wasm 运行时。

use guyu_transfer_quark::{
    ShareEntry, category_name, is_video, parse_episode, parse_share, select, select_episodes,
};

fn entry(name: &str, size: u64, dir: bool) -> ShareEntry {
    ShareEntry {
        fid: format!("fid-{name}"),
        name: name.to_string(),
        size,
        dir,
        token: format!("token-{name}"),
    }
}

#[test]
fn parse_episode_reads_season_and_episode_from_common_naming() {
    assert_eq!(
        parse_episode("凡人修仙传.S07E03.2160p.mkv"),
        Some((Some(7), 3))
    );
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
}

#[test]
fn parse_episode_ignores_samples_multi_episode_and_resolutions() {
    assert_eq!(parse_episode("EP1080.mp4"), None);
    assert_eq!(parse_episode("sample.mkv"), None);
    assert_eq!(parse_episode("trailer-203.mkv"), None);
    assert_eq!(parse_episode("预告 203.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传 特别篇.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传 番外 03.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传.S01E01-E02.mkv"), None);
    assert_eq!(parse_episode("凡人修仙传 第1-2集.mkv"), None);
    assert_eq!(parse_episode("2160.mkv"), None);
}

#[test]
fn is_video_accepts_containers_and_zip() {
    assert!(is_video("a.mkv"));
    assert!(is_video("a.MP4"));
    assert!(is_video("a.m2ts"));
    // zip 是单集压缩包：转存后由宿主解压入库
    assert!(is_video("a.zip"));
    assert!(!is_video("noext"));
}

#[test]
fn parse_share_extracts_id_and_passcode() {
    let (id, pwd) = parse_share("https://pan.quark.cn/s/abc123?pwd=xyz9").expect("解析分享链接");
    assert_eq!(id, "abc123");
    assert_eq!(pwd, "xyz9");

    let (id, pwd) = parse_share("https://pan.quark.cn/s/abc123").expect("解析无提取码链接");
    assert_eq!(id, "abc123");
    assert!(pwd.is_empty());
}

#[test]
fn parse_share_trims_trailing_punctuation() {
    let (id, _) = parse_share("https://pan.quark.cn/s/abc123。").expect("去掉尾部标点");
    assert_eq!(id, "abc123");
}

#[test]
fn parse_share_rejects_other_hosts() {
    assert!(parse_share("https://example.com/s/abc123").is_err());
    assert!(parse_share("not-a-url").is_err());
    assert!(parse_share("https://pan.quark.cn/s/").is_err());
}

#[test]
fn select_prefers_exact_episode_file() {
    let share = vec![
        entry("凡人修仙传.S01E202.mkv", 900, false),
        entry("凡人修仙传.S01E203.mkv", 1000, false),
    ];
    let picked = select(&share, 1, Some(203), &[]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].name, "凡人修仙传.S01E203.mkv");
    let many = select_episodes(&share, 1, &[202, 203]);
    assert_eq!(many.len(), 2);
    assert_eq!(many[0].name, "凡人修仙传.S01E202.mkv");
    assert_eq!(many[1].name, "凡人修仙传.S01E203.mkv");
}

#[test]
fn select_only_takes_files_from_the_target_season() {
    let share = vec![
        entry("凡人修仙传.S01E03.mkv", 1000, false),
        entry("凡人修仙传.S07E03.mkv", 2000, false),
    ];

    let picked = select(&share, 7, Some(3), &[]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].name, "凡人修仙传.S07E03.mkv");

    let picked = select(&share, 1, Some(3), &[]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].name, "凡人修仙传.S01E03.mkv");

    let other_season = vec![entry("凡人修仙传.S07E03.mkv", 2000, false)];
    assert!(
        select(&other_season, 1, Some(3), &[]).is_empty(),
        "只有第七季文件时不能当成第一季的第 3 集"
    );
}

#[test]
fn select_accepts_unmarked_files_in_any_season() {
    let share = vec![entry("凡人修仙传 第3集.mkv", 1000, false)];
    assert_eq!(select(&share, 7, Some(3), &[]).len(), 1);
    assert_eq!(select(&share, 1, Some(3), &[]).len(), 1);
}

#[test]
fn select_keeps_largest_duplicate_episode() {
    let share = vec![
        entry("凡人修仙传.S01E203.1080p.mkv", 1000, false),
        entry("凡人修仙传.S01E203.2160p.mkv", 4000, false),
    ];
    let picked = select(&share, 1, Some(203), &[]);
    assert_eq!(picked[0].size, 4000);
}

#[test]
fn select_returns_nothing_when_episode_is_missing() {
    let share = vec![
        entry("凡人修仙传 全集", 0, true),
        entry("凡人修仙传.S01E30.mkv", 1000, false),
        entry("说明.txt", 10, false),
    ];
    assert!(select(&share, 1, Some(203), &[]).is_empty());
}

#[test]
fn select_without_episode_takes_whole_share() {
    let share = vec![entry("a.mkv", 100, false), entry("b.mkv", 200, false)];
    assert_eq!(select(&share, 1, None, &[]).len(), 2);
}

#[test]
fn select_honours_explicit_wanted_files() {
    let share = vec![entry("a.mkv", 100, false), entry("b.mkv", 200, false)];
    let picked = select(&share, 1, Some(203), &["b.mkv".to_string()]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].name, "b.mkv");
}

#[test]
fn category_name_prefers_structure_then_subject() {
    assert_eq!(category_name("movie", &[]), "电影");
    assert_eq!(category_name("series", &[]), "电视剧");
    assert_eq!(category_name("series", &["animation".to_owned()]), "动画");
    assert_eq!(category_name("series", &["variety".to_owned()]), "综艺");
}

//! transfer-quark 的纯逻辑测试：集号识别、视频判定、分享链接解析、转存选择。
//!
//! 这些函数不碰网络与宿主能力，可以在宿主上直接跑，不需要 wasm 运行时。

use guyu_transfer_quark::{
    ShareEntry, category_name, episode_number, is_video, parse_share, select, select_episodes,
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
fn episode_number_supports_common_naming() {
    assert_eq!(episode_number("凡人修仙传.S01E203.2160p.mkv"), Some(203));
    assert_eq!(episode_number("凡人修仙传 EP203.mp4"), Some(203));
    assert_eq!(episode_number("凡人修仙传 第203集.mkv"), Some(203));
    assert_eq!(episode_number("203.mkv"), Some(203));
}

#[test]
fn episode_number_ignores_samples_and_resolutions() {
    assert_eq!(episode_number("EP1080.mp4"), None);
    assert_eq!(episode_number("sample.mkv"), None);
    assert_eq!(episode_number("trailer-203.mkv"), None);
    assert_eq!(episode_number("预告 203.mkv"), None);
    assert_eq!(episode_number("2160.mkv"), None);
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
    let picked = select(&share, Some(203), &[]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].name, "凡人修仙传.S01E203.mkv");
    let many = select_episodes(&share, &[202, 203]);
    assert_eq!(many.len(), 2);
    assert_eq!(many[0].name, "凡人修仙传.S01E202.mkv");
    assert_eq!(many[1].name, "凡人修仙传.S01E203.mkv");
}

#[test]
fn select_keeps_largest_duplicate_episode() {
    let share = vec![
        entry("凡人修仙传.S01E203.1080p.mkv", 1000, false),
        entry("凡人修仙传.S01E203.2160p.mkv", 4000, false),
    ];
    let picked = select(&share, Some(203), &[]);
    assert_eq!(picked[0].size, 4000);
}

#[test]
fn select_returns_nothing_when_episode_is_missing() {
    let share = vec![
        entry("凡人修仙传 全集", 0, true),
        entry("凡人修仙传.S01E30.mkv", 1000, false),
        entry("说明.txt", 10, false),
    ];
    assert!(select(&share, Some(203), &[]).is_empty());
}

#[test]
fn select_without_episode_takes_whole_share() {
    let share = vec![entry("a.mkv", 100, false), entry("b.mkv", 200, false)];
    assert_eq!(select(&share, None, &[]).len(), 2);
}

#[test]
fn select_honours_explicit_wanted_files() {
    let share = vec![entry("a.mkv", 100, false), entry("b.mkv", 200, false)];
    let picked = select(&share, Some(203), &["b.mkv".to_string()]);
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].name, "b.mkv");
}

#[test]
fn category_name_maps_media_kinds() {
    assert_eq!(category_name("movie"), "电影");
    assert_eq!(category_name("anime"), "动画");
    assert_eq!(category_name("tv"), "电视剧");
    assert_eq!(category_name("unknown"), "电视剧");
}

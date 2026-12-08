//! notifier-jellyfin 的纯逻辑测试：入库判定。

use guyu_notifier_jellyfin::is_indexed;

fn indexed() -> Vec<String> {
    vec![
        "/media/tv/凡人修仙传/Season 01/凡人修仙传 S01E203.mp4".to_string(),
        "/media/movies/某电影/某电影.mkv".to_string(),
    ]
}

#[test]
fn matches_exact_path_when_media_root_is_configured() {
    assert!(is_indexed(
        "/media",
        "tv/凡人修仙传/Season 01/凡人修仙传 S01E203.mp4",
        &indexed()
    ));
    assert!(is_indexed(
        "/media/",
        "tv/凡人修仙传/Season 01/凡人修仙传 S01E203.mp4",
        &indexed()
    ));
}

#[test]
fn rejects_other_episode_or_other_root() {
    assert!(!is_indexed(
        "/media",
        "tv/凡人修仙传/Season 01/凡人修仙传 S01E204.mp4",
        &indexed()
    ));
    assert!(!is_indexed(
        "/library",
        "tv/凡人修仙传/Season 01/凡人修仙传 S01E203.mp4",
        &indexed()
    ));
}

#[test]
fn falls_back_to_suffix_match_without_media_root() {
    assert!(is_indexed(
        "",
        "tv/凡人修仙传/Season 01/凡人修仙传 S01E203.mp4",
        &indexed()
    ));
    assert!(!is_indexed("", "Season 01/凡人修仙传 S01E203", &indexed()));
}

#[test]
fn empty_relative_path_never_matches() {
    assert!(!is_indexed("/media", "", &indexed()));
    assert!(!is_indexed("", "/", &indexed()));
}

//! `/xz` 命令解析测试：剧名、区间、媒体类型与各种边界。

use guyu_core::{EpisodeSet, MediaKind};
use telegram_bot::{USAGE, parse_xz};

fn parsed(text: &str) -> Result<telegram_bot::XzRequest, String> {
    parse_xz(text)
}

#[test]
fn title_with_range() {
    let request = parsed("/xz 凡人修仙传 1-5").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert_eq!(request.episodes, Some(EpisodeSet::parse("1-5").unwrap()));
    assert_eq!(request.kind, None);
}

#[test]
fn title_with_single_episode() {
    let request = parsed("/xz 凡人修仙传 203").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert_eq!(
        request.episodes.map(|s| s.episodes().to_vec()),
        Some(vec![203])
    );
}

#[test]
fn title_with_mixed_ranges() {
    let request = parsed("/xz 凡人修仙传 1-3,7,9-10").expect("合法命令");
    assert_eq!(
        request.episodes.map(|set| set.episodes().to_vec()),
        Some(vec![1, 2, 3, 7, 9, 10])
    );
}

#[test]
fn title_only_means_completion() {
    let request = parsed("/xz 凡人修仙传").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert_eq!(request.episodes, None);
    assert_eq!(request.kind, None);
}

#[test]
fn single_digit_word_is_title() {
    // `/xz 1917` 里的 1917 是电影名，不是集数
    let request = parsed("/xz 1917").expect("合法命令");
    assert_eq!(request.title, "1917");
    assert_eq!(request.episodes, None);
}

#[test]
fn trailing_kind_is_parsed() {
    let request = parsed("/xz 1917 movie").expect("合法命令");
    assert_eq!(request.title, "1917");
    assert_eq!(request.kind, Some(MediaKind::Movie));

    let request = parsed("/xz 凡人修仙传 1-5 series").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert_eq!(request.kind, Some(MediaKind::Series));
}

#[test]
fn title_ending_with_number_keeps_episode() {
    // 剧名本身带数字时，最后一词仍是集数
    let request = parsed("/xz 少年歌行2 5").expect("合法命令");
    assert_eq!(request.title, "少年歌行2");
    assert_eq!(
        request.episodes.map(|s| s.episodes().to_vec()),
        Some(vec![5])
    );
}

#[test]
fn command_with_bot_username_suffix() {
    let request = parsed("/xz@SomeBot 凡人修仙传 3").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
}

#[test]
fn missing_args_reports_usage() {
    assert_eq!(parse_xz("/xz"), Err(USAGE.to_string()));
}

#[test]
fn non_xz_command_is_rejected() {
    assert!(parse_xz("/list").is_err());
    assert!(parse_xz("随便一句话").is_err());
}

#[test]
fn invalid_range_reports_reason() {
    let error = parse_xz("/xz 凡人修仙传 5-1").unwrap_err();
    assert!(error.contains("起点 5 大于终点 1"), "实际错误：{error}");

    let error = parse_xz("/xz 凡人修仙传 0").unwrap_err();
    assert!(error.contains("1 到 9999"), "实际错误：{error}");

    let error = parse_xz("/xz 凡人修仙传 10000").unwrap_err();
    assert!(error.contains("超出范围"), "实际错误：{error}");
}

#[test]
fn trailing_force_marks_replace() {
    let request = parsed("/xz 凡人修仙传 1-5 force").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert!(request.force, "末尾 force 应开启强制替换");

    let request = parsed("/xz 凡人修仙传 force").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert!(request.force);
    assert_eq!(request.episodes, None);

    let request = parsed("/xz 凡人修仙传 203 series force").expect("合法命令");
    assert_eq!(request.kind, Some(MediaKind::Series));
    assert!(request.force);
}

#[test]
fn trailing_share_link_skips_search() {
    let request =
        parsed("/xz 凡人修仙传 110 https://pan.quark.cn/s/b4f238ea66ad").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert_eq!(
        request.episodes.map(|s| s.episodes().to_vec()),
        Some(vec![110])
    );
    assert_eq!(
        request.link.as_deref(),
        Some("https://pan.quark.cn/s/b4f238ea66ad")
    );

    let request =
        parsed("/xz 凡人修仙传 https://pan.quark.cn/s/abc123?pwd=x9Z1 force").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传");
    assert!(request.force);
    assert_eq!(
        request.link.as_deref(),
        Some("https://pan.quark.cn/s/abc123?pwd=x9Z1")
    );

    let request = parsed("/xz 凡人修仙传 1-5").expect("合法命令");
    assert_eq!(request.link, None, "没有链接时为空");
}

#[test]
fn single_force_word_is_title() {
    // 只剩一个词时 force 是剧名，不是开关
    let request = parsed("/xz force").expect("合法命令");
    assert_eq!(request.title, "force");
    assert!(!request.force);
}

#[test]
fn garbage_tail_is_part_of_title() {
    // 不像集数的词并进剧名，与点播语义一致
    let request = parsed("/xz 凡人修仙传 abc").expect("合法命令");
    assert_eq!(request.title, "凡人修仙传 abc");
    assert_eq!(request.episodes, None);
}

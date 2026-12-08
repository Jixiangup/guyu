//! [`guyu_core::EpisodeSet`] 的区间解析测试。

use guyu_core::{EpisodeSet, EpisodeSetError, MAX_RANGE_EPISODES};

fn parsed(input: &str) -> Vec<u32> {
    EpisodeSet::parse(input)
        .unwrap_or_else(|error| panic!("{input} 解析失败：{error}"))
        .episodes()
        .to_vec()
}

#[test]
fn single_episode() {
    assert_eq!(parsed("10"), vec![10]);
}

#[test]
fn simple_range() {
    assert_eq!(parsed("1-5"), vec![1, 2, 3, 4, 5]);
}

#[test]
fn range_and_single_mix() {
    assert_eq!(parsed("1-3,7,9-10"), vec![1, 2, 3, 7, 9, 10]);
}

#[test]
fn sorted_and_deduplicated() {
    assert_eq!(parsed("3,1-2,2"), vec![1, 2, 3]);
}

#[test]
fn whitespace_around_fragments() {
    assert_eq!(parsed(" 1 - 2 , 5 "), vec![1, 2, 5]);
}

#[test]
fn reversed_range_is_error() {
    let error = EpisodeSet::parse("5-1").unwrap_err();
    assert_eq!(error, EpisodeSetError::Reversed { start: 5, end: 1 });
    assert!(error.to_string().contains("起点 5 大于终点 1"));
}

#[test]
fn zero_is_error() {
    assert_eq!(EpisodeSet::parse("0"), Err(EpisodeSetError::Zero));
    assert_eq!(EpisodeSet::parse("0-3"), Err(EpisodeSetError::Zero));
}

#[test]
fn out_of_range_is_error() {
    assert_eq!(
        EpisodeSet::parse("10000"),
        Err(EpisodeSetError::OutOfRange(10000))
    );
}

#[test]
fn garbage_fragment_is_error() {
    for input in ["", "abc", "1-", "-3", "1-2-3", "1,,2", "1.5"] {
        let error = EpisodeSet::parse(input).unwrap_err();
        assert!(
            matches!(error, EpisodeSetError::InvalidFragment(_)),
            "{input} 应报 InvalidFragment，实际 {error:?}"
        );
    }
}

#[test]
fn too_many_episodes_is_error() {
    let wide = format!("1-{}", MAX_RANGE_EPISODES + 1);
    assert_eq!(EpisodeSet::parse(&wide), Err(EpisodeSetError::TooMany));

    let exact = format!("1-{MAX_RANGE_EPISODES}");
    let set = EpisodeSet::parse(&exact).expect("恰好达到上限应当合法");
    assert_eq!(set.len(), MAX_RANGE_EPISODES);
}

#[test]
fn display_merges_consecutive_runs() {
    let set = EpisodeSet::parse("1-5,7").expect("合法区间");
    assert_eq!(set.display(), "1-5、7");
}

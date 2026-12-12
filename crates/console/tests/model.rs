//! 视图模型的纯逻辑：集号格式化与分集状态优先级。

use std::collections::BTreeSet;

use console::studio::model::{EpisodeState, Season, format_episodes, paginate_episodes};
#[test]
fn episode_ranges_use_enumeration_marks() {
    assert_eq!(format_episodes(&[9, 3, 4, 5]), "3–5、9");
    assert_eq!(format_episodes(&[12]), "12");
    assert_eq!(format_episodes(&[]), "");
}

#[test]
fn season_state_priority_matches_contract() {
    let season = Season {
        number: 1,
        count: 12,
        aired: (1..=10).collect(),
        library: vec![1, 2, 3],
        running: vec![4],
        parked: vec![5],
        failed: vec![6],
    };

    assert_eq!(season.state_of(11), EpisodeState::Unaired);
    assert_eq!(season.state_of(1), EpisodeState::InLibrary);
    assert_eq!(season.state_of(4), EpisodeState::Running);
    assert_eq!(season.state_of(5), EpisodeState::Parked);
    assert_eq!(season.state_of(6), EpisodeState::Failed);
    assert_eq!(season.state_of(7), EpisodeState::Requested);
    assert_eq!(season.missing(), vec![4, 5, 6, 7, 8, 9, 10]);
    assert_eq!(season.library_count(), 3);
    assert_eq!(season.failed_count(), 1);
}

#[test]
fn pagination_splits_by_limit() {
    let episodes: BTreeSet<u32> = (1..=202).collect();
    let pages = paginate_episodes(&episodes, 100);

    assert_eq!(pages.len(), 3);
    assert_eq!(pages[0].len(), 100);
    assert_eq!(pages[2], vec![201, 202]);
}

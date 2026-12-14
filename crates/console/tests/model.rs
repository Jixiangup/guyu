//! 视图模型的纯逻辑：集号格式化与分集状态优先级。

use std::collections::BTreeSet;

use console::studio::model::{
    EpisodeState, Season, format_episodes, paginate_episodes, relative_time,
};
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

#[test]
fn relative_time_stays_human_readable() {
    let now = 1_797_000_000_000;
    assert_eq!(relative_time(now - 5_000, now), "刚刚");
    assert_eq!(relative_time(now - 5 * 60_000, now), "5 分钟前");
    assert_eq!(relative_time(now - 3 * 3_600_000, now), "3 小时前");
    assert_eq!(relative_time(now - 2 * 86_400_000, now), "2 天前");
    assert_eq!(relative_time(now - 30 * 86_400_000, now), "7 天前");
}

#[test]
fn episode_labels_keep_the_season() {
    let mut run = console::studio::fixtures::runs()
        .into_iter()
        .find(|run| run.title == "长风渡口")
        .expect("演示运行");
    run.season = 7;
    run.episodes = vec![5, 6];
    assert_eq!(run.season_episodes_label(&[5]), "第 7 季第 5 集");
    assert_eq!(run.season_episodes_label(&[5, 6]), "第 7 季第 5–6 集");

    run.kind = console::studio::model::MediaKind::Movie;
    assert_eq!(run.season_label(), "电影");
    assert_eq!(run.season_episodes_label(&[5]), "第 5 集");
    assert_eq!(
        run.episode_label(),
        "正片",
        "电影没有集号，不能渲染成空白集"
    );
}

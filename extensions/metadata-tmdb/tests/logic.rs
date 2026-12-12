//! metadata-tmdb 的纯逻辑测试：季解析、选剧、已播出集号、凭据类型。

use guyu_metadata_tmdb::{
    Credential, aired_episodes, credential, has_season, last_episode_to_air, normalize, pick_show,
    pick_shows, resolve_title_season, resolved_season, split_season_suffix,
};
use serde_json::json;

/// 没指定季时跟着「最新播出的季」走，避免多季剧永远停在第 1 季。
#[test]
fn unspecified_season_follows_the_latest_aired_season() {
    let details = json!({
        "last_episode_to_air": {"season_number": 7, "episode_number": 3},
        "seasons": [
            {"season_number": 1, "episode_count": 12},
            {"season_number": 7, "episode_count": 24},
            {"season_number": 8, "episode_count": 0}
        ]
    });
    assert_eq!(resolved_season(&details, None), 7);
    assert_eq!(resolved_season(&details, Some(2)), 2, "显式指定季优先");
    assert_eq!(
        resolved_season(&json!({}), None),
        1,
        "没有播出信息时退回第 1 季"
    );
}

#[test]
fn pick_shows_ranks_same_name_versions_and_checks_seasons() {
    let results = json!([
        {"id": 73078, "name": "武动乾坤", "original_name": "武动乾坤", "genre_ids": [18]},
        {"id": 87007, "name": "武动乾坤", "original_name": "武动乾坤", "genre_ids": [16]},
        {"id": 1, "name": "无关", "original_name": "Other", "genre_ids": [18]}
    ]);
    let tv = pick_shows(&results, "武动乾坤", false);
    let anime = pick_shows(&results, "武动乾坤", true);
    assert_eq!(tv.first().map(|(id, _)| *id), Some(73078), "tv 优先真人版");
    assert_eq!(
        anime.first().map(|(id, _)| *id),
        Some(87007),
        "anime 优先动画版"
    );
    assert_eq!(tv.len(), 2, "同名两版都保留，季核对可以往下找");

    let drama = json!({"seasons": [{"season_number": 1, "episode_count": 44}]});
    let donghua = json!({"seasons": [
        {"season_number": 1, "episode_count": 12},
        {"season_number": 7, "episode_count": 24}
    ]});
    assert!(has_season(&drama, 1));
    assert!(!has_season(&drama, 7), "真人版没有第 7 季");
    assert!(has_season(&donghua, 7));
    assert!(!has_season(
        &json!({"seasons": [{"season_number": 8, "episode_count": 0}]}),
        8
    ));
    assert!(!has_season(&json!({}), 1));
}

fn shows() -> serde_json::Value {
    json!([
        {"id": 1, "name": "凡人修仙传（剧版）", "original_name": "凡人修仙传", "genre_ids": [18]},
        {"id": 106449, "name": "凡人修仙传", "original_name": "凡人修仙传", "genre_ids": [16, 10759]},
        {"id": 3, "name": "完全无关的剧", "original_name": "Other", "genre_ids": [18]}
    ])
}

#[test]
fn pick_show_prefers_exact_name_then_matching_genre() {
    assert_eq!(
        pick_show(&shows(), "凡人修仙传", true),
        Some((106449, "凡人修仙传".to_string()))
    );
    assert_eq!(
        pick_show(&shows(), "凡人修仙传", false).map(|(id, _)| id),
        Some(1),
        "非动画偏好应选第一条，因为它的原名也精确等于剧名且不是动画"
    );
}

#[test]
fn pick_show_ignores_punctuation_and_case() {
    let results =
        json!([{"id": 7, "name": "A Record, of Mortals", "original_name": "", "genre_ids": []}]);
    assert_eq!(
        pick_show(&results, "a record of mortals", false).map(|(id, _)| id),
        Some(7)
    );
}

#[test]
fn pick_show_refuses_unrelated_results() {
    let results =
        json!([{"id": 3, "name": "完全无关的剧", "original_name": "Other", "genre_ids": []}]);
    assert_eq!(pick_show(&results, "凡人修仙传", true), None);
    assert_eq!(pick_show(&results, "   ", true), None);
    assert_eq!(pick_show(&json!(null), "凡人修仙传", true), None);
}

#[test]
fn split_season_suffix_reads_chinese_and_english_marks() {
    assert_eq!(
        split_season_suffix("凡人修仙传 第七季"),
        ("凡人修仙传".to_string(), Some(7))
    );
    assert_eq!(
        split_season_suffix("凡人修仙传 第12部"),
        ("凡人修仙传".to_string(), Some(12))
    );
    assert_eq!(
        split_season_suffix("凡人修仙传 Season 2"),
        ("凡人修仙传".to_string(), Some(2))
    );
    assert_eq!(
        split_season_suffix("凡人修仙传 season12"),
        ("凡人修仙传".to_string(), Some(12))
    );
    assert_eq!(
        split_season_suffix("凡人修仙传·第七季。"),
        ("凡人修仙传".to_string(), Some(7))
    );
}

#[test]
fn split_season_suffix_supports_chinese_numerals_up_to_99() {
    assert_eq!(split_season_suffix("剧 第十季").1, Some(10));
    assert_eq!(split_season_suffix("剧 第十一季").1, Some(11));
    assert_eq!(split_season_suffix("剧 第二十季").1, Some(20));
    assert_eq!(split_season_suffix("剧 第九十九季").1, Some(99));
    // 超过 99 的写法不在约定范围，整条标记都不认。
    assert_eq!(
        split_season_suffix("剧 第一百季"),
        ("剧 第一百季".to_string(), None)
    );
}

#[test]
fn split_season_suffix_keeps_non_suffix_and_plain_titles() {
    assert_eq!(
        split_season_suffix("凡人修仙传"),
        ("凡人修仙传".to_string(), None)
    );
    // 季标记后面还有别的字时不属于后缀，不能把中间的字误删。
    assert_eq!(
        split_season_suffix("第七季 凡人修仙传"),
        ("第七季 凡人修仙传".to_string(), None)
    );
    // 标题本身只有季标记时无法再缩短，保留原标题。
    assert_eq!(
        split_season_suffix("第七季"),
        ("第七季".to_string(), Some(7))
    );
}

#[test]
fn resolve_title_season_prefers_query_season_over_title_suffix() {
    assert_eq!(
        resolve_title_season(Some(3), "凡人修仙传 第七季"),
        ("凡人修仙传".to_string(), 3)
    );
    assert_eq!(
        resolve_title_season(None, "凡人修仙传 第七季"),
        ("凡人修仙传".to_string(), 7)
    );
    assert_eq!(
        resolve_title_season(None, "凡人修仙传"),
        ("凡人修仙传".to_string(), 1)
    );
}

#[test]
fn last_episode_to_air_reads_season_and_episode() {
    let details = json!({"last_episode_to_air": {"season_number": 1, "episode_number": 203}});
    assert_eq!(last_episode_to_air(&details), Some((1, 203)));
    assert_eq!(
        last_episode_to_air(&json!({"last_episode_to_air": null})),
        None
    );
    assert_eq!(last_episode_to_air(&json!({})), None);
}

fn season(numbers: &[u32]) -> serde_json::Value {
    json!({"episodes": numbers.iter().map(|n| json!({"episode_number": n})).collect::<Vec<_>>()})
}

#[test]
fn aired_episodes_cuts_at_the_latest_aired_one_in_that_season() {
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3, 4, 5]), Some((2, 3)), 2),
        vec![1, 2, 3]
    );
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3, 4, 5]), Some((1, 3)), 1),
        vec![1, 2, 3]
    );
}

#[test]
fn aired_episodes_keeps_all_when_latest_is_in_a_later_season() {
    assert_eq!(
        aired_episodes(&season(&[3, 1, 2, 2]), Some((2, 5)), 1),
        vec![1, 2, 3]
    );
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3]), Some((3, 1)), 2),
        vec![1, 2, 3]
    );
}

#[test]
fn aired_episodes_is_empty_for_a_season_that_has_not_started() {
    assert!(aired_episodes(&season(&[1, 2, 3, 4]), Some((7, 4)), 8).is_empty());
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3, 4]), Some((7, 4)), 7),
        vec![1, 2, 3, 4]
    );
}

#[test]
fn aired_episodes_is_empty_before_the_show_starts_or_without_episodes() {
    assert!(aired_episodes(&season(&[1, 2]), None, 1).is_empty());
    assert!(aired_episodes(&json!({}), Some((1, 1)), 1).is_empty());
    assert!(aired_episodes(&season(&[]), Some((1, 1)), 1).is_empty());
}

#[test]
fn credential_distinguishes_v4_tokens_from_api_keys() {
    assert!(matches!(
        credential("eyJhbGciOi.payload.sig"),
        Credential::Bearer(_)
    ));
    assert!(
        matches!(credential(" 0123456789abcdef0123456789abcdef "), Credential::ApiKey(key) if key.len() == 32)
    );
}

#[test]
fn normalize_keeps_only_letters_and_digits() {
    assert_eq!(normalize("凡人 修仙-传 S01!"), "凡人修仙传s01");
}

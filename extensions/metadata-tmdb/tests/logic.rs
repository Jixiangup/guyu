//! metadata-tmdb 的纯逻辑测试：选剧、已播出集号、凭据类型。

use guyu_metadata_tmdb::{
    Credential, aired_episodes, credential, last_episode_to_air, normalize, pick_show,
};
use serde_json::json;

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
fn aired_episodes_cuts_at_the_latest_aired_one() {
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3, 4, 5]), Some((1, 3))),
        vec![1, 2, 3]
    );
}

#[test]
fn aired_episodes_keeps_all_when_latest_is_in_a_later_season() {
    assert_eq!(
        aired_episodes(&season(&[3, 1, 2, 2]), Some((2, 5))),
        vec![1, 2, 3]
    );
}

#[test]
fn aired_episodes_is_empty_before_the_show_starts() {
    assert!(aired_episodes(&season(&[1, 2]), None).is_empty());
    assert!(aired_episodes(&json!({}), Some((1, 1))).is_empty());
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

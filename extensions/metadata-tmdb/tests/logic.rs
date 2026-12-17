//! metadata-tmdb 的纯逻辑测试：季解析、选剧、已播出集号、凭据类型。

use guyu_metadata_tmdb::{
    Credential, aired_episodes, credential, credits_from, date_days, episodes_from, has_season,
    last_episode_to_air, normalize, pick_show, pick_shows, resolve_title_season, resolved_season,
    split_season_suffix,
};
use serde_json::json;

#[test]
fn season_episodes_keep_titles_and_air_dates() {
    let details = json!({
        "episodes": [
            {"episode_number": 19, "name": "第10期上：我和春城有个约会", "air_date": "2026-12-12"},
            {"episode_number": 20, "name": "第10期下：我和春城有个约会", "air_date": "2026-12-13"},
            {"episode_number": 21, "name": "第 21 集", "air_date": null}
        ]
    });
    let episodes = episodes_from(&details);
    assert_eq!(episodes.len(), 3);
    assert_eq!(episodes[1].number, 20);
    assert_eq!(
        episodes[1].name.as_deref(),
        Some("第10期下：我和春城有个约会")
    );
    assert_eq!(episodes[1].air_date.as_deref(), Some("2026-12-13"));
    assert_eq!(episodes[2].air_date, None);
}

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
    let versions = pick_shows(&results, "武动乾坤");
    assert_eq!(
        versions.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
        vec![73078, 87007],
        "同名两版都保留，按 TMDb 热度顺序返回，交给调用方核对季或让用户挑"
    );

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
fn pick_show_prefers_exact_name_and_keeps_tmdb_order() {
    assert_eq!(
        pick_show(&shows(), "凡人修仙传").map(|(id, _)| id),
        Some(1),
        "原名精确匹配的两条同档，保持 TMDb 给的顺序"
    );
}

#[test]
fn pick_show_ignores_punctuation_and_case() {
    let results =
        json!([{"id": 7, "name": "A Record, of Mortals", "original_name": "", "genre_ids": []}]);
    assert_eq!(
        pick_show(&results, "a record of mortals").map(|(id, _)| id),
        Some(7)
    );
}

#[test]
fn pick_show_refuses_unrelated_results() {
    let results =
        json!([{"id": 3, "name": "完全无关的剧", "original_name": "Other", "genre_ids": []}]);
    assert_eq!(pick_show(&results, "凡人修仙传"), None);
    assert_eq!(pick_show(&results, "   "), None);
    assert_eq!(pick_show(&json!(null), "凡人修仙传"), None);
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
        aired_episodes(&season(&[1, 2, 3, 4, 5]), Some((2, 3)), 2, 0),
        vec![1, 2, 3]
    );
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3, 4, 5]), Some((1, 3)), 1, 0),
        vec![1, 2, 3]
    );
}

#[test]
fn aired_episodes_keeps_all_when_latest_is_in_a_later_season() {
    assert_eq!(
        aired_episodes(&season(&[3, 1, 2, 2]), Some((2, 5)), 1, 0),
        vec![1, 2, 3]
    );
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3]), Some((3, 1)), 2, 0),
        vec![1, 2, 3]
    );
}

#[test]
fn aired_episodes_is_empty_for_a_season_that_has_not_started() {
    assert!(aired_episodes(&season(&[1, 2, 3, 4]), Some((7, 4)), 8, 0).is_empty());
    assert_eq!(
        aired_episodes(&season(&[1, 2, 3, 4]), Some((7, 4)), 7, 0),
        vec![1, 2, 3, 4]
    );
}

#[test]
fn aired_episodes_is_empty_before_the_show_starts_or_without_episodes() {
    assert!(aired_episodes(&season(&[1, 2]), None, 1, 0).is_empty());
    assert!(aired_episodes(&json!({}), Some((1, 1)), 1, 0).is_empty());
    assert!(aired_episodes(&season(&[]), Some((1, 1)), 1, 0).is_empty());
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

/// 演职员来自 credits 接口：导演取 crew 里的 Director，编剧合并成一行，演员按番位。
#[test]
fn credits_read_director_writers_and_cast_in_order() {
    let value = json!({
        "cast": [
            {"name": "杨洋", "character": "林动"},
            {"name": "张天爱", "character": "应欢欢"},
            {"name": "吴尊", "character": "林琅天"}
        ],
        "crew": [
            {"name": "张黎", "job": "Director", "department": "Directing"},
            {"name": "白一骢", "job": "Writer", "department": "Writing"},
            {"name": "沈嵘", "job": "Screenplay", "department": "Writing"},
            {"name": "白一骢", "job": "Screenplay", "department": "Writing"},
            {"name": "某人", "job": "Producer", "department": "Production"}
        ]
    });

    let (director, writers, cast) = credits_from(&value, "https://image.tmdb.org/t/p/w342");
    assert_eq!(director.as_deref(), Some("张黎"));
    assert_eq!(
        writers.as_deref(),
        Some("白一骢 · 沈嵘"),
        "编剧去重后按出现顺序合并"
    );
    assert_eq!(cast.len(), 3);
    assert_eq!(cast[0].name, "杨洋");
    assert_eq!(cast[0].role, "林动");
}

/// TMDb 的英文占位角色要翻成界面能读懂的写法，头像换成小尺寸。
#[test]
fn credits_translate_placeholder_roles_and_resize_avatars() {
    let value = json!({
        "cast": [
            {
                "name": "柯暮卿",
                "character": "(voice)",
                "profile_path": "/abc.jpg"
            },
            {
                "name": "某某",
                "character": "(archive footage)"
            }
        ],
        "crew": []
    });

    let (_, _, cast) = credits_from(&value, "https://image.tmdb.org/t/p/w342");
    assert_eq!(cast[0].role, "配音", "不能把 (voice) 原样丢给用户");
    assert_eq!(cast[1].role, "资料影像");
    assert_eq!(
        cast[0].avatar_url.as_deref(),
        Some("https://image.tmdb.org/t/p/w185/abc.jpg")
    );
    assert!(cast[1].avatar_url.is_none(), "没有 profile_path 时不留头像");
}

#[test]
fn credits_are_optional() {
    let (director, writers, cast) = credits_from(&json!({}), "https://image.tmdb.org/t/p/w342");
    assert!(director.is_none());
    assert!(writers.is_none());
    assert!(cast.is_empty());
}

/// 刚播出的那一集：季列表里已经有播出日期，但 last_episode_to_air 还没更新。
#[test]
fn aired_episodes_trusts_the_air_date_over_a_stale_latest_episode() {
    let season = json!({"episodes": [
        {"episode_number": 18, "air_date": "2026-12-06"},
        {"episode_number": 19, "air_date": "2026-12-12"},
        {"episode_number": 20, "air_date": "2026-12-13"},
        {"episode_number": 21, "air_date": null},
        {"episode_number": 22, "air_date": null}
    ]});
    let today = date_days("2026-12-14").expect("日期应可解析");

    assert_eq!(
        aired_episodes(&season, Some((4, 19)), 4, today),
        vec![18, 19, 20],
        "第 20 集播出日期已到，不能因为 last_episode_to_air 滞后就漏掉"
    );
    assert_eq!(
        aired_episodes(
            &season,
            Some((4, 19)),
            4,
            date_days("2026-12-12").expect("日期")
        ),
        vec![18, 19],
        "播出日期还没到的一集不算已播"
    );
}

/// 刚开播的剧：TMDb 还没填 `last_episode_to_air`，但季详情里前四集的
/// `air_date` 已经到了。不能因为缺少最新播出信息就把整季当成未开播。
#[test]
fn aired_episodes_without_latest_episode_follows_air_dates() {
    let season = json!({"episodes": [
        {"episode_number": 1, "name": "人屠", "air_date": "2026-12-17"},
        {"episode_number": 2, "name": "血染妃子坟", "air_date": "2026-12-17"},
        {"episode_number": 3, "name": "白衣擂鼓", "air_date": "2026-12-17"},
        {"episode_number": 4, "name": "第 4 集", "air_date": "2026-12-17"},
        {"episode_number": 5, "name": "第 5 集", "air_date": "2026-12-23"},
        {"episode_number": 6, "name": "第 6 集", "air_date": "2026-12-30"}
    ]});

    assert_eq!(
        aired_episodes(
            &season,
            None,
            1,
            date_days("2026-12-17").expect("日期应可解析")
        ),
        vec![1, 2, 3, 4],
        "缺少 last_episode_to_air 时，已到播出日期的集仍应算出"
    );
    assert!(
        aired_episodes(
            &season,
            None,
            1,
            date_days("2026-12-16").expect("日期应可解析")
        )
        .is_empty(),
        "播出日期还没到时不能算已播"
    );
    assert_eq!(
        aired_episodes(
            &season,
            None,
            1,
            date_days("2026-12-30").expect("日期应可解析")
        ),
        vec![1, 2, 3, 4, 5, 6]
    );
}

#[test]
fn date_days_matches_known_dates() {
    assert_eq!(date_days("1970-01-01"), Some(0));
    assert_eq!(date_days("2026-12-14"), date_days("2026-12-14"));
    assert!(date_days("2026-13-01").is_none());
    assert!(date_days("not-a-date").is_none());
}

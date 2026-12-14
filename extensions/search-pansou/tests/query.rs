//! PanSou 搜索关键词的纯逻辑：季号写法要覆盖数字与中文两种。

use guyu_search_pansou::{chinese_season, season_queries, year_queries};

#[test]
fn chinese_season_covers_common_numbers() {
    assert_eq!(chinese_season(1).as_deref(), Some("一"));
    assert_eq!(chinese_season(4).as_deref(), Some("四"));
    assert_eq!(chinese_season(10).as_deref(), Some("十"));
    assert_eq!(chinese_season(12).as_deref(), Some("十二"));
    assert_eq!(chinese_season(20).as_deref(), Some("二十"));
    assert_eq!(chinese_season(21).as_deref(), Some("二十一"));
    assert_eq!(chinese_season(0), None);
    assert_eq!(chinese_season(100), None);
}

#[test]
fn season_queries_include_digit_and_chinese_forms() {
    assert_eq!(
        season_queries("现在就出发", Some(4)),
        vec!["现在就出发 第4季", "现在就出发 第四季"]
    );
    assert_eq!(
        season_queries("武动乾坤", Some(1)),
        vec!["武动乾坤 第1季", "武动乾坤 第一季"]
    );
    assert!(season_queries("现在就出发", None).is_empty());
    assert!(season_queries("现在就出发", Some(0)).is_empty());
}

#[test]
fn year_queries_disambiguate_remakes() {
    assert_eq!(year_queries("悲惨世界", Some(2026)), vec!["悲惨世界 2026"]);
    assert!(year_queries("悲惨世界", None).is_empty());
}

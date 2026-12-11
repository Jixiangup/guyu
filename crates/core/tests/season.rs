use guyu_core::split_season_suffix;

#[test]
fn splits_common_suffixes() {
    assert_eq!(
        split_season_suffix("武动乾坤第七季"),
        ("武动乾坤".to_string(), Some(7))
    );
    assert_eq!(
        split_season_suffix("武动乾坤 第七季"),
        ("武动乾坤".to_string(), Some(7))
    );
    assert_eq!(
        split_season_suffix("武动乾坤 第12季"),
        ("武动乾坤".to_string(), Some(12))
    );
    assert_eq!(
        split_season_suffix("武动乾坤 第十二季"),
        ("武动乾坤".to_string(), Some(12))
    );
    assert_eq!(
        split_season_suffix("武动乾坤 Season 3"),
        ("武动乾坤".to_string(), Some(3))
    );
    assert_eq!(
        split_season_suffix("武动乾坤 S03"),
        ("武动乾坤".to_string(), Some(3))
    );
}

#[test]
fn keeps_titles_without_suffix() {
    assert_eq!(
        split_season_suffix("武动乾坤"),
        ("武动乾坤".to_string(), None)
    );
    assert_eq!(split_season_suffix("第七季"), ("第七季".to_string(), None));
    assert_eq!(split_season_suffix(""), (String::new(), None));
}

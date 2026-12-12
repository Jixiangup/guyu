//! 主题包的 JSON 往返与差异补全。

use guyu_ui::{Appearance, GuyuTheme};

#[test]
fn theme_json_round_trip_keeps_palette() {
    let original = GuyuTheme::paper();
    let text = original.to_json().expect("主题应可序列化");
    let restored = GuyuTheme::from_json(&text).expect("刚导出的主题应可解析");

    assert_eq!(restored.appearance, Appearance::Paper);
    assert_eq!(restored.status, original.status);
    assert_eq!(
        restored.tokens.colors.background,
        original.tokens.colors.background
    );
    assert_eq!(restored.radius, original.radius);
}

#[test]
fn incomplete_theme_json_is_rejected_with_field_path() {
    let error = GuyuTheme::from_json(r#"{ "appearance": "dark", "status": {} }"#)
        .expect_err("缺字段的主题包应被拒绝");

    assert!(
        error.to_string().contains("status") || error.to_string().contains("missing field"),
        "错误应指出缺哪个字段，实际：{error}"
    );
}

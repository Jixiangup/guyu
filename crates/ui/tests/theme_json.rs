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

#[test]
fn partial_theme_patch_only_overrides_listed_tokens() {
    let base = GuyuTheme::dark();
    let patch = r##"{ "status": { "accent": "#22d3eeff" } }"##;
    let patched = GuyuTheme::from_json_patch(&base, patch).expect("部分主题包应合并到基准主题上");

    assert_eq!(patched.status.accent, gpui_kit::rgba(0x22d3eeff).into());
    // 没写的字段保持基准值
    assert_eq!(patched.status.running, base.status.running);
    assert_eq!(
        patched.tokens.colors.background,
        base.tokens.colors.background
    );
    assert_eq!(patched.appearance, base.appearance);
}

#[test]
fn theme_schema_lists_every_required_field() {
    let schema = GuyuTheme::schema();
    let required: Vec<&str> = schema["required"]
        .as_array()
        .expect("schema 应有 required")
        .iter()
        .filter_map(|value| value.as_str())
        .collect();

    for field in ["appearance", "tokens", "status", "poster_hue", "radius"] {
        assert!(required.contains(&field), "schema 缺少必填字段 {field}");
    }
}

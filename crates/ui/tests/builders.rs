use gpui_kit::{ElementId, ParentElement as _, div};
use guyu_ui::{Feedback, FeedbackTone, Heading, HeadingLevel, ListRow, MutedText, PageHeader};

#[test]
fn feedback_keeps_identity_and_defaults_to_muted() {
    let feedback = Feedback::new("settings-error", "无法保存设置。");

    assert_eq!(feedback.id(), &ElementId::from("settings-error"));
    assert_eq!(feedback.text().as_ref(), "无法保存设置。");
    assert_eq!(feedback.tone(), FeedbackTone::Muted);
}

#[test]
fn feedback_tone_builders_produce_expected_tone() {
    assert_eq!(
        Feedback::success("saved", "设置已保存").tone(),
        FeedbackTone::Success
    );
    assert_eq!(
        Feedback::error("failed", "无法保存设置").tone(),
        FeedbackTone::Error
    );
    assert_eq!(
        Feedback::new("status", "正在重连")
            .with_tone(FeedbackTone::Error)
            .tone(),
        FeedbackTone::Error
    );
}

#[test]
fn heading_constructors_select_page_and_section_levels() {
    let page = Heading::page("settings-heading", "设置");
    let section = Heading::new("desktop-heading", HeadingLevel::Section, "桌面版本");

    assert_eq!(page.level(), HeadingLevel::Page);
    assert_eq!(page.text().as_ref(), "设置");
    assert_eq!(section.level(), HeadingLevel::Section);
    assert_eq!(section.text().as_ref(), "桌面版本");
}

#[test]
fn page_header_reports_actions_and_title() {
    let header = PageHeader::new("store-header", "扩展商店");

    assert_eq!(header.title().as_ref(), "扩展商店");
    assert!(!header.has_actions());
    assert!(header.action(div().child("刷新")).has_actions());
}

#[test]
fn muted_text_keeps_identity_and_text() {
    let text = MutedText::new("extensions-empty", "这台服务器没有已加载的扩展。");

    assert_eq!(text.id(), &ElementId::from("extensions-empty"));
    assert_eq!(text.text().as_ref(), "这台服务器没有已加载的扩展。");
}

#[test]
fn list_row_starts_empty_and_accepts_children() {
    let row = ListRow::new("task/1");

    assert!(row.is_empty());
    assert!(!row.child("片名").is_empty());
}

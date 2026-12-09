//! decider-auto 的偏好判定测试：分享者白名单、全集识别、4K 识别。

use guyu_extension_api as guyu;

use guyu::abi::types::Candidate;
use guyu_decider_auto::{is_4k, is_full, is_full_keyword, owner_in};

fn candidate(title: &str, files: &[&str], meta: &str) -> Candidate {
    Candidate {
        id: "c1".to_string(),
        title: title.to_string(),
        share_url: "https://pan.quark.cn/s/abc123".to_string(),
        source: "pansou".to_string(),
        size: Some(1024),
        files: files.iter().map(|f| (*f).to_string()).collect(),
        meta: meta.to_string(),
    }
}

#[test]
fn owner_in_matches_sharer_from_meta() {
    let c = candidate("凡人修仙传", &[], r#"{"sharer":"某分享者"}"#);
    assert!(owner_in(&c, &["某分享者".to_string()]));
    assert!(!owner_in(&c, &["别的分享者".to_string()]));
}

#[test]
fn owner_in_matches_partial_overlap() {
    let c = candidate("凡人修仙传", &[], r#"{"sharer":"Bilibili-搬运组"}"#);
    assert!(owner_in(&c, &["搬运组".to_string()]));
}

#[test]
fn owner_in_falls_back_to_source() {
    let c = candidate("凡人修仙传", &[], r#"{"source":"tg:某频道"}"#);
    assert!(owner_in(&c, &["某频道".to_string()]));
}

#[test]
fn owner_in_ignores_blank_allowlist_entries() {
    let c = candidate("凡人修仙传", &[], r#"{"sharer":"某分享者"}"#);
    assert!(!owner_in(&c, &["".to_string(), "   ".to_string()]));
}

#[test]
fn owner_in_rejects_invalid_meta() {
    let c = candidate("凡人修仙传", &[], "not json");
    assert!(!owner_in(&c, &["某分享者".to_string()]));
}

#[test]
fn is_full_reads_meta_flag() {
    let c = candidate("凡人修仙传", &[], r#"{"full":true}"#);
    assert!(is_full(&c));
}

#[test]
fn is_full_reads_meta_note() {
    let c = candidate("凡人修仙传", &[], r#"{"note":"凡人修仙传 全集合集"}"#);
    assert!(is_full(&c));
}

#[test]
fn is_full_falls_back_to_title() {
    let c = candidate("凡人修仙传 全季", &[], "{}");
    assert!(is_full(&c));
}

#[test]
fn is_full_is_false_for_single_episode() {
    let c = candidate("凡人修仙传 S01E203", &["凡人修仙传.S01E203.mkv"], "{}");
    assert!(!is_full(&c));
}

#[test]
fn is_full_keyword_covers_common_words() {
    assert!(is_full_keyword("全集合集"));
    assert!(is_full_keyword("FULL SEASON"));
    assert!(!is_full_keyword("第 12 集"));
}

#[test]
fn is_4k_matches_file_names() {
    let c = candidate("凡人修仙传", &["凡人修仙传.S01E203.2160p.mkv"], "{}");
    assert!(is_4k(&c));
}

#[test]
fn is_4k_matches_title_when_files_empty() {
    let c = candidate("凡人修仙传 4K", &[], "{}");
    assert!(is_4k(&c));
}

#[test]
fn is_4k_ignores_1080p() {
    let c = candidate("凡人修仙传", &["凡人修仙传.S01E203.1080p.mkv"], "{}");
    assert!(!is_4k(&c));
}

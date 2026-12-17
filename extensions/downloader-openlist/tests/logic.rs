//! downloader-openlist 的纯逻辑测试：续传判定、下载地址与失败信息格式。
//!
//! 这些函数不碰网络与宿主能力，可以在宿主机上直接跑，不需要 wasm 运行时。

use guyu_downloader_openlist::{
    DownloadPlan, download_failure_message, download_url, expected_size, finish_download,
    percent_encode, plan_download, size_mismatch_message,
};
use guyu_extension_api::abi::types::DownloadedFile;

#[test]
fn expected_size_prefers_the_cloud_entry() {
    assert_eq!(expected_size(100, Some(90)), Some(100));
}

#[test]
fn expected_size_falls_back_to_the_manifest() {
    assert_eq!(expected_size(0, Some(90)), Some(90));
}

#[test]
fn expected_size_treats_zero_as_unknown() {
    assert_eq!(expected_size(0, None), None);
    assert_eq!(expected_size(0, Some(0)), None);
}

#[test]
fn plan_skips_a_complete_file() {
    assert_eq!(plan_download(100, Some(100)), DownloadPlan::Skip);
}

#[test]
fn plan_resumes_a_partial_file() {
    assert_eq!(
        plan_download(40, Some(100)),
        DownloadPlan::Resume { offset: 40 }
    );
}

#[test]
fn plan_restarts_an_oversized_file() {
    assert_eq!(plan_download(140, Some(100)), DownloadPlan::Restart);
}

#[test]
fn plan_restarts_when_the_expected_size_is_unknown() {
    assert_eq!(plan_download(0, None), DownloadPlan::Restart);
    assert_eq!(plan_download(40, None), DownloadPlan::Restart);
}

#[test]
fn size_mismatch_message_names_both_sizes() {
    let message = size_mismatch_message("第 1 集.mp4", "云上", 100, 90);
    assert!(message.contains("第 1 集.mp4"), "{message}");
    assert!(message.contains("云上记录 100 字节"), "{message}");
    assert!(message.contains("实际下载 90 字节"), "{message}");
}

#[test]
fn download_failure_message_aggregates_files() {
    let failures = vec!["A.mp4:超时".to_string(), "B.mp4:HTTP 500".to_string()];
    assert_eq!(
        download_failure_message(&failures),
        "下载失败:A.mp4:超时;B.mp4:HTTP 500"
    );
}

#[test]
fn download_url_encodes_each_path_segment() {
    assert_eq!(
        download_url(
            "https://openlist.example.test/",
            "/quark-tv/剧 名/E01.mp4",
            ""
        ),
        "https://openlist.example.test/p/quark-tv/%E5%89%A7%20%E5%90%8D/E01.mp4"
    );
}

#[test]
fn download_url_appends_an_encoded_sign() {
    assert_eq!(
        download_url(
            "https://openlist.example.test",
            "/quark-tv/E01.mp4",
            "abc+/="
        ),
        "https://openlist.example.test/p/quark-tv/E01.mp4?sign=abc%2B%2F%3D"
    );
}

#[test]
fn percent_encode_keeps_unreserved_characters() {
    assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    assert_eq!(percent_encode("a b"), "a%20b");
}

#[test]
fn partial_download_keeps_successful_episodes_and_removes_retry_for_them() {
    let downloaded = vec![DownloadedFile {
        path: "guyu-staging/电视剧/剧/剧.S01E01.mkv".to_string(),
        size: 100,
    }];
    let failures = vec!["剧.S01E02.mkv:OpenList 下载失败:连接重置".to_string()];
    let kept = finish_download(downloaded.clone(), &failures).expect("有成功分集就应继续发布");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].path, downloaded[0].path);

    let all_failed = finish_download(Vec::new(), &failures).expect_err("全部失败才报错");
    assert!(all_failed.contains("剧.S01E02.mkv"));
    assert!(all_failed.contains("连接重置"));
}

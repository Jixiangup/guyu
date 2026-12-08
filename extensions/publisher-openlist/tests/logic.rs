//! publisher-openlist 的纯逻辑测试：路径拼接、请求头编码、响应解析。
//!
//! 这些函数不碰网络与宿主能力，可以在宿主上直接跑，不需要 wasm 运行时。

use guyu_publisher_openlist::{parse_reply, percent_encode, put_headers, remote_path, remote_size};

#[test]
fn remote_path_joins_root_and_target() {
    assert_eq!(
        remote_path(
            "/nas-media",
            "tv/凡人修仙传/Season 01/凡人修仙传 S01E202.mp4"
        )
        .as_deref(),
        Ok("/nas-media/tv/凡人修仙传/Season 01/凡人修仙传 S01E202.mp4")
    );
}

#[test]
fn remote_path_tolerates_extra_slashes() {
    assert_eq!(
        remote_path("/nas-media/", "/tv//a.mp4").as_deref(),
        Ok("/nas-media/tv/a.mp4")
    );
}

#[test]
fn remote_path_rejects_traversal() {
    assert!(remote_path("/nas-media", "tv/../../etc/passwd").is_err());
    assert!(remote_path("/nas-media", "./a.mp4").is_err());
}

#[test]
fn remote_path_rejects_relative_root_and_empty_target() {
    assert!(remote_path("nas-media", "tv/a.mp4").is_err());
    assert!(remote_path("/nas-media", "").is_err());
    assert!(remote_path("/nas-media", "/").is_err());
}

#[test]
fn put_headers_encode_the_path_but_not_the_token() {
    let headers = put_headers("openlist-abc", "/nas-media/tv/凡人 S01.mp4");
    let get = |name: &str| {
        headers
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    assert_eq!(get("Authorization"), Some("openlist-abc"));
    assert_eq!(
        get("File-Path"),
        Some("%2Fnas-media%2Ftv%2F%E5%87%A1%E4%BA%BA%20S01.mp4")
    );
    assert_eq!(get("Content-Type"), Some("application/octet-stream"));
}

#[test]
fn percent_encode_keeps_unreserved_characters() {
    assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    assert_eq!(percent_encode("a b"), "a%20b");
}

#[test]
fn remote_size_reads_fs_get_reply() {
    let found = parse_reply(br#"{"code":200,"message":"success","data":{"name":"a.mp4","size":1527573713,"is_dir":false}}"#)
        .expect("合法响应应能解析");
    assert_eq!(remote_size(&found), Some(1_527_573_713));

    let missing = parse_reply(br#"{"code":500,"message":"object not found","data":null}"#)
        .expect("合法响应应能解析");
    assert_eq!(remote_size(&missing), None);
}

#[test]
fn parse_reply_rejects_non_json() {
    assert!(parse_reply(b"<html>502</html>").is_err());
}

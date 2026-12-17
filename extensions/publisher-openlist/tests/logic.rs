//! publisher-openlist 的纯逻辑测试：路径拼接、请求头编码、响应解析、分块计划与错误信息。
//!
//! 这些函数不碰网络与宿主能力，可以在宿主机上直接跑，不需要 wasm 运行时。

use guyu_extension_api::abi::types::PublishedFile;
use guyu_publisher_openlist::{
    Chunk, VerifyMode, chunk_backoff_ms, chunk_failure_message, chunk_headers, chunk_retryable,
    complete_headers, digest_mismatch_message, finish_publish, init_headers, missing_chunks,
    multipart_unsupported, parse_multipart_completion, parse_multipart_status,
    parse_multipart_upload, parse_remote_file, parse_reply, percent_encode, put_headers,
    remote_path, remote_size, sample_ranges,
};

#[test]
fn verify_mode_parses_known_values_and_rejects_unknown() {
    assert_eq!(VerifyMode::parse(None), Ok(VerifyMode::Full));
    assert_eq!(VerifyMode::parse(Some("full")), Ok(VerifyMode::Full));
    assert_eq!(VerifyMode::parse(Some("sample")), Ok(VerifyMode::Sample));
    assert_eq!(VerifyMode::parse(Some("size")), Ok(VerifyMode::Size));
    let error = VerifyMode::parse(Some("fast")).expect_err("未知档位必须报错");
    assert!(error.contains("fast"), "错误要带原值：{error}");
}

#[test]
fn sample_ranges_cover_head_middle_tail_without_overlap() {
    let segment = 4;
    // 小于三段的最小值：退化，由调用方走完整校验。
    assert!(sample_ranges(11, segment).expect("区间").is_empty());
    // 恰好 12：首/中/尾相接但不重叠。
    assert_eq!(
        sample_ranges(12, segment).expect("区间"),
        vec![(0, 4), (4, 4), (8, 4)]
    );
    // 13 字节的奇数文件：中段以中点为中心。
    let ranges = sample_ranges(13, segment).expect("区间");
    assert_eq!(ranges, vec![(0, 4), (4, 4), (9, 4)]);
    for window in ranges.windows(2) {
        assert!(window[0].0 + window[0].1 <= window[1].0, "区间不能重叠");
    }
    for (offset, length) in ranges {
        assert!(offset + length <= 13, "区间不能越界");
    }
}

/// 从请求头列表里取值，找不到返回 None。
fn header_value<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

// ---------- 路径 ----------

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

// ---------- 请求头 ----------

#[test]
fn put_headers_encode_the_path_but_not_the_token() {
    let headers = put_headers("openlist-abc", "/nas-media/tv/凡人 S01.mp4");
    assert_eq!(
        header_value(&headers, "Authorization"),
        Some("openlist-abc")
    );
    assert_eq!(
        header_value(&headers, "File-Path"),
        Some("%2Fnas-media%2Ftv%2F%E5%87%A1%E4%BA%BA%20S01.mp4")
    );
    assert_eq!(
        header_value(&headers, "Content-Type"),
        Some("application/octet-stream")
    );
}

#[test]
fn init_headers_carry_size_chunk_size_and_digest() {
    let headers = init_headers(
        "token",
        "/nas-media/tv/凡人 S01.mp4",
        1024,
        8_388_608,
        "abc123",
    );
    assert_eq!(header_value(&headers, "Authorization"), Some("token"));
    assert_eq!(
        header_value(&headers, "File-Path"),
        Some("%2Fnas-media%2Ftv%2F%E5%87%A1%E4%BA%BA%20S01.mp4")
    );
    assert_eq!(header_value(&headers, "X-File-Size"), Some("1024"));
    assert_eq!(header_value(&headers, "X-Chunk-Size"), Some("8388608"));
    assert_eq!(header_value(&headers, "X-File-Sha256"), Some("abc123"));
    assert_eq!(
        header_value(&headers, "Content-Type"),
        None,
        "init 的 Content-Type 会被 OpenList 当成文件 MIME，不能写成 application/json"
    );
}

#[test]
fn chunk_headers_carry_upload_id_and_index() {
    let headers = chunk_headers("token", "upload-1", 3);
    assert_eq!(header_value(&headers, "Authorization"), Some("token"));
    assert_eq!(header_value(&headers, "X-Upload-Id"), Some("upload-1"));
    assert_eq!(header_value(&headers, "X-Chunk-Index"), Some("3"));
    assert_eq!(
        header_value(&headers, "Content-Type"),
        Some("application/octet-stream")
    );
}

#[test]
fn complete_headers_carry_upload_id() {
    let headers = complete_headers("token", "upload-1");
    assert_eq!(header_value(&headers, "X-Upload-Id"), Some("upload-1"));
    assert_eq!(
        header_value(&headers, "Content-Type"),
        Some("application/json")
    );
}

// ---------- 编码与地址 ----------

#[test]
fn percent_encode_keeps_unreserved_characters() {
    assert_eq!(percent_encode("a-b_c.d~e"), "a-b_c.d~e");
    assert_eq!(percent_encode("a b"), "a%20b");
}

#[test]
fn parse_remote_file_keeps_the_signed_raw_url() {
    let data = serde_json::json!({
        "name": "凡人 S01.mp4",
        "size": 1527573713,
        "is_dir": false,
        "raw_url": "https://openlist.example.test/p/nas-media/tv/%E5%87%A1%E4%BA%BA%20S01.mp4?sign=abc:0"
    });
    let file = parse_remote_file(&data).expect("文件信息应能解析");
    assert_eq!(file.size, 1_527_573_713);
    assert_eq!(
        file.raw_url.as_deref(),
        Some(
            "https://openlist.example.test/p/nas-media/tv/%E5%87%A1%E4%BA%BA%20S01.mp4?sign=abc:0"
        ),
        "核对摘要必须用带签名的 raw_url，裸 /p/ 直链会 401"
    );

    let directory = serde_json::json!({ "name": "Season 01", "size": 0, "is_dir": true });
    assert!(parse_remote_file(&directory).is_none(), "目录不算文件");
}

// ---------- 响应解析 ----------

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

#[test]
fn parse_multipart_upload_accepts_null_received() {
    let reply = parse_reply(
        br#"{"code":200,"message":"success","data":{"upload_id":"u-1","state":"pending","chunk_size":8388608,"total_chunks":2,"received":null,"received_bytes":0,"resumed":false}}"#,
    )
    .expect("合法响应应能解析");
    let upload = parse_multipart_upload(&reply).expect("init 响应应能解析");
    assert_eq!(upload.upload_id, "u-1");
    assert_eq!(upload.chunk_size, 8_388_608);
    assert_eq!(upload.total_chunks, 2);
    assert_eq!(upload.received, None);
    assert!(!upload.resumed);
}

#[test]
fn parse_multipart_upload_reads_resumed_received_ranges() {
    let reply = parse_reply(
        br#"{"code":200,"message":"success","data":{"upload_id":"u-2","state":"uploading","chunk_size":1048576,"total_chunks":4,"received":[[0,1],[3,3]],"received_bytes":3145728,"resumed":true}}"#,
    )
    .expect("合法响应应能解析");
    let upload = parse_multipart_upload(&reply).expect("init 响应应能解析");
    assert_eq!(
        upload.received.as_deref(),
        Some([[0, 1], [3, 3]].as_slice())
    );
    assert_eq!(upload.received_bytes, 3_145_728);
    assert!(upload.resumed);
}

#[test]
fn parse_multipart_upload_requires_data() {
    let reply =
        parse_reply(br#"{"code":500,"message":"boom","data":null}"#).expect("合法响应应能解析");
    assert!(parse_multipart_upload(&reply).is_err());
}

#[test]
fn parse_multipart_completion_reads_state_and_attempt() {
    let completed = parse_reply(
        br#"{"code":200,"message":"success","data":{"upload_id":"u-1","state":"completed","attempt":1,"received":[[0,2]],"received_bytes":3145728}}"#,
    )
    .expect("合法响应应能解析");
    let completion = parse_multipart_completion(&completed).expect("complete 响应应能解析");
    assert_eq!(completion.state, "completed");
    assert_eq!(completion.attempt, Some(1));

    let pending = parse_reply(
        br#"{"code":200,"message":"success","data":{"upload_id":"u-1","state":"uploading","attempt":null}}"#,
    )
    .expect("合法响应应能解析");
    let completion = parse_multipart_completion(&pending).expect("complete 响应应能解析");
    assert_eq!(completion.state, "uploading");
    assert_eq!(completion.attempt, None);
}

#[test]
fn parse_multipart_status_reads_progress() {
    let reply = parse_reply(
        br#"{"code":200,"message":"success","data":{"upload_id":"u-1","state":"uploading","attempt":2,"chunk_size":1048576,"total_chunks":3,"received":[[0,1]],"received_bytes":2097152,"size":3145728,"resumed":false}}"#,
    )
    .expect("合法响应应能解析");
    let status = parse_multipart_status(&reply).expect("status 响应应能解析");
    assert_eq!(status.state, "uploading");
    assert_eq!(status.attempt, Some(2));
    assert_eq!(status.received_bytes, 2_097_152);
    assert_eq!(status.size, 3_145_728);
}

// ---------- 分块计划 ----------

fn chunk(index: u64, offset: u64, length: u64) -> Chunk {
    Chunk {
        index,
        offset,
        length,
    }
}

#[test]
fn missing_chunks_covers_the_whole_file_on_a_fresh_session() {
    let chunks = missing_chunks(20, 8, 3, &[]).expect("分块计划应成功");
    assert_eq!(
        chunks,
        vec![chunk(0, 0, 8), chunk(1, 8, 8), chunk(2, 16, 4)]
    );
}

#[test]
fn missing_chunks_skips_received_ranges() {
    let chunks = missing_chunks(20, 8, 3, &[[0, 0]]).expect("分块计划应成功");
    assert_eq!(chunks, vec![chunk(1, 8, 8), chunk(2, 16, 4)]);
}

#[test]
fn missing_chunks_is_empty_when_everything_arrived() {
    let chunks = missing_chunks(20, 8, 3, &[[0, 2]]).expect("分块计划应成功");
    assert!(chunks.is_empty());
}

#[test]
fn missing_chunks_clamps_out_of_range_ranges() {
    let chunks = missing_chunks(20, 8, 3, &[[1, 99]]).expect("分块计划应成功");
    assert_eq!(chunks, vec![chunk(0, 0, 8)]);
}

#[test]
fn missing_chunks_rejects_an_inconsistent_plan() {
    let error = missing_chunks(20, 8, 2, &[]).expect_err("块数不一致应报错");
    assert!(error.contains("分块计划不一致"), "{error}");
}

#[test]
fn missing_chunks_rejects_a_zero_chunk_size() {
    assert!(missing_chunks(20, 0, 3, &[]).is_err());
}

#[test]
fn missing_chunks_of_an_empty_file_is_empty() {
    assert!(
        missing_chunks(0, 8, 0, &[])
            .expect("空文件应成功")
            .is_empty()
    );
}

#[test]
fn missing_chunks_rejects_reversed_ranges() {
    assert!(missing_chunks(20, 8, 3, &[[2, 1]]).is_err());
}

// ---------- 重试与回退判定 ----------

#[test]
fn chunk_retryable_handles_window_and_in_flight_errors() {
    assert!(chunk_retryable(429, 0));
    assert!(chunk_retryable(200, 429));
    assert!(chunk_retryable(409, 0));
    assert!(chunk_retryable(200, 409));
    assert!(!chunk_retryable(500, 500));
    assert!(!chunk_retryable(200, 200));
}

#[test]
fn chunk_backoff_grows_and_is_capped() {
    assert_eq!(chunk_backoff_ms(0), 150);
    assert!(chunk_backoff_ms(1) > chunk_backoff_ms(0));
    assert_eq!(chunk_backoff_ms(100), 500);
}

#[test]
fn multipart_unsupported_detects_404_and_disabled() {
    assert!(multipart_unsupported(404, 0, ""));
    assert!(multipart_unsupported(200, 404, ""));
    assert!(multipart_unsupported(
        400,
        400,
        "Multipart upload is disabled"
    ));
    assert!(!multipart_unsupported(400, 400, "invalid chunk size"));
}

// ---------- 错误信息 ----------

#[test]
fn chunk_failure_message_is_actionable() {
    let message =
        chunk_failure_message(1, 3, 8, 8, 16, 20, 429, 429, "too many concurrent uploads");
    assert!(message.contains("第 2/3 块"), "{message}");
    assert!(message.contains("已发送 16 / 20 字节"), "{message}");
    assert!(message.contains("HTTP 429"), "{message}");
    assert!(message.contains("OpenList code 429"), "{message}");
    assert!(message.contains("too many concurrent uploads"), "{message}");
}

#[test]
fn digest_mismatch_message_shows_both_digests() {
    let message = digest_mismatch_message("/nas-media/a.mp4", "aaaa", "bbbb");
    assert!(message.contains("本地 sha256=aaaa"), "{message}");
    assert!(message.contains("远端 sha256=bbbb"), "{message}");
    assert!(message.contains("可能原因"), "{message}");
}

#[test]
fn partial_publish_returns_only_successful_files_for_index_and_retry() {
    let first = PublishedFile {
        source: "guyu-staging/电视剧/剧/剧 S01E01.mkv".to_string(),
        target: "tv/剧/Season 01/剧 S01E01.mkv".to_string(),
        size: 100,
    };
    let second = PublishedFile {
        source: "guyu-staging/电视剧/剧/剧 S01E02.mkv".to_string(),
        target: "tv/剧/Season 01/剧 S01E02.mkv".to_string(),
        size: 100,
    };
    let failures = vec![format!("{}:上传后大小不符", second.target)];
    let published = finish_publish(vec![first.clone()], &failures).expect("部分成功应继续索引");
    assert_eq!(published.len(), 1);
    assert_eq!(published[0].target, first.target);

    let all_failed = finish_publish(Vec::new(), &failures).expect_err("全部失败应报错");
    assert!(all_failed.contains("剧 S01E02.mkv"));
    assert!(all_failed.contains("上传后大小不符"));
}

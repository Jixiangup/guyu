//! 本机文件落地：原子写入不会留下半截内容，损坏文件能被识别并重写。

use console::studio::{
    model::{Airing, AiringStatus, Credits, Media, MediaKind, Season},
    snapshot::Snapshot,
    store::atomic_write,
};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "guyu-console-{tag}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("测试目录应能创建");
    dir
}

fn media(id: &str) -> Media {
    Media {
        id: id.to_owned(),
        kind: MediaKind::Tv,
        title: "雾隐之城".to_owned(),
        original_title: None,
        year: Some(2024),
        source: "TMDb".to_owned(),
        overview: Some("简介".to_owned()),
        seasons: vec![Season {
            number: 1,
            count: 10,
            ..Season::default()
        }],
        in_library: true,
        airing: Airing {
            status: AiringStatus::Returning,
            total: Some(10),
            next_air_date: None,
            air_time: None,
        },
        credits: Credits::default(),
    }
}

#[test]
fn atomic_write_replaces_content_completely() {
    let directory = temp_dir("atomic");
    let path = directory.join("snapshot.json");

    // 先写一份长内容，再写一份短内容：不能留下长内容的尾巴。
    let long = format!("{{\"pad\":\"{}\"}}", "x".repeat(4096));
    atomic_write(&path, &long).expect("长内容应能写入");
    atomic_write(&path, "{}").expect("短内容应能写入");

    let text = std::fs::read_to_string(&path).expect("文件应可读");
    assert_eq!(text, "{}", "写入必须截断旧内容");
    assert!(
        !directory.join("snapshot.json.tmp").exists(),
        "不应留下临时文件"
    );

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn a_truncated_snapshot_is_detected_as_corrupt() {
    let directory = temp_dir("corrupt");
    let path = directory.join("snapshot.json");

    // 模拟被打断的写入：合法开头 + 半截结构。
    atomic_write(&path, "{\"media\": {\"m1\": {\"title\": \"雾").expect("半截内容也应能写入");

    let text = std::fs::read_to_string(&path).expect("文件应可读");
    assert!(
        serde_json::from_str::<Snapshot>(&text).is_err(),
        "半截 JSON 必须被识别为损坏，而不是静默当成空快照"
    );

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn recording_rewrites_a_corrupt_snapshot() {
    let directory = temp_dir("heal");
    let path = directory.join("snapshot.json");
    atomic_write(&path, "{\"media\": {\"m1\": {\"title\": \"雾").expect("半截内容应能写入");

    // 载入时识别为损坏 → 标记需要重写，写回后是完整内容。
    let mut snapshot = Snapshot::load_from_path(&path).expect("损坏时应返回空快照");
    assert!(snapshot.needs_rewrite(), "损坏的文件必须被标记为需要重写");

    assert!(
        snapshot.record(&[media("m1")]),
        "损坏后的首次记录应要求写入"
    );
    snapshot.save_to_path(&path).expect("修复后应能写回");

    let text = std::fs::read_to_string(&path).expect("修复后文件应可读");
    let restored: Snapshot = serde_json::from_str(&text).expect("修复后应是合法 JSON");
    assert!(restored.contains("m1"), "损坏的快照应被完整重写");

    std::fs::remove_dir_all(&directory).ok();
}

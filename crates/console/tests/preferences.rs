//! 本机设置：主题与上次连接，只存软件设置，不存业务数据。

use console::studio::preferences::{Preferences, SavedConnection, load_from, save_to};

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let unique = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "guyu-console-prefs-{tag}-{}-{unique}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("测试目录应能创建");
    dir
}

#[test]
fn connection_round_trips_through_the_file() {
    let directory = temp_dir("round-trip");
    let path = directory.join("console.json");

    let preferences = Preferences {
        appearance: guyu_ui::Appearance::Paper,
        connection: Some(SavedConnection {
            server: "http://127.0.0.1:5266".to_owned(),
            name: "客厅 NAS".to_owned(),
            api_key: "secret-key".to_owned(),
        }),
    };
    save_to(&path, &preferences).expect("设置应能写入");
    assert_eq!(load_from(&path).expect("设置应能读回"), preferences);

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn missing_file_yields_defaults() {
    let directory = temp_dir("missing");
    let path = directory.join("console.json");

    let preferences = load_from(&path).expect("缺失文件应返回默认值");
    assert_eq!(preferences, Preferences::default());
    assert!(preferences.connection.is_none());

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn old_files_without_connection_still_load() {
    let directory = temp_dir("legacy");
    let path = directory.join("console.json");
    // 只有外观的旧文件：解析不能失败，连接为空。
    std::fs::write(&path, r#"{"appearance":"paper"}"#).expect("测试应能写入");

    let preferences = load_from(&path).expect("旧文件应能解析");
    assert_eq!(preferences.appearance, guyu_ui::Appearance::Paper);
    assert!(preferences.connection.is_none());

    std::fs::remove_dir_all(&directory).ok();
}

#[test]
fn saved_connection_is_only_usable_with_server_and_key() {
    let empty = SavedConnection::default();
    assert!(!empty.is_usable(), "空连接不应回填表单");

    let partial = SavedConnection {
        server: "http://127.0.0.1:5266".to_owned(),
        name: "本机".to_owned(),
        api_key: String::new(),
    };
    assert!(!partial.is_usable(), "没有 Key 的连接不应回填");

    let full = SavedConnection {
        server: "http://127.0.0.1:5266".to_owned(),
        name: "本机".to_owned(),
        api_key: "secret".to_owned(),
    };
    assert!(full.is_usable());
}

#[cfg(unix)]
#[test]
fn preferences_file_is_only_readable_by_owner() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = temp_dir("perms");
    let path = directory.join("console.json");
    save_to(&path, &Preferences::default()).expect("设置应能写入");

    let mode = std::fs::metadata(&path)
        .expect("文件应存在")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600, "文件里有 API Key，只能是 0600，实际 {mode:o}");

    std::fs::remove_dir_all(&directory).ok();
}

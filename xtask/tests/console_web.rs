use std::path::{Path, PathBuf};

use xtask::console_web::{
    content_type, parse_wasm_bindgen_version, resolve_static_path, upstream_request_url,
};

#[test]
fn static_path_joins_relative_segments() {
    let root = PathBuf::from("dist").join("console");
    let resolved =
        resolve_static_path(&root, "wasm/console.js").expect("构建产物内的相对路径应当可以解析");
    assert_eq!(resolved, root.join("wasm").join("console.js"));
}

#[test]
fn static_path_rejects_parent_components() {
    let root = PathBuf::from("dist").join("console");
    assert!(resolve_static_path(&root, "../Cargo.toml").is_err());
    assert!(resolve_static_path(&root, "wasm/../../Cargo.toml").is_err());
}

#[test]
fn static_path_rejects_absolute_components() {
    let root = PathBuf::from("dist").join("console");
    assert!(resolve_static_path(&root, "/etc/passwd").is_err());
}

#[test]
fn content_type_covers_browser_assets() {
    assert_eq!(
        content_type(Path::new("index.html")),
        "text/html; charset=utf-8"
    );
    assert_eq!(
        content_type(Path::new("console.js")),
        "text/javascript; charset=utf-8"
    );
    assert_eq!(
        content_type(Path::new("console_bg.wasm")),
        "application/wasm"
    );
    assert_eq!(
        content_type(Path::new("IBMPlexSans-Regular.ttf")),
        "font/ttf"
    );
    assert_eq!(
        content_type(Path::new("LICENSE-LUCIDE")),
        "application/octet-stream"
    );
}

#[test]
fn wasm_bindgen_version_is_parsed() {
    assert_eq!(
        parse_wasm_bindgen_version("wasm-bindgen 0.2.130\n"),
        Some("0.2.130")
    );
    assert_eq!(parse_wasm_bindgen_version(""), None);
}

#[test]
fn proxy_url_keeps_query() {
    assert_eq!(
        upstream_request_url(
            "http://127.0.0.1:5266/",
            "/api/v1/tasks?limit=100&cursor=next"
        ),
        "http://127.0.0.1:5266/api/v1/tasks?limit=100&cursor=next"
    );
}

#[test]
fn proxy_url_keeps_plain_path() {
    assert_eq!(
        upstream_request_url("https://guyu.example.com", "/api/v1/extensions"),
        "https://guyu.example.com/api/v1/extensions"
    );
}

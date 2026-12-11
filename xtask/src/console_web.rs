//! 控制台浏览器版的构建与本地托管。
//!
//! 构建步骤与控制台镜像一致：先用 `cargo build` 产出 WASM 库，再由 `wasm-bindgen` 生成浏览器
//! 绑定，最后把 `crates/console/web` 下的页面文件和字体许可复制到 `dist/console`。
//!
//! 托管步骤与 `crates/console/web/default.conf.template` 的 nginx 配置对齐：静态文件按原路径
//! 提供，`/api/v1/` 反向代理到 Guyu 宿主。浏览器版从当前页面源发请求，所以本地预览必须走
//! 同源代理，不能直接打开 `index.html`。

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
    process::Command,
    sync::Arc,
};

use anyhow::{Context, Result, bail};
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{HeaderName, HeaderValue, StatusCode, Uri, header},
    response::Response,
    routing::any,
};
use reqwest::{Client, Url};
use serde_json::Value;

use crate::workspace_root;

const CONSOLE_PACKAGE: &str = "console";
const WASM_TARGET: &str = "wasm32-unknown-unknown";
const WEB_SOURCES: [&str; 3] = ["index.html", "start.js", "shell.css"];

/// `cargo xtask console-web` 的运行参数。
#[derive(Debug, Clone)]
pub struct ServeOptions {
    /// 反向代理的目标宿主，例如 `http://127.0.0.1:5266`。
    pub upstream: String,
    /// 本地监听端口，只绑定回环地址。
    pub port: u16,
    /// 启动前是否重新构建 `dist/console`。
    pub build: bool,
}

/// 按需构建浏览器产物，然后启动本地静态服务器并代理 `/api/v1/`。
///
/// # Errors
///
/// 构建失败、产物缺失、宿主地址无效、端口被占用或服务器异常退出时返回错误。
pub fn run(options: ServeOptions) -> Result<()> {
    if options.build {
        build()?;
    }

    let dist = workspace_root()?.join("dist").join("console");
    ensure_dist_ready(&dist)?;

    let upstream = Url::parse(options.upstream.trim())
        .with_context(|| format!("宿主地址 {} 不是合法的 URL", options.upstream))?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("创建异步运行时失败")?;
    runtime.block_on(serve(dist, upstream, options.port))
}

/// 构建控制台浏览器产物到 `dist/console`。
///
/// 需要已安装 `wasm32-unknown-unknown` 目标和与锁定依赖一致的 `wasm-bindgen-cli`。
///
/// # Errors
///
/// 依赖版本不匹配、`cargo` 或 `wasm-bindgen` 执行失败、文件复制失败时返回错误。
pub fn build() -> Result<()> {
    let root = workspace_root()?;
    let metadata = cargo_metadata(&root)?;
    let target_directory = metadata_target_directory(&metadata)?;
    let expected_bindgen = expected_wasm_bindgen_version(&metadata);
    check_wasm_bindgen(expected_bindgen)?;

    println!("构建控制台 WASM 库…");
    run_command(Command::new("cargo").current_dir(&root).args([
        "build",
        "--locked",
        "--release",
        "--target",
        WASM_TARGET,
        "-p",
        CONSOLE_PACKAGE,
        "--lib",
    ]))?;

    let wasm = target_directory
        .join(WASM_TARGET)
        .join("release")
        .join("console.wasm");
    if !wasm.is_file() {
        bail!(
            "没有找到 {}；请先执行 rustup target add {WASM_TARGET}",
            wasm.display()
        );
    }

    let dist = root.join("dist").join("console");
    if dist.exists() {
        fs::remove_dir_all(&dist)
            .with_context(|| format!("清理旧的构建产物 {} 失败", dist.display()))?;
    }

    let wasm_directory = dist.join("wasm");
    fs::create_dir_all(&wasm_directory)
        .with_context(|| format!("创建 {} 失败", wasm_directory.display()))?;

    println!("生成 wasm-bindgen 浏览器绑定…");
    run_command(
        Command::new("wasm-bindgen")
            .args(["--target", "web", "--no-typescript", "--out-dir"])
            .arg(&wasm_directory)
            .arg(&wasm),
    )?;

    copy_web_sources(&root, &dist)?;
    println!("控制台浏览器产物已生成到 {}", dist.display());
    Ok(())
}

async fn serve(dist: PathBuf, upstream: Url, port: u16) -> Result<()> {
    let client = Client::builder()
        .build()
        .context("创建访问 Guyu 宿主的 HTTP 客户端失败")?;
    let upstream_display = upstream.to_string();
    let state = Arc::new(ServerState {
        dist,
        upstream,
        client,
    });
    let app = Router::new()
        .route("/api/v1", any(proxy))
        .route("/api/v1/{*path}", any(proxy))
        .fallback(serve_static)
        .with_state(Arc::clone(&state));

    let address = format!("127.0.0.1:{port}");
    let listener = tokio::net::TcpListener::bind(&address)
        .await
        .with_context(|| format!("无法监听 {address}，端口可能已被占用；用 --port 换一个端口"))?;

    println!("控制台已启动：http://{address}");
    println!("API 代理：/api/v1/ → {upstream_display}");
    println!("按 Ctrl+C 停止。");

    axum::serve(listener, app)
        .await
        .context("本地控制台服务器异常退出")
}

struct ServerState {
    dist: PathBuf,
    upstream: Url,
    client: Client,
}

async fn serve_static(State(state): State<Arc<ServerState>>, uri: Uri) -> Response {
    let relative = match uri.path() {
        "/" => "index.html",
        path => path.trim_start_matches('/'),
    };
    let path = match resolve_static_path(&state.dist, relative) {
        Ok(path) => path,
        Err(error) => return problem(StatusCode::BAD_REQUEST, format!("{error:#}")),
    };

    match tokio::fs::metadata(&path).await {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => return problem(StatusCode::NOT_FOUND, format!("未找到 {relative}")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return problem(StatusCode::NOT_FOUND, format!("未找到 {relative}"));
        }
        Err(error) => {
            return problem(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("读取 {relative} 失败：{error}"),
            );
        }
    }

    match tokio::fs::read(&path).await {
        Ok(bytes) => file_response(&path, bytes),
        Err(error) => problem(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("读取 {relative} 失败：{error}"),
        ),
    }
}

async fn proxy(State(state): State<Arc<ServerState>>, request: Request) -> Response {
    let path_and_query = request
        .uri()
        .path_and_query()
        .map(|value| value.as_str())
        .unwrap_or("/")
        .to_owned();
    let url = upstream_request_url(state.upstream.as_str(), &path_and_query);
    let method = request.method().clone();
    let headers = request.headers().clone();
    let body = reqwest::Body::wrap_stream(request.into_body().into_data_stream());

    let mut outgoing = state.client.request(method, &url).body(body);
    for (name, value) in &headers {
        if is_hop_by_hop(name)
            || name == header::HOST
            || name == header::CONTENT_LENGTH
            || name == header::ACCEPT_ENCODING
        {
            continue;
        }
        outgoing = outgoing.header(name.clone(), value.clone());
    }

    let upstream_response = match outgoing.send().await {
        Ok(response) => response,
        Err(error) => {
            return problem(
                StatusCode::BAD_GATEWAY,
                format!("无法连接 Guyu 宿主 {}：{error}", state.upstream),
            );
        }
    };

    let status = upstream_response.status();
    let headers = upstream_response.headers().clone();
    let mut response = Response::new(Body::from_stream(upstream_response.bytes_stream()));
    *response.status_mut() = status;
    for (name, value) in &headers {
        if is_hop_by_hop(name) || name == header::CONTENT_LENGTH {
            continue;
        }
        response.headers_mut().append(name.clone(), value.clone());
    }
    response
}

fn ensure_dist_ready(dist: &Path) -> Result<()> {
    if !dist.join("index.html").is_file() {
        bail!(
            "控制台浏览器产物不存在：{}；先运行 cargo xtask build-console-web，或去掉 --no-build 重新构建",
            dist.display()
        );
    }
    Ok(())
}

/// 把请求路径解析成构建产物中的文件路径，拒绝绝对路径和 `..` 片段。
///
/// # Errors
///
/// 路径包含 `..`、根目录或盘符前缀时返回错误。
pub fn resolve_static_path(root: &Path, relative: &str) -> Result<PathBuf> {
    let mut path = root.to_path_buf();
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => path.push(part),
            Component::CurDir => {}
            Component::ParentDir => bail!("路径 {relative} 不允许包含 .."),
            Component::RootDir | Component::Prefix(_) => {
                bail!("路径 {relative} 必须是相对路径")
            }
        }
    }
    Ok(path)
}

/// 按扩展名返回浏览器需要的 MIME 类型。
pub fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "wasm" => "application/wasm",
        "ttf" => "font/ttf",
        "woff2" => "font/woff2",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// 把请求的路径和查询参数拼到宿主地址后面。
pub fn upstream_request_url(upstream: &str, path_and_query: &str) -> String {
    format!("{}{}", upstream.trim_end_matches('/'), path_and_query)
}

/// 从 `wasm-bindgen --version` 的输出中取出 CLI 版本。
pub fn parse_wasm_bindgen_version(output: &str) -> Option<&str> {
    let version = output.lines().next()?.split_whitespace().last()?;
    version
        .starts_with(|character: char| character.is_ascii_digit())
        .then_some(version)
}

fn cargo_metadata(root: &Path) -> Result<Value> {
    let output = Command::new("cargo")
        .current_dir(root)
        .args(["metadata", "--locked", "--format-version", "1"])
        .output()
        .context("运行 cargo metadata 失败")?;
    if !output.status.success() {
        bail!(
            "cargo metadata 失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    serde_json::from_slice(&output.stdout).context("解析 cargo metadata 输出失败")
}

fn metadata_target_directory(metadata: &Value) -> Result<PathBuf> {
    metadata
        .get("target_directory")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .context("cargo metadata 没有返回 target_directory")
}

fn expected_wasm_bindgen_version(metadata: &Value) -> Option<&str> {
    metadata
        .get("packages")?
        .as_array()?
        .iter()
        .find(|package| package.get("name").and_then(Value::as_str) == Some("wasm-bindgen"))?
        .get("version")?
        .as_str()
}

fn check_wasm_bindgen(expected: Option<&str>) -> Result<()> {
    let output = match Command::new("wasm-bindgen").arg("--version").output() {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            bail!(
                "缺少 wasm-bindgen-cli，无法生成浏览器绑定。安装与锁定依赖一致的 CLI：\n    cargo install --locked wasm-bindgen-cli --version {}",
                expected.unwrap_or("0.2.130")
            );
        }
        Err(error) => return Err(error).context("运行 wasm-bindgen --version 失败"),
    };
    if !output.status.success() {
        bail!(
            "wasm-bindgen --version 执行失败：{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let Some(version) = parse_wasm_bindgen_version(&stdout) else {
        bail!("无法识别 wasm-bindgen 版本：{}", stdout.trim());
    };
    if let Some(expected) = expected {
        if version != expected {
            bail!(
                "wasm-bindgen-cli 是 {version}，与锁定依赖的 wasm-bindgen {expected} 不一致。安装匹配版本：\n    cargo install --locked wasm-bindgen-cli --version {expected}"
            );
        }
    }
    Ok(())
}

fn copy_web_sources(root: &Path, dist: &Path) -> Result<()> {
    let web = root.join("crates").join("console").join("web");
    for name in WEB_SOURCES {
        let source = web.join(name);
        fs::copy(&source, dist.join(name))
            .with_context(|| format!("复制 {} 失败", source.display()))?;
    }

    let notice = root
        .join("crates")
        .join("console")
        .join("assets")
        .join("OFL.txt");
    fs::copy(&notice, dist.join("OFL.txt"))
        .with_context(|| format!("复制 {} 失败", notice.display()))?;

    copy_directory(&web.join("assets"), &dist.join("assets"))
}

fn copy_directory(source: &Path, target: &Path) -> Result<()> {
    fs::create_dir_all(target).with_context(|| format!("创建 {} 失败", target.display()))?;
    for entry in fs::read_dir(source).with_context(|| format!("读取 {} 失败", source.display()))?
    {
        let entry = entry.with_context(|| format!("读取 {} 的目录项失败", source.display()))?;
        let path = entry.path();
        let destination = target.join(entry.file_name());
        if path.is_dir() {
            copy_directory(&path, &destination)?;
        } else {
            fs::copy(&path, &destination)
                .with_context(|| format!("复制 {} 失败", path.display()))?;
        }
    }
    Ok(())
}

fn run_command(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("运行 {command:?} 失败"))?;
    if !status.success() {
        bail!("命令 {command:?} 执行失败（{status}）");
    }
    Ok(())
}

fn file_response(path: &Path, bytes: Vec<u8>) -> Response {
    let mut response = Response::new(Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(content_type(path)),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn problem(status: StatusCode, message: impl Into<String>) -> Response {
    let mut response = Response::new(Body::from(message.into()));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
    )
}

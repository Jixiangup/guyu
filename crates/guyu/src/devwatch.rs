//! 开发期扩展监听：轮询扩展目录里的 `.guyu-published` 标记，校验构建产物摘要后
//! 在进程内重新预检并激活，省去每次改扩展都重启宿主。默认关闭，由 `GUYU_DEV_WATCH` 开启。
//!
//! 标记由 `scripts/build-extensions.sh` 在完整包写完后原子写入，内容是
//! `{"manifest_sha256":"<hex>","wasm_sha256":"<hex>"}`。文件缺失或删除不会卸载扩展，
//! 只等待下一次构建标记；发布失败只告警并保持上一版继续可用。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use sha2::{Digest, Sha256};
use tracing::{debug, info, warn};

use crate::{
    extension::{ExtensionRegistry, PublishError},
    installer,
};

/// 标记轮询间隔。
const POLL_INTERVAL: Duration = Duration::from_millis(500);
/// 检测到标记变化后再等一小段时间，合并同一次构建里的连续写入。
const DEBOUNCE: Duration = Duration::from_millis(300);

const MARKER_NAME: &str = ".guyu-published";

#[derive(Clone, Debug, PartialEq, Eq)]
struct PublishedMarker {
    manifest_sha256: String,
    wasm_sha256: String,
}

#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct MarkerFile {
    manifest_sha256: String,
    wasm_sha256: String,
}

/// 启动开发监听任务。只应在一个 tokio runtime 里调用一次；返回的句柄可被丢弃，
/// 任务随 runtime 一起结束。
pub fn spawn(
    registry: Arc<ExtensionRegistry>,
    extensions_dir: PathBuf,
) -> tokio::task::JoinHandle<()> {
    info!(directory = %extensions_dir.display(), "扩展开发监听已启动");
    tokio::spawn(run(registry, extensions_dir))
}

async fn run(registry: Arc<ExtensionRegistry>, extensions_dir: PathBuf) {
    // 已处理过的标记内容摘要；标记没变就不再重复发布。
    let mut seen: HashMap<String, PublishedMarker> = HashMap::new();
    // 已检测到变化、等待防抖结束的标记。
    let mut pending: HashMap<String, (PublishedMarker, Instant)> = HashMap::new();
    // 发布失败但标记没有变化的名字：下一轮继续重试，同一份失败原因只告警一次。
    let mut failed: HashMap<String, PublishedMarker> = HashMap::new();

    loop {
        tokio::time::sleep(POLL_INTERVAL).await;

        let markers = scan_markers(&extensions_dir);
        debug!(
            markers = markers.len(),
            pending = pending.len(),
            "开发监听轮询"
        );
        // 标记消失只代表这次没有新构建，不卸载、不报错。
        pending.retain(|name, (marker, _)| markers.get(name) == Some(marker));
        for (name, marker) in markers {
            if seen.get(&name) == Some(&marker) {
                continue;
            }
            match pending.get(&name) {
                Some((pending_marker, _)) if pending_marker == &marker => {}
                _ => {
                    debug!(extension = %name, "检测到扩展发布标记变化");
                    pending.insert(name, (marker, Instant::now()));
                }
            }
        }

        let ready: Vec<(String, PublishedMarker)> = pending
            .iter()
            .filter(|(_, (_, detected_at))| detected_at.elapsed() >= DEBOUNCE)
            .map(|(name, (marker, _))| (name.clone(), marker.clone()))
            .collect();
        for (name, marker) in ready {
            pending.remove(&name);

            let directory = extensions_dir.join(&name);
            let published = tokio::task::spawn_blocking({
                let registry = registry.clone();
                let marker = marker.clone();
                move || publish_marked_package(&registry, &directory, &marker)
            })
            .await;

            match published {
                Ok(Ok(())) => {
                    seen.insert(name.clone(), marker.clone());
                    failed.remove(&name);
                    registry.clear_watch_error();
                }
                Ok(Err(error)) => {
                    // 不删除标记、不记为已处理：下一轮仍会重试，保持上一版继续可用；
                    // 同一份失败原因只记录一次，避免每轮重试都刷日志。
                    if failed.get(&name) != Some(&marker) {
                        registry
                            .note_watch_error(format!("扩展 {name} 的开发监听发布失败：{error}"));
                    } else {
                        debug!(extension = %name, "开发监听仍无法发布：{error}");
                    }
                    failed.insert(name, marker);
                }
                Err(error) => {
                    warn!(extension = %name, "开发监听任务线程异常退出：{error}");
                }
            }
        }
    }
}

/// 扫描扩展目录，返回名字到标记内容的映射；只接受普通目录，忽略隐藏条目。
fn scan_markers(extensions_dir: &Path) -> HashMap<String, PublishedMarker> {
    let mut markers = HashMap::new();
    let entries = match std::fs::read_dir(extensions_dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return markers,
        Err(error) => {
            debug!(
                directory = %extensions_dir.display(),
                "读取扩展目录失败，等下一轮：{error}"
            );
            return markers;
        }
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let marker_path = entry.path().join(MARKER_NAME);
        let bytes = match std::fs::read(&marker_path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                warn!(marker = %marker_path.display(), "读取扩展发布标记失败：{error}");
                continue;
            }
        };
        match serde_json::from_slice::<MarkerFile>(&bytes) {
            Ok(marker) => {
                markers.insert(
                    name,
                    PublishedMarker {
                        manifest_sha256: marker.manifest_sha256,
                        wasm_sha256: marker.wasm_sha256,
                    },
                );
            }
            Err(error) => {
                // 构建脚本原子替换标记，正常不会读到半成品；读到无法解析的内容就等下一轮。
                debug!(marker = %marker_path.display(), "扩展发布标记尚不完整：{error}");
            }
        }
    }
    markers
}

/// 把已激活标记原子写回包目录，内容与构建脚本写入的格式一致。
fn write_marker(directory: &Path, marker: &PublishedMarker) -> Result<(), String> {
    let marker_file = MarkerFile {
        manifest_sha256: marker.manifest_sha256.clone(),
        wasm_sha256: marker.wasm_sha256.clone(),
    };
    let bytes = serde_json::to_vec(&marker_file)
        .map_err(|error| format!("扩展发布标记序列化失败：{error}"))?;
    let temporary = directory.join(format!("{MARKER_NAME}.tmp"));
    std::fs::write(&temporary, bytes)
        .map_err(|error| format!("写扩展发布标记失败 {}：{error}", temporary.display()))?;
    std::fs::rename(&temporary, directory.join(MARKER_NAME))
        .map_err(|error| format!("替换扩展发布标记失败 {}：{error}", temporary.display()))
}

fn publish_marked_package(
    registry: &ExtensionRegistry,
    directory: &Path,
    marker: &PublishedMarker,
) -> Result<(), String> {
    let package = installer::read_package_dir(directory)
        .map_err(|error| format!("读取完整扩展包失败：{error}"))?;
    let manifest_hash = hex::encode(Sha256::digest(&package.manifest));
    let wasm_hash = hex::encode(Sha256::digest(&package.wasm));
    if manifest_hash != marker.manifest_sha256 || wasm_hash != marker.wasm_sha256 {
        return Err(format!(
            "发布标记与扩展文件摘要不一致（manifest {manifest_hash} / wasm {wasm_hash}），等下一次构建"
        ));
    }

    match registry.publish_local(package) {
        Ok(result) if result.changed => {
            info!(
                extension = %result.name,
                revision = result.revision,
                "开发监听已激活新构建"
            );
            // 发布会把整个目录换成暂存包，构建标记不在包内；写回标记，
            // 让后续构建与会话中的磁盘核对仍能看到「最近一次已发布」。
            if let Err(error) = write_marker(directory, marker) {
                warn!(extension = %result.name, "写回扩展发布标记失败：{error}");
            }
            Ok(())
        }
        Ok(result) => {
            debug!(extension = %result.name, "开发监听内容未变化，跳过发布");
            if result.activated {
                Ok(())
            } else {
                Err(result.error.unwrap_or_else(|| "扩展未激活".to_string()))
            }
        }
        Err(PublishError::Rejected { code, message }) => {
            Err(format!("预检失败 [{code}]：{message}"))
        }
        Err(PublishError::PublishedNotActive { message, .. }) => {
            Err(format!("已落盘但未激活：{message}"))
        }
        Err(PublishError::Storage(message)) => Err(message),
    }
}

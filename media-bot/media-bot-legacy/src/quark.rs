use std::{
    collections::{BTreeSet, VecDeque},
    fs,
    future::Future,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail, ensure};
use reqwest::Url;
use serde::Deserialize;
use serde_json::Value;
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    process::Command,
    time::timeout,
};

use crate::episodes::{episode_number, video_extension};

#[derive(Debug)]
pub struct UnsupportedAgent;

impl std::fmt::Display for UnsupportedAgent {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("夸克官方 CLI 拒绝当前 Agent 环境（-104）")
    }
}

impl std::error::Error for UnsupportedAgent {}

#[derive(Debug)]
pub struct UnavailableShare(u16);

impl std::fmt::Display for UnavailableShare {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            41011 => formatter.write_str("夸克分享链接已失效（41011）"),
            41012 => formatter.write_str("夸克分享已被分享者取消（41012）"),
            code => write!(formatter, "夸克分享不存在（{code}）"),
        }
    }
}

impl std::error::Error for UnavailableShare {}

#[derive(Debug)]
pub struct DownloadSizeLimit {
    pub bytes: Option<u64>,
}

impl std::fmt::Display for DownloadSizeLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("夸克官方 CLI 拒绝此文件的大小（23018）")?;
        if let Some(bytes) = self.bytes {
            let mib = bytes as f64 / (1024.0 * 1024.0);
            write!(formatter, "，接口上限为 {mib:.1} MiB")?;
        }
        Ok(())
    }
}

impl std::error::Error for DownloadSizeLimit {}

#[derive(Clone)]
pub struct Quark {
    pub script: PathBuf,
    pub work_dir: PathBuf,
    pub staging_fid: String,
}

#[derive(Clone, Deserialize)]
pub struct CloudFile {
    pub fid: String,
    pub filename: String,
    pub size: u64,
    #[serde(default)]
    file_type: Option<Value>,
}

impl CloudFile {
    fn is_directory(&self) -> bool {
        self.file_type
            .as_ref()
            .is_some_and(|kind| kind == "0" || kind == 0)
    }

    pub fn episode(&self) -> Option<(u16, String)> {
        if self.is_directory() || self.size == 0 {
            return None;
        }
        Some((
            episode_number(&self.filename)?,
            video_extension(&self.filename)?,
        ))
    }
}

pub fn share_url(input: &str) -> Option<Url> {
    let input = input.trim_end_matches([')', ']', '。', '，', '>']);
    let url = Url::parse(input).ok()?;
    let id = url.path().strip_prefix("/s/")?;
    (url.scheme() == "https"
        && url.host_str() == Some("pan.quark.cn")
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')))
    .then_some(url)
}

impl Quark {
    pub async fn authorize<F, Fut>(&self, code: Option<&str>, mut publish_link: F) -> Result<()>
    where
        F: FnMut(Url) -> Fut,
        Fut: Future<Output = ()>,
    {
        let mut command = self.command();
        command
            .arg("login")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(code) = code {
            command.args(["--token", code]);
        }
        let mut child = command
            .spawn()
            .context("无法启动夸克授权，请检查 Node.js 和 CLI")?;
        let mut stdout = BufReader::new(child.stdout.take().context("缺少授权输出")?).lines();
        let mut stderr = BufReader::new(child.stderr.take().context("缺少授权诊断")?).lines();
        let mut reading_stdout = true;
        let mut reading_stderr = true;
        let mut result = None;
        let mut link_sent = false;
        while reading_stdout || reading_stderr {
            let line = tokio::select! {
                line = stdout.next_line(), if reading_stdout => {
                    let line = line.context("无法读取夸克授权结果")?;
                    reading_stdout = line.is_some();
                    line
                }
                line = stderr.next_line(), if reading_stderr => {
                    let line = line.context("无法读取夸克授权诊断")?;
                    reading_stderr = line.is_some();
                    line
                }
            };
            let Some(line) = line else { continue };
            let decoded = serde_json::from_str::<Value>(&line).ok();
            if let Some(value) = decoded.as_ref().filter(|value| value["type"] == "result") {
                result = value["code"].as_i64();
            }
            let message = decoded
                .as_ref()
                .and_then(|value| value["msg"].as_str())
                .unwrap_or(&line);
            if code.is_none()
                && !link_sent
                && let Some(url) = authorization_url(message)
            {
                link_sent = true;
                publish_link(url).await;
            }
        }
        let exit = child.wait().await.context("无法读取夸克授权状态")?;
        match result {
            Some(-118) => Ok(()),
            Some(0) if exit.success() => Ok(()),
            Some(-104) => Err(UnsupportedAgent.into()),
            Some(code) => bail!("夸克授权失败（{code}）"),
            None => bail!("夸克 CLI 未返回授权结果"),
        }
    }

    pub async fn series_staging(&self, category: &str, title: &str) -> Result<Self> {
        let default_root;
        let staging_root = if self.staging_fid.is_empty() {
            default_root = self.create_folder("0", "media-bot-staging").await?;
            &default_root
        } else {
            &self.staging_fid
        };
        let category_fid = self.create_folder(staging_root, category).await?;
        let title_fid = self.create_folder(&category_fid, title).await?;
        Ok(Self {
            staging_fid: title_fid,
            ..self.clone()
        })
    }

    pub async fn alternate_staging(&self, size: u64) -> Result<Self> {
        let staging_fid = self
            .create_folder(&self.staging_fid, &format!("备选-{size}"))
            .await?;
        Ok(Self {
            staging_fid,
            ..self.clone()
        })
    }

    async fn create_folder(&self, parent: &str, name: &str) -> Result<String> {
        let (folder, _) = self
            .run(
                &["create-folder", "--parent-fid", parent, "--dir-path", name],
                Duration::from_secs(60),
            )
            .await?;
        folder["fid"]
            .as_str()
            .filter(|fid| !fid.is_empty() && *fid != "0")
            .map(str::to_owned)
            .context("夸克未返回中转子目录 ID")
    }

    pub async fn list_share(&self, url: &Url) -> Result<Vec<CloudFile>> {
        let mut seen = BTreeSet::from([String::from("0")]);
        let mut directories = VecDeque::from([String::from("0")]);
        let mut files = Vec::new();
        while let Some(dir) = directories.pop_front() {
            ensure!(
                seen.len() <= 120,
                "分享目录过多，请指定剧集子目录对应的分享"
            );
            for page in 1..=80 {
                let page_number = page.to_string();
                let (result, _) = self
                    .run(
                        &[
                            "share-detail",
                            "--url",
                            url.as_str(),
                            "--pdir-fid",
                            &dir,
                            "--page",
                            &page_number,
                            "--size",
                            "50",
                        ],
                        Duration::from_secs(60),
                    )
                    .await?;
                let entries: Vec<CloudFile> = serde_json::from_value(result["files"].clone())
                    .context("夸克分享未返回可识别的文件列表")?;
                let more = share_has_more(&result, page, entries.len());
                for entry in entries {
                    if entry.is_directory() {
                        if seen.insert(entry.fid.clone()) {
                            directories.push_back(entry.fid);
                        }
                    } else {
                        files.push(entry);
                    }
                }
                if !more {
                    break;
                }
                ensure!(page < 80, "分享文件过多，请指定剧集子目录对应的分享");
            }
        }
        Ok(files)
    }

    pub async fn download(
        &self,
        url: &Url,
        file: &CloudFile,
        target_dir: &Path,
        on_download: impl AsyncFnOnce(),
        on_progress: impl AsyncFnMut(u64),
    ) -> Result<PathBuf> {
        let name = &file.filename;
        ensure!(
            !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\']),
            "网盘文件名不适合写入本地"
        );
        let fid = match self.staged_file(file, target_dir).await? {
            Some(fid) => fid,
            None => {
                self.run(
                    &[
                        "saveas",
                        "--url",
                        url.as_str(),
                        "--fid-list",
                        &file.fid,
                        "--to-pdir-fid",
                        &self.staging_fid,
                    ],
                    Duration::from_secs(120),
                )
                .await?;
                let mut staged = self.staged_file(file, target_dir).await?;
                for _ in 0..3 {
                    if staged.is_some() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    staged = self.staged_file(file, target_dir).await?;
                }
                staged.context("夸克转存后暂未找到目标文件")?
            }
        };
        let output_dir = target_dir.to_str().context("下载路径必须是 UTF-8")?;
        on_download().await;
        let (downloaded, _) = self
            .run_with_progress(
                &["download", "--fid", &fid, "--output-dir", output_dir],
                Duration::from_secs(4 * 60 * 60),
                on_progress,
            )
            .await?;
        let path = downloaded["filePath"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(|| target_dir.join(name));
        let path = target_dir.join(path);
        ensure!(
            fs::canonicalize(&path)?.starts_with(fs::canonicalize(target_dir)?),
            "下载结果位于任务目录之外"
        );
        Ok(path)
    }

    async fn staged_file(&self, expected: &CloudFile, work: &Path) -> Result<Option<String>> {
        let work_dir = work.to_str().context("下载路径必须是 UTF-8")?;
        let (_, artifact) = self
            .run(
                &[
                    "browse",
                    "--parent-fid",
                    &self.staging_fid,
                    "--all",
                    "--task-dir",
                    work_dir,
                ],
                Duration::from_secs(120),
            )
            .await?;
        let path = fs::canonicalize(artifact.context("夸克未返回完整转存目录清单")?)?;
        ensure!(
            path.starts_with(fs::canonicalize(work)?),
            "夸克清单位于任务目录之外"
        );
        let list = fs::read_to_string(path)?;
        let mut matching_fid = None;
        for line in list.lines().filter(|line| !line.trim().is_empty()) {
            let entry: Value = serde_json::from_str(line).context("夸克转存目录清单格式错误")?;
            if entry["filename"].as_str() == Some(&expected.filename) {
                ensure!(
                    entry["size"].as_u64() == Some(expected.size),
                    "夸克中转目录存在大小不同的同名文件"
                );
                ensure!(matching_fid.is_none(), "夸克中转目录有多个同名文件");
                matching_fid = Some(
                    entry["fid"]
                        .as_str()
                        .context("夸克未返回文件 ID")?
                        .to_owned(),
                );
            }
        }
        Ok(matching_fid)
    }

    async fn run(&self, args: &[&str], limit: Duration) -> Result<(Value, Option<PathBuf>)> {
        self.run_with_progress(args, limit, async |_| {}).await
    }

    async fn run_with_progress(
        &self,
        args: &[&str],
        limit: Duration,
        mut on_progress: impl AsyncFnMut(u64),
    ) -> Result<(Value, Option<PathBuf>)> {
        let action = args.first().copied().context("缺少夸克操作")?;
        let mut command = self.command();
        command
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = command
            .spawn()
            .with_context(|| format!("无法运行夸克 {action}。请检查 Node.js 和 CLI 配置"))?;
        let mut lines = BufReader::new(child.stdout.take().context("缺少夸克 CLI 输出")?).lines();
        let (result, mut artifact, status) = timeout(limit, async {
            let mut result = None;
            let mut artifact = None;
            while let Some(line) = lines.next_line().await.context("无法读取夸克 CLI 输出")?
            {
                let Ok(line) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                match line["type"].as_str() {
                    Some("result") => result = Some(line),
                    Some("artifact") => {
                        artifact = line["data"]["file_path"].as_str().map(PathBuf::from);
                    }
                    Some("progress") if action == "download" && line["action"] == "download" => {
                        if let Some(current) = line["data"]["current"].as_u64() {
                            on_progress(current).await;
                        }
                    }
                    _ => {}
                }
            }
            Ok::<_, anyhow::Error>((result, artifact, child.wait().await?))
        })
        .await
        .map_err(|_| anyhow!("夸克 {action} 超时"))??;
        let result = result.with_context(|| format!("夸克 {action} 未返回结果"))?;
        match result["code"].as_i64() {
            Some(0) if status.success() => {}
            Some(code @ (41007 | 41011 | 41012)) if action == "share-detail" => {
                return Err(UnavailableShare(code as u16).into());
            }
            Some(23018) if action == "download" => {
                let bytes = result["msg"]
                    .as_str()
                    .and_then(|message| message.split_once("download file size limit["))
                    .and_then(|(_, limit)| limit.split_once(']'))
                    .and_then(|(limit, _)| limit.parse::<u64>().ok())
                    .filter(|limit| *limit > 0);
                return Err(DownloadSizeLimit { bytes }.into());
            }
            Some(-104) => return Err(UnsupportedAgent.into()),
            Some(-1408) => bail!("夸克尚未授权或登录已过期，请发送 /login"),
            Some(11001) => bail!("夸克授权需要检查（11001）"),
            Some(code) => bail!("夸克 {action} 失败（{code}）"),
            None => bail!("夸克 {action} 未返回状态码"),
        }
        if artifact.is_none() {
            artifact = result["data"]["file_path"].as_str().map(PathBuf::from);
        }
        Ok((
            result["data"].clone(),
            artifact.map(|path| self.work_dir.join(path)),
        ))
    }

    fn command(&self) -> Command {
        let mut command = Command::new("node");
        command
            .arg(&self.script)
            .current_dir(&self.work_dir)
            .env_remove("TELEGRAM_BOT_TOKEN")
            .env_remove("TELEGRAM_PROXY_URL")
            .env_remove("JELLYFIN_API_KEY")
            .env_remove("PANSOU_TOKEN")
            .env_remove("OPENLIST_TOKEN")
            .env_remove("MEDIA_SSH_PASSWORD")
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    }
}

fn authorization_url(line: &str) -> Option<Url> {
    let start = line.find("https://pan.quark.cn/open/v1/oauth/agent?")?;
    let end = line[start..]
        .find(|character: char| {
            character.is_whitespace() || ['"', '\'', '<', '>'].contains(&character)
        })
        .map_or(line.len(), |offset| start + offset);
    let url = Url::parse(&line[start..end]).ok()?;
    (url.host_str() == Some("pan.quark.cn") && url.path() == "/open/v1/oauth/agent").then_some(url)
}

fn share_has_more(result: &Value, page: u64, count: usize) -> bool {
    // The published response's file_count is the current page count.
    result["has_more"].as_bool().unwrap_or_else(|| {
        count == 50
            && result["share_info"]["file_num"]
                .as_u64()
                .is_none_or(|total| page * 50 < total)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_login_link_from_cli_and_completes_manual_authorization() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let script = dir.path().join("quark.cjs");
        fs::write(
            &script,
            r#"
if (process.argv[2] !== 'login') process.exit(2);
const url = 'https://pan.quark.cn/open/v1/oauth/agent?test=1';
if (process.argv[3] === '--token' && process.argv[4] === 'AAC-test') {
  console.log(JSON.stringify({type:'result',code:0}));
} else {
  console.log(JSON.stringify({type:'result',code:-1408,msg:'Authorize here: ' + url + '#/agent-oauth\n\n欢迎使用夸克'}));
  process.exitCode = 1;
}
"#,
        )?;
        let cli = Quark {
            script,
            work_dir: dir.path().to_owned(),
            staging_fid: String::new(),
        };
        let (links, mut received) = tokio::sync::mpsc::unbounded_channel();
        let initial = cli
            .authorize(None, |url| {
                let _ = links.send(url);
                async {}
            })
            .await;
        assert!(initial.is_err());
        assert_eq!(
            received.try_recv()?.as_str(),
            "https://pan.quark.cn/open/v1/oauth/agent?test=1#/agent-oauth"
        );
        cli.authorize(Some("AAC-test"), |_| async {}).await?;
        Ok(())
    }

    #[test]
    fn accepts_only_quark_share_urls_and_paginates() {
        assert!(share_url("https://pan.quark.cn/s/abc123?pwd=1234").is_some());
        assert!(share_url("https://pan.baidu.com/s/abc123").is_none());
        assert!(share_url("https://pan.quark.cn.example/s/abc123").is_none());
        assert!(share_url("https://pan.quark.cn@other.example/s/abc123").is_none());
        assert!(share_has_more(&serde_json::json!({"file_count":50}), 1, 50));
        assert!(!share_has_more(
            &serde_json::json!({"share_info":{"file_num":100}}),
            2,
            50
        ));
    }
}

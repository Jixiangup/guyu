use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

use crate::episodes::{episode_number, video_extension};

pub struct RemoteMedia {
    target: String,
    root: String,
    password: Option<String>,
}

pub const ASKPASS_PASSWORD: &str = "MEDIA_BOT_SSH_ASKPASS_PASSWORD";

impl RemoteMedia {
    pub fn new(target: String, root: String, password: Option<String>) -> Result<Self> {
        ensure!(
            !target.is_empty()
                && !target.starts_with('-')
                && target
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"@-._".contains(&byte)),
            "MEDIA_SSH_TARGET 应填写 SSH 主机别名或 user@IPv4 地址"
        );
        ensure!(
            root.starts_with('/')
                && root.split('/').skip(1).all(|part| !part.is_empty()
                    && part != "."
                    && part != ".."
                    && part
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"-._".contains(&byte))),
            "MEDIA_REMOTE_ROOT 应填写 ASCII 绝对目录路径"
        );
        Ok(Self {
            target,
            root,
            password,
        })
    }

    pub async fn check(&self) -> Result<()> {
        self.ssh(format!(
            "test -d {}/tv && test -w {}/tv",
            self.root, self.root
        ))
        .await
        .context("请检查 SSH 主机密钥、登录凭据和远程媒体目录权限")?;
        Ok(())
    }

    pub async fn check_sftp(&self) -> Result<()> {
        self.run(
            "sftp",
            &["-b", "-"],
            "pwd".to_owned(),
            Duration::from_secs(20),
        )
        .await?;
        Ok(())
    }

    pub async fn episodes(&self, logical: &Path, title: &str) -> Result<BTreeMap<u16, PathBuf>> {
        let remote_dir = self.season(title);
        let directory = quoted(&remote_dir);
        let output = self.ssh(format!(
            "set -e\n{}\nif [ -d {directory} ]; then find {directory} -maxdepth 1 -type f -size +0c -print0; fi",
            self.check_directories(title)
        )).await?;
        let mut episodes = BTreeMap::new();
        let output = String::from_utf8(output).context("远程媒体路径必须是 UTF-8")?;
        let prefix = format!("{remote_dir}/");
        for name in output
            .split('\0')
            .filter_map(|path| path.strip_prefix(&prefix))
        {
            if video_extension(name).is_some()
                && let Some(number) = episode_number(name)
            {
                episodes
                    .entry(number)
                    .or_insert_with(|| crate::episodes::season_dir(logical, title).join(name));
            }
        }
        Ok(episodes)
    }

    pub async fn install(
        &self,
        root: &Path,
        title: &str,
        episode: u16,
        source: &Path,
        extension: &str,
        size: u64,
    ) -> Result<PathBuf> {
        crate::episodes::check_download(source, size)?;
        if let Some(existing) = self.episodes(root, title).await?.remove(&episode) {
            return Ok(existing);
        }
        let directory = self.season(title);
        let name = format!("{title} S01E{episode:02}.{extension}");
        let relative = crate::episodes::season_dir(root, title).join(&name);
        let remote_file = quoted(&format!("{directory}/{name}"));
        let staging = format!("{}/.media-bot", self.root);
        let payload = source.with_file_name(".sftp-payload");
        let upload_source = sftp_local_path(&payload)?;
        std::fs::rename(source, &payload).context("无法准备 SFTP 本地上传文件")?;
        let temporary = String::from_utf8(self.ssh(format!(
            "set -e\n{}\n[ ! -L {staging} ]\nmkdir -p {staging}\nmktemp {staging}/upload-XXXXXXXXXX",
            self.check_directories(title)
        )).await?)?;
        let temporary = temporary.trim();
        // Only pass the ASCII path created by the server to sftp's batch parser.
        ensure!(
            temporary
                .strip_prefix(&format!("{staging}/upload-"))
                .is_some_and(|suffix| suffix.len() == 10
                    && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())),
            "远程媒体暂存路径无效"
        );
        let upload = self
            .run(
                "sftp",
                &["-b", "-"],
                format!("put \"{upload_source}\" {temporary}\n"),
                Duration::from_secs(4 * 60 * 60),
            )
            .await;
        let result = match upload {
            Ok(_) => self.ssh(format!(
                "set -e\n{}\n[ \"$(stat -c %s {temporary})\" = {size} ]\nchmod 0644 {temporary}\nmkdir -p {}\n[ ! -e {remote_file} ] && [ ! -L {remote_file} ] || exit 1\nln {temporary} {remote_file}",
                self.check_directories(title), quoted(&directory)
            )).await,
            Err(error) => Err(error),
        };
        let cleanup = self.ssh(format!("rm -f {temporary}")).await;
        match result {
            Ok(_) => {
                cleanup?;
                Ok(relative)
            }
            Err(error) => {
                if let Some(existing) = self.episodes(root, title).await?.remove(&episode) {
                    return Ok(existing);
                }
                Err(error).context("SFTP 上传或媒体发布失败")
            }
        }
    }

    fn season(&self, title: &str) -> String {
        format!("{}/tv/{title}/Season 01", self.root)
    }

    fn check_directories(&self, title: &str) -> String {
        let series = quoted(&format!("{}/tv/{title}", self.root));
        let season = quoted(&self.season(title));
        format!(
            "[ ! -L {} ] && [ ! -L {}/tv ] && [ ! -L {series} ] && [ ! -L {season} ] || exit 1",
            self.root, self.root
        )
    }

    async fn ssh(&self, script: String) -> Result<Vec<u8>> {
        self.run("ssh", &["-T"], script, Duration::from_secs(45))
            .await
    }

    async fn run(
        &self,
        program: &str,
        args: &[&str],
        input: String,
        limit: Duration,
    ) -> Result<Vec<u8>> {
        let mut command = Command::new(program);
        command
            .args([
                "-o",
                if self.password.is_some() {
                    "BatchMode=no"
                } else {
                    "BatchMode=yes"
                },
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "ConnectTimeout=10",
            ])
            .args(args)
            .arg(&self.target)
            .env_remove("MEDIA_SSH_PASSWORD")
            .env_remove("TELEGRAM_BOT_TOKEN")
            .env_remove("TELEGRAM_PROXY_URL")
            .env_remove("JELLYFIN_API_KEY")
            .env_remove("PANSOU_TOKEN")
            .env_remove("OPENLIST_TOKEN");
        if let Some(password) = &self.password {
            command
                .env("SSH_ASKPASS", env::current_exe()?)
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(ASKPASS_PASSWORD, password);
        }
        if program == "ssh" {
            command.args(["sh", "-s"]);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .with_context(|| format!("无法启动 {program}"))?;
        let mut stdin = child.stdin.take().context("无法打开 SSH/SFTP 输入流")?;
        let output = timeout(limit, async {
            stdin.write_all(input.as_bytes()).await?;
            stdin.write_all(b"\n").await?;
            drop(stdin);
            child.wait_with_output().await
        })
        .await
        .with_context(|| format!("{program} 操作超时"))?
        .with_context(|| format!("{program} 通信失败"))?;
        ensure!(
            output.status.success(),
            "{program} 操作失败，请核对连接和媒体目录权限"
        );
        Ok(output.stdout)
    }
}

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn sftp_local_path(path: &Path) -> Result<String> {
    let path = path.to_str().context("本地文件路径必须是 UTF-8")?;
    let path = path.strip_prefix(r"\\?\").unwrap_or(path);
    ensure!(
        !path.contains(['"', '\r', '\n', '[', ']', '*', '?']),
        "SFTP 暂存目录路径含特殊字符，请设置 STATE_DIR"
    );
    Ok(path.replace('\\', "/"))
}

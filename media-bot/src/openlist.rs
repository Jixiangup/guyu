use std::{
    collections::{BTreeMap, VecDeque},
    path::Path,
    time::Duration,
};

use anyhow::{Result, anyhow, ensure};
use reqwest::{Client, StatusCode, Url, header};
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use crate::episodes::{episode_number, video_extension};

pub struct OpenList {
    client: Client,
    base: Url,
    token: header::HeaderValue,
    pub root: String,
}

#[derive(Deserialize)]
struct Listing {
    content: Option<Vec<Entry>>,
    total: usize,
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    size: u64,
    is_dir: bool,
    #[serde(default)]
    sign: String,
}

#[derive(Deserialize)]
struct ApiResponse {
    code: u16,
    data: Option<Listing>,
}

pub struct MediaFile {
    path: String,
    sign: String,
    pub extension: String,
    pub size: u64,
}

impl OpenList {
    pub fn new(client: Client, base: Url, token: &str, root: String) -> Result<Self> {
        let root = root.trim_end_matches('/');
        ensure!(
            root.starts_with('/') && root[1..].split('/').all(valid_segment),
            "OPENLIST_ROOT 应填写完整的挂载路径，例如 /quark-tv"
        );
        let mut token = header::HeaderValue::from_str(token.trim())
            .map_err(|_| anyhow!("OPENLIST_TOKEN 格式无效"))?;
        token.set_sensitive(true);
        Ok(Self {
            client,
            base,
            token,
            root: root.to_owned(),
        })
    }

    async fn list(&self, path: &str) -> Result<Vec<Entry>> {
        let url = self.base.join("api/fs/list")?;
        let mut entries = Vec::new();
        for page in 1..=100 {
            let response = self
                .client
                .post(url.clone())
                .header(header::AUTHORIZATION, self.token.clone())
                .json(&json!({"path": path, "page": page, "per_page": 100, "refresh": page == 1}))
                .send()
                .await
                .map_err(|_| anyhow!("无法连接 OpenList，请检查 OPENLIST_URL 和服务状态"))?;
            let status = response.status();
            ensure!(status.is_success(), "OpenList 列目录失败（HTTP {status}）");
            let response: ApiResponse = response
                .json()
                .await
                .map_err(|_| anyhow!("OpenList 列目录返回了无法识别的响应"))?;
            match response.code {
                200 => {}
                401 | 403 => anyhow::bail!("OpenList 拒绝访问，请核对 OPENLIST_TOKEN 和目录权限"),
                code => anyhow::bail!(
                    "OpenList 无法读取 {path}（{code}）。请检查挂载路径和夸克 TV 登录状态"
                ),
            }
            let data = response
                .data
                .ok_or_else(|| anyhow!("OpenList 缺少目录数据"))?;
            let content = data.content.unwrap_or_default();
            let empty = content.is_empty();
            entries.extend(content);
            if entries.len() >= data.total {
                return Ok(entries);
            }
            ensure!(!empty, "OpenList 目录分页返回不完整，请重试");
        }
        anyhow::bail!("OpenList 目录条目过多，请为剧集设置独立的存放目录")
    }

    pub async fn check(&self) -> Result<()> {
        self.list(&self.root).await?;
        Ok(())
    }

    pub async fn episodes(&self, title: &str) -> Result<BTreeMap<u16, MediaFile>> {
        ensure!(valid_segment(title), "OpenList 剧名路径无效");
        if !self
            .list(&self.root)
            .await?
            .iter()
            .any(|entry| entry.is_dir && entry.name == title)
        {
            return Ok(BTreeMap::new());
        }
        let mut pending = VecDeque::from([format!("{}/{title}", self.root)]);
        let mut episodes = BTreeMap::new();
        let mut visited = 0;
        while let Some(path) = pending.pop_front() {
            visited += 1;
            ensure!(visited <= 120, "OpenList 剧集目录下的子目录太多");
            for entry in self.list(&path).await? {
                if !valid_segment(&entry.name) {
                    continue;
                }
                let child = format!("{path}/{}", entry.name);
                if entry.is_dir {
                    pending.push_back(child);
                } else if let (Some(number), Some(extension)) =
                    (episode_number(&entry.name), video_extension(&entry.name))
                    && entry.size > 0
                {
                    episodes.entry(number).or_insert(MediaFile {
                        path: child,
                        sign: entry.sign,
                        extension,
                        size: entry.size,
                    });
                }
            }
        }
        Ok(episodes)
    }

    pub fn page(&self, title: &str, file: Option<&MediaFile>) -> Url {
        match file {
            Some(file) => self.url(None, &file.path),
            None => self.url(None, &format!("{}/{title}", self.root)),
        }
    }

    fn url(&self, prefix: Option<&str>, path: &str) -> Url {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("OpenList HTTP URL")
            .pop_if_empty()
            .extend(prefix)
            .extend(path[1..].split('/'));
        url
    }

    pub async fn download(
        &self,
        file: &MediaFile,
        destination: &Path,
        mut progress: impl AsyncFnMut(u64),
    ) -> Result<()> {
        let mut url = self.url(Some("p"), &file.path);
        if !file.sign.is_empty() {
            url.query_pairs_mut().append_pair("sign", &file.sign);
        }
        let mut response = self
            .client
            .get(url)
            .timeout(Duration::from_secs(6 * 3600))
            .send()
            .await
            .map_err(|_| anyhow!("无法开始 OpenList 下载，请检查挂载状态"))?;
        let status = response.status();
        ensure!(
            status == StatusCode::OK,
            "OpenList 下载失败（HTTP {status}）。请确认存储已开启 Web 代理，并能在 OpenList 页面下载"
        );
        ensure!(
            response
                .content_length()
                .is_none_or(|size| size == file.size),
            "OpenList 返回的文件大小与目录记录不符"
        );
        if let Some(content_type) = response.headers().get(header::CONTENT_TYPE) {
            ensure!(
                !content_type.as_bytes().starts_with(b"text/")
                    && !content_type.as_bytes().starts_with(b"application/json"),
                "OpenList 返回了错误页面，无法下载视频"
            );
        }
        let mut output = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)
            .await?;
        let mut written = 0;
        while let Some(bytes) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("OpenList 下载中断"))?
        {
            written += bytes.len() as u64;
            ensure!(written <= file.size, "OpenList 下载超出预期文件大小");
            output.write_all(&bytes).await?;
            progress(written).await;
        }
        output.flush().await?;
        ensure!(written == file.size, "OpenList 下载不完整");
        Ok(())
    }
}

fn valid_segment(segment: &str) -> bool {
    !matches!(segment, "" | "." | "..")
        && !segment
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::{
        Mock, MockServer, ResponseTemplate,
        matchers::{body_json, header, method, path, query_param},
    };

    #[tokio::test]
    async fn downloads_from_authenticated_listing_and_checks_size() -> Result<()> {
        let server = MockServer::start().await;
        let show = "/quark-tv/凡人修仙传";
        for (folder, content) in [
            (
                "/quark-tv",
                json!([{"name":"凡人修仙传","is_dir":true,"size":0}]),
            ),
            (
                show,
                json!([
                    {"name":"201 #片源.mkv","is_dir":false,"size":7,"sign":"signed:123"},
                    {"name":"202.mkv","is_dir":false,"size":20},
                    {"name":"第 203 集预告.mkv","is_dir":false,"size":7}
                ]),
            ),
        ] {
            Mock::given(method("POST"))
                .and(path("/api/fs/list"))
                .and(header("Authorization", "test-token"))
                .and(body_json(json!({
                    "path":folder, "page":1, "per_page":100, "refresh":true
                })))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                    "code":200, "data":{"total":content.as_array().unwrap().len(),"content":content}
                })))
                .expect(1)
                .mount(&server)
                .await;
        }
        let openlist = OpenList::new(
            Client::new(),
            Url::parse(&format!("{}/", server.uri()))?,
            "test-token",
            "/quark-tv".to_owned(),
        )?;
        let files = openlist.episodes("凡人修仙传").await?;
        assert_eq!(files.keys().copied().collect::<Vec<_>>(), [201, 202]);
        let file = &files[&201];
        let page = openlist.page("凡人修仙传", Some(file));
        assert!(page.query().is_none());
        assert!(page.as_str().contains("%23"));
        Mock::given(method("GET"))
            .and(path(format!("/p{}", page.path())))
            .and(query_param("sign", "signed:123"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"example"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/p{}",
                openlist.page("凡人修仙传", Some(&files[&202])).path()
            )))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(b"short"))
            .expect(1)
            .mount(&server)
            .await;
        let temp = tempfile::tempdir()?;
        let destination = temp.path().join("transfer");
        let mut written = 0;
        openlist
            .download(file, &destination, async |bytes| written = bytes)
            .await?;
        assert_eq!(written, 7);
        assert_eq!(std::fs::read(&destination)?, b"example");
        let incomplete = temp.path().join("incomplete");
        assert!(
            openlist
                .download(&files[&202], &incomplete, async |_| {})
                .await
                .is_err()
        );
        assert!(!incomplete.exists());
        server.verify().await;
        Ok(())
    }
}

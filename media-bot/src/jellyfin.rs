use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Result, anyhow};
use reqwest::{Client, Url, header::AUTHORIZATION};
use serde::Deserialize;
use serde_json::json;

pub struct Jellyfin {
    pub url: Url,
    pub key: String,
    pub media_root: String,
    pub client: Client,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Items {
    items: Vec<Item>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Item {
    id: String,
    path: Option<String>,
}

impl Jellyfin {
    fn authorization(&self) -> String {
        format!("MediaBrowser Token=\"{}\"", self.key)
    }
    pub async fn check_tv_library(&self) -> Result<()> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Library {
            locations: Vec<String>,
        }
        let response = self
            .client
            .get(self.url.join("Library/VirtualFolders")?)
            .header(AUTHORIZATION, self.authorization())
            .send()
            .await
            .map_err(|_| anyhow!("无法访问 JELLYFIN_URL"))?;
        if !response.status().is_success() {
            return Err(anyhow!(
                "Jellyfin 媒体库查询返回 HTTP {}，请核对地址和 API 密钥",
                response.status().as_u16()
            ));
        }
        let libraries: Vec<Library> = response
            .json()
            .await
            .map_err(|_| anyhow!("Jellyfin 媒体库列表格式无效"))?;
        let path = format!("{}/tv", self.media_root.trim_end_matches('/'));
        anyhow::ensure!(
            libraries
                .iter()
                .flat_map(|library| &library.locations)
                .any(|location| location.trim_end_matches('/') == path),
            "Jellyfin 未配置 {path} 媒体库"
        );
        Ok(())
    }

    pub fn library_path(&self, root: &Path, local: &Path) -> Result<String> {
        let relative = local.strip_prefix(root)?;
        let path = relative
            .iter()
            .map(|part| part.to_str().ok_or_else(|| anyhow!("媒体路径必须是 UTF-8")))
            .collect::<Result<Vec<_>>>()?
            .join("/");
        Ok(format!("{}/{path}", self.media_root.trim_end_matches('/')))
    }

    pub async fn verify(
        &self,
        root: &Path,
        title: &str,
        paths: &[PathBuf],
    ) -> Result<BTreeSet<String>> {
        if paths.is_empty() {
            return Ok(BTreeSet::new());
        }
        let expected: BTreeSet<_> = paths
            .iter()
            .map(|path| self.library_path(root, path))
            .collect::<Result<_>>()?;
        let series_path = format!("{}/tv/{title}", self.media_root.trim_end_matches('/'));
        let mut indexed = self.indexed(title, &series_path).await?;
        if expected.is_subset(&indexed) {
            return Ok(indexed);
        }
        let updates: Vec<_> = expected
            .difference(&indexed)
            .map(|path| json!({"Path":path,"UpdateType":"Created"}))
            .collect();
        self.client
            .post(self.url.join("Library/Media/Updated")?)
            .header(AUTHORIZATION, self.authorization())
            .json(&json!({"Updates":updates}))
            .send()
            .await
            .map_err(|_| anyhow!("无法连接 Jellyfin 请求扫描"))?
            .error_for_status()
            .map_err(|error| {
                anyhow!(
                    "Jellyfin 扫描请求失败（{}）",
                    error.status().map_or(0, |status| status.as_u16())
                )
            })?;
        for _ in 0..8 {
            indexed = self.indexed(title, &series_path).await?;
            if expected.is_subset(&indexed) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        Ok(indexed)
    }

    async fn indexed(&self, title: &str, series_path: &str) -> Result<BTreeSet<String>> {
        let series = self
            .get(
                "Items",
                &[
                    ("Recursive", "true"),
                    ("IncludeItemTypes", "Series"),
                    ("Fields", "Path"),
                    ("SearchTerm", title),
                ],
            )
            .await?;
        let Some(show) = series
            .items
            .iter()
            .find(|show| show.path.as_deref() == Some(series_path))
        else {
            return Ok(BTreeSet::new());
        };
        let episodes = self
            .get(
                &format!("Shows/{}/Episodes", show.id),
                &[("Fields", "Path")],
            )
            .await?;
        Ok(episodes
            .items
            .into_iter()
            .filter_map(|episode| episode.path)
            .collect())
    }

    async fn get(&self, route: &str, query: &[(&str, &str)]) -> Result<Items> {
        let response = self
            .client
            .get(self.url.join(route)?)
            .header(AUTHORIZATION, self.authorization())
            .query(query)
            .send()
            .await
            .map_err(|_| anyhow!("无法连接 Jellyfin 查询剧集"))?;
        let status = response.status();
        if !status.is_success() {
            return Err(anyhow!("Jellyfin 查询失败（{}）", status.as_u16()));
        }
        response
            .json()
            .await
            .map_err(|_| anyhow!("Jellyfin 返回的剧集清单格式无效"))
    }
}

//! 媒体库：宿主是媒体数据的唯一来源。
//!
//! # 为什么以媒体为主体
//!
//! 以前片库是「任务按元数据聚合」出来的，没有任务就没有影片。现在媒体有自己的
//! 表：加入媒体库是一次显式动作，任务是它下面的执行记录。删掉任务不会让影片消失，
//! 同一部作品也可以被反复点播。
//!
//! 媒体主键由宿主生成，与数据源无关；数据源的身份放在 `(source, kind, external_id)`
//! 上。换数据源不需要改媒体 ID，也不会把外部 ID 泄漏成对外标识。
//!
//! # 边界
//!
//! 本模块负责媒体的持久化与读取，不碰 HTTP；扩展调用在 `extension` 与
//! `http/media` 里完成。

use anyhow::{Context, Result};
use guyu_api::{
    AiringInfo, AiringStatus, CastMember, Category, EpisodeRecord, MediaKind, MediaRecord,
    MediaRef, SeasonRecord,
};
use guyu_core::{MediaInfo, SeasonInfo};
use rusqlite::{OptionalExtension, params};

use crate::state::{State, now_ms};

/// 一次媒体行读出的原始字段，构造 [`MediaRecord`] 时再补季。
struct Row {
    id: String,
    source: String,
    kind: MediaKind,
    title: String,
    original_title: Option<String>,
    year: Option<u32>,
    overview: Option<String>,
    poster_url: Option<String>,
    backdrop_url: Option<String>,
    categories: Vec<Category>,
    director: Option<String>,
    writers: Option<String>,
    cast: Vec<CastMember>,
}

impl State {
    /// 按数据源条目查媒体。已经在库时返回媒体 ID。
    ///
    /// # Errors
    ///
    /// 读取失败时返回错误。
    pub fn find_media(&self, reference: &MediaRef) -> Result<Option<String>> {
        let conn = self.conn();
        conn.query_row(
            "SELECT id FROM media WHERE source = ?1 AND kind = ?2 AND external_id = ?3",
            params![
                reference.source,
                reference.kind.as_str(),
                reference.external_id
            ],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .context("查询媒体失败")
    }

    /// 读取媒体的数据源条目；媒体不存在或没有来源时返回 `None`。
    pub fn media_ref(&self, media_id: &str) -> Result<Option<MediaRef>> {
        let conn = self.conn();
        let found = conn
            .query_row(
                "SELECT source, kind, external_id FROM media WHERE id = ?1",
                [media_id],
                |row| {
                    let source: String = row.get(0)?;
                    let kind: String = row.get(1)?;
                    let external_id: String = row.get(2)?;
                    Ok((source, kind, external_id))
                },
            )
            .optional()
            .context("查询媒体来源失败")?;
        Ok(found.and_then(|(source, kind, external_id)| {
            MediaKind::parse(&kind).map(|kind| MediaRef {
                source,
                kind,
                external_id,
            })
        }))
    }

    /// 把数据源里的作品加入媒体库；已存在时返回原媒体 ID。
    ///
    /// 重复加入是幂等操作：唯一键是 `(source, kind, external_id)`。
    ///
    /// # Errors
    ///
    /// 写入失败时返回错误。
    pub fn add_media(&self, info: &MediaInfo) -> Result<String> {
        if let Some(existing) = self.find_media(&MediaRef {
            source: info.source.clone(),
            kind: info.kind,
            external_id: info.external_id.clone(),
        })? {
            self.replace_seasons(&existing, &info.seasons)?;
            return Ok(existing);
        }

        let id = new_media_id();
        let now = now_ms();
        let categories = serde_json::to_string(&info.categories).context("分类序列化失败")?;
        let cast = serde_json::to_string(&info.cast).context("演职员序列化失败")?;
        {
            let conn = self.conn();
            conn.execute(
                "INSERT INTO media(id, source, kind, external_id, title, original_title, year,
                  overview, poster_url, backdrop_url, categories, director, writers, cast_json,
                  created_at, updated_at)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15)",
                params![
                    id,
                    info.source,
                    info.kind.as_str(),
                    info.external_id,
                    info.title,
                    info.original_title,
                    info.year,
                    info.overview,
                    info.poster_url,
                    info.backdrop_url,
                    categories,
                    info.director,
                    info.writers,
                    cast,
                    now,
                ],
            )
            .context("写入媒体失败")?;
        }
        self.replace_seasons(&id, &info.seasons)?;
        Ok(id)
    }

    /// 用数据源最新的季列表替换某一部媒体的季。
    ///
    /// 季是数据源的事实，不是用户的编辑，因此整体替换而不是合并，避免下架的
    /// 季一直留在片库里。
    ///
    /// # Errors
    ///
    /// 写入失败时返回错误。
    pub fn replace_seasons(&self, media_id: &str, seasons: &[SeasonInfo]) -> Result<()> {
        let mut conn = self.conn();
        let transaction = conn.transaction()?;
        transaction.execute("DELETE FROM media_season WHERE media_id = ?1", [media_id])?;
        for season in seasons {
            let aired = serde_json::to_string(&season.aired).context("已播集序列化失败")?;
            let episodes = serde_json::to_string(&season.episodes).context("分集信息序列化失败")?;
            transaction.execute(
                "INSERT INTO media_season(
                    media_id, number, episode_count, air_date, aired, episodes_json
                 ) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    media_id,
                    season.number,
                    season.episode_count,
                    season.air_date,
                    aired,
                    episodes
                ],
            )?;
        }
        transaction.execute(
            "UPDATE media SET updated_at = ?2 WHERE id = ?1",
            params![media_id, now_ms()],
        )?;
        transaction.commit()?;
        Ok(())
    }

    /// 片库里的媒体，按标题升序。
    ///
    /// `after` 是上一页最后一条的 `(title, id)`，用于游标分页。
    ///
    /// # Errors
    ///
    /// 读取失败时返回错误。
    pub fn list_media(
        &self,
        after: Option<(&str, &str)>,
        limit: usize,
    ) -> Result<Vec<MediaRecord>> {
        let conn = self.conn();
        let mut statement = match after {
            Some(_) => conn.prepare(
                "SELECT id, source, kind, external_id, title, original_title, year, overview,
                  poster_url, backdrop_url, categories, director, writers, cast_json FROM media
                 WHERE (title, id) > (?1, ?2) ORDER BY title, id LIMIT ?3",
            )?,
            None => conn.prepare(
                "SELECT id, source, kind, external_id, title, original_title, year, overview,
                  poster_url, backdrop_url, categories, director, writers, cast_json FROM media ORDER BY title, id
                 LIMIT ?1",
            )?,
        };
        let rows: Vec<Row> = match after {
            Some((title, id)) => {
                let mut rows = statement.query(params![title, id, limit as i64])?;
                collect_rows(&mut rows)?
            }
            None => {
                let mut rows = statement.query(params![limit as i64])?;
                collect_rows(&mut rows)?
            }
        };
        rows.into_iter()
            .map(|row| self.build_record(&conn, row))
            .collect()
    }

    /// 读取一部媒体。
    ///
    /// # Errors
    ///
    /// 读取失败时返回错误。
    pub fn get_media(&self, media_id: &str) -> Result<Option<MediaRecord>> {
        let conn = self.conn();
        let found = conn
            .query_row(
                "SELECT id, source, kind, external_id, title, original_title, year, overview,
                  poster_url, backdrop_url, categories, director, writers, cast_json FROM media WHERE id = ?1",
                [media_id],
                read_row,
            )
            .optional()
            .context("读取媒体失败")?;
        found.map(|row| self.build_record(&conn, row)).transpose()
    }

    /// 读取某一季的首播年份（取季首播日期的前四位）。找不到该季或日期时返回 `None`。
    ///
    /// 同名作品可能有多季跨年播出；搜索时区分季版本应使用这一季自己的年份，
    /// 不能用作品首播年份代替每一季。
    ///
    /// # Errors
    ///
    /// 查询媒体季信息失败时返回错误。
    pub fn season_air_year(&self, media_id: &str, season: u32) -> Result<Option<u32>> {
        let conn = self.conn();
        let air_date: String = conn
            .query_row(
                "SELECT COALESCE(air_date, '') FROM media_season WHERE media_id = ?1 AND number = ?2",
                params![media_id, season],
                |row| row.get(0),
            )
            .optional()
            .context("读取季首播日期失败")?
            .unwrap_or_default();
        Ok(air_date.get(..4).and_then(|year| year.parse::<u32>().ok()))
    }

    /// 补充数据源详情：标题、简介、海报与全部分季。
    ///
    /// # Errors
    ///
    /// 媒体不存在或写入失败时返回错误。
    pub fn refresh_media(&self, media_id: &str, info: &MediaInfo) -> Result<()> {
        let categories = serde_json::to_string(&info.categories).context("分类序列化失败")?;
        let cast = serde_json::to_string(&info.cast).context("演职员序列化失败")?;
        let updated = {
            let conn = self.conn();
            conn.execute(
                "UPDATE media SET title = ?2, original_title = ?3, year = ?4, overview = ?5,
                  poster_url = ?6, backdrop_url = ?7, categories = ?8, director = ?9,
                  writers = ?10, cast_json = ?11, updated_at = ?12 WHERE id = ?1",
                params![
                    media_id,
                    info.title,
                    info.original_title,
                    info.year,
                    info.overview,
                    info.poster_url,
                    info.backdrop_url,
                    categories,
                    info.director,
                    info.writers,
                    cast,
                    now_ms(),
                ],
            )
            .context("更新媒体失败")?
        };
        if updated == 0 {
            anyhow::bail!("媒体 {media_id} 不存在");
        }
        self.replace_seasons(media_id, &info.seasons)
    }

    fn build_record(&self, conn: &rusqlite::Connection, row: Row) -> Result<MediaRecord> {
        let mut statement = conn.prepare(
            "SELECT number, episode_count, aired, episodes_json FROM media_season
             WHERE media_id = ?1 ORDER BY number",
        )?;
        let mut rows = statement.query([&row.id])?;
        let mut seasons = Vec::new();
        while let Some(season) = rows.next()? {
            let number: u32 = season.get(0)?;
            let total_episodes: u32 = season.get(1)?;
            let aired: String = season.get(2)?;
            let aired: Vec<u32> = serde_json::from_str(&aired).unwrap_or_default();
            let episodes: String = season.get(3)?;
            let episodes: Vec<EpisodeRecord> = serde_json::from_str(&episodes).unwrap_or_default();
            seasons.push(SeasonRecord {
                number,
                total_episodes,
                aired,
                episodes,
            });
        }

        let airing = airing_of(&seasons, row.kind);
        Ok(MediaRecord {
            id: row.id,
            kind: row.kind,
            title: row.title,
            original_title: row.original_title,
            year: row.year,
            source: row.source,
            overview: row.overview,
            poster_url: row.poster_url,
            backdrop_url: row.backdrop_url,
            categories: row.categories,
            director: row.director,
            writers: row.writers,
            cast: row.cast,
            airing,
            seasons,
        })
    }

    /// 数据源条目反查媒体 ID，用于判断搜索结果是否已在库。
    ///
    /// 片库规模有限，一次读全集比逐条查询更省。
    ///
    /// # Errors
    ///
    /// 读取失败时返回错误。
    pub fn media_index(&self) -> Result<Vec<(MediaRef, String)>> {
        let conn = self.conn();
        let mut statement = conn.prepare("SELECT source, kind, external_id, id FROM media")?;
        let mut rows = statement.query([])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let source: String = row.get(0)?;
            let kind: String = row.get(1)?;
            let external_id: String = row.get(2)?;
            let id: String = row.get(3)?;
            if let Some(kind) = MediaKind::parse(&kind) {
                out.push((
                    MediaRef {
                        source,
                        kind,
                        external_id,
                    },
                    id,
                ));
            }
        }
        Ok(out)
    }
}

fn collect_rows(rows: &mut rusqlite::Rows<'_>) -> Result<Vec<Row>> {
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(read_row(row)?);
    }
    Ok(out)
}

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    let kind: String = row.get(2)?;
    let categories: String = row.get(10)?;
    Ok(Row {
        id: row.get(0)?,
        source: row.get(1)?,
        kind: MediaKind::parse(&kind).unwrap_or(MediaKind::Series),
        title: row.get(4)?,
        original_title: row.get(5)?,
        year: row.get(6)?,
        overview: row.get(7)?,
        poster_url: row.get(8)?,
        backdrop_url: row.get(9)?,
        categories: serde_json::from_str::<Vec<Category>>(&categories)
            .unwrap_or_else(|_| Vec::new()),
        director: row.get(11)?,
        writers: row.get(12)?,
        cast: {
            let cast: String = row.get(13)?;
            serde_json::from_str::<Vec<CastMember>>(&cast).unwrap_or_else(|_| Vec::new())
        },
    })
}

/// 由季列表推导连载状态。
///
/// 元数据只给「更新到第几集」，没有完结标记；有已播集就按连载中处理，
/// 由用户在界面上补充追更信息。
fn airing_of(seasons: &[SeasonRecord], kind: MediaKind) -> AiringInfo {
    if matches!(kind, MediaKind::Movie) {
        return AiringInfo {
            status: AiringStatus::Released,
            ..AiringInfo::default()
        };
    }
    let latest = seasons.last();
    let latest_aired = latest.and_then(|season| season.aired.last().copied());
    AiringInfo {
        status: if latest_aired.is_some() {
            AiringStatus::Returning
        } else {
            AiringStatus::Ended
        },
        total_episodes: latest.map(|season| season.total_episodes),
        latest_aired,
        next_air_date: None,
    }
}

/// 宿主生成的媒体 ID：时间前缀加随机尾巴，既不透明也可按创建顺序读日志。
fn new_media_id() -> String {
    format!("med_{:012x}{:08x}", now_ms(), fastrand::u32(..))
}

//! 适配层：宿主的媒体记录与任务映射成界面模型。

use console::studio::{
    adapter::{apply_event_to_runs, apply_runs_to_media, media_from_records, runs_from_tasks},
    model::{RunItem, RunItemState, RunStatus},
};
use guyu_api::{
    AiringStatus as ApiAiringStatus, ItemStatus, MediaKind as ApiMediaKind, MediaRecord,
    MetadataStatus, RunStatus as ApiRunStatus, TaskMetadata, TaskRow,
};

fn task(title: &str, media_id: &str) -> TaskRow {
    TaskRow {
        id: format!("t-{title}"),
        media_id: Some(media_id.to_owned()),
        title: title.to_owned(),
        episodes: vec![1, 2],
        season: Some(1),
        items: Vec::new(),
        kind: ApiMediaKind::Series,
        status: ApiRunStatus::Running,
        progress: 10,
        message: None,
        candidates: Vec::new(),
        chosen: None,
        error: None,
        step: None,
        step_label: None,
        created_at: 0,
        updated_at: 0,
        profile: String::new(),
        share_url: None,
        decision_strategy: None,
        decision_params: None,
        force: false,
        attempts: Vec::new(),
        metadata: Some(TaskMetadata {
            status: MetadataStatus::Matched,
            source: "TMDb".to_owned(),
            external_id: media_id.to_owned(),
            kind: Some(ApiMediaKind::Series),
            matched_title: title.to_owned(),
            year: Some(2024),
            overview: None,
            poster_url: None,
            season: Some(1),
            latest_aired: Some(2),
            aired: vec![1, 2],
            categories: Vec::new(),
            error: None,
        }),
        actions: Default::default(),
    }
}

fn record(id: &str) -> MediaRecord {
    MediaRecord {
        id: id.to_owned(),
        kind: ApiMediaKind::Series,
        title: "雾隐之城".to_owned(),
        original_title: None,
        year: Some(2024),
        source: "tmdb".to_owned(),
        overview: Some("简介".to_owned()),
        poster_url: None,
        backdrop_url: None,
        categories: Vec::new(),
        director: Some("林知远".to_owned()),
        writers: None,
        cast: vec![guyu_api::CastMember {
            name: "陈砚".to_owned(),
            role: "林叙".to_owned(),
            avatar_url: Some("https://image.example/chen.jpg".to_owned()),
        }],
        airing: guyu_api::AiringInfo {
            status: ApiAiringStatus::Returning,
            total_episodes: Some(10),
            latest_aired: Some(3),
            next_air_date: None,
        },
        seasons: vec![guyu_api::SeasonRecord {
            number: 1,
            total_episodes: 10,
            aired: vec![1, 2, 3],
            episodes: Vec::new(),
        }],
    }
}

#[test]
fn host_media_records_map_to_view_media() {
    let media = media_from_records(&[record("m1")]);
    assert_eq!(media.len(), 1, "宿主给了几条媒体就是几条，控制台不再聚合");
    assert_eq!(media[0].title, "雾隐之城");
    assert_eq!(media[0].year, Some(2024));
    assert_eq!(media[0].credits.cast.len(), 1);
    assert_eq!(
        media[0].airing.status,
        console::studio::model::AiringStatus::Returning
    );
    assert_eq!(media[0].seasons[0].count, 10);
    assert_eq!(media[0].seasons[0].aired, vec![1, 2, 3]);
    // 入库状态来自运行，而不是媒体记录。
    assert!(!media[0].in_library);
}

#[test]
fn runs_fill_library_state_on_media() {
    let mut media = media_from_records(&[record("m1")]);
    let mut runs = runs_from_tasks(&[task("雾隐之城", "123")]);
    runs[0].media_id = "m1".to_owned();
    runs[0].items = vec![RunItem {
        episode: 1,
        state: RunItemState::Done,
        error: None,
    }];

    apply_runs_to_media(&mut media, &runs);
    assert!(media[0].in_library);
    assert_eq!(media[0].seasons[0].library, vec![1]);
}

/// 电影没有季与集，完成的正片运行仍必须让「已入库」成立。
#[test]
fn movie_runs_mark_the_feature_as_in_library() {
    let mut record = record("m-movie");
    record.kind = ApiMediaKind::Movie;
    record.seasons.clear();
    let mut media = media_from_records(&[record]);

    let mut done = task("悲惨世界", "m-movie");
    done.kind = ApiMediaKind::Movie;
    done.status = ApiRunStatus::Done;
    done.episodes.clear();
    done.season = None;
    let runs = runs_from_tasks(&[done]);

    apply_runs_to_media(&mut media, &runs);
    assert!(media[0].seasons.is_empty(), "电影的季列表必须保持为空");
    assert!(media[0].in_library, "正片完成即整片入库");
}

#[test]
fn event_patches_an_existing_run_only() {
    let tasks = vec![task("雾隐之城", "123")];
    let mut runs = runs_from_tasks(&tasks);
    let run_id = runs[0].id.clone();

    let mut event = guyu_api::TaskEvent::new(&run_id, ApiRunStatus::Running, 55, 1);
    event.step_label = Some("转存到夸克".to_owned());
    event.message = Some("正在转存第 2 / 3 集".to_owned());
    event.items = vec![guyu_api::EpisodeItem {
        episode: 1,
        status: ItemStatus::Done,
        error: None,
    }];

    assert!(apply_event_to_runs(&mut runs, &event));
    assert_eq!(runs[0].progress, 55);
    assert_eq!(runs[0].step_label, "转存到夸克");
    assert_eq!(runs[0].items.len(), 1);
    assert_eq!(runs[0].items[0].state, RunItemState::Done);

    // 未知任务不新建运行。
    let mut unknown = guyu_api::TaskEvent::new("missing", ApiRunStatus::Running, 0, 1);
    unknown.step_label = None;
    assert!(!apply_event_to_runs(&mut runs, &unknown));
    assert_eq!(runs.len(), 1);
}

#[test]
fn event_without_transfer_clears_the_previous_progress() {
    let tasks = vec![task("凡人修仙传", "m1")];
    let mut runs = runs_from_tasks(&tasks);
    let run_id = runs[0].id.clone();

    let mut downloading = guyu_api::TaskEvent::new(&run_id, ApiRunStatus::Running, 40, 1);
    downloading.transfer = Some(guyu_api::TransferInfo {
        direction: guyu_api::TransferDirection::Download,
        file_id: "198".to_owned(),
        file_name: "凡人修仙传 S01E198.mp4".to_owned(),
        episode: Some(198),
        bytes: 1024,
        total: Some(1024),
        rate: Some(30.2 * 1024.0 * 1024.0),
        phase: guyu_api::TransferPhase::Done,
    });
    assert!(apply_event_to_runs(&mut runs, &downloading));
    assert!(runs[0].transfer.is_some());

    // 进入发布步骤：事件不带传输进度，说明下载进度已经过期。
    let mut publishing = guyu_api::TaskEvent::new(&run_id, ApiRunStatus::Running, 71, 1);
    publishing.step_label = Some("OpenList 发布".to_owned());
    publishing.message = Some("正在 OpenList 发布…".to_owned());
    assert!(apply_event_to_runs(&mut runs, &publishing));
    assert!(
        runs[0].transfer.is_none(),
        "上一步的 100% 进度不能留在发布步骤上"
    );
    assert_eq!(runs[0].progress, 71);
}

#[test]
fn terminal_event_clears_the_previous_progress() {
    let tasks = vec![task("凡人修仙传", "m1")];
    let mut runs = runs_from_tasks(&tasks);
    let run_id = runs[0].id.clone();

    for status in [
        ApiRunStatus::Done,
        ApiRunStatus::Partial,
        ApiRunStatus::Failed,
        ApiRunStatus::Cancelled,
    ] {
        let mut uploading = guyu_api::TaskEvent::new(&run_id, ApiRunStatus::Running, 90, 1);
        uploading.transfer = Some(guyu_api::TransferInfo {
            direction: guyu_api::TransferDirection::Upload,
            file_id: "uploading".to_owned(),
            file_name: "凡人修仙传 S01E198.mp4".to_owned(),
            episode: Some(198),
            bytes: 1024,
            total: Some(1024),
            rate: Some(30.2 * 1024.0 * 1024.0),
            phase: guyu_api::TransferPhase::Done,
        });
        assert!(apply_event_to_runs(&mut runs, &uploading));
        assert!(runs[0].transfer.is_some());

        let mut terminal = guyu_api::TaskEvent::new(&run_id, status, 100, 1);
        terminal.transfer = uploading.transfer.clone();
        assert!(apply_event_to_runs(&mut runs, &terminal));
        assert!(
            runs[0].transfer.is_none(),
            "终态 {status:?} 不应保留最后一条传输进度"
        );
    }
}

#[test]
fn runs_keep_task_identity() {
    let tasks = vec![task("雾隐之城", "123")];
    let runs = runs_from_tasks(&tasks);
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].id, "t-雾隐之城");
    assert_eq!(runs[0].status, RunStatus::Running);
}

#[test]
fn candidate_coverage_comes_from_validation_metadata() {
    let mut row = task("现在就出发", "m2");
    row.candidates = vec![guyu_api::Candidate {
        id: "c1".to_owned(),
        title: "现在就出发 第四季".to_owned(),
        share_url: "https://pan.quark.cn/s/abc".to_owned(),
        source: "pansou".to_owned(),
        size: Some(2 * 1024 * 1024 * 1024),
        files: vec!["现在出发 S04E19.mp4".to_owned()],
        meta: r#"{"coverage":"partial","covered_episodes":[19],"missing_episodes":[20]}"#
            .to_owned(),
    }];

    let runs = runs_from_tasks(&[row]);
    let candidate = &runs[0].candidates[0];
    assert_eq!(candidate.episodes, vec![19]);
    assert_eq!(candidate.missing, vec![20]);
    assert_eq!(candidate.name, "现在就出发 第四季");
}

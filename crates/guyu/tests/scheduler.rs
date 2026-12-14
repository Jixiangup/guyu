use std::{collections::HashMap, fs, sync::Arc, time::Duration};

use anyhow::{Context, Result};
use guyu_core::{
    Candidate, DownloadedFile, ItemStatus, MediaKind, Profile, ScheduleStatus, TaskRequest,
    season_dir,
};
use guyu_host::{Config, Engine, ExtensionRegistry, State, state::TaskStepOutput};

fn create_queued(state: &State, request: &TaskRequest) -> Result<String> {
    let id = state.create_task(request, None)?;
    state.start_task(&id)?;
    Ok(id)
}

fn engine(config: Config) -> Result<Engine> {
    Ok(Engine::new(
        config,
        Arc::new(State::open_in_memory()?),
        Arc::new(ExtensionRegistry::empty()),
    ))
}

fn series() -> TaskRequest {
    TaskRequest {
        title: "雨季".into(),
        kind: MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        episodes: vec![1, 2],
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: true,
        season: None,
    }
}

#[test]
fn task_uses_the_saved_snapshot_and_requires_every_merge_member() -> Result<()> {
    let engine = engine(Config::from_envs(Default::default())?)?;
    let saved = Profile::parse("name: 聚合\nsteps:\n  - merge: [finder-a, finder-b]\n")?;
    engine.state.save_profile(&saved, true)?;
    let id = create_queued(&engine.state, &series())?;
    let replacement = Profile::parse("name: 新默认\nsteps: [other-finder]\n")?;
    engine.state.save_profile(&replacement, true)?;

    let error = engine.run_task(&id).expect_err("方案需要未加载的精确成员");
    let message = format!("{error:#}");
    assert!(
        message.contains("聚合") && message.contains("finder-a"),
        "{message}"
    );
    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    assert_eq!(record.profile, saved);
    assert_eq!(record.step_index, Some(0));
    assert_eq!(record.step.as_deref(), Some("finder-a"));
    assert_eq!(record.completed_step, None);
    Ok(())
}

#[test]
fn resume_uses_step_position_when_the_same_extension_appears_twice() -> Result<()> {
    let engine = engine(Config::from_envs(Default::default())?)?;
    let saved = Profile::parse("name: 顺序\nsteps: [finder, check, check]\n")?;
    engine.state.save_profile(&saved, true)?;
    let id = create_queued(&engine.state, &series())?;
    let candidate = Candidate {
        id: "found".into(),
        title: "雨季".into(),
        share_url: "https://example.com/share/1".into(),
        source: "test".into(),
        size: None,
        files: Vec::new(),
        meta: "{}".into(),
    };
    for (index, name) in ["finder", "check"].into_iter().enumerate() {
        engine.state.set_task_step_at(&id, index, name)?;
        engine.state.finish_task_step(
            &id,
            index,
            TaskStepOutput::Candidates(vec![candidate.clone()]),
        )?;
    }

    let error = engine.run_task(&id).expect_err("必须尝试第三步中的扩展");
    let message = format!("{error:#}");
    assert!(
        message.contains("第 3 步") && message.contains("check"),
        "{message}"
    );
    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    assert_eq!(record.step_index, Some(2));
    assert_eq!(record.completed_step, Some(1));
    assert_eq!(
        record
            .candidates
            .first()
            .map(|candidate| candidate.id.as_str()),
        Some("found")
    );
    Ok(())
}

#[test]
fn resume_rejects_a_checkpoint_that_disagrees_with_the_saved_plan() -> Result<()> {
    let engine = engine(Config::from_envs(Default::default())?)?;
    let saved = Profile::parse("name: 校验断点\nsteps: [finder]\n")?;
    engine.state.save_profile(&saved, true)?;
    let id = create_queued(&engine.state, &series())?;
    engine.state.set_task_step_at(&id, 0, "unrelated")?;

    let error = engine.run_task(&id).expect_err("断点名称错误时应停止");
    assert!(
        error.to_string().contains("当前步骤与保存的方案不一致"),
        "{error:#}"
    );
    Ok(())
}

#[test]
fn retry_resume_does_not_organize_an_already_finished_episode() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let mut config = Config::from_envs(Default::default())?;
    config.staging_dir = directory.path().join("staging");
    config.media_root = directory.path().join("library");
    fs::create_dir_all(&config.staging_dir)?;
    let request = series();
    let library = season_dir(
        &config.media_root,
        &request.title,
        request.effective_season(),
    );
    fs::create_dir_all(&library)?;
    let existing = library.join("雨季 S01E01.mkv");
    fs::write(&existing, b"old")?;
    for name in ["1.mkv", "2.mkv"] {
        fs::write(config.staging_dir.join(name), b"new")?;
    }

    let engine = engine(config)?;
    let saved = Profile::parse("name: 已下载\nsteps: [finder, choose, store, download]\n")?;
    engine.state.save_profile(&saved, true)?;
    let id = create_queued(&engine.state, &request)?;
    engine.state.set_episode_result(&id, 1, false, None)?;
    engine.mark_failed(&id, "第 2 集下载失败")?;
    let queued = engine.retry_task(&id)?;
    assert_eq!(queued.req.episodes, vec![1, 2]);
    assert_eq!(
        queued
            .items
            .iter()
            .map(|item| item.status)
            .collect::<Vec<_>>(),
        vec![ItemStatus::Done, ItemStatus::Pending]
    );
    engine.state.set_task_step_at(&id, 3, "download")?;
    engine.state.finish_task_step(
        &id,
        3,
        TaskStepOutput::LocalFiles(vec![
            DownloadedFile {
                path: "1.mkv".into(),
                size: 3,
            },
            DownloadedFile {
                path: "2.mkv".into(),
                size: 3,
            },
        ]),
    )?;

    engine.run_task(&id)?;
    assert_eq!(fs::read(existing)?, b"old");
    assert_eq!(fs::read(library.join("雨季 S01E02.mkv"))?, b"new");
    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    assert_eq!(record.schedule, ScheduleStatus::Done);
    assert!(
        record
            .items
            .iter()
            .all(|item| item.status == ItemStatus::Done)
    );
    Ok(())
}

/// 一套带发布步骤的测试方案：搜索/下载/发布/通知四步都用可加载但不执行的测试组件。
fn publish_engine(directory: &std::path::Path) -> Result<Engine> {
    let extensions = directory.join("extensions");
    for (name, kind, input, output, accepts) in [
        ("find-fixture", "search", "query", "candidates", ""),
        (
            "load-fixture",
            "downloader",
            "remote-files",
            "local-files",
            "\naccepts: [quark]\n",
        ),
        (
            "deliver-fixture",
            "publisher",
            "local-files",
            "library-files",
            "",
        ),
        ("notify-fixture", "notifier", "library-files", "indexed", ""),
    ] {
        let folder = extensions.join(name);
        fs::create_dir_all(&folder)?;
        fs::write(
            folder.join("manifest.yaml"),
            format!(
                "name: {name}\nlabel: 测试扩展\nabi: {}\nkind: {kind}\ninput: {input}\noutput: {output}\n{accepts}",
                guyu_core::ABI
            ),
        )?;
        fs::write(
            folder.join("test.wasm"),
            include_str!("fixtures/extension-http.wat"),
        )?;
    }
    let mut config = Config::from_envs(HashMap::from([(
        "EXTENSIONS_DIR".into(),
        extensions.to_string_lossy().into_owned(),
    )]))?;
    config.staging_dir = directory.join("staging");
    config.media_root = directory.join("library");
    fs::create_dir_all(&config.staging_dir)?;
    let state = Arc::new(State::open_in_memory()?);
    let registry = Arc::new(ExtensionRegistry::load(&config, state.clone())?);
    let engine = Engine::new(config, state, registry);
    let saved = Profile::parse(
        "name: 发布续跑\nsteps: [find-fixture, load-fixture, deliver-fixture, notify-fixture]\n",
    )?;
    engine.state.save_profile(&saved, true)?;
    Ok(engine)
}

#[test]
fn retry_resumes_publishing_from_the_local_library() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let engine = publish_engine(directory.path())?;
    let request = series();
    let library = season_dir(
        &directory.path().join("library"),
        &request.title,
        request.effective_season(),
    );
    fs::create_dir_all(&library)?;
    for episode in [1u16, 2] {
        fs::write(
            library.join(format!("雨季 S01E{episode:02}.mp4")),
            b"episode",
        )?;
    }
    let id = create_queued(&engine.state, &request)?;
    // 模拟发布前被打断后重试：分集都转存完成，步骤位置与本机文件都被重试清空。
    for episode in [1, 2] {
        engine.state.set_episode_result(&id, episode, false, None)?;
    }
    engine.mark_failed(&id, "发布时进程退出")?;
    let retried = engine.retry_task(&id)?;
    assert!(retried.local_files.is_empty());

    let error = engine.run_task(&id).expect_err("测试组件在发布时 trap");
    let message = format!("{error:#}");
    assert!(message.contains("deliver-fixture"), "{message}");
    assert!(!message.contains("无法执行的端口"), "{message}");

    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    assert_eq!(
        record.completed_step,
        Some(1),
        "应从发布步骤续跑，而不是重新搜索"
    );
    assert_eq!(record.local_files.len(), 2);
    assert_eq!(
        record
            .local_files
            .iter()
            .map(|file| file.size)
            .collect::<Vec<_>>(),
        vec![7, 7]
    );
    assert!(
        record
            .local_files
            .iter()
            .all(|file| file.path.starts_with(".republish/")),
        "{:?}",
        record.local_files
    );
    assert!(record.published_files.is_empty());
    assert!(directory.path().join("staging").join(".republish").is_dir());
    Ok(())
}

#[test]
fn retry_does_not_republish_when_the_local_library_is_incomplete() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let engine = publish_engine(directory.path())?;
    let request = series();
    let library = season_dir(
        &directory.path().join("library"),
        &request.title,
        request.effective_season(),
    );
    fs::create_dir_all(&library)?;
    fs::write(library.join("雨季 S01E01.mp4"), b"episode")?;
    let id = create_queued(&engine.state, &request)?;
    for episode in [1, 2] {
        engine.state.set_episode_result(&id, episode, false, None)?;
    }
    engine.mark_failed(&id, "发布时进程退出")?;
    engine.retry_task(&id)?;

    let error = engine
        .run_task(&id)
        .expect_err("缺少第 2 集时不能假装能续跑");
    assert!(
        format!("{error:#}").contains("没有可继续处理的分集"),
        "{error:#}"
    );
    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    assert!(record.local_files.is_empty());
    assert_eq!(record.completed_step, None);
    Ok(())
}

#[test]
fn retry_keeps_the_checkpoint_and_artifacts_of_finished_steps() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let engine = publish_engine(directory.path())?;
    let id = create_queued(&engine.state, &series())?;
    for episode in [1, 2] {
        engine.state.set_episode_result(&id, episode, false, None)?;
    }
    // 下载步完成：断点与暂存文件都落库。
    engine.state.set_task_step_at(&id, 1, "load-fixture")?;
    engine.state.finish_task_step(
        &id,
        1,
        TaskStepOutput::LocalFiles(vec![
            DownloadedFile {
                path: "guyu-staging/雨季/S01E01.mp4".into(),
                size: 7,
            },
            DownloadedFile {
                path: "guyu-staging/雨季/S01E02.mp4".into(),
                size: 7,
            },
        ]),
    )?;
    // 发布步失败：这一步没有完成，不能写 completed_step。
    engine.state.set_task_step_at(&id, 2, "deliver-fixture")?;
    engine.mark_failed(&id, "上传第 2 集时连接被重置")?;

    let retried = engine.retry_task(&id)?;
    assert_eq!(retried.schedule, ScheduleStatus::Queued);
    assert_eq!(
        retried.completed_step,
        Some(1),
        "重试必须从失败的那一步续跑"
    );
    assert_eq!(retried.step.as_deref(), Some("deliver-fixture"));
    assert_eq!(retried.local_files.len(), 2, "已完成步骤的产物不能被清空");
    assert!(retried.error.is_none(), "重试要清掉上次的失败原因");

    let error = engine.run_task(&id).expect_err("测试组件在发布时 trap");
    assert!(
        format!("{error:#}").contains("deliver-fixture"),
        "{error:#}"
    );
    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    assert_eq!(
        record.completed_step,
        Some(1),
        "续跑时不应重新执行已经完成的前两步"
    );
    Ok(())
}

#[test]
fn finished_steps_merge_file_lists_instead_of_replacing_them() -> Result<()> {
    let engine = engine(Config::from_envs(Default::default())?)?;
    let saved = Profile::parse("name: 合并产物\nsteps: [a, b, c]\n")?;
    engine.state.save_profile(&saved, true)?;
    let id = create_queued(&engine.state, &series())?;

    engine.state.set_task_step_at(&id, 0, "a")?;
    engine.state.finish_task_step(
        &id,
        0,
        TaskStepOutput::LocalFiles(vec![DownloadedFile {
            path: "guyu-staging/雨季/S01E01.mp4".into(),
            size: 7,
        }]),
    )?;
    engine.state.set_task_step_at(&id, 1, "b")?;
    engine.state.finish_task_step(
        &id,
        1,
        TaskStepOutput::LocalFiles(vec![DownloadedFile {
            path: "guyu-staging/雨季/S01E02.mp4".into(),
            size: 7,
        }]),
    )?;

    let record = engine.state.get_task(&id)?.context("无法读取任务")?;
    let mut paths: Vec<&str> = record
        .local_files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        vec![
            "guyu-staging/雨季/S01E01.mp4",
            "guyu-staging/雨季/S01E02.mp4"
        ],
        "后续步骤只处理剩余分集，不能把前面步骤的产物覆盖掉"
    );
    Ok(())
}

#[tokio::test]
async fn worker_recovers_queued_and_running_tasks_at_startup() -> Result<()> {
    let engine = Arc::new(engine(Config::from_envs(Default::default())?)?);
    let saved = Profile::parse("name: 续跑\nsteps: [missing-finder]\n")?;
    engine.state.save_profile(&saved, true)?;
    let queued = create_queued(&engine.state, &series())?;
    let running = create_queued(&engine.state, &series())?;
    engine
        .state
        .set_task_step_at(&running, 0, "missing-finder")?;
    engine.state.update_task(
        &running,
        ScheduleStatus::Running,
        10,
        None,
        None,
        None,
        None,
    )?;

    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    engine.set_event_sink(Arc::new(move |event| {
        if event.status == guyu_core::RunStatus::Failed {
            sender.send(event.task_id).expect("测试仍在接收事件");
        }
    }));
    let worker = guyu_host::transport::spawn_worker(engine)?;
    let recovered = tokio::time::timeout(Duration::from_secs(3), async {
        [receiver.recv().await, receiver.recv().await]
    })
    .await;
    worker.abort();
    assert_eq!(recovered?, [Some(queued), Some(running)]);
    Ok(())
}

#[tokio::test]
async fn worker_uses_the_saved_park_time_after_restart() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let database = directory.path().join("guyu.db");
    let id = {
        let state = State::open(directory.path())?;
        let mut request = series();
        request.decision_params = Some(r#"{"timeout_sec": 3600}"#.into());
        let id = create_queued(&state, &request)?;
        state.mark_parked(&id, "等待用户选择候选")?;
        id
    };
    rusqlite::Connection::open(&database)?.execute(
        "UPDATE tasks SET updated_at = ?1 WHERE id = ?2",
        rusqlite::params![guyu_host::state::now_ms() - 3_601_000, id],
    )?;
    let engine = Arc::new(Engine::new(
        Config::from_envs(Default::default())?,
        Arc::new(State::open(directory.path())?),
        Arc::new(ExtensionRegistry::empty()),
    ));
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    engine.set_event_sink(Arc::new(move |event| {
        if event.status == guyu_core::RunStatus::Failed {
            sender.send(event).expect("测试仍在接收事件");
        }
    }));
    let worker = guyu_host::transport::spawn_worker(engine)?;
    let result = tokio::time::timeout(Duration::from_secs(3), receiver.recv()).await;
    worker.abort();
    let event = result?.context("等待中的任务应触发超时兜底")?;
    assert_eq!(event.task_id, id);
    assert!(
        event
            .error
            .as_deref()
            .is_some_and(|error| error.contains("decider-auto"))
    );
    Ok(())
}

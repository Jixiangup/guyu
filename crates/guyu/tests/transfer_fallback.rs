//! 候选换源与分集推进的纯逻辑：剩余集、候选覆盖、候选挑选与尝试记录。

use std::sync::Arc;

use guyu_api::CandidateAttempt;
use guyu_core::{ArtifactKind, Candidate, ItemStatus, MediaKind, TaskRequest};
use guyu_host::extension::ExtensionRegistry;
use guyu_host::{
    Engine, State,
    engine::{attempt_episodes_for, pick_candidate, remaining_episodes, step_request},
};

fn request(episodes: &[u32]) -> TaskRequest {
    TaskRequest {
        title: "仙逆".into(),
        episodes: episodes.to_vec(),
        kind: MediaKind::Series,
        categories: Vec::new(),
        media_id: None,
        decision_strategy: None,
        share_url: None,
        decision_params: None,
        force: false,
        season: None,
    }
}

fn candidate(id: &str, files: &[&str], meta: &str) -> Candidate {
    Candidate {
        id: id.to_string(),
        title: "仙逆".into(),
        share_url: format!("https://pan.quark.cn/s/{id}"),
        source: "pansou".into(),
        size: None,
        files: files.iter().map(|file| (*file).to_string()).collect(),
        meta: meta.to_string(),
    }
}

fn record_with_items(episodes: &[u32], done: &[u32]) -> guyu_host::state::TaskRecord {
    let engine = Engine::new(
        guyu_host::Config::from_envs(Default::default()).expect("配置"),
        Arc::new(State::open_in_memory().expect("状态库")),
        Arc::new(ExtensionRegistry::empty()),
    );
    let id = engine
        .state
        .create_task(&request(episodes), None)
        .expect("草稿");
    for episode in done {
        engine
            .state
            .set_episode_result(&id, *episode, false, None)
            .expect("标记完成");
    }
    engine.state.get_task(&id).expect("读").expect("存在")
}

#[test]
fn later_steps_keep_the_full_target_set_after_transfer_marks_episodes_done() {
    let record = record_with_items(&[1, 2], &[1, 2]);

    // 下载/发布/入库：转存已经把分集标成完成，仍要按完整目标集执行。
    let request = step_request(&record, ArtifactKind::RemoteFiles).expect("下载步骤不应缺集");
    assert_eq!(request.episodes, vec![1, 2]);
    assert_eq!(
        step_request(&record, ArtifactKind::LibraryFiles)
            .expect("发布步骤不应缺集")
            .episodes,
        vec![1, 2]
    );

    // 搜索/校验/转存：没有剩余集时明确报错，避免空目标集继续跑。
    let error = step_request(&record, ArtifactKind::Choice).expect_err("转存没有剩余集");
    assert!(format!("{error:#}").contains("任务没有可继续处理的分集"));
}

#[test]
fn remaining_episodes_skips_completed_ones() {
    let record = record_with_items(&[163, 164, 165], &[163, 165]);
    assert_eq!(
        remaining_episodes(&record, &request(&[163, 164, 165])),
        vec![164]
    );
    assert_eq!(record.items[0].status, ItemStatus::Done);
}

#[test]
fn attempt_episode_selection_uses_candidate_files() {
    let mixed = candidate(
        "c1",
        &["仙逆.S01E163.mkv", "仙逆.S01E165.mkv"],
        r#"{"coverage":"partial","covered_episodes":[163,165]}"#,
    );
    assert_eq!(
        attempt_episodes_for(&mixed, &[163, 164, 165], 1),
        vec![163, 165]
    );

    // 识别不出集号的候选按剩余目标整体尝试。
    let unknown = candidate("c2", &[], "{}");
    assert_eq!(
        attempt_episodes_for(&unknown, &[163, 164], 1),
        vec![163, 164]
    );
}

#[test]
fn pick_candidate_prefers_verified_full_coverage_and_skips_attempted() {
    let mut record = record_with_items(&[163, 164], &[]);
    record.candidates = vec![
        candidate(
            "partial",
            &["仙逆.S01E163.mkv"],
            r#"{"coverage":"partial","covered_episodes":[163]}"#,
        ),
        candidate(
            "full",
            &["仙逆.S01E163.mkv", "仙逆.S01E164.mkv"],
            r#"{"coverage":"complete","covered_episodes":[163,164]}"#,
        ),
        candidate(
            "tried",
            &["仙逆.S01E163.mkv"],
            r#"{"coverage":"complete","covered_episodes":[163,164]}"#,
        ),
    ];
    record.attempts = vec![CandidateAttempt {
        candidate_id: "tried".into(),
        episodes: vec![163, 164],
        reason: "分享已失效或被取消".into(),
        at: 1,
        round: 0,
    }];
    record.attempt_round = 0;

    let picked = pick_candidate(&record, &[163, 164], 1).expect("有候选");
    assert_eq!(picked.id, "full", "优先完整覆盖且没试过的候选");

    // 本轮已经试过所有候选时不再重复尝试。
    record.attempts.extend([
        CandidateAttempt {
            candidate_id: "full".into(),
            episodes: vec![163, 164],
            reason: "网络故障".into(),
            at: 2,
            round: 0,
        },
        CandidateAttempt {
            candidate_id: "partial".into(),
            episodes: vec![163],
            reason: "缺少目标集".into(),
            at: 3,
            round: 0,
        },
    ]);
    assert!(pick_candidate(&record, &[163, 164], 1).is_none());
}

#[test]
fn new_round_prefers_never_failed_then_revisits_history() {
    let mut record = record_with_items(&[163, 164], &[]);
    record.candidates = vec![
        candidate(
            "complete",
            &["仙逆.S01E163.mkv", "仙逆.S01E164.mkv"],
            r#"{"coverage":"complete","covered_episodes":[163,164]}"#,
        ),
        candidate(
            "partial",
            &["仙逆.S01E163.mkv"],
            r#"{"coverage":"partial","covered_episodes":[163]}"#,
        ),
    ];
    record.attempts = vec![CandidateAttempt {
        candidate_id: "complete".into(),
        episodes: vec![163, 164],
        reason: "限流".into(),
        at: 1,
        round: 0,
    }];
    // 新一轮：先试本轮没试过、历史上也没失败过的候选。
    record.attempt_round = 1;
    assert_eq!(
        pick_candidate(&record, &[163, 164], 1).map(|c| c.id),
        Some("partial".to_string())
    );

    // 候选池里没试过的都用完，仍可回到历史候选重试。
    record.attempts.push(CandidateAttempt {
        candidate_id: "partial".into(),
        episodes: vec![163],
        reason: "缺少目标集".into(),
        at: 2,
        round: 1,
    });
    assert_eq!(
        pick_candidate(&record, &[163, 164], 1).map(|c| c.id),
        Some("complete".to_string())
    );
}

#[test]
fn candidate_without_target_episodes_is_not_attempted() {
    let mut record = record_with_items(&[163, 164], &[]);
    record.candidates = vec![candidate("other", &["仙逆.S01E001.mkv"], "{}")];
    assert!(pick_candidate(&record, &[163, 164], 1).is_none());
}

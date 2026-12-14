//! 任务消息渲染与回调 token 映射测试，不需要 Telegram 或宿主在线。

use guyu_core::{MediaKind, RunStatus};
use jingzhe::CallbackData;
use telegram_bot::host::{Candidate, TaskView};
use telegram_bot::tracker::{
    Action, CallbackTarget, Tracker, candidate_button_text, status_label, task_text, truncate_chars,
};

fn task(status: RunStatus, episodes: &[u32]) -> TaskView {
    TaskView {
        id: "42".into(),
        title: "凡人修仙传".into(),
        step: None,
        step_label: None,
        episodes: episodes.to_vec(),
        items: Vec::new(),
        kind: MediaKind::Series,
        status,
        progress: 35,
        message: None,
        candidates: Vec::new(),
        error: None,
    }
}

#[test]
fn done_message_has_check() {
    let text = task_text(&task(RunStatus::Done, &[203]));
    assert_eq!(text, "任务 42《凡人修仙传》E203 完成 ✅");
}

#[test]
fn failed_message_carries_error() {
    let mut failed = task(RunStatus::Failed, &[203]);
    failed.error = Some("链接失效".into());
    assert_eq!(
        task_text(&failed),
        "任务 42《凡人修仙传》E203 失败：链接失效"
    );
}

#[test]
fn running_message_shows_status_and_progress() {
    let mut downloading = task(RunStatus::Running, &[1]);
    downloading.message = Some("正在下载".into());
    assert_eq!(
        task_text(&downloading),
        "任务 42《凡人修仙传》E1 运行中 35%（正在下载）"
    );
}

#[test]
fn deciding_message_mentions_timeout() {
    let text = task_text(&task(RunStatus::Parked, &[1]));
    assert!(text.contains("等待选择候选"), "实际：{text}");
    assert!(text.contains("超时"), "实际：{text}");
}

#[test]
fn running_message_prefers_step_name() {
    let mut downloading = task(RunStatus::Running, &[1]);
    downloading.step = Some("downloader-openlist".into());
    downloading.message = Some("正在下载".into());
    assert_eq!(
        task_text(&downloading),
        "任务 42《凡人修仙传》E1 downloader-openlist 35%（正在下载）"
    );
}

#[test]
fn partial_message_shows_the_failed_episode_and_its_reason() {
    let mut partial = task(RunStatus::Partial, &[1, 2]);
    partial.items = vec![guyu_core::EpisodeItem {
        episode: 2,
        status: guyu_core::ItemStatus::Failed,
        error: Some("分享缺集".into()),
    }];
    assert_eq!(
        task_text(&partial),
        "任务 42《凡人修仙传》E1-2 部分完成，失败分集 E2 分享缺集"
    );
}

#[test]
fn completion_task_has_no_episodes_suffix() {
    let text = task_text(&task(RunStatus::Running, &[]));
    assert_eq!(text, "任务 42《凡人修仙传》 运行中 35%");
}

#[test]
fn status_labels_cover_all_statuses() {
    for status in RunStatus::ALL {
        assert!(!status_label(status).is_empty());
    }
}

#[test]
fn candidate_button_text_includes_size() {
    let candidate = Candidate {
        id: "c1".into(),
        title: "凡人修仙传 S01E203 4K".into(),
        source: "pansou".into(),
        size: Some(1 << 30),
    };
    let label = candidate_button_text(0, &candidate);
    assert!(label.starts_with("1 "), "实际：{label}");
    assert!(label.contains("1.0 GiB"), "实际：{label}");
}

#[test]
fn candidate_button_text_truncates() {
    let candidate = Candidate {
        id: "c1".into(),
        title: "很长的标题".repeat(50),
        source: "pansou".into(),
        size: None,
    };
    let label = candidate_button_text(0, &candidate);
    // 48 个字符上限 + 省略号
    assert!(
        label.chars().count() <= 49,
        "实际长度：{}",
        label.chars().count()
    );
    assert!(label.ends_with('…'));
}

#[test]
fn truncate_keeps_short_text() {
    assert_eq!(truncate_chars("短文本", 48), "短文本");
}

#[test]
fn token_register_take_are_one_shot() {
    let tracker = Tracker::new();
    let token = tracker.register(CallbackTarget {
        chat_id: 7,
        task_id: "42".into(),
        candidate_id: Some("c1".into()),
    });
    let target = tracker.take(&token).expect("token 应当有效");
    assert_eq!(target.task_id, "42");
    assert_eq!(target.candidate_id.as_deref(), Some("c1"));
    assert!(tracker.take(&token).is_none(), "token 用过即失效");
}

#[test]
fn callback_action_encoding_fits_telegram_limit() {
    // 线协议 = gu:1:变体:JSON 载荷，必须满足 Telegram 的 1–64 字节限制
    for action in [
        Action::Pick("123456".into()),
        Action::Cancel("7".into()),
        Action::Retry("42".into()),
    ] {
        let encoded = action.encode().expect("编码成功");
        assert!((1..=64).contains(&encoded.len()), "{encoded} 超出 64 字节");
    }
}

#[test]
fn create_task_payload_uses_only_the_episodes_target_set() {
    let item = telegram_bot::host::CreateTask {
        title: "凡人修仙传".into(),
        episodes: vec![203],
        kind: Some(MediaKind::Series),
        decision_strategy: Some("auto".into()),
        force: None,
        share_url: None,
    };
    let value = serde_json::to_value(item).expect("应能序列化");
    assert_eq!(
        value,
        serde_json::json!({
            "title": "凡人修仙传",
            "episodes": [203],
            "kind": "series",
            "decision_strategy": "auto"
        })
    );
    assert!(value.get("episode").is_none());
}

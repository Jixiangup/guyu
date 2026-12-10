//! 日志面板的性能对照基准：缓存重建成本与每帧构建行数。
//!
//! 默认不跑，需要看数时执行：
//! `cargo test -p console --release --test log_panel_bench -- --ignored --nocapture`

use std::time::Instant;

use console::workbench::state::{
    BoundedLog, EventLevel, LevelFilter, TaskLogEntry, filter_task_log, format_host_clock,
};

const ROWS: usize = 2000;
const VISIBLE_ROWS: usize = 30;

fn sample_log() -> BoundedLog<TaskLogEntry> {
    let mut log = BoundedLog::with_capacity(ROWS);
    for index in 0..ROWS {
        let level = match index % 7 {
            0 => EventLevel::Error,
            1 => EventLevel::Warn,
            _ => EventLevel::Info,
        };
        log.push(move |id| TaskLogEntry {
            id,
            at: 1_760_000_000_000 + index as i64,
            task_id: Some(format!("task-{}", index % 40)),
            level,
            transfer: None,
            text: format!(
                "任务事件 {index}：下载并整理第 {} 集，步骤完成",
                index % 12 + 1
            ),
        });
    }
    log
}

#[test]
#[ignore = "性能基准，按需运行"]
fn cache_rebuild_is_cheaper_than_building_every_row_per_frame() {
    let log = sample_log();
    let iterations = 200;

    // 改后：缓存重建（过滤 + 索引）只在数据修订号变化时做一次。
    let start = Instant::now();
    for _ in 0..iterations {
        let rows = filter_task_log(&log, LevelFilter::All, None);
        assert_eq!(rows.len(), ROWS);
    }
    let cache_rebuild = start.elapsed() / iterations;

    // 改前：每帧过滤全部事件、格式化时间、构建全部行元素与尺寸表。
    let start = Instant::now();
    for _ in 0..iterations {
        let rows = filter_task_log(&log, LevelFilter::All, None);
        let mut rendered = Vec::with_capacity(rows.len());
        for entry in &rows {
            rendered.push(format!(
                "{} {} {}",
                format_host_clock(entry.at),
                entry.level.label(),
                entry.text
            ));
        }
        let sizes: Vec<usize> = (0..rendered.len()).map(|_| 20).collect();
        assert_eq!(sizes.len(), ROWS);
        assert_eq!(rendered.len(), ROWS);
    }
    let per_frame_all_rows = start.elapsed() / iterations;

    // 改后每帧只构建视口附近的行。
    let start = Instant::now();
    for _ in 0..iterations {
        let mut rows = Vec::with_capacity(VISIBLE_ROWS);
        for entry in log.iter().take(VISIBLE_ROWS) {
            rows.push(format!(
                "{} {} {}",
                format_host_clock(entry.at),
                entry.level.label(),
                entry.text
            ));
        }
        assert_eq!(rows.len(), VISIBLE_ROWS);
    }
    let per_frame_viewport = start.elapsed() / iterations;

    println!("rows={ROWS} visible={VISIBLE_ROWS}");
    println!("cache rebuild (per update): {cache_rebuild:?}");
    println!("legacy per-frame (build all rows): {per_frame_all_rows:?}");
    println!("virtual per-frame (viewport rows only): {per_frame_viewport:?}");
    assert!(per_frame_viewport < per_frame_all_rows);
}

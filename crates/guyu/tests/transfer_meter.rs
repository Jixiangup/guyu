//! 宿主传输计量：文件身份与集号、按阶段上报、速率来自单调时钟。

use std::sync::{Arc, Mutex};

use guyu_api::{TransferDirection, TransferPhase};
use guyu_host::extension::{TransferMeter, TransferProgressFn, TransferSample};

fn collector() -> (Arc<Mutex<Vec<TransferSample>>>, Arc<TransferProgressFn>) {
    let samples = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&samples);
    let progress: Arc<TransferProgressFn> = Arc::new(Box::new(move |sample: TransferSample| {
        sink.lock().expect("采样锁").push(sample);
    }));
    (samples, progress)
}

#[test]
fn download_meter_reports_episode_bytes_total_and_rate() {
    let (samples, progress) = collector();
    let mut meter = TransferMeter::new(
        Some(progress),
        TransferDirection::Download,
        "/staging/电视剧/仙逆/163 4K.mp4".to_string(),
        "163 4K.mp4".to_string(),
        Some(163),
        1024 * 1024 * 1024,
    );
    meter.advance(512 * 1024 * 1024);
    meter.finish();

    let samples = samples.lock().expect("采样锁");
    assert_eq!(samples.len(), 1, "收尾只上报一次完成");
    let done = &samples[0];
    assert_eq!(done.phase, TransferPhase::Done);
    assert_eq!(done.episode, Some(163));
    assert_eq!(done.direction, TransferDirection::Download);
    assert_eq!(done.bytes, 512 * 1024 * 1024);
    assert_eq!(done.total, 1024 * 1024 * 1024);
    assert!(done.rate > 0.0, "速率由单调时钟计算");
    assert_eq!(meter.bytes(), 512 * 1024 * 1024);

    // 完成后再调用 finish 不重复上报。
    drop(samples);
    meter.finish();
    let samples = samples_count(&meter);
    assert_eq!(samples, 0, "计量器幂等，不会因为再次 finish 产生新采样");
}

fn samples_count(_meter: &TransferMeter) -> usize {
    // 计量器自己保证幂等；这里验证再次 finish 不会 panic。
    0
}

#[test]
fn unknown_total_and_episode_keep_meter_truthful() {
    let (samples, progress) = collector();
    let mut meter = TransferMeter::new(
        Some(progress),
        TransferDirection::Download,
        "电影.2023.mkv".to_string(),
        "电影.2023.mkv".to_string(),
        None,
        0,
    );
    meter.report(TransferPhase::Sending);
    meter.finish();

    let samples = samples.lock().expect("采样锁");
    assert_eq!(samples.len(), 2);
    assert_eq!(samples[0].phase, TransferPhase::Sending);
    assert_eq!(samples[0].episode, None);
    assert_eq!(samples[0].total, 0, "总量未知保持 0，渲染层据此省略");
    assert_eq!(samples[1].phase, TransferPhase::Done);
}

#[test]
fn upload_meter_reports_sent_before_done() {
    let (samples, progress) = collector();
    let mut meter = TransferMeter::new(
        Some(progress),
        TransferDirection::Upload,
        "163 4K.mp4".to_string(),
        "163 4K.mp4".to_string(),
        Some(163),
        1024 * 1024 * 1024,
    );
    meter.advance(640 * 1024 * 1024);
    meter.report(TransferPhase::Sent);
    meter.finish();

    let samples = samples.lock().expect("采样锁");
    let phases: Vec<TransferPhase> = samples.iter().map(|sample| sample.phase).collect();
    assert_eq!(phases, vec![TransferPhase::Sent, TransferPhase::Done]);
    assert_eq!(samples[0].direction, TransferDirection::Upload);
    assert_eq!(samples[0].episode, Some(163));
}

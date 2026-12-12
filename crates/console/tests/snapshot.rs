//! 元数据快照：只缓存静态字段，不缓存季与集。

use console::studio::{
    model::{Airing, AiringStatus, Credits, Media, MediaKind, Person, Season},
    snapshot::Snapshot,
};

fn media(id: &str, with_overview: bool) -> Media {
    Media {
        id: id.to_owned(),
        kind: MediaKind::Tv,
        title: "雾隐之城".to_owned(),
        original_title: None,
        year: None,
        source: "TMDb".to_owned(),
        overview: with_overview.then(|| "一场持续四十年的浓雾".to_owned()),
        seasons: vec![Season {
            number: 1,
            count: 10,
            aired: vec![1, 2, 3],
            ..Season::default()
        }],
        in_library: true,
        airing: Airing {
            status: AiringStatus::Returning,
            total: Some(10),
            next_air_date: None,
            air_time: None,
        },
        credits: Credits::default(),
    }
}

#[test]
fn snapshot_keeps_static_metadata_only() {
    let mut snapshot = Snapshot::default();
    assert!(snapshot.record(&[media("m1", true)]));

    assert!(snapshot.contains("m1"));

    // 宿主这次没给简介，快照补上。
    let mut incoming = vec![media("m1", false)];
    incoming[0].year = None;
    snapshot.apply(&mut incoming);
    assert_eq!(
        incoming[0].overview.as_deref(),
        Some("一场持续四十年的浓雾")
    );

    // 但集数必须来自宿主：快照里根本没有这一项。
    let json = serde_json::to_string(&snapshot).expect("快照应可序列化");
    assert!(
        !json.contains("aired") && !json.contains("seasons"),
        "快照不能包含季与集，否则会停在旧的一集上：{json}"
    );
}

#[test]
fn entries_without_metadata_are_not_cached() {
    let mut snapshot = Snapshot::default();
    assert!(!snapshot.record(&[media("m1", false)]));
    assert!(!snapshot.contains("m1"), "没有任何元数据的条目没有缓存价值");
}

#[test]
fn host_values_win_over_the_snapshot() {
    let mut snapshot = Snapshot::default();
    assert!(snapshot.record(&[media("m1", true)]));

    let mut incoming = vec![media("m1", true)];
    incoming[0].overview = Some("宿主给的新简介".to_owned());
    snapshot.apply(&mut incoming);

    assert_eq!(
        incoming[0].overview.as_deref(),
        Some("宿主给的新简介"),
        "宿主的数据更新，不应被快照覆盖"
    );
}

#[test]
fn cast_survives_a_round_trip() {
    let mut snapshot = Snapshot::default();
    let mut original = media("m1", true);
    original.credits.cast = vec![Person {
        name: "陈砚".to_owned(),
        role: "林叙".to_owned(),
    }];
    assert!(snapshot.record(&[original]));

    let text = serde_json::to_string(&snapshot).expect("快照应可序列化");
    let restored: Snapshot = serde_json::from_str(&text).expect("快照应可解析");

    let mut incoming = vec![media("m1", false)];
    restored.apply(&mut incoming);
    assert_eq!(incoming[0].credits.cast.len(), 1);
    assert_eq!(incoming[0].credits.cast[0].name, "陈砚");
}

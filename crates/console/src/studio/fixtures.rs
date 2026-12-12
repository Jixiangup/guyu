//! 演示数据：在宿主提供媒体接口之前，让界面可以完整走通。
//!
//! 数据形状与 [`super::model`] 一致，等 `/api/v1/media/*` 就绪后替换为真实响应，
//! 界面代码不需要改动。

use super::model::{
    Airing, AiringStatus, Candidate, Credits, Media, MediaKind, Person, Run, RunItem, RunItemState,
    RunStatus, Season,
};

fn episodes(from: u32, to: u32) -> Vec<u32> {
    (from..=to).collect()
}

fn person(name: &str, role: &str) -> Person {
    Person {
        name: name.to_owned(),
        role: role.to_owned(),
    }
}

/// 全部演示媒体。
pub fn media() -> Vec<Media> {
    vec![
        Media {
            id: "m1".to_owned(),
            kind: MediaKind::Tv,
            title: "雾隐之城".to_owned(),
            original_title: Some("City of the Mist".to_owned()),
            year: Some(2024),
            source: "TMDb".to_owned(),
            poster_url: None,
            overview: Some(
                "一场持续四十年的浓雾笼罩着港口城市。失踪的灯塔守夜人、不肯离港的货轮，以及一位只在雾天出现的少女，把三代人的秘密串在一起。\n\n故事的起点是 1984 年的那场海难。守夜人林叙在最后一班渡轮上留下了一本没有署名的航海日志，四十年后，他的孙女在整理遗物时发现，日志里记录的潮汐与今日的雾天完全吻合。\n\n随着调查深入，她遇到了一位自称见过「雾中少女」的老船工，也发现整座城市的排水系统在四十年前被悄悄改道——那些被藏起来的隧道，通向一个不该存在的码头。".to_owned(),
            ),
            seasons: vec![
                Season {
                    number: 1,
                    count: 12,
                    aired: episodes(1, 10),
                    library: vec![1, 2, 3, 4, 5, 7, 8, 9],
                    running: vec![],
                    parked: vec![],
                    failed: vec![6, 10],
                },
                Season {
                    number: 2,
                    count: 12,
                    aired: episodes(1, 4),
                    library: vec![],
                    running: vec![],
                    parked: vec![],
                    failed: vec![],
                },
            ],
            in_library: true,
            airing: Airing {
                status: AiringStatus::Returning,
                total: Some(12),
                next_air_date: Some("12-18".to_owned()),
                air_time: Some("18:00".to_owned()),
            },
            credits: Credits {
                director: Some("林知远".to_owned()),
                writers: Some("苏禾".to_owned()),
                cast: vec![
                    person("陈砚", "林叙"),
                    person("周晚", "林听澜"),
                    person("许野", "老船工 何伯"),
                    person("沈秋白", "港口站长"),
                    person("罗青", "灯塔助手"),
                    person("白露", "雾中少女"),
                    person("程野", "货轮船长"),
                    person("赵珩", "少年林叙"),
                    person("吴岚", "记者"),
                    person("顾一舟", "潜水员"),
                ],
            },
        },
        Media {
            id: "m2".to_owned(),
            kind: MediaKind::Movie,
            title: "星轨之外".to_owned(),
            original_title: Some("Beyond the Orbit".to_owned()),
            year: Some(2023),
            source: "TMDb".to_owned(),
            poster_url: None,
            overview: Some(
                "一名轨道维修工在报废卫星里发现了一段不属于任何人的录音，随后整座空间站开始重复同一天。".to_owned(),
            ),
            seasons: Vec::new(),
            in_library: true,
            airing: Airing { status: AiringStatus::Released, total: None, next_air_date: None, air_time: None },
            credits: Credits {
                director: Some("许南舟".to_owned()),
                writers: Some("许南舟 · 陆语".to_owned()),
                cast: vec![
                    person("张屿", "轨道维修工 江迁"),
                    person("林絮", "通讯官"),
                    person("何洛", "站长"),
                    person("王一鸣", "机械师"),
                    person("夏至", "AI 语音（配音）"),
                    person("姜莱", "地面联络员"),
                ],
            },
        },
        Media {
            id: "m3".to_owned(),
            kind: MediaKind::Movie,
            title: "雨落长街".to_owned(),
            original_title: Some("Rain on the Long Street".to_owned()),
            year: Some(2021),
            source: "TMDb".to_owned(),
            poster_url: None,
            // 故意留空：验证简介缺失时的降级文案
            overview: None,
            seasons: Vec::new(),
            in_library: false,
            airing: Airing { status: AiringStatus::Released, total: None, next_air_date: None, air_time: None },
            credits: Credits {
                director: Some("沈砚".to_owned()),
                writers: Some("沈砚".to_owned()),
                cast: vec![
                    person("苏芮", "照相馆老板"),
                    person("陈默", "老邮差"),
                    person("柳晴", "女儿"),
                    person("孙岚", "街坊"),
                ],
            },
        },
        Media {
            id: "m4".to_owned(),
            kind: MediaKind::Anime,
            title: "机械花园".to_owned(),
            original_title: Some("Garden of Machines".to_owned()),
            year: Some(2025),
            source: "TMDb".to_owned(),
            poster_url: None,
            overview: Some(
                "在最后一座会呼吸的城市里，修理工和一台拒绝报废的园艺机器人一起寻找种子库。".to_owned(),
            ),
            seasons: vec![Season {
                number: 1,
                count: 12,
                aired: episodes(1, 12),
                library: episodes(1, 8),
                running: vec![9],
                parked: vec![10],
                failed: vec![],
            }],
            in_library: true,
            airing: Airing { status: AiringStatus::Ended, total: Some(12), next_air_date: None, air_time: None },
            credits: Credits {
                director: Some("叶川".to_owned()),
                writers: Some("叶川 · 白树".to_owned()),
                cast: vec![
                    person("芽衣", "修理工 小满（配音）"),
                    person("凉太", "园艺机器人 R-7（配音）"),
                    person("千夏", "种子库管理员（配音）"),
                    person("佐和", "长老（配音）"),
                    person("青木", "流浪商人（配音）"),
                    person("美咲", "城市核心（配音）"),
                    person("春野", "儿童（配音）"),
                ],
            },
        },
        Media {
            id: "m5".to_owned(),
            kind: MediaKind::Variety,
            title: "周末厨房".to_owned(),
            original_title: Some("Weekend Kitchen".to_owned()),
            year: Some(2025),
            source: "TMDb".to_owned(),
            poster_url: None,
            overview: Some("六位从不下厨的嘉宾，用一个周末的时间为彼此做一顿饭。".to_owned()),
            seasons: vec![Season {
                number: 1,
                count: 10,
                aired: episodes(1, 10),
                library: vec![],
                running: vec![],
                parked: vec![],
                failed: vec![],
            }],
            in_library: false,
            airing: Airing { status: AiringStatus::Ended, total: Some(10), next_air_date: None, air_time: None },
            credits: Credits {
                director: Some("何田".to_owned()),
                writers: Some("何田".to_owned()),
                cast: vec![
                    person("周一舟", "常驻嘉宾"),
                    person("苏可", "常驻嘉宾"),
                    person("吕方", "常驻嘉宾"),
                    person("陈小满", "常驻嘉宾"),
                    person("林一", "常驻嘉宾"),
                    person("郭雨", "常驻嘉宾"),
                ],
            },
        },
        Media {
            id: "m6".to_owned(),
            kind: MediaKind::Tv,
            title: "长风渡口".to_owned(),
            original_title: Some("The Long Wind Ferry".to_owned()),
            year: Some(2020),
            source: "TMDb".to_owned(),
            poster_url: None,
            overview: Some("渡口、铁路与两代摆渡人，一条江上的七十年。".to_owned()),
            seasons: vec![Season {
                number: 1,
                count: 202,
                aired: episodes(1, 202),
                library: vec![],
                running: vec![201, 202],
                parked: vec![],
                failed: vec![],
            }],
            in_library: false,
            airing: Airing {
                status: AiringStatus::Returning,
                total: None,
                next_air_date: Some("12-13".to_owned()),
                air_time: None,
            },
            credits: Credits {
                director: Some("罗尽".to_owned()),
                writers: Some("罗尽 · 陈澈".to_owned()),
                cast: vec![
                    person("江阔", "摆渡人 老周"),
                    person("江别", "周家幼子"),
                    person("许棠", "铁路工程师"),
                    person("方岩", "渡口管事"),
                    person("李澈", "船工"),
                    person("阿绣", "绣娘"),
                ],
            },
        },
        Media {
            id: "m7".to_owned(),
            kind: MediaKind::Tv,
            title: "北纬三十度".to_owned(),
            original_title: Some("Latitude 30".to_owned()),
            year: Some(2022),
            source: "TMDb".to_owned(),
            poster_url: None,
            overview: Some("沿着北纬三十度线的一次公路纪录：气候、城市与留下来的人。".to_owned()),
            seasons: vec![Season {
                number: 1,
                count: 24,
                aired: episodes(1, 24),
                library: vec![3, 4, 5],
                running: vec![],
                parked: vec![],
                failed: vec![],
            }],
            in_library: true,
            airing: Airing { status: AiringStatus::Ended, total: Some(24), next_air_date: None, air_time: None },
            credits: Credits {
                director: Some("温野".to_owned()),
                writers: Some("温野".to_owned()),
                cast: vec![
                    person("温野", "旁白"),
                    person("段溪", "受访者"),
                    person("陈禾", "受访者"),
                    person("郑岭", "受访者"),
                ],
            },
        },
    ]
}

/// 全部演示运行。
pub fn runs() -> Vec<Run> {
    vec![
        Run {
            id: "r6".to_owned(),
            media_id: "m6".to_owned(),
            season: 1,
            episodes: vec![201, 202],
            status: RunStatus::Running,
            progress: 15,
            step_index: 1,
            step_label: "校验".to_owned(),
            message: "正在校验第 201、202 集".to_owned(),
            updated_at: "刚刚".to_owned(),
            items: vec![
                RunItem {
                    episode: 201,
                    state: RunItemState::Running,
                    error: None,
                },
                RunItem {
                    episode: 202,
                    state: RunItemState::Pending,
                    error: None,
                },
            ],
            candidates: Vec::new(),
            auto: true,
        },
        Run {
            id: "r4".to_owned(),
            media_id: "m5".to_owned(),
            season: 1,
            episodes: episodes(1, 10),
            status: RunStatus::Running,
            progress: 42,
            step_index: 3,
            step_label: "转存到夸克".to_owned(),
            message: "正在转存第 4 / 10 集".to_owned(),
            updated_at: "12-12 10:31".to_owned(),
            items: vec![
                RunItem {
                    episode: 4,
                    state: RunItemState::Running,
                    error: None,
                },
                RunItem {
                    episode: 5,
                    state: RunItemState::Running,
                    error: None,
                },
            ],
            candidates: Vec::new(),
            auto: false,
        },
        Run {
            id: "r2".to_owned(),
            media_id: "m4".to_owned(),
            season: 1,
            episodes: episodes(1, 8),
            status: RunStatus::Parked,
            progress: 35,
            step_index: 2,
            step_label: "选择资源".to_owned(),
            message: "3 个候选等待确认".to_owned(),
            updated_at: "12-12 10:22".to_owned(),
            items: Vec::new(),
            candidates: vec![
                Candidate {
                    id: "c-机械花园 1".to_owned(),
                    name: "机械花园 1080P 全 8 集".to_owned(),
                    source: "夸克".to_owned(),
                    size: "8.4 GB".to_owned(),
                    episodes: episodes(1, 8),
                },
                Candidate {
                    id: "c-机械花园 2".to_owned(),
                    name: "机械花园 2160P 前 4 集".to_owned(),
                    source: "夸克".to_owned(),
                    size: "11.2 GB".to_owned(),
                    episodes: episodes(1, 4),
                },
                Candidate {
                    id: "c-机械花园 W".to_owned(),
                    name: "机械花园 WEB-DL 1-8".to_owned(),
                    source: "夸克".to_owned(),
                    size: "6.1 GB".to_owned(),
                    episodes: episodes(1, 8),
                },
            ],
            auto: false,
        },
        Run {
            id: "r1".to_owned(),
            media_id: "m1".to_owned(),
            season: 1,
            episodes: vec![6, 10],
            status: RunStatus::Failed,
            progress: 60,
            step_index: 0,
            step_label: "搜索资源".to_owned(),
            message: "第 10 集没有可用候选".to_owned(),
            updated_at: "12-12 09:41".to_owned(),
            items: vec![
                RunItem {
                    episode: 6,
                    state: RunItemState::Failed,
                    error: Some("没有覆盖第 6 集的候选".to_owned()),
                },
                RunItem {
                    episode: 10,
                    state: RunItemState::Failed,
                    error: Some("校验后没有可用链接".to_owned()),
                },
            ],
            candidates: Vec::new(),
            auto: false,
        },
        Run {
            id: "r3".to_owned(),
            media_id: "m1".to_owned(),
            season: 1,
            episodes: episodes(1, 9),
            status: RunStatus::Done,
            progress: 100,
            step_index: 6,
            step_label: "发布".to_owned(),
            message: "8 集已发布到媒体库".to_owned(),
            updated_at: "12-11 22:08".to_owned(),
            items: episodes(1, 9)
                .into_iter()
                .map(|episode| RunItem {
                    episode,
                    state: if episode == 6 {
                        RunItemState::Failed
                    } else {
                        RunItemState::Done
                    },
                    error: None,
                })
                .collect(),
            candidates: Vec::new(),
            auto: false,
        },
        Run {
            id: "r5".to_owned(),
            media_id: "m2".to_owned(),
            season: 1,
            episodes: vec![1],
            status: RunStatus::Done,
            progress: 100,
            step_index: 6,
            step_label: "发布".to_owned(),
            message: "已入库并完成 Jellyfin 索引".to_owned(),
            updated_at: "12-10 20:14".to_owned(),
            items: vec![RunItem {
                episode: 1,
                state: RunItemState::Done,
                error: None,
            }],
            candidates: Vec::new(),
            auto: false,
        },
    ]
}

//! 状态层纯函数：集号区间、点播拆批、错误文案、浮层收起的优先级。

use std::collections::BTreeSet;

use console::studio::state::{
    DEMAND_BATCH, Overlay, Route, demand_targets, describe_client_error, is_input_change,
    parse_clock, parse_episode_range, split_batches,
};
use gpui_kit::base::input::InputEvent;
#[test]
fn range_parsing_expands_and_sorts() {
    assert_eq!(parse_episode_range("3,1-2", 12), Ok(vec![1, 2, 3]));
    assert_eq!(
        parse_episode_range("1-3,7,9-10", 12),
        Ok(vec![1, 2, 3, 7, 9, 10])
    );
}

#[test]
fn demand_targets_falls_back_to_all_aired() {
    let aired = vec![1, 2, 3];
    assert_eq!(demand_targets(&BTreeSet::new(), &aired), aired);

    let selection: BTreeSet<u32> = [3, 7].into_iter().collect();
    assert_eq!(demand_targets(&selection, &aired), vec![3, 7]);

    assert!(demand_targets(&BTreeSet::new(), &[]).is_empty());
}

#[test]
fn split_batches_respects_the_host_limit() {
    let episodes: Vec<u32> = (1..=202).collect();
    let batches = split_batches(&episodes, DEMAND_BATCH);

    assert_eq!(batches.len(), 3);
    assert_eq!(batches[0].len(), 100);
    assert_eq!(batches[2], vec![201, 202]);
    // 零批次按 1 处理，不会 panic。
    assert_eq!(split_batches(&[1, 2], 0).len(), 2);
}

#[test]
fn client_errors_are_described_without_internal_wording() {
    let transport = guyu_client::ClientError::InvalidUrl;
    assert_eq!(
        describe_client_error(&transport),
        "地址格式不正确",
        "低层错误应转成可行动的说明"
    );

    let http = guyu_client::ClientError::Http {
        status: 401,
        error: None,
        retry_after: None,
    };
    assert_eq!(describe_client_error(&http), "宿主返回 HTTP 401");
}

#[test]
fn clock_parsing_rejects_out_of_range_values() {
    assert_eq!(parse_clock("10:00"), Some((10, 0)));
    assert_eq!(parse_clock("0:30"), Some((0, 30)));
    assert_eq!(parse_clock("24:00"), None);
    assert_eq!(parse_clock("10:60"), None);
    assert_eq!(parse_clock("10点"), None);
    assert_eq!(parse_clock(""), None);
}

#[test]
fn dismiss_layer_prefers_overlay_then_falls_back_to_theater() {
    // 用一个最小状态验证纯转移逻辑，不依赖窗口。
    let mut overlay = Overlay::Search;
    let mut route = Route::Detail {
        media_id: "m1".to_owned(),
        season: 1,
    };

    // 有浮层：先收浮层，路由不变。
    let dismiss = |overlay: &mut Overlay, route: &mut Route| {
        if !matches!(overlay, Overlay::None) {
            *overlay = Overlay::None;
            return true;
        }
        if !matches!(route, Route::Theater) {
            *route = Route::Theater;
            return true;
        }
        false
    };

    assert!(dismiss(&mut overlay, &mut route));
    assert!(matches!(overlay, Overlay::None));
    assert!(matches!(route, Route::Detail { .. }));

    // 无浮层：退回剧场。
    assert!(dismiss(&mut overlay, &mut route));
    assert!(matches!(route, Route::Theater));

    // 都已复位：不再消费。
    assert!(!dismiss(&mut overlay, &mut route));
}

#[test]
fn range_parsing_rejects_reversed_and_out_of_bounds() {
    assert!(parse_episode_range("5-1", 12).is_err());
    assert!(parse_episode_range("0", 12).is_err());
    assert!(parse_episode_range("13", 12).is_err());
    assert!(parse_episode_range("abc", 12).is_err());
}

/// 只有内容真的变了才重新搜索：切窗口回来触发的 Focus 不能当成输入变化。
#[test]
fn only_a_value_change_triggers_a_new_search() {
    assert!(is_input_change(&InputEvent::Change));
    assert!(!is_input_change(&InputEvent::Focus), "重新聚焦不算改内容");
    assert!(!is_input_change(&InputEvent::Blur));
    assert!(!is_input_change(&InputEvent::PressEnter {
        secondary: false,
        shift: false,
    }));
}

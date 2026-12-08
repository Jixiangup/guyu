use std::{collections::BTreeMap, path::PathBuf};

use guyu_core::{format_episode_ranges, missing_episodes};

fn have(numbers: &[u16]) -> BTreeMap<u16, PathBuf> {
    numbers
        .iter()
        .map(|number| (*number, PathBuf::from(format!("{number}.mp4"))))
        .collect()
}

#[test]
fn missing_episodes_are_aired_minus_present_in_order() {
    assert_eq!(
        missing_episodes(&[1, 2, 3, 4, 5], &have(&[2, 4])),
        vec![1, 3, 5]
    );
}

#[test]
fn missing_episodes_dedups_and_sorts_input() {
    assert_eq!(missing_episodes(&[5, 3, 3, 1], &have(&[])), vec![1, 3, 5]);
    assert!(missing_episodes(&[], &have(&[1])).is_empty());
}

#[test]
fn missing_episodes_treats_numbers_beyond_u16_as_missing() {
    assert_eq!(missing_episodes(&[70_000], &have(&[1])), vec![70_000]);
}

#[test]
fn ranges_collapse_consecutive_numbers() {
    assert_eq!(format_episode_ranges(&[1, 2, 3, 7, 9, 10]), "1-3、7、9-10");
    assert_eq!(format_episode_ranges(&[5]), "5");
    assert_eq!(format_episode_ranges(&[3, 1, 2, 2]), "1-3");
    assert_eq!(format_episode_ranges(&[]), "");
}

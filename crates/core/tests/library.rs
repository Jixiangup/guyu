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

#[test]
fn install_places_files_in_the_requested_season() {
    let tree = tempfile::tempdir().expect("临时目录");
    let root = tree.path();
    let source = root.join("stage.mkv");
    std::fs::write(&source, b"video").expect("写暂存文件");

    let target =
        guyu_core::install(root, "武动乾坤", 7, 3, &source, 5, false).expect("归档到第七季");
    assert_eq!(
        target,
        root.join("tv")
            .join("武动乾坤")
            .join("Season 07")
            .join("武动乾坤 S07E03.mkv")
    );

    let season_seven = guyu_core::local_episodes(root, "武动乾坤", 7).expect("读第七季");
    assert!(season_seven.contains_key(&3));
    let season_one = guyu_core::local_episodes(root, "武动乾坤", 1).expect("读第一季");
    assert!(season_one.is_empty(), "季之间互相隔离");
}

#[test]
fn episode_ref_reads_the_season_from_file_names() {
    let parsed = guyu_core::episode_ref("武动乾坤.S07E03.1080p.mkv").expect("识别季与集");
    assert_eq!(parsed.season, Some(7));
    assert_eq!(parsed.episode, 3);
    assert!(parsed.belongs_to(7));
    assert!(!parsed.belongs_to(1));

    let unmarked = guyu_core::episode_ref("武动乾坤 第3集.mkv").expect("识别集");
    assert_eq!(unmarked.season, None);
    assert!(unmarked.belongs_to(1) && unmarked.belongs_to(7));

    let chinese = guyu_core::episode_ref("武动乾坤 第七季 03.mkv").expect("识别中文季");
    assert_eq!(chinese.season, Some(7));
    assert_eq!(chinese.episode, 3);
}

#[test]
fn variety_parts_map_to_sequential_episodes() {
    let upper = guyu_core::episode_ref("20261212 第10期上：我和春城有个约会.mp4").expect("上集");
    assert_eq!(upper.episode, 19);
    let lower = guyu_core::episode_ref("20261213 第10期下：我和春城有个约会.mp4").expect("下集");
    assert_eq!(lower.episode, 20);

    // 没有上下标记的一期仍然按原期号算。
    let single = guyu_core::episode_ref("20261206 第9期.mp4").expect("单集");
    assert_eq!(single.episode, 9);
}

#[cfg(feature = "archive")]
#[test]
fn extract_archive_video_unpacks_first_video_and_uses_only_file_name() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let tree = tempfile::tempdir().expect("临时目录");
    let archive = tree
        .path()
        .join("Renegade.Immortal.S01E110.2160p.PanWEB.zip");

    let file = std::fs::File::create(&archive).expect("建压缩包");
    let mut writer = zip::ZipWriter::new(file);
    writer
        .start_file("README.txt", SimpleFileOptions::default())
        .expect("写入条目");
    writer.write_all(b"not-a-video").expect("写内容");
    writer
        .start_file(
            "剧集/Renegade.Immortal.S01E110.2160p.mkv",
            SimpleFileOptions::default(),
        )
        .expect("写入条目");
    writer.write_all(b"video-bytes").expect("写内容");
    writer.finish().expect("完成压缩包");

    let dest = tree.path().join("out");
    std::fs::create_dir_all(&dest).expect("建解压目录");
    let video = guyu_core::extract_archive_video(&archive, &dest).expect("解压成功");

    assert_eq!(video, dest.join("Renegade.Immortal.S01E110.2160p.mkv"));
    assert_eq!(std::fs::read(&video).expect("读解压文件"), b"video-bytes");
    assert!(!dest.join("README.txt").exists(), "非视频条目不解压");
}

#[cfg(feature = "archive")]
#[test]
fn archive_without_video_is_an_error() {
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    let tree = tempfile::tempdir().expect("临时目录");
    let archive = tree.path().join("empty.zip");
    let file = std::fs::File::create(&archive).expect("建压缩包");
    let mut writer = zip::ZipWriter::new(file);
    writer
        .start_file("only-text.txt", SimpleFileOptions::default())
        .expect("写入条目");
    writer.write_all(b"text").expect("写内容");
    writer.finish().expect("完成压缩包");

    let error = guyu_core::extract_archive_video(&archive, tree.path()).expect_err("应报错");
    assert!(format!("{error:#}").contains("没有视频文件"), "{error:#}");
}

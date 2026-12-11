//! 季标记识别：把「武动乾坤第七季」这类标题拆成剧名与季号。
//!
//! 媒体库按 `tv/<剧名>/Season 07/` 分层，所以任务标题里不该再带「第七季」；
//! 控制台、CLI 和机器人可以原样输入带季后缀的标题，由宿在建任务时拆开。

use std::sync::LazyLock;

use regex::Regex;

/// 标题末尾的季标记。中文数字与阿拉伯数字都接受，`Season 7` / `S7` 同样识别。
static SEASON_SUFFIX: LazyLock<Result<Regex, regex::Error>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)^(?P<base>.+?)[\s._·-]*(?:第\s*(?P<cn>[0-9一二三四五六七八九十]{1,3})\s*[季部]|season\s*(?P<en>[0-9]{1,2})|s(?P<short>[0-9]{1,2}))\s*$",
    )
});

/// 拆出剧名与季号；没有季标记时返回原标题与 `None`。
///
/// 拆完剧名为空（例如标题就是「第七季」）时原样返回，避免把用户输入清空。
pub fn split_season_suffix(title: &str) -> (String, Option<u32>) {
    let Some(parts) = SEASON_SUFFIX
        .as_ref()
        .ok()
        .and_then(|re| re.captures(title))
    else {
        return (title.trim().to_string(), None);
    };
    let number = parts
        .name("cn")
        .and_then(|value| parse_number(value.as_str()))
        .or_else(|| {
            parts
                .name("en")
                .and_then(|value| value.as_str().parse::<u32>().ok())
        })
        .or_else(|| {
            parts
                .name("short")
                .and_then(|value| value.as_str().parse::<u32>().ok())
        });
    let Some(number) = number.filter(|value| (1..=99).contains(value)) else {
        return (title.trim().to_string(), None);
    };
    let base = parts
        .name("base")
        .map(|value| value.as_str().trim().to_string())
        .unwrap_or_default();
    if base.is_empty() {
        return (title.trim().to_string(), None);
    }
    (base, Some(number))
}

/// 解析中文数字（一 到 九十九）或阿拉伯数字。
pub(crate) fn parse_number(raw: &str) -> Option<u32> {
    let trimmed = raw.trim();
    if let Ok(value) = trimmed.parse::<u32>() {
        return Some(value);
    }
    let digits = "零一二三四五六七八九";
    let mut total = 0u32;
    let mut current = 0u32;
    for character in trimmed.chars() {
        match character {
            '十' => {
                current = if current == 0 { 10 } else { current * 10 };
                total += current;
                current = 0;
            }
            '百' => {
                current = if current == 0 { 100 } else { current * 100 };
                total += current;
                current = 0;
            }
            _ => {
                let digit = digits.chars().position(|value| value == character)?;
                current = u32::try_from(digit).ok()?;
            }
        }
    }
    let value = total + current;
    (value > 0).then_some(value)
}

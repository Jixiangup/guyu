//! 日志初始化：进程内唯一的日志格式与默认过滤级别来源。
//!
//! 可执行进程（`guyu`、`guyu-cli`）启动时调用 [`init`]，保证两边格式一致；
//! 库里的其他模块只管用 `tracing` 打日志，不自己安装订阅器。
//! 级别、字段和敏感信息的约定见仓库 `.agents/rules/logging.md`。

use std::{
    env,
    fmt::Result as FmtResult,
    io::{self, IsTerminal},
};

use time::OffsetDateTime;
use tracing_subscriber::fmt::{format::Writer, time::FormatTime};
use tracing_subscriber::{EnvFilter, fmt};

/// 未设置 `RUST_LOG` 时的默认过滤级别：只放行本项目的事件，第三方库保持安静。
const DEFAULT_FILTER: &str = "guyu=info";

/// 服务器本地时间，形如 `2026-12-08 20:12:03.123`。
struct LocalTimestamp;

impl FormatTime for LocalTimestamp {
    fn format_time(&self, writer: &mut Writer<'_>) -> FmtResult {
        // 拿不到本地时区（例如容器没挂 /etc/localtime 且没设 TZ）时退回 UTC，
        // 宁可时间戳有明确的偏差，也不要整行丢时间或直接 panic。
        let now = OffsetDateTime::now_local().unwrap_or_else(|_| OffsetDateTime::now_utc());

        write!(
            writer,
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            now.year(),
            u8::from(now.month()),
            now.day(),
            now.hour(),
            now.minute(),
            now.second(),
            now.millisecond()
        )
    }
}

/// 安装全局日志订阅器：本地时间（含毫秒）、级别、target、结构化字段，写到 stderr。
///
/// 过滤级别由 `RUST_LOG` 决定，未设置时用 `guyu=info`；`RUST_LOG` 写错时在
/// stderr 留一行提示再按默认级别启动，避免用户误以为级别没生效。
///
/// 日志走 stderr，stdout 留给 CLI 的命令结果，管道和脚本不会被日志污染。
/// stderr 是终端时带 ANSI 颜色，重定向到文件或设置了 `NO_COLOR` 时关闭。
///
/// # Panics
///
/// 进程内已经安装过全局订阅器时 panic。每个可执行进程只在启动时调用一次。
pub fn init() {
    let filter = match EnvFilter::try_from_default_env() {
        Ok(filter) => filter,
        Err(_) => {
            if let Ok(raw) = env::var("RUST_LOG") {
                eprintln!("RUST_LOG={raw:?} 无法解析，按默认级别 {DEFAULT_FILTER} 启动");
            }
            EnvFilter::new(DEFAULT_FILTER)
        }
    };

    let ansi = io::stderr().is_terminal() && env::var_os("NO_COLOR").is_none();

    fmt()
        .with_env_filter(filter)
        .with_timer(LocalTimestamp)
        .with_writer(io::stderr)
        .with_ansi(ansi)
        .init();
}

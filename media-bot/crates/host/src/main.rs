use clap::{Parser, Subcommand};

/// media_bot —— 媒体资源流转引擎宿主（插件 = WASM 组件）
#[derive(Parser)]
#[command(name = "media-bot", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 运行引擎与聊天传输器（Telegram long-poll 等）
    Serve,
    /// 点播一集：搜索 → 校验 → 决策 → 转存 → 下载 → 整理 → 通知
    OnDemand {
        /// 剧名/片名
        title: String,
        /// 集号（缺省 = 补缺集）
        episode: Option<u32>,
        /// 决策策略插件名（user-choice/auto/ai，缺省用默认 decider）
        #[arg(long)]
        strategy: Option<String>,
        /// 直接提供的分享链接（跳过搜索）
        #[arg(long)]
        link: Option<String>,
        /// 媒体类型（tv/movie/anime；缺省按 ANIME_TITLES 自动判定）
        #[arg(long)]
        kind: Option<String>,
    },
    /// 配置与插件加载自检
    Doctor,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "media_bot=info".into()),
        )
        .init();
    let cli = Cli::parse();
    match cli.command {
        Command::Serve => media_bot_host::serve(),
        Command::OnDemand {
            title,
            episode,
            strategy,
            link,
            kind,
        } => media_bot_host::on_demand(
            &title,
            episode,
            strategy.as_deref(),
            link.as_deref(),
            kind.as_deref(),
        ),
        Command::Doctor => media_bot_host::doctor(),
    }
}

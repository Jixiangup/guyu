use clap::{Parser, Subcommand};

/// guyu —— 媒体资源流转引擎宿主（扩展 = WASM 组件）
#[derive(Parser)]
#[command(name = "guyu", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 运行引擎与 HTTP 服务（需要 GUYU_API_TOKEN）
    Serve,
    /// 点播一集：搜索 → 校验 → 决策 → 转存 → 下载 → 整理 → 通知
    OnDemand {
        /// 剧名/片名
        title: String,
        /// 集号（缺省 = 补缺集）
        episode: Option<u32>,
        /// 决策策略扩展名（user-choice/auto/ai，缺省用默认 decider）
        #[arg(long)]
        strategy: Option<String>,
        /// 直接提供的分享链接（跳过搜索）
        #[arg(long)]
        link: Option<String>,
        /// 媒体类型（tv/movie/anime；缺省按 ANIME_TITLES 自动判定）
        #[arg(long)]
        kind: Option<String>,
    },
    /// 配置与扩展加载自检
    Doctor,
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "guyu=info".into()),
        )
        .init();
    let cli = Cli::parse();
    match cli.command {
        Command::Serve => guyu_host::serve(),
        Command::OnDemand {
            title,
            episode,
            strategy,
            link,
            kind,
        } => guyu_host::on_demand(
            &title,
            episode,
            strategy.as_deref(),
            link.as_deref(),
            kind.as_deref(),
        ),
        Command::Doctor => guyu_host::doctor(),
    }
}

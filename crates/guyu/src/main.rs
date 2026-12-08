//! `guyu` 二进制入口：初始化日志后启动 HTTP 服务。
//!
//! 进程级初始化只放在这里，服务实现仍在 [`guyu_host::serve`]，这样
//! `cargo run`（workspace 默认成员只有宿主三件套）跑起来的就是 server。
//! 命令行工具是独立 crate `guyu-cli`，不参与本进程。

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "guyu=info".into()),
        )
        .init();

    guyu_host::serve()
}

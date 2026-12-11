use std::process::ExitCode;

use clap::{Parser, Subcommand};
use xtask::console_web::{self, ServeOptions};

#[derive(Debug, Parser)]
#[command(name = "xtask", about = "Guyu 仓库的构建与本地开发命令")]
struct Arguments {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// 构建控制台浏览器产物到 dist/console
    BuildConsoleWeb,
    /// 构建并在本地托管控制台浏览器版，/api/v1/ 代理到 Guyu 宿主
    ConsoleWeb {
        /// 反向代理的目标宿主
        #[arg(long, value_name = "URL", default_value = "http://127.0.0.1:5266")]
        server: String,
        /// 本地监听端口
        #[arg(long, value_name = "PORT", default_value_t = 8080)]
        port: u16,
        /// 跳过构建，直接托管已有的 dist/console
        #[arg(long)]
        no_build: bool,
    },
}

fn main() -> ExitCode {
    let arguments = Arguments::parse();
    let result = match arguments.command {
        Command::BuildConsoleWeb => console_web::build(),
        Command::ConsoleWeb {
            server,
            port,
            no_build,
        } => console_web::run(ServeOptions {
            upstream: server,
            port,
            build: !no_build,
        }),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

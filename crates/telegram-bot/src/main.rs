//! 二进制入口：`cargo run -p telegram-bot`。
//!
//! 逻辑全部在库 crate（`telegram_bot`）里，方便 `tests/` 集成测试直接引用。

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    telegram_bot::run().await
}

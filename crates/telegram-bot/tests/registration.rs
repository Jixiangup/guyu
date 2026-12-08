//! Bot 注册校验：组装全部处理器后本地 validate 通过，全程不联网。

use std::sync::Arc;

use jingzhe::{Bot, BotConfig, CommandMenuPolicy};
use telegram_bot::host::HostClient;
use telegram_bot::tracker::Tracker;
use telegram_bot::{AppState, register_handlers};

fn build_bot() -> jingzhe::Result<jingzhe::Bot<AppState>> {
    let bot = Bot::new(
        BotConfig::new("123456:test-token").command_menu_policy(CommandMenuPolicy::Disabled),
    )?;
    let state = AppState {
        admin_id: 42,
        host: HostClient::new("http://127.0.0.1:5266".into(), "example-key".into()),
        telegram: bot.client().clone(),
        tracker: Arc::new(Tracker::new()),
    };
    Ok(register_handlers(bot, state))
}

#[test]
fn registration_validates_without_network() {
    let bot = build_bot().expect("Bot 构建成功");
    bot.validate().expect("处理器注册应当合法");
}

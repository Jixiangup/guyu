# Jingzhe application patterns

Use these patterns as starting points. Adapt names and state to the existing project instead of copying unrelated architecture.

## Minimal long-polling bot

```rust
use anyhow::{Context as _, Result};
use jingzhe::{Bot, BotConfig, Context as BotContext, command};

#[command(description = "Start the bot")]
async fn start(context: BotContext) -> Result<()> {
    context.reply("Ready").await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let token = std::env::var("TELEGRAM_BOT_TOKEN").context("set TELEGRAM_BOT_TOKEN")?;
    let bot = Bot::new(BotConfig::new(token))?.command(start);

    bot.run_polling().await?;
    Ok(())
}
```

## Shared state and commands

Install state before handlers. Access it through `context.state()`.

```rust
struct AppState {
    greeting: String,
}

#[command(description = "Start")]
async fn start(context: Context<AppState>) -> anyhow::Result<()> {
    context.reply(&context.state().greeting).await?;
    Ok(())
}

let bot = Bot::new(BotConfig::new(token))?
    .state(AppState { greeting: "Welcome".into() })
    .command(start);
```

Do not clone the entire state into every handler. The Bot shares it through `Arc<State>`. Mutability must be explicit through the state type or a store.

## Database pool in state

Long-lived clients such as PostgreSQL pools belong in application state:

```rust
use sqlx::PgPool;

struct AppState {
    pool: PgPool,
}

async fn count_notes(context: Context<AppState>) -> anyhow::Result<()> {
    let chat = context
        .chat()
        .ok_or_else(|| anyhow::anyhow!("command has no chat target"))?;
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM bot_notes WHERE chat_id = $1",
    )
    .bind(chat.id)
    .fetch_one(&context.state().pool)
    .await?;

    context.reply(format!("notes: {count}")).await?;
    Ok(())
}
```

Keep the pool in state rather than creating a connection per update. Use migrations in production instead of initializing schema in the request path.

## Ordinary message fallback

```rust
async fn handle_message(context: Context<AppState>) -> anyhow::Result<()> {
    let Some(message) = context.message() else {
        return Ok(());
    };

    if let Some(text) = message.text.as_deref() {
        context.reply(format!("Received: {text}")).await?;
    } else {
        context.reply("Received a non-text message").await?;
    }

    Ok(())
}
```

Remember that reply-keyboard text buttons arrive as ordinary messages, not typed callbacks.

## Typed callback

```rust
#[derive(CallbackData)]
enum Action {
    ShowHelp,
    OpenPage { page: u32 },
}

async fn handle_action(
    context: Context<AppState>,
    callback: Callback<Action>,
) -> anyhow::Result<()> {
    callback.answer("Working").await?;

    match callback.data() {
        Action::ShowHelp => context.reply("Help").await?,
        Action::OpenPage { page } => context.reply(format!("Page: {page}")).await?,
    }

    Ok(())
}

let bot = Bot::new(BotConfig::new(token))?
    .state(AppState::new())
    .callback::<Action>(handle_action)
    .on_callback(|context: Context<AppState>, callback: Callback<Option<String>>| async move {
        callback.answer("This button is no longer valid.").await?;
        tracing::debug!(update_id = context.event().update_id, "unmatched callback");
        Ok::<_, anyhow::Error>(())
    });
```

Callback payloads are limited to 1–64 UTF-8 bytes. Do not use callback data as an authorization token.

## Typed event

```rust
#[event(UpdateEvent::InlineQuery)]
async fn inline_query(
    context: Context,
    query: InlineQuery,
) -> anyhow::Result<()> {
    let result = InlineQueryResultArticle::new(
        "result-1",
        "Reply",
        InputTextMessageContent::new(query.query.clone()),
    );

    context
        .request(AnswerInlineQuery::new(query.id, vec![result.into()]))
        .await?;
    Ok(())
}
```

Use the payload type that matches the `UpdateEvent` field. Do not use `.on_event(...)` with a guessed type string.

## Webhook

For a new dependency, add the latest crates.io release with Webhook support.

```sh
cargo add jingzhe --features webhook
```

For an existing crates.io dependency, add `webhook` to its features in `Cargo.toml`.

```rust
let bot = Bot::new(BotConfig::new(token))?
    .command(start)
    .run_webhook(
        WebhookConfig::new(public_url)
            .listen("127.0.0.1:3000")
            .secret_token(secret),
    )
    .await?;
```

The Telegram cloud API requires HTTPS. For a local Bot API server, `WebhookConfig::allow_http()` can skip the client-side HTTPS check, but it does not change Telegram cloud requirements.

## Error handling and tracing

```rust
async fn handle_message(context: Context<AppState>) -> anyhow::Result<()> {
    let chat = context
        .chat()
        .ok_or_else(|| anyhow::anyhow!("message has no chat target"))?;

    context
        .reply("Processing")
        .await
        .map_err(|error| anyhow::anyhow!("failed to reply in chat {chat_id}: {error}", chat_id = chat.id))?;

    tracing::debug!(update_id = context.event().update_id, chat_id = chat.id, "message handled");
    Ok(())
}
```

Use `tracing` fields for identifiers and operational context. Do not log tokens, secrets, or full private messages.

## Minimal test strategy

- Keep tests in the project's `tests/` directory unless the existing project uses another convention.
- Test command registration and validation without Telegram access.
- Use the public `Request` abstraction or the project's test HTTP server for request tests.
- Test handler decisions separately from network calls where possible.
- Do not weaken assertions or delete valid tests to make a change pass.

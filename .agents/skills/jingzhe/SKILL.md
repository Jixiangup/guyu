---
name: jingzhe
description: Build, review, or modify Rust Telegram bots that use the jingzhe crate. Use when a project depends on jingzhe or when the user asks for a Telegram bot built with this library.
metadata:
  short-description: Build and review Telegram bots with jingzhe
---

# Jingzhe

Use this skill when writing consumer application code with the `jingzhe` crate. The goal is not merely to produce code that compiles, but code that follows the library's routing, state, error, formatting, and runtime semantics.

If the workspace is the `jingzhe` repository itself, also follow `AGENTS.md`. That file governs changes to the library; this skill governs how applications use its public API.

## Dependency setup

- For a new application dependency, run `cargo add jingzhe` to select the latest stable release from crates.io. Use `cargo add jingzhe --features webhook` when the application needs Webhook support.
- If a consumer already depends on `jingzhe` via Git, migrate the dependency to the latest stable crates.io release. Check `cargo search jingzhe` for the published version, replace `git` and any `branch`, `tag`, or `rev` settings with a registry version, and retain the existing feature settings. Run `cargo check` to resolve the new source and verify compatibility.
- When working with an existing crates.io dependency, use the project's resolved version and features. Upgrade it when the task calls for an upgrade.

## Source of truth

Before choosing API names or signatures:

1. Read `Cargo.toml` and `Cargo.lock` to identify the resolved `jingzhe` version and configured features.
2. Read the existing application modules, state type, and runtime entrypoint.
3. Verify APIs against the resolved crate source or its versioned docs.rs page, `https://docs.rs/jingzhe/<version>/jingzhe/`. When using repository examples for a published release, open the matching release tag.
4. Never invent a method, builder setter, feature, event field, or response model. If an API is uncertain, inspect the source before editing.
5. Do not add dependencies unless the requested behavior genuinely requires them.

Useful local sources when the workspace contains the crate source:

- `crates/jingzhe/src/jingzhe.rs`: crate root exports
- `crates/jingzhe/src/bot.rs`: registration and routing
- `crates/jingzhe/src/context.rs`: per-update access and reply behavior
- `crates/jingzhe/src/requests/`: typed API requests
- `crates/jingzhe/src/types.rs` and `crates/jingzhe/src/types/`: Telegram models
- `examples/`: complete integration examples

## Implementation workflow

### 1. Identify the bot shape

Decide which inputs and outputs the user actually needs:

| Requirement | Preferred API |
| --- | --- |
| Slash command | `#[command(...)]` plus `.command(...)` |
| Typed Telegram event field | `#[event(UpdateEvent::...)]` plus `.event(...)` |
| Typed inline-button payload | `#[derive(CallbackData)]` plus `.callback::<Data>(...)` |
| Ordinary new message fallback | `.on_message(...)` |
| Unknown callback fallback | `.on_callback(...)` |
| Unhandled update fallback | `.on_update(...)` |
| Update field without a typed definition | `.on_event(...)` |
| Long-running receiver | `run_polling` or `run_polling_until` |
| HTTP receiver | `webhook` feature plus `run_webhook` or `webhook_router` |
| Direct API call | A typed request awaited through `Bot::request` or `Context::request` |

Do not choose a lower-level API merely because it is shorter. Prefer the typed abstraction that preserves Telegram field semantics.

### 2. Build one Bot and one state boundary

Use one `Bot` value as the application entrypoint. Install state before registering any handler:

```rust
let bot = Bot::new(BotConfig::new(token))?
    .state(AppState::new())
    .command(start)
    .on_message(handle_message);
```

`Bot::new(BotConfig::new(token))`, request construction, handler registration, and state installation do not perform network I/O. Network work begins only when a request, `publish_commands`, or a runner is explicitly awaited.

### BotConfig and startup behavior

`Bot::new` accepts only `BotConfig`. Use `BotConfig::new(token)` for defaults, then configure the API URL, HTTP backend, timeout, proxy, file limits, polling, and command menu policy on the config:

```rust
let config = BotConfig::new(token)
    .api_url("https://api.telegram.org")
    .command_menu_policy(CommandMenuPolicy::BestEffort);
let bot = Bot::new(config)?;
```

`CommandMenuPolicy::BestEffort` is the default. `run_polling` and `run_webhook` validate registered commands, publish the menu when commands exist, log publication failures, and continue. Use `CommandMenuPolicy::Required` to make publication failure fatal or `CommandMenuPolicy::Disabled` to disable automatic publication. If no commands are registered, automatic publication is skipped.

### Context and state

`Context` is created for one update. It is request-scoped input and output, not a conversation store. Use it to inspect the update, access the shared state, call the shared client, and reply to the current chat. Do not store cross-message data on a `Context`.

`State` is application-owned and shared by the Bot. Install it before any handler, and use it for configuration, clients, database pools, and other long-lived services. `State` must be `Send + Sync + 'static`, but does not need to implement `Clone`. The library shares `Arc<State>` and does not automatically wrap the whole state in a mutex.

Use `Context::state()` for read access to state. If a service needs mutable data, put an explicit synchronization primitive or database/store inside the state instead of relying on `Context` or an implicit global lock. A PostgreSQL pool, for example, can be stored directly in state and cloned by the connection pool implementation.

`Context::reply` quotes the current accessible message by default. Use `reply_with(text, None)` to disable the quote. Inline callbacks may not have a chat target, so do not assume `reply()` is available in every callback handler.

### 3. Register the correct routes

Current route priority is:

1. Typed event handlers
2. Typed callback handlers and callback fallback
3. Commands
4. Ordinary message fallback
5. Unhandled-update fallback

Important consequences:

- A typed event for `UpdateEvent::Message` consumes command messages too.
- A typed event for `UpdateEvent::CallbackQuery` runs before `.callback::<Data>(...)`.
- Only one handler may be registered for the same typed event field.
- Only one `.on_message(...)` fallback is allowed.
- Command names must be unique.
- Registering state after a handler is an error.

Use `.callback::<Data>(...)` when the application wants the decoded callback payload. Use `.on_callback(...)` for unmatched, expired, or invalid data while preserving the original string.

### 4. Use typed requests and preserve builder semantics

Use request types from the crate root. Set optional parameters through their builder methods:

```rust
context
    .request(
        SendMessage::new(chat_id, "<b>Ready</b>")
            .parse_mode(ParseMode::Html)
            .reply_markup(keyboard),
    )
    .await?;
```

Requests validate locally where possible, but Telegram still validates permissions, eligibility, and service-side constraints. Local validation does not guarantee that a Telegram call will succeed.

### 5. Verify

Run the checks appropriate to the project:

```sh
cargo fmt --all -- --check
cargo check
cargo test
```

For webhook changes, also verify the feature build:

```sh
cargo check --features webhook
cargo test --features webhook
```

Only report commands as passing after running them. If a check cannot run, state why and what risk remains.

## Non-negotiable correctness rules

- Avoid `unwrap()` and `expect()` in application code. Use `?`, `match`, or `if let Err(...)`, and add context to failures.
- Do not silently discard a failed operation.
- Do not hard-code bot tokens, webhook secrets, or proxy credentials.
- Use `tracing` for diagnostics. Do not log secrets or private message content by default.
- `Context::reply` quotes the current accessible message by default. Use `reply_with(text, None)` to disable the quote.
- `callback_data` is routing input, not authorization. Check the sender and permissions in the handler.
- Escape external text before using `ParseMode::Html` or `ParseMode::MarkdownV2`.
- Keep text within 4096 characters and media captions within 1024 characters.
- Long polling is sequential and does not deduplicate `update_id`. Webhook delivery can also duplicate updates. Make side effects idempotent where required.
- Webhook requires the `webhook` feature. Use HTTPS for the Telegram cloud API; `allow_http()` is only for an explicitly local Bot API server.
- `run_polling` and `run_webhook` validate registrations and apply `CommandMenuPolicy`. `BestEffort` logs publication failures and continues; `Required` aborts startup; `Disabled` skips automatic publication. `publish_commands()` remains available for explicit publication and also validates.

## Detailed references

Read only the references needed for the current task:

- [`references/patterns.md`](references/patterns.md): complete command, event, callback, fallback, webhook, error, and test patterns
- [`references/review-checklist.md`](references/review-checklist.md): pre-delivery review checklist for AI-generated code

External references:

- [Telegram Bot API](https://core.telegram.org/bots/api)
- [Latest published Jingzhe API reference](https://docs.rs/jingzhe/latest/jingzhe/)
- [Jingzhe documentation](https://jingzhe.liujixiang.me/)
- [Context and state](https://jingzhe.liujixiang.me/skill/context-state/)
- [Jingzhe release tags](https://github.com/Jixiangup/jingzhe/tags)

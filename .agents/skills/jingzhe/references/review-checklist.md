# Review checklist for Jingzhe-generated code

## Version and API correctness

- [ ] New `jingzhe` dependencies use the latest stable crates.io release.
- [ ] The code uses the resolved `jingzhe` version and enabled features.
- [ ] Every request, type, method, and feature exists in the installed crate.
- [ ] No undocumented API or guessed field was introduced.
- [ ] The change extends existing project structure rather than creating a parallel runtime.
- [ ] New dependencies are necessary and justified.

## Bot construction and state

- [ ] One Bot is used as the application entrypoint.
- [ ] `.state(...)` appears before `.command(...)`, `.event(...)`, `.callback(...)`, or `.on_message(...)`.
- [ ] `Context` is not used as a cross-message store.
- [ ] Shared mutable state has an explicit synchronization or storage strategy.
- [ ] Tokens and secrets come from configuration or environment, not source code.

## Routing

- [ ] Command names are valid and unique.
- [ ] Only one handler exists for each typed event field.
- [ ] Only one `.on_message(...)` fallback is registered.
- [ ] The chosen route matches the required priority.
- [ ] A typed `Message` event is not used when commands must still be handled separately.
- [ ] `callback_data` is treated as untrusted input.
- [ ] Unknown callbacks have an explicit policy.

## Requests and responses

- [ ] Typed request builders are preferred over hand-written JSON.
- [ ] Constructors and builder setters are not expected to perform network I/O.
- [ ] Network failures are propagated or handled explicitly.
- [ ] Local validation limits are not confused with Telegram-side permission checks.
- [ ] Errors include enough context to identify the failed operation.

## Telegram output

- [ ] External text is escaped when using HTML or MarkdownV2.
- [ ] Text messages stay within 4096 characters.
- [ ] Media captions stay within 1024 characters.
- [ ] Reply behavior is intentional; `reply()` quotes by default.
- [ ] Inline callback handlers do not assume a chat target exists.
- [ ] Reply keyboards and inline keyboards use the correct update path.

## Runtime

- [ ] Long polling is used only when sequential processing is acceptable.
- [ ] Webhook code enables the `webhook` feature.
- [ ] Webhook URLs use HTTPS for the Telegram cloud API.
- [ ] Duplicate delivery and restart behavior are considered for side effects.
- [ ] The `CommandMenuPolicy` matches the required startup behavior.
- [ ] Automatic command publication is disabled when the application manages its own scoped or localized menu.
- [ ] Shutdown behavior is considered for long-running services.

## Security and observability

- [ ] User input is validated before privileged actions.
- [ ] Callback payloads are not used as authorization credentials.
- [ ] Secrets and private content are not logged.
- [ ] `tracing` is used at appropriate levels.
- [ ] Error paths produce useful diagnostics without exposing sensitive data.

## Verification

- [ ] `cargo fmt --all -- --check` passes.
- [ ] `cargo check` passes.
- [ ] `cargo test` passes.
- [ ] Feature-specific checks pass when applicable.
- [ ] The final report distinguishes commands actually run from checks not run.

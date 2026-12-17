# Migrate from chrono and humantime to jiff

- **Status**: Todo
- **Authors**: jp
- **Date**: 2026-11-17
- **Label**: domain=tooling
- **Label**: type=task

RustSec marks both `chrono` (RUSTSEC-2026-0543) and `humantime`
(RUSTSEC-2026-0542) as unmaintained.
Both advisories recommend `jiff`.
`deny.toml` ignores the two advisories so `cargo deny` passes in CI until the
migration lands.

Usage at time of filing:

- `chrono` is a workspace dependency used by 24 workspace members: most `jp_*`
  crates, the internal crates (`dash`, `doc`, `ticket`), the command plugins
  (`rfd`, `serve-chat`, `serve-web`, `ticket`, `wiki`), `bookworm`, and
  `.config/jp/tools`.
- `humantime` is used by `jp_cli`, `jp_config`, and `jp-serve-chat`.

Persisted timestamps (conversation metadata, events, tickets, wiki pages) are
serialized through chrono's serde impls, so the migration has to keep the
on-disk format readable: same RFC 3339 shape, including fractional seconds where
they are written today.
The macOS app parses `lastActivatedAt` from `jp_ffi` as text, so the FFI JSON
format is part of the contract too.

The workspace may still pull `chrono` or `humantime` in transitively after the
direct uses are gone; check `cargo tree -i` before dropping the ignores.

`jp_clock` is jiff-based from the start (T-1haqsmg).
`jp_cli`'s `Ctx::now()` and `serve-chat`'s conversation clock convert its
`Timestamp` and `ZonedDateTime` to chrono at the edge; the migration deletes
those conversions.

Reading the current time directly (`Utc::now()`, `Local::now()`, and their jiff
equivalents once migrated) is rewritten here too, since every such call changes
type anyway: code under test reads the time from a `jp_clock::Clock` its caller
injects.
At filing time that was at least 65 production call sites across `jp_cli`,
`jp_conversation`, `jp_llm`, `jp_workspace`, `jp_storage`, and five command
plugins, some of them in constructors other crates depend on
(`Conversation::default`, `ConversationEvent::now`, `ConversationStream::new`).

`ConversationStream::new_test` exists mostly to pin `created_at`, because
`ConversationStream::new` reads `Utc::now()`.
Once the stream takes its time from an injected clock, a test can build one with
`ConversationStream::new` and the test config, and the fixture goes.

- [ ] Replace `humantime` with `jiff` in `jp_cli`, `jp_config`, and
      `jp-serve-chat`, keeping the accepted duration syntax in config and CLI
      flags
- [ ] Replace `chrono` with `jiff` across the workspace, with tests pinning the
      serialized timestamp format
- [ ] Read the current time through `jp_clock` in code under test, and remove
      the chrono conversions in `Ctx::now()` and `serve-chat`
- [ ] Remove `ConversationStream::new_test` once the stream reads an injected
      clock
- [ ] Format remaining durations in one shared style: `humanize` in
      `jp_cli::cmd::provider` prints `1day 14h` through humantime, while
      `format_reset_duration` in `jp_llm::provider::notices` prints `2 days` for
      the same cooldown
- [ ] Remove the RUSTSEC-2026-0542 and RUSTSEC-2026-0543 entries from
      `deny.toml`

## Comments

-----

- **From**: jp
- **Date**: 2026-12-07T19:41:51Z

`humantime::parse_duration` can panic, and the jiff migration should close that
path (found reviewing #1430).

`add_current` in humantime's `duration.rs` normalizes the nanosecond carry only
when `nsec > 1_000_000_000`.
When the sub-second parts add up to exactly one second, `Duration::new(sec,
1_000_000_000)` carries it itself, and that panics when `sec` is already
`u64::MAX`.
Example input: `"18446744073709551615s 500ms 500ms"`.
The bug is in 2.3.0 (pinned) and 2.4.0 (latest), so upgrading humantime doesn't
fix it.

Every caller is reachable from user input:
`jp_config::types::duration::DurationUnit::parse` (all `*_secs` / `*_ms`
settings and Ollama's `keep_alive_secs`), `style.typewriter.*`,
`assistant.request.cache`, the compaction `keep_first` / `keep_last` bounds, `jp
query --tmp`, the turn-selection and time parsers in `jp_cli`, and serve-chat's
`conversation_ttl` and `checkout.pull_interval`.

When replacing humantime, add a regression test that this input (and the same
overflow through whatever jiff parser replaces it) returns an error instead of
panicking.

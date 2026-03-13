# AgentOps

Personal observability CLI for Claude Code sessions. Rust, single binary, local-first.

## Build

```
cargo build
cargo run -- --help
```

## Project structure

```
src/
  main.rs           CLI entrypoint (clap)
  cli/              Command handlers: live, sessions, inspect
  ingest/           Hook ingestion from stdin
  models/           Domain types: Event, Session
  store/            SQLite storage layer
```

## Architecture decisions

- **No traits for the store.** One implementation (SQLite), no abstraction layer. Add a trait only if a second backend is needed.
- **Hybrid ingestion.** `agentops ingest --hook-type <type>` reads one JSON event from stdin, writes to SQLite, exits. No daemon. `live` polls the store.
- **Sessions are upserted from events.** `SessionStart` creates the row, `SessionEnd` marks it finished, other events ensure the row exists.
- **No token analytics yet.** We track event counts and tool call counts. Token data depends on what Claude Code hooks actually provide.

## Conventions

- Keep dependencies minimal. Justify new crates.
- No placeholder traits or interfaces — add abstraction when there's a second use case.
- Prefer `anyhow` for errors. No custom error types unless a caller needs to match on variants.
- Store timestamps as RFC 3339 strings in SQLite.
- `agentops ingest` must be fast — it runs in the hot path of every Claude Code hook invocation.

## Storage

- SQLite database: `~/.agentops/data.db`
- Debug payload log: `~/.agentops/hook-debug.log` (always-on during early development)

## Testing

```
# Ingest a test event
echo '{"session_id":"test-1","cwd":"/tmp/repo","tool_name":"Read"}' | cargo run -- ingest --hook-type PreToolUse

# List sessions
cargo run -- sessions

# Inspect a session (supports prefix matching)
cargo run -- inspect test-1
```

## Phase 1 scope

Only build what's in Phase 1 of README.md:
- `agentops live` — poll + redraw active sessions
- `agentops sessions` — list all sessions
- `agentops inspect <session>` — session detail + event timeline
- `agentops ingest --hook-type <type>` — hook event ingestion from stdin

Do not build: `top`, `waste-report`, org telemetry, dashboards, cost analytics.

# AgentOps

Personal observability CLI and terminal dashboard for Claude Code sessions. Rust, single binary, local-first.

## Build

```
cargo build
cargo run -- --help
```

## Project structure

```
src/
  main.rs           CLI entrypoint (clap), 6 subcommands
  analysis/         Deterministic recommendation engine and snippet definitions
  fmt.rs            Shared formatting: tokens(), duration(), ellipsize(), cost()
  turns.rs          Turn model, extract_turns(), current_turn(), Signal enum, phase()
  transcript.rs     Transcript JSONL analysis: per-turn token attribution, aggregate usage
  pricing.rs        Estimated cost from ~/.agentops/pricing.json (user-editable, not hardcoded)
  cli/              Command handlers: live, sessions, inspect, summary
  ingest/           Hook ingestion from stdin
  models/           Domain types: Event, Session
  store/            SQLite storage layer
  tui/              Ratatui dashboard: state, rendering, event loop
```

## Architecture decisions

- **No traits for the store.** One implementation (SQLite), no abstraction layer. Add a trait only if a second backend is needed.
- **Hybrid ingestion.** `agentops ingest --hook-type <type>` reads one JSON event from stdin, writes to SQLite, exits. No daemon. `live` polls the store.
- **Sessions are upserted from events.** `SessionStart` creates the row, `SessionEnd` marks it finished, other events ensure the row exists.
- **Turn model.** A turn = `UserPromptSubmit` → [tool calls] → `Stop`. Turns track tool counts, bash commands, files touched, and signals (heuristics like bash-heavy, edit-heavy, read-only, repeated bash).
- **Transcript-based token reporting.** Token data comes from Claude Code's transcript JSONL files, parsed at query time (not during ingestion). Deduplicates streaming chunks by `message.id`. Reports input, output, cache creation, and cache read tokens.
- **Per-turn token attribution.** Transcript assistant messages are grouped between real user prompts (text blocks, not tool results) to compute per-turn usage. When transcript has more turns than hooks (pre-hook activity, compaction boundaries), later transcript turns are aligned to hook turns.
- **Estimated cost from config file.** Pricing profiles live in `~/.agentops/pricing.json` (auto-created with defaults on first use). Model names from transcripts are matched by substring against profile patterns. No hardcoded prices in code — edit the JSON for new models or custom rates.
- **Shared report model.** `cli::summary::build_report()` is the main analysis entrypoint. Both text summary modes and the TUI consume the same `SummaryReport`.
- **Deterministic recommendations first.** Cost drivers and recommendations are computed from local data. Optional AI notes are enrichment only and must never be the core report logic.
- **Mode separation matters.** `summary` is compact, `summary --explain` is detailed, `summary --emit-claude-md` is snippet-only, and `tui` is the interactive exploration surface.
- **tool_call_count counts PreToolUse only**, not Pre+Post pairs.

## Conventions

- Keep dependencies minimal. Justify new crates.
- No placeholder traits or interfaces — add abstraction when there's a second use case.
- Prefer `anyhow` for errors. No custom error types unless a caller needs to match on variants.
- Store timestamps as RFC 3339 strings in SQLite.
- `agentops ingest` must be fast — it runs in the hot path of every Claude Code hook invocation.

## Storage

- SQLite database: `~/.agentops/data.db`
- Debug payload log: `~/.agentops/hook-debug.log` (always-on during early development)

## Hook wiring

Configured in `~/.claude/settings.json` under the `hooks` key. Each of the 7 event types (SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PreCompact, Stop, SessionEnd) maps to an async command that pipes JSON to `agentops ingest --hook-type <type>`.

## Testing

```
# Ingest a test event
echo '{"session_id":"test-1","cwd":"/tmp/repo","tool_name":"Read"}' | cargo run -- ingest --hook-type PreToolUse

# List sessions
cargo run -- sessions

# Inspect a session (supports prefix matching, --raw for event timeline)
cargo run -- inspect test-1
cargo run -- inspect test-1 --raw

# Live monitor (--raw for hook event stream instead of turn view)
cargo run -- live
cargo run -- live --raw

# Aggregate summary with token totals
cargo run -- summary
cargo run -- summary --explain
cargo run -- summary --emit-claude-md

# Interactive dashboard
cargo run -- tui
```

## Phase 1 scope (complete)

- `agentops ingest --hook-type <type>` — hook event ingestion from stdin
- `agentops live [--raw]` — turn-based live monitor (default) or raw hook event stream
- `agentops sessions` — tabular session list
- `agentops inspect <session> [--raw|--json]` — turn-based session detail with signals (default), raw event timeline, or JSON
- `agentops summary [--json|--explain|--emit-claude-md|--since|--today|--week|--month]` — compact report, detailed report, snippet-only output, or structured JSON
- `agentops tui [--since|--today|--week|--month]` — dashboard view over the same report model

## UX direction

Default views should be insight-oriented, not raw-event-oriented.

- Prefer turn summaries over raw hook dumps
- Prefer “what happened?” over “which hooks fired?”
- Keep raw views behind `--raw`
- Surface useful signals, concentration, and concrete next actions
- In the TUI, prioritize hotspots and recommendations over exhaustive log browsing

## Performance rule

Keep `agentops ingest` extremely lightweight.
Any heavier analysis (transcript parsing, token aggregation, turn summarization, estimated cost, recommendations, dashboard data prep) should happen at query time.

## Privacy/default capture

Do not extract or surface full user prompts or assistant responses by default.
Prefer metadata-first observability.

## Current reporting contract

- `summary` should stay glanceable in a terminal.
- `summary --explain` is where detailed concentration metrics, cost drivers, full recommendations, and optional AI notes belong.
- `summary --emit-claude-md` must emit only triggered snippets, ordered by priority, without the rest of the report.
- The TUI should reuse report data, not fork analysis logic.

## Do not build yet

- org/team telemetry
- SaaS/backend features
- official billing analytics
- prompt capture by default
- a second storage backend unless SQLite becomes a real constraint

Estimated costs are labeled as estimates sourced from `~/.agentops/pricing.json`, not official billing.

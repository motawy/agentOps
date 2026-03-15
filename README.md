# AgentOps

### Personal Observability for Claude Code Sessions

## Overview

AgentOps is a lightweight CLI and terminal dashboard that provides **live observability and cost intelligence for Claude Code sessions**.

Claude Code already exposes useful signals (hooks, session lifecycle events, tool calls, compaction events, etc.), but these are currently **hard to inspect in real time or analyze after the session ends**.

AgentOps collects those signals locally and turns them into actionable insights for individual developers.

The goal of Phase 1 is **not organization-wide monitoring**, but **personal visibility**:

* What is my agent doing right now?
* Which session is consuming the most tokens?
* Where is token spend concentrated?
* What action should I take to reduce waste?

AgentOps answers these questions without modifying Claude Code or requiring enterprise access.

---

# Problem

Developers using Claude Code heavily face several issues:

### 1. Lack of visibility during execution

While Claude Code can show some activity (for example expanding steps in the UI), developers often see the agent sitting idle and cannot easily determine:

* whether it is reading files
* executing tools
* running shell commands
* waiting for context compaction
* stuck in a loop

### 2. Token usage is hard to attribute

Developers typically only see:

* session-level `/cost`
* vague awareness of token usage

But they cannot easily answer:

* which **task** consumed the most tokens
* which **session** was the most expensive
* which **repos** cause the largest context loads

### 3. No personal analytics

Teams may have enterprise-level reporting, but individual developers usually lack:

* session history
* token leaderboard
* long-term usage insights

---

# Goal

Provide **local, developer-focused observability** for Claude Code sessions.

AgentOps should:

* capture session events
* show live activity
* attribute token usage
* store historical session metadata
* surface waste patterns

All **locally**, without requiring enterprise telemetry access.

---

# Design Principles

### 1. Local-first

All data stays on the developer machine.

No prompts or code are uploaded anywhere.

### 2. Metadata-first

AgentOps primarily tracks:

* timing
* tool names
* token counts
* session boundaries
* file paths

Prompt bodies are optional.

### 3. Minimal friction

AgentOps should run alongside Claude Code without changing the developer workflow.

### 4. Fast and lightweight

Written in **Rust** as a single binary with near-zero runtime overhead.

---

# Core Concept

Claude Code emits structured events via **hooks**.

AgentOps listens to these events and converts them into an **event stream** that can be inspected in real time or queried later.

Hook event types:

```
SessionStart
UserPromptSubmit
PreToolUse
PostToolUse
PreCompact
Stop
SessionEnd
```

These events are stored locally and correlated by `session_id`.

---

# Phase 1 Features (Personal Developer Tool)

## 1. Hook Event Ingestion

AgentOps captures Claude Code hook events via stdin. Each invocation reads one JSON payload, writes to SQLite, and exits. Runs in the hot path of every hook — must be fast.

```
echo '{"session_id":"abc123","cwd":"/repo",...}' | agentops ingest --hook-type PreToolUse
```

Supports all 7 hook event types: `SessionStart`, `UserPromptSubmit`, `PreToolUse`, `PostToolUse`, `PreCompact`, `Stop`, `SessionEnd`.

---

## 2. Live Session Monitor

Watch what the agent is doing in real time. Default view is turn-based, showing the current turn number, phase (thinking/editing/running commands/exploring), elapsed time, tool summary, and signals.

```
agentops live
agentops live --raw   # raw hook event stream
```

Runs in a **side terminal**, polls every 2 seconds.

---

## 3. Session List

Show all recent Claude Code sessions.

```
agentops sessions
```

Tabular output with session ID, repo, status, event count, and tool call count.

---

## 4. Session Detail

Inspect one specific session. Default view shows session metadata, token totals (from transcript), activity summary across turns with tool breakdowns, signals, and bash commands. Supports prefix matching with ambiguity handling.

```
agentops inspect abc123
agentops inspect abc123 --raw   # full event timeline
```

---

## 5. Aggregate Summary

Cross-session stats and optimization reporting built from a shared report model.

```
agentops summary                    # compact, glanceable report
agentops summary --explain          # detailed optimization report
agentops summary --emit-claude-md   # triggered snippets only
agentops summary --json             # structured output
agentops summary --week             # time-filtered window
```

Default `summary` stays compact: headline metrics, top tools/repos, biggest sessions, key findings, and compact recommendations.

`summary --explain` adds:

* cost concentration metrics
* observed patterns
* ranked cost drivers
* full recommendation blocks
* optional AI notes when available

`summary --emit-claude-md` is snippet-only output for copy-pasting the triggered rules into `CLAUDE.md`.

---

## 6. Interactive Dashboard

Terminal dashboard for exploring hotspots, session details, and triggered recommendations without reading a long text report.

```
agentops tui
agentops tui --week
```

Current dashboard layout:

* header + metric cards
* left: cost signals + hotspots list
* right: selected hotspot details
* bottom: action center + selected recommendation

Controls:

* `j` / `k` or arrows — move selection
* `Tab` — switch interactive pane
* `f` — cycle hotspot filter
* `s` — cycle sort mode
* `q` — quit

---

## 7. Turn Model & Signals

Events are grouped into turns (UserPromptSubmit → tool calls → Stop). Each turn tracks tool counts, bash commands, and files touched.

Signal heuristics flag notable patterns:
* **bash-heavy** — 4+ Bash calls in a turn
* **edit-heavy** — 4+ Edit calls in a turn
* **read-only** — 3+ Reads with 0 Edits
* **repeated bash** — same command 3+ times in a turn

---

## 8. Token Reporting

Token data comes from Claude Code's transcript JSONL files, parsed at query time. Reports input tokens, output tokens, cache creation tokens, and cache read tokens. Also extracts the model name.

Per-turn token attribution groups all assistant messages between real user prompts in the transcript. When the transcript has more turns than hook events (common when hooks were wired mid-session), earlier transcript turns are skipped to align with hook data.

---

## 9. Estimated Cost

Session and per-turn estimated costs are computed from token usage and a user-editable pricing config at `~/.agentops/pricing.json`. Created with defaults on first run. Model names from transcripts are matched by substring against profile patterns.

```json
{
  "profiles": [
    { "match": "opus", "name": "Claude Opus", "input": 15.0, "output": 75.0, "cache_write": 18.75, "cache_read": 1.5 },
    { "match": "sonnet", "name": "Claude Sonnet", "input": 3.0, "output": 15.0, "cache_write": 3.75, "cache_read": 0.3 }
  ],
  "default_profile": "sonnet"
}
```

Rates are per million tokens in USD. New model? Edit the JSON — no code changes needed.

**These are estimates, not official billing.** Enterprise contracts, volume discounts, and internal billing may differ.

---

# Architecture

## Hook Wiring

Configure in `~/.claude/settings.json` under the `hooks` key. Each event type maps to an async command:

```json
{
  "hooks": {
    "PreToolUse": [{ "hooks": [{ "type": "command", "command": "/path/to/agentops ingest --hook-type PreToolUse", "async": true }] }],
    "PostToolUse": [{ "hooks": [{ "type": "command", "command": "/path/to/agentops ingest --hook-type PostToolUse", "async": true }] }]
  }
}
```

Wire all 7 event types: SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PreCompact, Stop, SessionEnd.

---

## Event Ingestion

AgentOps reads hook JSON from stdin, writes an event to SQLite, upserts the session row, and exits. Each hook payload includes `session_id`, `cwd`, `hook_event_name`, `permission_mode`, and `transcript_path`. Tool hooks add `tool_name`, `tool_use_id`, `tool_input`.

---

## Local Storage

SQLite database at `~/.agentops/data.db`. Two tables: `events` and `sessions`. Debug payload log at `~/.agentops/hook-debug.log` (always-on during early development).

---

## CLI Layer

```
agentops ingest --hook-type <type>   # hook event ingestion from stdin
agentops live [--raw]                # live session monitor
agentops sessions                    # session list
agentops inspect <session> [--raw]   # session detail
agentops summary [flags]             # compact or detailed reporting
agentops tui [time-filter flags]     # interactive dashboard
```

---

# Phase 1 Milestone

## Phase 1 Status: Complete

All deliverables shipped plus extras:

1. Hook event ingestion (all 7 event types)
2. Local event store (SQLite)
3. Live session monitor (turn-based with phase detection)
4. Session list (tabular)
5. Session inspect (turn-based with signals)
6. Aggregate summary with token totals (bonus)
7. Transcript-based token reporting (bonus)
8. Turn model with signal detection (bonus)
9. Estimated session cost from pricing config
10. Per-turn token attribution and cost
11. Deterministic recommendation engine with `CLAUDE.md` snippets
12. Interactive TUI dashboard for hotspots and actions

---

## Non-goals (Phase 1)

* `agentops top` (token leaderboard)
* `agentops waste-report` (waste heuristics)
* organization-wide telemetry
* multi-user aggregation
* SaaS backend
* full prompt capture
* Claude Code modification

---

# Future Phases

## Phase 2

Deeper optimization workflows

* richer action tracking
* session handoff analysis
* better snippet generation and review workflows

## Phase 3

Team observability

* aggregated dashboards
* shared metrics
* cost governance

## Phase 4

Agent debugging

* replay sessions
* diff agent behavior
* performance insights

---

# Why Rust

Rust is ideal for this tool because it provides:

* fast event ingestion
* low overhead background process
* easy single binary distribution
* safe concurrency for event streaming
* strong TUI ecosystem

---

# Vision

Claude Code is becoming an **autonomous development environment**.

AgentOps provides the missing layer:

**observability for AI-driven development workflows.**

# AgentOps (Phase 1)

### Personal Observability for Claude Code Sessions

## Overview

AgentOps is a lightweight CLI tool that provides **live observability and cost intelligence for Claude Code sessions**.

Claude Code already exposes useful signals (hooks, session lifecycle events, tool calls, compaction events, etc.), but these are currently **hard to inspect in real time or analyze after the session ends**.

AgentOps collects those signals locally and turns them into actionable insights for individual developers.

The goal of Phase 1 is **not organization-wide monitoring**, but **personal visibility**:

* What is my agent doing right now?
* Which session is consuming the most tokens?
* Which tasks are the biggest token sinks?
* Why did a session suddenly spike in cost?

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

Example events:

```
session.started
prompt.submitted
tool.started
tool.finished
shell.started
shell.finished
compact.triggered
session.finished
```

These events are stored locally and correlated by `session_id`.

---

# Phase 1 Features (Personal Developer Tool)

## 1. Live Session Monitor

Watch what the agent is doing in real time.

Example:

```
agentops live
```

Output:

```
Session: abc123
Repo: payments-service
Status: running

Last actions:
[09:41:12] prompt submitted
[09:41:14] tool: Atlassian MCP started
[09:41:15] tool: Atlassian MCP finished
[09:41:17] read internal/billing/service.go
[09:41:22] wrote internal/billing/plan.md
[09:41:29] shell: go test ./...
```

This can run in a **side terminal**.

---

## 2. Session List

Show all recent Claude Code sessions.

```
agentops sessions
```

Example output:

```
ID        Repo              Duration    Tokens
abc123    payments-service  14m         210k
def456    identity-api      6m          95k
ghi789    monorepo          52m         1.4M
```

---

## 3. Token Leaderboard

Find the most expensive sessions.

```
agentops top
```

Example:

```
Top token sessions this month

1. billing investigation
   tokens: 1.4M

2. PFS-9432 implementation plan
   tokens: 870k

3. auth refactor
   tokens: 510k
```

---

## 4. Session Detail

Inspect one specific session.

```
agentops inspect abc123
```

Output:

```
Session: abc123
Repo: payments-service
Duration: 14m

Tokens: 210k
Tool calls: 12
Shell commands: 3
Files written: 5

Timeline:
09:41:12 prompt submitted
09:41:14 tool: Atlassian MCP
09:41:22 file edit: billing/service.go
09:41:29 shell: go test
```

---

## 5. Waste Indicators

Basic heuristics to detect inefficient sessions.

Examples:

* repeated compaction events
* long idle periods
* repeated file scanning
* excessive token bursts

Example command:

```
agentops waste-report
```

Output:

```
Session abc123
Repeated compaction: 4 times

Session ghi789
High context load: 3.2M tokens read
```

---

# Architecture

## Event Ingestion

AgentOps listens to Claude Code hooks.

Possible events:

* `SessionStart`
* `UserPromptSubmit`
* `PreToolUse`
* `PostToolUse`
* `PreCompact`
* `Stop`
* `SessionEnd`

These events are converted into internal event objects.

---

## Local Storage

Simple embedded store.

Options:

* SQLite
* DuckDB
* embedded log store

Data stored:

```
sessions
events
token_usage
tool_calls
```

---

## CLI Layer

Rust CLI provides:

```
agentops live
agentops sessions
agentops inspect
agentops top
agentops waste-report
```

---

# Phase 1 Milestone

## Milestone Goal

A working local CLI that:

1. captures Claude Code hook events
2. stores session metadata
3. displays live session activity
4. shows basic token usage reports

---

## Deliverables

### CLI binary

Commands:

```
agentops live
agentops sessions
agentops inspect <session>
```

### Event ingestion

AgentOps reads hook payloads and converts them into events.

### Local event store

Sessions and events persisted locally.

### Live TUI

Terminal UI showing:

* active session
* last tool call
* recent actions

---

## Non-goals (Phase 1)

* organization-wide telemetry
* dashboards
* multi-user aggregation
* SaaS backend
* full prompt capture
* Claude Code modification

---

# Future Phases

## Phase 2

Cost analytics

* token burn rate
* repo cost attribution
* task classification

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

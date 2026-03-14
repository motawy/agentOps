# TUI Dashboard Redesign

Comprehensive redesign of the `agentops tui` dashboard from a multi-panel grid layout to a Hub & Spoke model optimized for glanceability.

## Problem

The current TUI crams six competing sections onto one screen (cost signals, hotspots list, selected hotspot detail, findings strip, recommendations list, selected action detail). None of them land because they're all fighting for attention. Additionally, four bugs degrade the experience:

1. **Meter bars rescale on scroll** — `max_tokens` is computed from the visible window, not the full filtered list, causing bars to jump as you scroll past large sessions.
2. **Expensive flag hidden** — the `E` badge only appears when no other flags are set (`if flags.expensive && parts.is_empty()`), making expensive sessions invisible when they also have behavioral flags.
3. **Detail text truncated** — recommendation why/action text is clipped at 40 chars mid-sentence via `clip_right(value, 40)`.
4. **Cost signals panel overflow** — 4 lines of content in a 3-line inner area; the "Next" driver line is always cut off.

## Design Principles

- **Glanceability first** — open the TUI, know the story in 2 seconds: what happened, what cost the most, what to change.
- **Narrative flow** — information progresses top→bottom: headline → hotspots → actions.
- **Hub & Spoke navigation** — clean overview as the hub, full-screen detail views on demand.
- **Verify the evidence** — recommendations are cross-session patterns; detail views must show which sessions contributed.

## Architecture: Hub & Spoke

Three views, one active at a time:

```
                    ┌─────────────────────┐
                    │      Overview        │
                    │                      │
                    │  [Hotspots section]  │◄── Tab toggles active section
                    │  [Recommends section]│
                    └──────┬──────┬───────┘
                           │      │
                  Enter on │      │ Enter on
                  hotspot  │      │ recommendation
                           ▼      ▼
              ┌────────────┐      ┌─────────────────┐
              │  Session    │      │ Recommendation   │
              │  Detail     │      │ Detail           │
              └────────────┘      └─────────────────┘
                    │                     │
                    └──── Esc returns ────┘
                       (selection preserved)
```

## View 1: Overview

Three horizontal bands, full terminal width, vertical flow:

### Band 1: Headline Metrics Strip

Single row of key metrics. No borders or boxes — clean inline presentation.

```
agentops  all sessions · 33 tracked              filter:all · sort:tokens · ? help

SESSIONS   TOKENS    EST. COST    TOP 3         MAIN DRIVER
33         41.0M     $99.50       93% of spend  Context-heavy sessions
```

Fields: session count, total tokens, estimated cost, top-3 concentration %, primary cost driver title. Main driver comes from `SummaryReport.cost_drivers.first()`, with fallback text "No dominant driver" if empty.

### Band 2: Hotspots Table

Full-width single-line rows with column headers. Each session is one row (not two like current).

```
  #  SESSION   COST     TOKENS  CACHE  FLAGS             ▐bar▐
▌ 1  10a8de4d  $31.78   14.5M    97%  [CTX] [LOOP]      ████████████████████████
  2  4a7ede4d  $31.03   12.0M    96%  [CTX] [READ]      ████████████████████
  3  f04f00f1  $28.13   11.6M    96%  [CTX] [BASH]      ███████████████████
  4  06126436   $7.95    2.5M    95%  [CTX]              ████
  5  de33ed1c   $0.03   29.4k     0%  -                  ▏
                              ↓ 27 more sessions
```

**Session flag to badge mapping:**

| Flag | Badge | Color |
|------|-------|-------|
| `context_heavy` | `[CTX]` | ALERT (red) |
| `read_heavy` | `[READ]` | CAUTION (yellow) |
| `bash_heavy` | `[BASH]` | BASH (blue) |
| `repeated_loop` | `[LOOP]` | LOOP (magenta) |
| `expensive` | `[EXP]` | WARNING (light yellow) |

All applicable flags are shown. If no flags are set, display `-`.

Key changes from current:
- **Column headers** — table structure instead of ad-hoc formatting.
- **Single-line rows** — flags rendered as inline pill badges. Doubles visible sessions.
- **Stable bars** — `max_tokens` computed from all `visible_sessions`, not the window.
- **"↓ N more" indicator** — shows position in the list.
- **All flags shown** — expensive flag no longer suppressed when other flags are present.
- Section header shows `sorted by X · Enter to inspect`.

### Band 3: Recommendations

Recommendations listed with evidence visible inline.

```
RECOMMENDATIONS · Enter to inspect evidence

[HIGH] Session handoff protocol
       6/33 sessions were context-heavy, accounting for 99% of total tokens
[MED]  Working-set protocol
       3 read-heavy turns consumed 6.4M total; largest was 4a7ede4d#4
[MED]  Command rerun protocol
       Repeated-command turns consumed 3.9M across 3 sessions
```

Each recommendation shows priority badge, snippet title, and evidence text. Two lines per recommendation. `Enter` opens the full detail view.

### Footer

```
  j/k move   Enter inspect   Tab section   f filter   s sort   q quit
```

## View 2: Session Detail

Full-screen view shown when pressing `Enter` on a hotspot. Breadcrumb header for context.

### Layout

```
Overview › Session 10a8de4d · /Users/mido/Desktop/...         Esc to return
─────────────────────────────────────────────────────────────────────────────
TOKENS    EST. COST    CACHE READ       TURNS    FLAGS
14.5M     $31.78       97% ████████████  14      [CTX] [LOOP]
─────────────────────────────────────────────────────────────────────────────

Turn timeline                          │ Tool distribution
                                       │
TURN  TOKENS  ▐bar▐          SIGNALS   │ Bash   25  ████████████████████
 #1    245k   ██              -        │ Edit   22  ██████████████████
 #2    310k   ██▌             -        │ Read   14  ███████████
 #3    890k   ███████        [CTX]     │ Write   6  █████
 #4    420k   ███▌           [READ]    │ Glob    3  ██
 #5    1.1M   █████████      [CTX]     │
▌#10   3.6M   ████████████   [CTX][BASH][EDIT]  ◄── largest turn highlighted
 #11   920k   ███████▌        -        │ Why it matters
                                       │
↓ 3 more turns                         │ Context reload dominates this
                                       │ session. 97% of input tokens come
                                       │ from cache. Turn #10 was the most
                                       │ expensive at 3.6M tokens.
                                       │
                                       │ Related recommendation
                                       │ [HIGH] Session handoff protocol
─────────────────────────────────────────────────────────────────────────────
  j/k scroll turns   Esc back to overview   q quit
```

Two-column layout:
- **Left:** Turn timeline — per-turn tokens, proportional bars, signal badges. Largest turn highlighted with a left border accent. Scrollable with j/k.
- **Right:** Tool distribution bars, "Why it matters" narrative (generated from session flags), and linked recommendation if one applies.

### Data sources

- Turn data: filter `report.turns` where `session_id` matches, then sort by `turn_number` ascending for timeline display. The global `report.turns` is sorted by tokens descending — the session detail must re-sort.
- Tool data: `session.top_tools`.
- "Why it matters": generated from `session.flags` using the same logic as current `why_session_line` and `structured_why_detail`.
- Turn signal badges: use the existing `signal_badges()` substring matching logic (`"context-heavy"` → `[CTX]`, `"bash-heavy"` → `[BASH]`, `"read-heavy"` → `[READ]`, `"repeated"` → `[LOOP]`, `"expensive"` → `[EXP]`, `"edit-heavy"` → `[EDIT]`). Unknown signals are clipped and shown in muted text.
- Related recommendation: match by checking if this session's flags align with any triggered recommendation's pattern (context_heavy → SessionCompaction, read_heavy → ExplorationControl, repeated_loop → CommandLoopControl). If a session's primary flags (e.g. `bash_heavy`) have no matching recommendation, the "Related recommendation" section is omitted.

## View 3: Recommendation Detail

Full-screen view shown when pressing `Enter` on a recommendation. Shows the cross-session evidence.

### Layout

```
Overview › Session handoff protocol                           Esc to return
─────────────────────────────────────────────────────────────────────────────
[HIGH PRIORITY]  Session handoff protocol
Triggered because expensive turns were dominated by cached context.
─────────────────────────────────────────────────────────────────────────────

Evidence                               │ Action
                                       │
Problem:                               │ Start a fresh session after major
Long-running sessions carry too much   │ phase changes or large context
accumulated context, so each new turn  │ growth.
reloads expensive cached state.        │
                                       │ CLAUDE.md snippet
Impact:                                │ ┌──────────────────────────────┐
This was the main cost driver: 3 of    │ │ ## Session handoff protocol  │
4 expensive turns were context-heavy.  │ │                              │
                                       │ │ When context becomes large   │
Contributing sessions                  │ │ or the task changes phase:   │
                                       │ │                              │
SESSION   COST    TOKENS  CACHE        │ │ Create a compact handoff     │
10a8de4d  $31.78  14.5M    97%        │ │ summary containing:          │
4a7ede4d  $31.03  12.0M    96%        │ │ - task goal                  │
f04f00f1  $28.13  11.6M    96%        │ │ - files inspected or changed │
06126436   $7.95   2.5M    95%        │ │ - current hypothesis         │
a91bc3f2   $0.32   180k    88%        │ │ - unresolved issue           │
7c4e02d9   $0.18    95k    82%        │ │ - next step                  │
                                       │ └──────────────────────────────┘
6/33 sessions matched this pattern     │
                                       │     Press y to copy snippet
─────────────────────────────────────────────────────────────────────────────
  j/k scroll   y copy snippet   Esc back to overview   q quit
```

Two-column layout:
- **Left:** Problem statement, impact assessment, and contributing sessions table (sessions matching the recommendation's pattern, sorted by tokens descending). Scrollable with j/k when content overflows.
- **Right:** Action text and full CLAUDE.md snippet in a bordered code block. `y` copies the snippet to clipboard.

### Contributing sessions logic

Each `RecommendationKind` maps to a session flag:
- `SessionCompaction` → `flags.context_heavy`
- `ExplorationControl` → `flags.read_heavy`
- `CommandLoopControl` → `flags.repeated_loop`

Filter `report.sessions` by the matching flag, sort by `total_tokens` descending.

Note: contributing sessions are an approximate superset. Every session with the matching flag is shown, even if not all contributed to the trigger threshold. For example, `ExplorationControl` triggers on `expensive_read_heavy >= 2` (counting expensive read-heavy turns), but the contributing sessions table shows all sessions with `flags.read_heavy`, which may include sessions without expensive turns. This is intentional — the table shows the full scope of the pattern, not just the trigger subset.

### Cross-navigation

Pressing `Enter` on a contributing session in the Recommendation Detail view is a no-op in the initial implementation. Future enhancement could navigate to Session Detail with a back-stack (`Esc` → Recommendation Detail → `Esc` → Overview), but this adds navigation complexity. Defer until user feedback confirms the need.

## State Model

### Current

```rust
enum ActivePane { Hotspots, Recommendations }

struct AppState {
    report: SummaryReport,
    active_pane: ActivePane,
    filter: SessionFilter,
    sort: SessionSort,
    session_selection: usize,
    recommendation_selection: usize,
    visible_sessions: Vec<usize>,  // private, accessed via visible_sessions()
}
```

### New

```rust
enum View {
    Overview,
    SessionDetail(usize),         // index into visible_sessions
    RecommendationDetail(usize),  // index into report.recommendations
}

enum ActiveSection {
    Hotspots,
    Recommendations,
}

struct AppState {
    report: SummaryReport,
    view: View,
    active_section: ActiveSection,  // within Overview only
    filter: SessionFilter,
    sort: SessionSort,
    session_selection: usize,
    recommendation_selection: usize,
    visible_sessions: Vec<usize>,   // private, accessed via visible_sessions()
    turn_scroll_offset: usize,      // for scrolling turn list in session detail
    rec_scroll_offset: usize,       // for scrolling evidence in recommendation detail
}
```

### Key transitions

- `Enter` in Overview: `view` changes to `SessionDetail(session_selection)` or `RecommendationDetail(recommendation_selection)` depending on `active_section`. Resets `turn_scroll_offset` or `rec_scroll_offset` to 0.
- `Esc` in any detail view: `view` returns to `Overview`. Selection indices are preserved.
- `Tab` in Overview: toggles `active_section`.
- `j/k` in Overview: updates `session_selection` or `recommendation_selection` depending on `active_section`.
- `j/k` in SessionDetail: updates `turn_scroll_offset`.
- `j/k` in RecommendationDetail: updates `rec_scroll_offset`.
- `f/s` only work in Overview. When filter/sort changes, `session_selection` is clamped to bounds but may point to a different session. This is acceptable — the user is actively changing the view context.

## Keyboard Model

| Key | Overview | Detail view |
|-----|----------|-------------|
| `j/k` or `↑/↓` | Move selection in active section | Scroll turn list / evidence |
| `Tab` | Toggle section (Hotspots ↔ Recommendations) | — |
| `Enter` | Open detail view for selected item | — |
| `Esc` | — | Return to overview |
| `f` | Cycle filter | — |
| `s` | Cycle sort | — |
| `y` | — | Copy snippet (recommendation detail only) |
| `q` | Quit | Quit |

Removed: `h/l` pane jump (no split panes). Removed: `?` help overlay (deferred — add when user feedback confirms need).

## Bug Fixes

All four bugs are resolved by the redesign:

| Bug | Fix |
|-----|-----|
| Meter bars rescale on scroll | `max_tokens` computed from all `visible_sessions`, not window slice |
| Expensive flag hidden | Always show `[EXP]` badge when `flags.expensive` is true |
| Detail text truncated at 40 chars | Overview clips evidence for glance (acceptable); detail views show full text with wrapping |
| Cost signals panel overflow | Panel removed; main driver in headline strip, secondary drivers in detail views |

## Rendering Architecture

### File organization

Reorganize `render.rs` (1048 lines) into a module directory:

```
tui/render.rs  →  tui/render/mod.rs       dispatch by View
                  tui/render/overview.rs  headline + hotspots + recommendations
                  tui/render/session.rs   session detail view
                  tui/render/recommend.rs recommendation detail view
                  tui/render/shared.rs    meter(), badge_span(), pill badges, palette, clip_right()
```

### Render dispatch

```rust
pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    match state.view {
        View::Overview => overview::draw(frame, state),
        View::SessionDetail(idx) => session::draw(frame, state, idx),
        View::RecommendationDetail(idx) => recommend::draw(frame, state, idx),
    }
}
```

Each view function owns its full layout. No shared panel-splitting logic.

## Dependencies

Clipboard support requires adding the `arboard` crate. Justification: `y` to copy snippet is a core interaction in the recommendation detail view — it converts insight into action by putting the CLAUDE.md snippet on the clipboard. Fallback: if clipboard access fails (e.g. headless environment), print the snippet to stderr after the TUI exits and show a brief "Copied to clipboard failed — snippet printed to stderr" message.

## Filter note

The existing `SessionFilter` enum cycles through `All → ContextHeavy → ReadHeavy → RepeatedLoop → Expensive → All`. There is no `BashHeavy` filter despite `bash_heavy` existing as a session flag. This is an intentional omission — bash-heavy is a secondary signal, not a primary filter axis. If user feedback shows demand, the variant can be added later.

## Scope Boundaries

### In scope
- Redesigned overview with three-band layout
- Session detail view with turn timeline
- Recommendation detail view with contributing sessions and snippet
- All four bug fixes
- `y` to copy snippet to clipboard (with `arboard` crate)
- Refactored render.rs into modules

### Out of scope
- `?` help overlay (deferred)
- Cross-navigation from recommendation detail to session detail
- Search/filter by text
- Session comparison (side-by-side)
- Real-time data refresh
- New recommendation types
- `BashHeavy` filter variant
- Changes to the data model in `summary.rs` beyond what's needed for rendering

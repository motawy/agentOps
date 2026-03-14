# TUI Dashboard Redesign Implementation Plan

> **For agentic workers:** REQUIRED: Use superpowers:subagent-driven-development (if subagents available) or superpowers:executing-plans to implement this plan. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Redesign the agentops TUI from a multi-panel grid into a Hub & Spoke dashboard with a glanceable overview and full-screen detail views.

**Architecture:** Three views (Overview, Session Detail, Recommendation Detail) with `Enter`/`Esc` navigation between them. The overview uses a vertical three-band layout (headline → hotspots → recommendations). render.rs (1048 lines) is decomposed into a module directory with one file per view plus shared utilities.

**Tech Stack:** Rust, ratatui 0.29, crossterm 0.28, arboard (new — clipboard)

**Spec:** `docs/superpowers/specs/2026-03-14-tui-redesign-design.md`

---

## File Structure

### Files to create
- `src/tui/render/mod.rs` — View dispatch: match on `View` enum, delegate to view-specific modules
- `src/tui/render/overview.rs` — Overview rendering: header, headline strip, hotspots table, recommendations list, footer
- `src/tui/render/session.rs` — Session detail view: breadcrumb, summary strip, turn timeline, tool distribution, "why it matters"
- `src/tui/render/recommend.rs` — Recommendation detail view: breadcrumb, evidence, contributing sessions, snippet, clipboard
- `src/tui/render/shared.rs` — Shared utilities: `meter()`, `clip_right()`, `badge_span()`, `flag_badges()`, `signal_badges()`, `palette` module, label/style helpers

### Files to modify
- `src/tui/state.rs` — Replace `ActivePane` with `View` + `ActiveSection` enums, add scroll offsets, add `enter_detail()`/`exit_detail()` methods
- `src/tui/mod.rs` — Update key handling to dispatch by `View`, add `Enter`/`Esc`/`y` keys, remove `h`/`l` keys
- `Cargo.toml` — Add `arboard` dependency

### Files to delete
- `src/tui/render.rs` — Replaced by `src/tui/render/` module directory

---

## Chunk 1: State Model and Shared Rendering Utilities

### Task 1: Update state model

**Files:**
- Modify: `src/tui/state.rs`

This task replaces `ActivePane` with `View` + `ActiveSection`, adds scroll offsets, and adds navigation methods. The existing `SessionFilter`, `SessionSort`, `refresh_sessions()`, `selected_session()`, `selected_recommendation()`, and `visible_sessions()` logic is preserved.

- [ ] **Step 1: Replace `ActivePane` with `View` and `ActiveSection` enums**

Replace the `ActivePane` enum and its `next()` impl with two new enums. Update `AppState` struct fields.

```rust
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Overview,
    SessionDetail(usize),         // session_selection index at time of entry
    RecommendationDetail(usize),  // recommendation_selection index at time of entry
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveSection {
    Hotspots,
    Recommendations,
}

impl ActiveSection {
    pub(crate) fn toggle(self) -> Self {
        match self {
            Self::Hotspots => Self::Recommendations,
            Self::Recommendations => Self::Hotspots,
        }
    }
}
```

In `AppState`, replace `active_pane: ActivePane` with:

```rust
pub(crate) view: View,
pub(crate) active_section: ActiveSection,
pub(crate) turn_scroll_offset: usize,
pub(crate) rec_scroll_offset: usize,
```

Update `AppState::new()` to initialize `view: View::Overview`, `active_section: ActiveSection::Hotspots`, both scroll offsets to `0`.

- [ ] **Step 2: Update navigation methods**

Replace `next_pane()` with `toggle_section()`:

```rust
pub(crate) fn toggle_section(&mut self) {
    self.active_section = self.active_section.toggle();
}
```

Update `next()` and `previous()` to use `self.active_section` instead of `self.active_pane`:

```rust
pub(crate) fn next(&mut self) {
    match self.active_section {
        ActiveSection::Recommendations => { /* same logic */ }
        ActiveSection::Hotspots => { /* same logic */ }
    }
}
```

Same pattern for `previous()`.

- [ ] **Step 3: Add detail view entry/exit methods**

```rust
pub(crate) fn enter_detail(&mut self) {
    match self.active_section {
        ActiveSection::Hotspots => {
            if self.selected_session().is_some() {
                self.turn_scroll_offset = 0;
                self.view = View::SessionDetail(self.session_selection);
            }
        }
        ActiveSection::Recommendations => {
            if self.selected_recommendation().is_some() {
                self.rec_scroll_offset = 0;
                self.view = View::RecommendationDetail(self.recommendation_selection);
            }
        }
    }
}

pub(crate) fn exit_detail(&mut self) {
    self.view = View::Overview;
}
```

- [ ] **Step 4: Add helper to get turns for a session**

This is needed by the session detail view. Filters `report.turns` by session ID and sorts by turn number ascending.

```rust
pub(crate) fn selected_session_at(&self, selection_idx: usize) -> Option<&crate::cli::summary::SessionAnalysis> {
    let idx = *self.visible_sessions.get(selection_idx)?;
    self.report.sessions.get(idx)
}

pub(crate) fn session_turns(&self, session_idx: usize) -> Vec<&crate::cli::summary::TurnAnalysis> {
    let Some(real_idx) = self.visible_sessions.get(session_idx) else {
        return Vec::new();
    };
    let Some(session) = self.report.sessions.get(*real_idx) else {
        return Vec::new();
    };
    let mut turns: Vec<_> = self.report.turns.iter()
        .filter(|t| t.session_id == session.session_id)
        .collect();
    turns.sort_by_key(|t| t.turn_number);
    turns
}
```

- [ ] **Step 5: Add helper to get contributing sessions for a recommendation**

```rust
pub(crate) fn contributing_sessions(&self, rec_idx: usize) -> Vec<&crate::cli::summary::SessionAnalysis> {
    use crate::analysis::recommendations::RecommendationKind;
    let Some(rec) = self.report.recommendations.get(rec_idx) else {
        return Vec::new();
    };
    let mut sessions: Vec<_> = self.report.sessions.iter()
        .filter(|s| match rec.kind {
            RecommendationKind::SessionCompaction => s.flags.context_heavy,
            RecommendationKind::ExplorationControl => s.flags.read_heavy,
            RecommendationKind::CommandLoopControl => s.flags.repeated_loop,
        })
        .collect();
    sessions.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
    sessions
}
```

- [ ] **Step 6: Add helper to find related recommendation for a session**

```rust
pub(crate) fn related_recommendation(&self, session_idx: usize) -> Option<&crate::analysis::recommendations::Recommendation> {
    use crate::analysis::recommendations::RecommendationKind;
    let real_idx = *self.visible_sessions.get(session_idx)?;
    let session = self.report.sessions.get(real_idx)?;
    self.report.recommendations.iter().find(|rec| match rec.kind {
        RecommendationKind::SessionCompaction => session.flags.context_heavy,
        RecommendationKind::ExplorationControl => session.flags.read_heavy,
        RecommendationKind::CommandLoopControl => session.flags.repeated_loop,
    })
}
```

- [ ] **Step 7: Add `max_visible_tokens()` helper**

This fixes the bar rescaling bug. Computes max from all visible sessions, not the window slice.

```rust
pub(crate) fn max_visible_tokens(&self) -> u64 {
    self.visible_sessions.iter()
        .filter_map(|idx| self.report.sessions.get(*idx))
        .map(|s| s.total_tokens)
        .max()
        .unwrap_or(0)
}
```

- [ ] **Step 8: Build and verify**

Run: `cargo build 2>&1`
Expected: Warnings about unused `View`, `ActiveSection`, and the new methods (render.rs still uses the old types). No errors.

- [ ] **Step 9: Commit**

```bash
git add src/tui/state.rs
git commit -m "refactor(tui): replace ActivePane with View + ActiveSection state model"
```

---

### Task 2: Extract shared rendering utilities

**Files:**
- Create: `src/tui/render/shared.rs`
- Create: `src/tui/render/mod.rs`

Extract all reusable rendering functions from the current `render.rs` into `shared.rs`, and create the dispatch module. The old `render.rs` is deleted in Step 3 and replaced by the `render/` module directory.

- [ ] **Step 1: Create the render module directory and `shared.rs`**

Create `src/tui/render/` directory. Create `shared.rs` with all shared utilities extracted from the current `render.rs`. These are the functions that will be used across multiple views:

```rust
// src/tui/render/shared.rs

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders};

use crate::analysis::recommendations::Priority;
use crate::cli::summary::SessionFlags;

// --- Palette ---

pub(crate) mod palette {
    use ratatui::style::Color;

    pub const ACCENT: Color = Color::Cyan;
    pub const ALERT: Color = Color::LightRed;
    pub const BASH: Color = Color::LightBlue;
    pub const BORDER: Color = Color::DarkGray;
    pub const CAUTION: Color = Color::Yellow;
    pub const DIM: Color = Color::Rgb(140, 140, 140);
    pub const LOOP: Color = Color::Magenta;
    pub const MUTED: Color = Color::Gray;
    pub const SECONDARY_TEXT: Color = Color::DarkGray;
    pub const SELECT_BG: Color = Color::Cyan;
    pub const SELECT_TEXT: Color = Color::Black;
    pub const SUBTLE_BORDER: Color = Color::Gray;
    pub const TEXT: Color = Color::White;
    pub const WARNING: Color = Color::LightYellow;
}

// --- Meter bar ---

pub(crate) fn meter(value: u64, max: u64, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    if max == 0 {
        return "░".repeat(width);
    }
    let filled = (((value as f64 / max as f64) * width as f64).round() as usize).min(width);
    let filled = if value == 0 {
        0
    } else {
        filled.max(2).min(width)
    };
    format!("{}{}", "█".repeat(filled), "░".repeat(width - filled))
}

// --- Text clipping ---

pub(crate) fn clip_right(value: &str, width: usize) -> String {
    let clipped: String = value.chars().take(width).collect();
    if clipped.is_empty() {
        "-".to_string()
    } else {
        clipped
    }
}

// --- Badge rendering ---

pub(crate) fn badge_span(label: &str, color: Color) -> Span<'static> {
    Span::styled(
        format!("[{label}]"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

/// Render session flags as a sequence of pill badge spans.
/// All applicable flags are shown (expensive is never suppressed).
pub(crate) fn flag_badges(flags: SessionFlags) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if flags.context_heavy {
        spans.push(badge_span("CTX", palette::ALERT));
        spans.push(Span::raw(" "));
    }
    if flags.read_heavy {
        spans.push(badge_span("READ", palette::CAUTION));
        spans.push(Span::raw(" "));
    }
    if flags.bash_heavy {
        spans.push(badge_span("BASH", palette::BASH));
        spans.push(Span::raw(" "));
    }
    if flags.repeated_loop {
        spans.push(badge_span("LOOP", palette::LOOP));
        spans.push(Span::raw(" "));
    }
    if flags.expensive {
        spans.push(badge_span("EXP", palette::WARNING));
        spans.push(Span::raw(" "));
    }
    if spans.is_empty() {
        spans.push(Span::styled("-", Style::default().fg(palette::MUTED)));
    } else {
        spans.pop(); // remove trailing space
    }
    spans
}

/// Render turn-level signal strings as badge spans.
/// Uses substring matching on the free-text signal strings.
pub(crate) fn signal_badges(signals: &[String]) -> Vec<Span<'static>> {
    if signals.is_empty() {
        return vec![Span::styled("-", Style::default().fg(palette::MUTED))];
    }
    let mut spans = Vec::new();
    for signal in signals.iter().take(4) {
        let (label, color) = if signal.contains("context-heavy") {
            ("CTX".to_string(), palette::ALERT)
        } else if signal.contains("read-heavy") {
            ("READ".to_string(), palette::CAUTION)
        } else if signal.contains("bash-heavy") {
            ("BASH".to_string(), palette::BASH)
        } else if signal.contains("repeated") {
            ("LOOP".to_string(), palette::LOOP)
        } else if signal.contains("expensive") {
            ("EXP".to_string(), palette::WARNING)
        } else if signal.contains("edit-heavy") {
            ("EDIT".to_string(), palette::ACCENT)
        } else {
            (clip_right(signal, 8), palette::SECONDARY_TEXT)
        };
        spans.push(badge_span(&label, color));
        spans.push(Span::raw(" "));
    }
    spans.pop();
    spans
}

pub(crate) fn priority_badge(priority: Priority) -> Span<'static> {
    match priority {
        Priority::High => badge_span("HIGH", palette::ALERT),
        Priority::Medium => badge_span("MED", palette::CAUTION),
    }
}

// --- Style helpers ---

pub(crate) fn label_style() -> Style {
    Style::default().fg(palette::MUTED)
}

pub(crate) fn primary_metric_style() -> Style {
    Style::default()
        .fg(palette::TEXT)
        .add_modifier(Modifier::BOLD)
}

pub(crate) fn cache_tone(cache_read_pct: u64) -> Color {
    if cache_read_pct >= 85 {
        palette::ALERT
    } else if cache_read_pct >= 60 {
        palette::CAUTION
    } else {
        palette::ACCENT
    }
}

// --- Section header ---

pub(crate) fn section_header(title: &str) -> Line<'static> {
    Line::from(Span::styled(
        title.to_uppercase(),
        Style::default()
            .fg(palette::MUTED)
            .add_modifier(Modifier::BOLD),
    ))
}

// --- Chip (inline label:value) ---

pub(crate) fn chip(label: &str, value: &str, color: Color) -> Span<'static> {
    Span::styled(
        format!("{label}:{value}"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

// --- Hotkey label ---

pub(crate) fn hotkey(value: &str) -> Span<'static> {
    Span::styled(
        value.to_string(),
        Style::default()
            .fg(palette::ACCENT)
            .add_modifier(Modifier::BOLD),
    )
}

// --- Truncation ---

pub(crate) fn truncate_lines(lines: Vec<Line<'static>>, max_lines: usize) -> Vec<Line<'static>> {
    if lines.len() <= max_lines {
        return lines;
    }
    if max_lines == 0 {
        return Vec::new();
    }
    let mut clipped = lines.into_iter().take(max_lines).collect::<Vec<_>>();
    if let Some(last) = clipped.last_mut() {
        *last = Line::from(Span::styled("...", Style::default().fg(palette::MUTED)));
    }
    clipped
}
```

- [ ] **Step 2: Create `render/mod.rs` with temporary passthrough**

For now, `mod.rs` just re-exports the old render module's `draw` function. This will be replaced in later tasks.

```rust
// src/tui/render/mod.rs

pub(crate) mod overview;
pub(crate) mod recommend;
pub(crate) mod session;
pub(crate) mod shared;

use ratatui::Frame;
use crate::tui::state::AppState;

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    // Temporary: will be replaced with View dispatch in Task 5
    overview::draw(frame, state);
}
```

Create empty placeholder files so the module compiles:

`src/tui/render/overview.rs`:
```rust
use ratatui::Frame;
use crate::tui::state::AppState;

pub(crate) fn draw(_frame: &mut Frame, _state: &AppState) {
    // TODO: implement in Task 3
}
```

`src/tui/render/session.rs`:
```rust
use ratatui::Frame;
use crate::tui::state::AppState;

pub(crate) fn draw(_frame: &mut Frame, _state: &AppState, _session_idx: usize) {
    // TODO: implement in Task 4
}
```

`src/tui/render/recommend.rs`:
```rust
use ratatui::Frame;
use crate::tui::state::AppState;

pub(crate) fn draw(_frame: &mut Frame, _state: &AppState, _rec_idx: usize) {
    // TODO: implement in Task 4
}
```

- [ ] **Step 3: Update `tui/mod.rs` module declaration**

Change `mod render;` to point at the new module directory. The compiler will find `render/mod.rs` automatically — no path change needed, just delete the old `render.rs` file and ensure the directory exists.

Actually: Rust's module resolution means `mod render;` will resolve to either `render.rs` OR `render/mod.rs`. Delete `src/tui/render.rs` and the compiler will find `src/tui/render/mod.rs`.

- [ ] **Step 4: Build and verify**

Run: `cargo build 2>&1`
Expected: Compiles (the TUI will render blank since `overview::draw` is a no-op, but no build errors). Warnings about unused imports in shared.rs are fine.

- [ ] **Step 5: Commit**

```bash
git add src/tui/render/ Cargo.toml
git rm src/tui/render.rs
git commit -m "refactor(tui): extract shared rendering utilities into render module directory"
```

---

## Chunk 2: Overview View

### Task 3: Implement the overview view

**Files:**
- Modify: `src/tui/render/overview.rs`

The overview has three bands: headline metrics strip, hotspots table, recommendations list, plus header and footer lines.

- [ ] **Step 1: Implement the header line**

```rust
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::cli::summary::SessionAnalysis;
use crate::fmt;
use crate::tui::render::shared::*;
use crate::tui::state::{ActiveSection, AppState};

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),  // header
            Constraint::Length(3),  // headline metrics
            Constraint::Min(6),    // hotspots table (takes remaining space)
            Constraint::Length(2 + state.report.recommendations.len().min(6) as u16 * 2 + 1), // recommendations
            Constraint::Length(1),  // footer
        ])
        .split(frame.area());

    render_header(frame, layout[0], state);
    render_headline(frame, layout[1], state);
    render_hotspots(frame, layout[2], state);
    render_recommendations(frame, layout[3], state);
    render_footer(frame, layout[4], state);
}
```

The `render_header` function:

```rust
fn render_header(frame: &mut Frame, area: Rect, state: &AppState) {
    let range = state
        .report
        .since
        .map(|since| format!("since {}", since.format("%Y-%m-%d %H:%M UTC")))
        .unwrap_or_else(|| "all recorded sessions".to_string());

    let line = Line::from(vec![
        Span::styled(
            "agentops",
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(
            format!("{} · {} tracked", range, state.report.headline.total_sessions),
            Style::default().fg(palette::MUTED),
        ),
        Span::raw("  "),
        // Right-aligned filter/sort chips — build them inline
        chip("filter", state.filter.label(), palette::CAUTION),
        Span::raw(" "),
        chip("sort", state.sort.label(), palette::BASH),
    ]);

    frame.render_widget(Paragraph::new(line), area);
}
```

- [ ] **Step 2: Implement the headline metrics strip**

```rust
fn render_headline(frame: &mut Frame, area: Rect, state: &AppState) {
    let cost_value = if state.report.headline.total_est_cost > 0.0 {
        fmt::cost(state.report.headline.total_est_cost)
    } else {
        "n/a".to_string()
    };
    let main_driver = state
        .report
        .cost_drivers
        .first()
        .map(|d| d.title.as_str())
        .unwrap_or("No dominant driver");

    let labels = Line::from(vec![
        Span::styled(format!("{:<11}", "SESSIONS"), label_style()),
        Span::styled(format!("{:<11}", "TOKENS"), label_style()),
        Span::styled(format!("{:<13}", "EST. COST"), label_style()),
        Span::styled(format!("{:<16}", "TOP 3"), label_style()),
        Span::styled("MAIN DRIVER", label_style()),
    ]);
    let values = Line::from(vec![
        Span::styled(
            format!("{:<11}", state.report.headline.total_sessions),
            primary_metric_style(),
        ),
        Span::styled(
            format!("{:<11}", fmt::tokens(state.report.headline.grand_total)),
            primary_metric_style(),
        ),
        Span::styled(
            format!("{:<13}", cost_value),
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "{:<16}",
                format!("{}% of spend", state.report.concentration.top_3_sessions_pct)
            ),
            Style::default()
                .fg(palette::WARNING)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(main_driver.to_string(), Style::default().fg(palette::TEXT)),
    ]);

    let paragraph = Paragraph::new(vec![Line::default(), labels, values]);
    frame.render_widget(paragraph, area);
}
```

- [ ] **Step 3: Implement the hotspots table**

This is the core of the overview. Full-width, single-line rows, column headers, stable bars.

```rust
fn render_hotspots(frame: &mut Frame, area: Rect, state: &AppState) {
    let is_active = state.active_section == ActiveSection::Hotspots;

    // Section header
    let header_line = Line::from(vec![
        Span::styled(
            "HOTSPOTS",
            Style::default()
                .fg(if is_active { palette::ACCENT } else { palette::MUTED })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · sorted by {} · Enter to inspect", state.sort.label()),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
    ]);

    // Column headers
    let col_header = Line::from(vec![
        Span::styled(format!("{:<4}", "#"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:<10}", "SESSION"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>8}", "COST"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>8}", "TOKENS"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>6}", "CACHE"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled("  FLAGS", Style::default().fg(palette::SECONDARY_TEXT)),
    ]);

    // Compute available rows for sessions (area height - 3 for header/col_header/footer_indicator)
    let available_rows = area.height.saturating_sub(3) as usize;
    let max_tokens = state.max_visible_tokens(); // BUG FIX: stable across scroll
    let visible = state.visible_sessions();
    let total = visible.len();

    // Window calculation (center selection)
    let selected = state.session_selection.min(total.saturating_sub(1));
    let half = available_rows / 2;
    let mut start = selected.saturating_sub(half);
    if start + available_rows > total {
        start = total.saturating_sub(available_rows);
    }
    let end = (start + available_rows).min(total);
    let window = &visible[start..end];

    // Build list items
    let items: Vec<ListItem> = window
        .iter()
        .enumerate()
        .map(|(row, idx)| {
            let rank = start + row + 1;
            let session = &state.report.sessions[*idx];
            hotspot_row(session, rank, max_tokens, area.width, selected == start + row)
        })
        .collect();

    // "↓ N more" indicator
    let remaining = total.saturating_sub(end);
    let footer_indicator = if remaining > 0 {
        Line::from(Span::styled(
            format!("↓ {} more sessions", remaining),
            Style::default().fg(palette::SECONDARY_TEXT),
        ))
    } else {
        Line::default()
    };

    // Render
    let inner_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // section header
            Constraint::Length(1), // column headers
            Constraint::Min(1),   // list
            Constraint::Length(1), // footer indicator
        ])
        .split(area);

    frame.render_widget(Paragraph::new(header_line), inner_layout[0]);
    frame.render_widget(Paragraph::new(col_header), inner_layout[1]);

    let highlight_style = if is_active {
        Style::default()
            .fg(palette::SELECT_TEXT)
            .bg(palette::SELECT_BG)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::BOLD)
    };

    let list = List::new(items)
        .highlight_symbol("▌ ")
        .highlight_style(highlight_style);
    let mut list_state = ListState::default();
    if !window.is_empty() {
        let selected_in_window = selected.saturating_sub(start);
        list_state.select(Some(selected_in_window));
    }
    frame.render_stateful_widget(list, inner_layout[2], &mut list_state);

    frame.render_widget(
        Paragraph::new(footer_indicator).alignment(Alignment::Center),
        inner_layout[3],
    );
}

fn hotspot_row(
    session: &SessionAnalysis,
    rank: usize,
    max_tokens: u64,
    terminal_width: u16,
    _is_selected: bool,
) -> ListItem<'static> {
    let cost = if session.est_cost > 0.0 {
        fmt::cost(session.est_cost)
    } else {
        "-".to_string()
    };

    let rank_style = if rank <= 3 {
        Style::default()
            .fg(palette::WARNING)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette::DIM)
    };
    let text_style = if rank <= 3 {
        Style::default()
            .fg(palette::TEXT)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(palette::DIM)
    };

    let bar_width = terminal_width.saturating_sub(60).clamp(8, 28) as usize;
    let bar_color = if rank <= 3 { palette::WARNING } else { palette::ACCENT };

    let mut spans = vec![
        Span::styled(format!("{:>3} ", rank), rank_style),
        Span::styled(format!("{:<10}", clip_right(&session.session_id, 8)), text_style),
        Span::styled(format!("{:>8}", clip_right(&cost, 8)), Style::default().fg(palette::DIM)),
        Span::styled(
            format!("{:>8}", clip_right(&fmt::tokens(session.total_tokens), 7)),
            Style::default().fg(palette::DIM),
        ),
        Span::styled(
            format!("{:>5}%", session.cache_read_pct),
            Style::default().fg(cache_tone(session.cache_read_pct)),
        ),
        Span::raw("  "),
    ];
    spans.extend(flag_badges(session.flags));
    // Pad flags to consistent width before bar
    spans.push(Span::raw("  "));
    spans.push(Span::styled(
        meter(session.total_tokens, max_tokens, bar_width),
        Style::default().fg(bar_color),
    ));

    ListItem::new(Line::from(spans))
}
```

- [ ] **Step 4: Implement the recommendations list**

```rust
fn render_recommendations(frame: &mut Frame, area: Rect, state: &AppState) {
    let is_active = state.active_section == ActiveSection::Recommendations;

    let header_line = Line::from(vec![
        Span::styled(
            "RECOMMENDATIONS",
            Style::default()
                .fg(if is_active { palette::ACCENT } else { palette::MUTED })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " · Enter to inspect evidence",
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
    ]);

    let inner_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1)])
        .split(area);

    frame.render_widget(Paragraph::new(header_line), inner_layout[0]);

    if state.report.recommendations.is_empty() {
        frame.render_widget(
            Paragraph::new("No triggered recommendations.")
                .style(Style::default().fg(palette::MUTED)),
            inner_layout[1],
        );
        return;
    }

    let items: Vec<ListItem> = state
        .report
        .recommendations
        .iter()
        .map(|rec| {
            ListItem::new(vec![
                Line::from(vec![
                    priority_badge(rec.priority),
                    Span::raw(" "),
                    Span::styled(
                        rec.snippet_title.clone(),
                        Style::default()
                            .fg(palette::TEXT)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::raw("       "),
                    Span::styled(
                        clip_right(&rec.evidence, inner_layout[1].width.saturating_sub(9) as usize),
                        Style::default().fg(palette::SECONDARY_TEXT),
                    ),
                ]),
            ])
        })
        .collect();

    let highlight_style = if is_active {
        Style::default()
            .fg(palette::SELECT_TEXT)
            .bg(palette::SELECT_BG)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().add_modifier(Modifier::BOLD)
    };

    let list = List::new(items)
        .highlight_symbol("▌ ")
        .highlight_style(highlight_style);
    let mut list_state = ListState::default();
    list_state.select(Some(state.recommendation_selection));
    frame.render_stateful_widget(list, inner_layout[1], &mut list_state);
}
```

- [ ] **Step 5: Implement the footer**

```rust
fn render_footer(frame: &mut Frame, area: Rect, _state: &AppState) {
    let line = Line::from(vec![
        hotkey("j/k"),
        Span::styled(" move  ", Style::default().fg(palette::MUTED)),
        hotkey("Enter"),
        Span::styled(" inspect  ", Style::default().fg(palette::MUTED)),
        hotkey("Tab"),
        Span::styled(" section  ", Style::default().fg(palette::MUTED)),
        hotkey("f"),
        Span::styled(" filter  ", Style::default().fg(palette::MUTED)),
        hotkey("s"),
        Span::styled(" sort  ", Style::default().fg(palette::MUTED)),
        hotkey("q"),
        Span::styled(" quit", Style::default().fg(palette::MUTED)),
    ]);
    frame.render_widget(Paragraph::new(line).alignment(Alignment::Center), area);
}
```

- [ ] **Step 6: Build and verify**

Run: `cargo build 2>&1`
Expected: Compiles successfully. Run `cargo run -- tui` to visually verify the overview renders with the three-band layout.

- [ ] **Step 7: Commit**

```bash
git add src/tui/render/overview.rs
git commit -m "feat(tui): implement overview view with headline, hotspots table, and recommendations"
```

---

## Chunk 3: Detail Views and Event Loop

### Task 4: Implement detail views

**Files:**
- Modify: `src/tui/render/session.rs`
- Modify: `src/tui/render/recommend.rs`

- [ ] **Step 1: Implement session detail view**

Full-screen view with breadcrumb, summary strip, two-column body (turn timeline + tools/why).

```rust
// src/tui/render/session.rs

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::fmt;
use crate::tui::render::shared::*;
use crate::tui::state::AppState;

pub(crate) fn draw(frame: &mut Frame, state: &AppState, session_idx: usize) {
    let Some(session) = state.selected_session_at(session_idx) else {
        return;
    };

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // breadcrumb
            Constraint::Length(3), // summary strip
            Constraint::Min(6),   // body (two columns)
            Constraint::Length(1), // footer
        ])
        .split(frame.area());

    // Breadcrumb
    let repo = session
        .repo
        .as_deref()
        .map(|r| format!(" · {}", clip_right(r, 40)))
        .unwrap_or_default();
    let breadcrumb = Line::from(vec![
        Span::styled("Overview", Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(" › ", Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(
            format!("Session {}", clip_right(&session.session_id, 12)),
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(repo, Style::default().fg(palette::SECONDARY_TEXT)),
        // Right side: Esc hint (just append — ratatui won't right-align inline, but it's fine)
    ]);
    frame.render_widget(Paragraph::new(breadcrumb), layout[0]);

    // Summary strip
    let cost = if session.est_cost > 0.0 {
        fmt::cost(session.est_cost)
    } else {
        "-".to_string()
    };
    let session_turns = state.session_turns(session_idx);
    let turn_count = session_turns.len();

    let labels = Line::from(vec![
        Span::styled(format!("{:<11}", "TOKENS"), label_style()),
        Span::styled(format!("{:<13}", "EST. COST"), label_style()),
        Span::styled(format!("{:<22}", "CACHE READ"), label_style()),
        Span::styled(format!("{:<8}", "TURNS"), label_style()),
        Span::styled("FLAGS", label_style()),
    ]);
    let values = Line::from(vec![
        Span::styled(
            format!("{:<11}", fmt::tokens(session.total_tokens)),
            primary_metric_style(),
        ),
        Span::styled(
            format!("{:<13}", cost),
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "{:<22}",
                format!(
                    "{}% {}",
                    session.cache_read_pct,
                    meter(session.cache_read_pct, 100, 10)
                )
            ),
            Style::default().fg(cache_tone(session.cache_read_pct)),
        ),
        Span::styled(
            format!("{:<8}", turn_count),
            primary_metric_style(),
        ),
        Span::raw(""),
    ]);
    // Flags on value line
    let mut value_spans: Vec<Span> = values.spans.into_iter().collect();
    value_spans.extend(flag_badges(session.flags));
    let values = Line::from(value_spans);

    let summary = Paragraph::new(vec![Line::default(), labels, values]);
    frame.render_widget(summary, layout[1]);

    // Two-column body
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(layout[2]);

    render_turn_timeline(frame, columns[0], state, session_idx);
    render_session_sidebar(frame, columns[1], state, session_idx);

    // Footer
    let footer = Line::from(vec![
        hotkey("j/k"),
        Span::styled(" scroll turns  ", Style::default().fg(palette::MUTED)),
        hotkey("Esc"),
        Span::styled(" back to overview  ", Style::default().fg(palette::MUTED)),
        hotkey("q"),
        Span::styled(" quit", Style::default().fg(palette::MUTED)),
    ]);
    frame.render_widget(Paragraph::new(footer).alignment(Alignment::Center), layout[3]);
}
```

The turn timeline and sidebar functions:

```rust
fn render_turn_timeline(frame: &mut Frame, area: Rect, state: &AppState, session_idx: usize) {
    let turns = state.session_turns(session_idx);
    if turns.is_empty() {
        frame.render_widget(
            Paragraph::new("No turn data available.")
                .style(Style::default().fg(palette::MUTED)),
            area,
        );
        return;
    }

    let max_turn_tokens = turns.iter().map(|t| t.tokens).max().unwrap_or(1);
    let biggest_turn_num = turns.iter().max_by_key(|t| t.tokens).map(|t| t.turn_number);
    let bar_width = area.width.saturating_sub(30).clamp(8, 30) as usize;

    // Header
    let header = Line::from(vec![
        Span::styled("TURN TIMELINE", Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD)),
    ]);

    let col_header = Line::from(vec![
        Span::styled(format!("{:<6}", "TURN"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>7}", "TOKENS"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::raw("  "),
        Span::styled(format!("{:<width$}", "", width = bar_width), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled("  SIGNALS", Style::default().fg(palette::SECONDARY_TEXT)),
    ]);

    let available = area.height.saturating_sub(3) as usize; // header + col_header + footer
    let total = turns.len();
    let scroll = state.turn_scroll_offset.min(total.saturating_sub(available));
    let end = (scroll + available).min(total);
    let window = &turns[scroll..end];
    let remaining = total.saturating_sub(end);

    let mut lines = vec![header, col_header];

    for turn in window {
        let is_biggest = Some(turn.turn_number) == biggest_turn_num;
        let style = if is_biggest {
            Style::default().fg(palette::WARNING).add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette::DIM)
        };
        let bar_color = if is_biggest { palette::WARNING } else { palette::ACCENT };

        let mut spans = vec![
            Span::styled(format!("#{:<5}", turn.turn_number), style),
            Span::styled(format!("{:>7}", fmt::tokens(turn.tokens)), style),
            Span::raw("  "),
            Span::styled(
                meter(turn.tokens, max_turn_tokens, bar_width),
                Style::default().fg(bar_color),
            ),
            Span::raw("  "),
        ];
        spans.extend(signal_badges(&turn.signals));
        lines.push(Line::from(spans));
    }

    if remaining > 0 {
        lines.push(Line::from(Span::styled(
            format!("↓ {} more turns", remaining),
            Style::default().fg(palette::SECONDARY_TEXT),
        )));
    }

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)),
        area,
    );
}

fn render_session_sidebar(frame: &mut Frame, area: Rect, state: &AppState, session_idx: usize) {
    let Some(session) = state.selected_session_at(session_idx) else { return; };

    let mut lines: Vec<Line> = Vec::new();

    // Tool distribution
    if !session.top_tools.is_empty() {
        lines.push(Line::from(Span::styled(
            "TOOL DISTRIBUTION",
            Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
        )));
        let max_count = session.top_tools.iter().map(|t| t.count).max().unwrap_or(1);
        for tool in session.top_tools.iter().take(5) {
            lines.push(Line::from(vec![
                Span::styled(
                    format!("{:<6}", clip_right(&tool.name, 6)),
                    Style::default().fg(palette::TEXT),
                ),
                Span::styled(
                    format!("{:>3}", tool.count),
                    Style::default().fg(palette::SECONDARY_TEXT),
                ),
                Span::raw("  "),
                Span::styled(
                    meter(tool.count as u64, max_count as u64, 16),
                    Style::default().fg(palette::ACCENT),
                ),
            ]));
        }
        lines.push(Line::default());
    }

    // Why it matters
    lines.push(Line::from(Span::styled(
        "WHY IT MATTERS",
        Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
    )));

    let why_text = if session.flags.context_heavy {
        format!(
            "Context reload dominates this session. {}% of input tokens come from cache, meaning the conversation has grown large and each turn re-processes accumulated context.",
            session.cache_read_pct
        )
    } else if session.flags.read_heavy {
        "Read-heavy exploration is driving token spend. Broad file reading without converting to edits.".to_string()
    } else if session.flags.repeated_loop {
        "Repeated validation loops are inflating spend. The same commands are being re-run without new information.".to_string()
    } else if session.flags.expensive {
        "This session sits in the expensive tail of your usage.".to_string()
    } else {
        format!("This session is one of the top filtered hotspots. Cache reuse: {}%.", session.cache_read_pct)
    };

    lines.push(Line::from(Span::styled(
        why_text,
        Style::default().fg(palette::DIM),
    )));
    // Note: the Paragraph wraps this text via Wrap { trim: true } at render time

    if let Some((turn_num, tokens, _, _)) = &session.biggest_turn {
        lines.push(Line::default());
        lines.push(Line::from(vec![
            Span::styled("Largest turn: ", Style::default().fg(palette::MUTED)),
            Span::styled(
                format!("#{} at {}", turn_num, fmt::tokens(*tokens)),
                Style::default().fg(palette::WARNING),
            ),
        ]));
    }

    // Related recommendation
    if let Some(rec) = state.related_recommendation(session_idx) {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            "RELATED RECOMMENDATION",
            Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(vec![
            priority_badge(rec.priority),
            Span::raw(" "),
            Span::styled(
                rec.snippet_title.clone(),
                Style::default().fg(palette::TEXT).add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)).wrap(Wrap { trim: true }),
        area,
    );
}
```

- [ ] **Step 2: Implement recommendation detail view**

```rust
// src/tui/render/recommend.rs

use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph, Wrap};
use ratatui::Frame;

use crate::fmt;
use crate::tui::render::shared::*;
use crate::tui::state::AppState;

pub(crate) fn draw(frame: &mut Frame, state: &AppState, rec_idx: usize) {
    let Some(rec) = state.report.recommendations.get(rec_idx) else {
        return;
    };

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // breadcrumb
            Constraint::Length(3), // priority + title + reason
            Constraint::Min(6),   // body
            Constraint::Length(1), // footer
        ])
        .split(frame.area());

    // Breadcrumb
    let breadcrumb = Line::from(vec![
        Span::styled("Overview", Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(" › ", Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(
            rec.snippet_title.clone(),
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
    ]);
    frame.render_widget(Paragraph::new(breadcrumb), layout[0]);

    // Priority + title + reason
    let header = Paragraph::new(vec![
        Line::from(vec![
            priority_badge(rec.priority),
            Span::raw("  "),
            Span::styled(
                rec.snippet_title.clone(),
                Style::default()
                    .fg(palette::TEXT)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::default(),
        Line::from(Span::styled(
            rec.reason.clone(),
            Style::default().fg(palette::DIM),
        )),
    ]);
    frame.render_widget(header, layout[1]);

    // Two-column body
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
        .split(layout[2]);

    render_evidence(frame, columns[0], state, rec_idx);
    render_action_and_snippet(frame, columns[1], rec);

    // Footer
    let footer = Line::from(vec![
        hotkey("j/k"),
        Span::styled(" scroll  ", Style::default().fg(palette::MUTED)),
        hotkey("y"),
        Span::styled(" copy snippet  ", Style::default().fg(palette::MUTED)),
        hotkey("Esc"),
        Span::styled(" back to overview  ", Style::default().fg(palette::MUTED)),
        hotkey("q"),
        Span::styled(" quit", Style::default().fg(palette::MUTED)),
    ]);
    frame.render_widget(Paragraph::new(footer).alignment(Alignment::Center), layout[3]);
}

fn render_evidence(frame: &mut Frame, area: Rect, state: &AppState, rec_idx: usize) {
    let rec = &state.report.recommendations[rec_idx];
    let contributing = state.contributing_sessions(rec_idx);

    let mut lines = vec![
        Line::from(Span::styled(
            "EVIDENCE",
            Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
        )),
        Line::default(),
        Line::from(vec![
            Span::styled("Problem: ", label_style()),
        ]),
        Line::from(Span::styled(rec.problem.clone(), Style::default().fg(palette::DIM))),
        Line::default(),
        Line::from(vec![
            Span::styled("Impact: ", label_style()),
        ]),
        Line::from(Span::styled(rec.impact.clone(), Style::default().fg(palette::DIM))),
        Line::default(),
    ];

    // Contributing sessions
    lines.push(Line::from(Span::styled(
        "CONTRIBUTING SESSIONS",
        Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(vec![
        Span::styled(format!("{:<10}", "SESSION"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>8}", "COST"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>8}", "TOKENS"), Style::default().fg(palette::SECONDARY_TEXT)),
        Span::styled(format!("{:>7}", "CACHE"), Style::default().fg(palette::SECONDARY_TEXT)),
    ]));

    let scroll = state.rec_scroll_offset;
    let available = area.height.saturating_sub(lines.len() as u16 + 2) as usize; // +2 for summary line + padding
    let visible_sessions = &contributing[scroll.min(contributing.len().saturating_sub(1))..];
    for session in visible_sessions.iter().take(available) {
        let cost = if session.est_cost > 0.0 {
            fmt::cost(session.est_cost)
        } else {
            "-".to_string()
        };
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:<10}", clip_right(&session.session_id, 8)),
                Style::default().fg(palette::TEXT),
            ),
            Span::styled(format!("{:>8}", cost), Style::default().fg(palette::DIM)),
            Span::styled(
                format!("{:>8}", fmt::tokens(session.total_tokens)),
                Style::default().fg(palette::DIM),
            ),
            Span::styled(
                format!("{:>6}%", session.cache_read_pct),
                Style::default().fg(cache_tone(session.cache_read_pct)),
            ),
        ]));
    }

    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        format!(
            "{}/{} sessions matched this pattern",
            contributing.len(),
            state.report.sessions.len()
        ),
        Style::default().fg(palette::SECONDARY_TEXT),
    )));

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)).wrap(Wrap { trim: true }),
        area,
    );
}

fn render_action_and_snippet(
    frame: &mut Frame,
    area: Rect,
    rec: &crate::analysis::recommendations::Recommendation,
) {
    let mut lines = vec![
        Line::from(Span::styled(
            "ACTION",
            Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            rec.action.clone(),
            Style::default().fg(palette::TEXT),
        )),
        Line::default(),
        Line::from(Span::styled(
            "CLAUDE.MD SNIPPET",
            Style::default().fg(palette::MUTED).add_modifier(Modifier::BOLD),
        )),
    ];

    // Render snippet body as dimmed text within a visual border
    lines.push(Line::from(Span::styled(
        "┌".to_string() + &"─".repeat(area.width.saturating_sub(3) as usize) + "┐",
        Style::default().fg(palette::BORDER),
    )));
    for snippet_line in rec.snippet_body.lines() {
        let padded = format!(
            "│ {:<width$}│",
            clip_right(snippet_line, area.width.saturating_sub(5) as usize),
            width = area.width.saturating_sub(4) as usize
        );
        lines.push(Line::from(Span::styled(
            padded,
            Style::default().fg(palette::DIM),
        )));
    }
    lines.push(Line::from(Span::styled(
        "└".to_string() + &"─".repeat(area.width.saturating_sub(3) as usize) + "┘",
        Style::default().fg(palette::BORDER),
    )));

    lines.push(Line::default());
    lines.push(Line::from(vec![
        Span::styled("Press ", Style::default().fg(palette::SECONDARY_TEXT)),
        hotkey("y"),
        Span::styled(" to copy snippet", Style::default().fg(palette::SECONDARY_TEXT)),
    ]));

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)),
        area,
    );
}
```

- [ ] **Step 3: Build and verify**

Run: `cargo build 2>&1`
Expected: Compiles. Detail views aren't reachable yet (event loop still uses old key handling), but no build errors.

- [ ] **Step 4: Commit**

```bash
git add src/tui/render/session.rs src/tui/render/recommend.rs src/tui/state.rs
git commit -m "feat(tui): implement session detail and recommendation detail views"
```

---

### Task 5: Wire up event loop and view dispatch

**Files:**
- Modify: `src/tui/mod.rs`
- Modify: `src/tui/render/mod.rs`
- Modify: `Cargo.toml`

- [ ] **Step 1: Update `render/mod.rs` to dispatch by View**

```rust
// src/tui/render/mod.rs

pub(crate) mod overview;
pub(crate) mod recommend;
pub(crate) mod session;
pub(crate) mod shared;

use ratatui::Frame;
use crate::tui::state::{AppState, View};

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    match state.view {
        View::Overview => overview::draw(frame, state),
        View::SessionDetail(idx) => session::draw(frame, state, idx),
        View::RecommendationDetail(idx) => recommend::draw(frame, state, idx),
    }
}
```

- [ ] **Step 2: Update `tui/mod.rs` event loop**

Replace the key handling to dispatch by `View`. Add `Enter`, `Esc`, `y` keys. Remove `h`/`l`.

```rust
mod render;
mod state;

use anyhow::Result;
use chrono::{DateTime, Utc};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::time::Duration;

use crate::cli::summary;
use crate::store::SqliteStore;
use state::{AppState, View};

pub fn run(store: &SqliteStore, since: Option<DateTime<Utc>>) -> Result<()> {
    let report = summary::build_report(store, since)?;
    let mut state = AppState::new(report);
    let mut pending_snippet: Option<String> = None;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_app(&mut terminal, &mut state, &mut pending_snippet);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    // Print pending snippet to stderr if clipboard copy failed
    if let Some(snippet) = pending_snippet {
        eprintln!("\n--- CLAUDE.md snippet (clipboard copy failed) ---\n{}\n---", snippet);
    }

    result
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &mut AppState,
    pending_snippet: &mut Option<String>,
) -> Result<()> {
    loop {
        terminal.draw(|frame| render::draw(frame, state))?;

        if !event::poll(Duration::from_millis(200))? {
            continue;
        }

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match &state.view {
            View::Overview => match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Tab => state.toggle_section(),
                KeyCode::Char('j') | KeyCode::Down => state.next(),
                KeyCode::Char('k') | KeyCode::Up => state.previous(),
                KeyCode::Char('f') => state.cycle_filter(),
                KeyCode::Char('s') => state.cycle_sort(),
                KeyCode::Enter => state.enter_detail(),
                _ => {}
            },
            View::SessionDetail(_) => match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Esc => state.exit_detail(),
                KeyCode::Char('j') | KeyCode::Down => {
                    state.turn_scroll_offset = state.turn_scroll_offset.saturating_add(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    state.turn_scroll_offset = state.turn_scroll_offset.saturating_sub(1);
                }
                _ => {}
            },
            View::RecommendationDetail(idx) => match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Esc => state.exit_detail(),
                KeyCode::Char('j') | KeyCode::Down => {
                    state.rec_scroll_offset = state.rec_scroll_offset.saturating_add(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    state.rec_scroll_offset = state.rec_scroll_offset.saturating_sub(1);
                }
                KeyCode::Char('y') => {
                    if let Some(rec) = state.report.recommendations.get(*idx) {
                        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(rec.snippet_body.clone())) {
                            Ok(_) => { *pending_snippet = None; }
                            Err(_) => { *pending_snippet = Some(rec.snippet_body.clone()); }
                        }
                    }
                }
                _ => {}
            },
        }
    }
}
```

- [ ] **Step 3: Add arboard dependency**

In `Cargo.toml`, add:

```toml
arboard = "3"
```

- [ ] **Step 4: Build and verify**

Run: `cargo build 2>&1`
Expected: Compiles. No errors.

- [ ] **Step 5: Manual smoke test**

Run: `cargo run -- tui`

Verify:
1. Overview renders with three bands (headline, hotspots table, recommendations)
2. `j/k` moves selection in hotspots
3. `Tab` switches active section highlight to recommendations
4. `Enter` on a hotspot opens session detail (breadcrumb, turns, tools)
5. `Esc` returns to overview with selection preserved
6. `Enter` on a recommendation opens recommendation detail (evidence, snippet)
7. `y` copies snippet (verify by pasting)
8. `f` cycles filter, `s` cycles sort
9. Meter bars don't rescale when scrolling
10. `[EXP]` badge appears alongside other flags on expensive sessions
11. `q` quits from any view

- [ ] **Step 6: Commit**

```bash
git add src/tui/mod.rs src/tui/render/mod.rs Cargo.toml
git commit -m "feat(tui): wire up Hub & Spoke navigation with Enter/Esc and clipboard support"
```

---

### Task 6: Clean up and final polish

**Files:**
- Delete: `src/tui/render.rs` (if not already deleted in Task 2)
- Modify: `src/tui/render/overview.rs` — fix any rendering alignment issues found during smoke test
- Modify: `src/tui/render/session.rs` — fix any rendering issues
- Modify: `src/tui/render/recommend.rs` — fix any rendering issues

- [ ] **Step 1: Delete old render.rs if still present**

```bash
rm -f src/tui/render.rs
```

The module directory `src/tui/render/mod.rs` takes its place.

- [ ] **Step 2: Fix any compilation warnings**

Run: `cargo build 2>&1 | grep warning`

Address any unused import warnings, dead code warnings, etc.

- [ ] **Step 3: Run existing tests**

Run: `cargo test 2>&1`
Expected: All existing tests pass. The TUI code has no tests (it's rendering code), but `analysis::recommendations` and `cli::summary` tests should still pass.

- [ ] **Step 4: Final smoke test**

Run the full smoke test checklist from Task 5 Step 5 again. Additionally verify:
- Empty state: `cargo run -- tui --today` (if no sessions today, verify "No sessions match" message)
- Filter cycling: cycle through all 5 filters, verify hotspot list updates
- Sort cycling: all 3 sorts work correctly
- Large session list: scroll to bottom, verify "↓ N more" updates correctly

- [ ] **Step 5: Commit**

```bash
git add -A
git commit -m "chore(tui): clean up warnings and finalize Hub & Spoke redesign"
```

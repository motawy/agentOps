use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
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
            Constraint::Min(6),    // body (two columns)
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
        Span::styled(format!("{:<8}", turn_count), primary_metric_style()),
        Span::raw(""),
    ]);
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

    let header = Line::from(vec![Span::styled(
        "TURN TIMELINE",
        Style::default()
            .fg(palette::MUTED)
            .add_modifier(Modifier::BOLD),
    )]);

    let col_header = Line::from(vec![
        Span::styled(
            format!("{:<6}", "TURN"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>7}", "TOKENS"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::raw("  "),
        Span::styled(
            format!("{:<width$}", "", width = bar_width),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled("  SIGNALS", Style::default().fg(palette::SECONDARY_TEXT)),
    ]);

    let available = area.height.saturating_sub(3) as usize;
    let total = turns.len();
    let scroll = state.turn_scroll_offset.min(total.saturating_sub(available));
    let end = (scroll + available).min(total);
    let window = &turns[scroll..end];
    let remaining = total.saturating_sub(end);

    let mut lines = vec![header, col_header];

    for turn in window {
        let is_biggest = Some(turn.turn_number) == biggest_turn_num;
        let style = if is_biggest {
            Style::default()
                .fg(palette::WARNING)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette::DIM)
        };
        let bar_color = if is_biggest {
            palette::WARNING
        } else {
            palette::ACCENT
        };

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
    let Some(session) = state.selected_session_at(session_idx) else {
        return;
    };

    let mut lines: Vec<Line> = Vec::new();

    // Tool distribution
    if !session.top_tools.is_empty() {
        lines.push(Line::from(Span::styled(
            "TOOL DISTRIBUTION",
            Style::default()
                .fg(palette::MUTED)
                .add_modifier(Modifier::BOLD),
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
        Style::default()
            .fg(palette::MUTED)
            .add_modifier(Modifier::BOLD),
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
        format!(
            "This session is one of the top filtered hotspots. Cache reuse: {}%.",
            session.cache_read_pct
        )
    };

    lines.push(Line::from(Span::styled(
        why_text,
        Style::default().fg(palette::DIM),
    )));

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
            Style::default()
                .fg(palette::MUTED)
                .add_modifier(Modifier::BOLD),
        )));
        lines.push(Line::from(vec![
            priority_badge(rec.priority),
            Span::raw(" "),
            Span::styled(
                rec.snippet_title.clone(),
                Style::default()
                    .fg(palette::TEXT)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
    }

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)).wrap(Wrap { trim: true }),
        area,
    );
}

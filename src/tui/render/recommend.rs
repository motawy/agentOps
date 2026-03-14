use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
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
            Constraint::Min(6),    // body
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
            Style::default()
                .fg(palette::MUTED)
                .add_modifier(Modifier::BOLD),
        )),
        Line::default(),
        Line::from(vec![Span::styled("Problem: ", label_style())]),
        Line::from(Span::styled(
            rec.problem.clone(),
            Style::default().fg(palette::DIM),
        )),
        Line::default(),
        Line::from(vec![Span::styled("Impact: ", label_style())]),
        Line::from(Span::styled(
            rec.impact.clone(),
            Style::default().fg(palette::DIM),
        )),
        Line::default(),
    ];

    // Contributing sessions
    lines.push(Line::from(Span::styled(
        "CONTRIBUTING SESSIONS",
        Style::default()
            .fg(palette::MUTED)
            .add_modifier(Modifier::BOLD),
    )));
    lines.push(Line::from(vec![
        Span::styled(
            format!("{:<10}", "SESSION"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>8}", "COST"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>8}", "TOKENS"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>7}", "CACHE"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
    ]));

    let scroll = state.rec_scroll_offset;
    let available = area.height.saturating_sub(lines.len() as u16 + 2) as usize;
    let start = scroll.min(contributing.len().saturating_sub(1));
    let visible_sessions = &contributing[start..];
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
            Span::styled(
                format!("{:>8}", cost),
                Style::default().fg(palette::DIM),
            ),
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
            Style::default()
                .fg(palette::MUTED)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            rec.action.clone(),
            Style::default().fg(palette::TEXT),
        )),
        Line::default(),
        Line::from(Span::styled(
            "CLAUDE.MD SNIPPET",
            Style::default()
                .fg(palette::MUTED)
                .add_modifier(Modifier::BOLD),
        )),
    ];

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
        Span::styled(
            " to copy snippet",
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
    ]));

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)),
        area,
    );
}

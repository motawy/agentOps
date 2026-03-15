use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::Frame;

use crate::cli::summary::{SessionAnalysis, SessionFlags};
use crate::fmt;
use crate::tui::render::shared::*;
use crate::tui::state::{ActiveSection, AppState};

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    let rec_count = state.report.recommendations.len().min(6) as u16;
    let rec_height = if rec_count == 0 { 3 } else { 2 + rec_count * 3 };

    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(2),         // header + blank line
            Constraint::Length(3),         // headline metrics
            Constraint::Min(10),           // hotspots table
            Constraint::Length(rec_height), // recommendations
            Constraint::Length(1),         // footer
        ])
        .split(frame.area());

    render_header(frame, layout[0], state);
    render_headline(frame, layout[1], state);
    render_hotspots(frame, layout[2], state);
    render_recommendations(frame, layout[3], state);
    render_footer(frame, layout[4], state);
}

fn render_header(frame: &mut Frame, area: Rect, state: &AppState) {
    let range = state
        .report
        .since
        .map(|since| format!("since {}", since.format("%Y-%m-%d %H:%M UTC")))
        .unwrap_or_else(|| "all sessions".to_string());

    // Left side: branding + info
    let left = Line::from(vec![
        Span::styled(
            "agentops",
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" {} · {} tracked", range, state.report.headline.total_sessions),
            Style::default().fg(palette::MUTED),
        ),
    ]);

    // Right side: filter/sort chips
    let right_text = format!(
        "filter:{} · sort:{}",
        state.filter.label(),
        state.sort.label(),
    );
    let right = Line::from(vec![
        chip("filter", state.filter.label(), palette::CAUTION),
        Span::styled(" · ", Style::default().fg(palette::MUTED)),
        chip("sort", state.sort.label(), palette::BASH),
    ]);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(1), Constraint::Length(right_text.len() as u16 + 2)])
        .split(area);

    frame.render_widget(Paragraph::new(left), cols[0]);
    frame.render_widget(Paragraph::new(right).alignment(Alignment::Right), cols[1]);
}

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
        Span::styled(format!("{:<14}", "SESSIONS"), label_style()),
        Span::styled(format!("{:<14}", "TOKENS"), label_style()),
        Span::styled(format!("{:<16}", "EST. COST"), label_style()),
        Span::styled(format!("{:<20}", "TOP 3"), label_style()),
        Span::styled("MAIN DRIVER", label_style()),
    ]);
    let values = Line::from(vec![
        Span::styled(
            format!("{:<14}", state.report.headline.total_sessions),
            primary_metric_style(),
        ),
        Span::styled(
            format!("{:<14}", fmt::tokens(state.report.headline.grand_total)),
            primary_metric_style(),
        ),
        Span::styled(
            format!("{:<16}", cost_value),
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(
                "{:<20}",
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

fn render_hotspots(frame: &mut Frame, area: Rect, state: &AppState) {
    let is_active = state.active_section == ActiveSection::Hotspots;

    let header_line = Line::from(vec![
        Span::styled(
            "HOTSPOTS",
            Style::default()
                .fg(if is_active {
                    palette::ACCENT
                } else {
                    palette::MUTED
                })
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            format!(" · sorted by {} · Enter to inspect", state.sort.label()),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
    ]);

    let col_header = Line::from(vec![
        Span::styled(
            format!("{:<6}", "#"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:<14}", "SESSION"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>12}", "COST"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>12}", "TOKENS"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            format!("{:>10}", "CACHE"),
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
        Span::styled(
            "    FLAGS",
            Style::default().fg(palette::SECONDARY_TEXT),
        ),
    ]);

    // Dim gray separator under column headers
    let separator = Line::from(Span::styled(
        "─".repeat(area.width as usize),
        Style::default().fg(palette::BORDER),
    ));

    // Reserve lines: header, blank, col_header, separator, footer = 5
    let available_rows = area.height.saturating_sub(5) as usize;
    let visible = state.visible_sessions();
    let total = visible.len();

    let selected = state.session_selection.min(total.saturating_sub(1));
    let half = available_rows / 2;
    let mut start = selected.saturating_sub(half);
    if start + available_rows > total {
        start = total.saturating_sub(available_rows);
    }
    let end = (start + available_rows).min(total);
    let window = &visible[start..end];

    let max_tokens = visible
        .iter()
        .map(|idx| state.report.sessions[*idx].total_tokens)
        .max()
        .unwrap_or(0);

    let items: Vec<ListItem> = window
        .iter()
        .enumerate()
        .map(|(row, idx)| {
            let rank = start + row + 1;
            let session = &state.report.sessions[*idx];
            hotspot_row(session, rank, max_tokens)
        })
        .collect();

    let remaining = total.saturating_sub(end);
    let footer_indicator = if remaining > 0 {
        Line::from(Span::styled(
            format!("↓ {} more sessions", remaining),
            Style::default().fg(palette::SECONDARY_TEXT),
        ))
    } else {
        Line::default()
    };

    let inner_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1), // section header
            Constraint::Length(1), // blank line
            Constraint::Length(1), // column headers
            Constraint::Length(1), // separator
            Constraint::Min(1),   // list
            Constraint::Length(1), // footer indicator
        ])
        .split(area);

    frame.render_widget(Paragraph::new(header_line), inner_layout[0]);
    // inner_layout[1] is the blank separator line
    frame.render_widget(Paragraph::new(col_header), inner_layout[2]);
    frame.render_widget(Paragraph::new(separator), inner_layout[3]);

    // Subtle dark-gray background for selected row
    let highlight_style = if is_active {
        Style::default().bg(palette::HIGHLIGHT_BG)
    } else {
        Style::default()
    };

    let list = List::new(items)
        .highlight_symbol("▌ ")
        .highlight_style(highlight_style);
    let mut list_state = ListState::default();
    if !window.is_empty() {
        let selected_in_window = selected.saturating_sub(start);
        list_state.select(Some(selected_in_window));
    }
    frame.render_stateful_widget(list, inner_layout[4], &mut list_state);

    frame.render_widget(
        Paragraph::new(footer_indicator).alignment(Alignment::Center),
        inner_layout[5],
    );
}

fn hotspot_row(session: &SessionAnalysis, rank: usize, max_tokens: u64) -> ListItem<'static> {
    let cost = if session.est_cost > 0.0 {
        fmt::cost(session.est_cost)
    } else {
        "-".to_string()
    };

    // Dim cheap rows ($0.01–$0.03) to reduce visual noise
    let is_cheap = session.est_cost > 0.0 && session.est_cost <= 0.03;

    let rank_style = if rank <= 3 {
        Style::default()
            .fg(palette::WARNING)
            .add_modifier(Modifier::BOLD)
    } else {
        let mut s = Style::default().fg(palette::DIM);
        if is_cheap {
            s = s.add_modifier(Modifier::DIM);
        }
        s
    };

    let text_style = if rank <= 3 {
        Style::default()
            .fg(palette::TEXT)
            .add_modifier(Modifier::BOLD)
    } else {
        let mut s = Style::default().fg(palette::DIM);
        if is_cheap {
            s = s.add_modifier(Modifier::DIM);
        }
        s
    };

    let value_style = {
        let mut s = Style::default().fg(palette::DIM);
        if is_cheap {
            s = s.add_modifier(Modifier::DIM);
        }
        s
    };

    // Fixed-width flags column: max is all 5 pills =
    // ` CTX ` ` READ ` ` BASH ` ` LOOP ` ` EXP ` = 5+1+6+1+6+1+6+1+5 = 32
    const FLAGS_COL: usize = 32;

    let flags_width = flags_char_width(session.flags);
    let flags_pad = FLAGS_COL.saturating_sub(flags_width);

    let mut spans = vec![
        Span::styled(format!("{:>4}  ", rank), rank_style),
        Span::styled(
            format!("{:<14}", clip_right(&session.session_id, 12)),
            text_style,
        ),
        Span::styled(
            format!("{:>12}", clip_right(&cost, 10)),
            value_style,
        ),
        Span::styled(
            format!("{:>12}", clip_right(&fmt::tokens(session.total_tokens), 10)),
            value_style,
        ),
        Span::styled(
            format!("{:>8}%", session.cache_read_pct),
            Style::default().fg(cache_tone(session.cache_read_pct)),
        ),
        Span::raw("    "),
    ];
    spans.extend(flag_badges(session.flags));
    spans.push(Span::raw(" ".repeat(flags_pad)));
    spans.push(Span::raw(" "));
    spans.push(token_bar(session.total_tokens, max_tokens, rank));

    ListItem::new(Line::from(spans))
}

/// Character width of rendered flag pills for a given set of flags.
fn flags_char_width(flags: SessionFlags) -> usize {
    let mut width = 0usize;
    let mut count = 0usize;
    if flags.context_heavy {
        width += 5;
        count += 1;
    } // ` CTX `
    if flags.read_heavy {
        width += 6;
        count += 1;
    } // ` READ `
    if flags.bash_heavy {
        width += 6;
        count += 1;
    } // ` BASH `
    if flags.repeated_loop {
        width += 6;
        count += 1;
    } // ` LOOP `
    if flags.expensive {
        width += 5;
        count += 1;
    } // ` EXP `
    if count == 0 {
        1 // "-"
    } else {
        width + count - 1 // spaces between pills
    }
}

fn render_recommendations(frame: &mut Frame, area: Rect, state: &AppState) {
    let is_active = state.active_section == ActiveSection::Recommendations;

    let header_line = Line::from(vec![
        Span::styled(
            "RECOMMENDATIONS",
            Style::default()
                .fg(if is_active {
                    palette::ACCENT
                } else {
                    palette::MUTED
                })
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
                    Span::raw("  "),
                    Span::styled(
                        rec.snippet_title.clone(),
                        Style::default()
                            .fg(palette::TEXT)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::raw("         "),
                    Span::styled(
                        clip_right(
                            &rec.evidence,
                            inner_layout[1].width.saturating_sub(11) as usize,
                        ),
                        Style::default().fg(palette::SECONDARY_TEXT),
                    ),
                ]),
                Line::default(), // blank line between items
            ])
        })
        .collect();

    // Subtle dark-gray background for selected row
    let highlight_style = if is_active {
        Style::default().bg(palette::HIGHLIGHT_BG)
    } else {
        Style::default()
    };

    let list = List::new(items)
        .highlight_symbol("▌ ")
        .highlight_style(highlight_style);
    let mut list_state = ListState::default();
    list_state.select(Some(state.recommendation_selection));
    frame.render_stateful_widget(list, inner_layout[1], &mut list_state);
}

fn render_footer(frame: &mut Frame, area: Rect, _state: &AppState) {
    let line = Line::from(vec![
        hotkey("j/k"),
        Span::styled(" move    ", Style::default().fg(palette::MUTED)),
        hotkey("Enter"),
        Span::styled(" inspect    ", Style::default().fg(palette::MUTED)),
        hotkey("Tab"),
        Span::styled(" section    ", Style::default().fg(palette::MUTED)),
        hotkey("f"),
        Span::styled(" filter    ", Style::default().fg(palette::MUTED)),
        hotkey("s"),
        Span::styled(" sort    ", Style::default().fg(palette::MUTED)),
        hotkey("q"),
        Span::styled(" quit", Style::default().fg(palette::MUTED)),
    ]);
    frame.render_widget(Paragraph::new(line).alignment(Alignment::Center), area);
}

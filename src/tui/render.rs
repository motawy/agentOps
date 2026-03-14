use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::analysis::recommendations::Priority;
use crate::cli::summary::{CostDriver, SessionAnalysis, SessionFlags};
use crate::fmt;
use crate::tui::state::{ActivePane, AppState};

const HEADER_HEIGHT: u16 = 1;
const SUMMARY_HEIGHT: u16 = 3;
const FOOTER_HEIGHT: u16 = 1;

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(HEADER_HEIGHT),
            Constraint::Length(SUMMARY_HEIGHT),
            Constraint::Percentage(56),
            Constraint::Min(7),
            Constraint::Length(FOOTER_HEIGHT),
        ])
        .split(frame.area());

    render_header(frame, layout[0], state);
    render_summary_row(frame, layout[1], state);
    render_dashboard_body(frame, layout[2], state);
    render_action_center(frame, layout[3], state);
    render_footer(frame, layout[4], state);
}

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
        Span::styled(
            " dashboard",
            Style::default()
                .fg(palette::TEXT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw("  "),
        Span::styled(range, Style::default().fg(palette::MUTED)),
        Span::raw("  "),
        chip("filter", state.filter.label(), palette::CAUTION),
        Span::raw(" "),
        chip("sort", state.sort.label(), palette::BASH),
        Span::raw(" "),
        chip(
            "visible",
            &format!(
                "{}/{}",
                state.visible_sessions().len(),
                state.report.sessions.len()
            ),
            palette::WARNING,
        ),
    ]);

    frame.render_widget(Paragraph::new(line), area);
}

fn render_summary_row(frame: &mut Frame, area: Rect, state: &AppState) {
    let context_count = state
        .report
        .sessions
        .iter()
        .filter(|session| session.flags.context_heavy)
        .count();
    let loop_count = state
        .report
        .sessions
        .iter()
        .filter(|session| session.flags.repeated_loop)
        .count();
    let cost_value = if state.report.headline.total_est_cost > 0.0 {
        fmt::cost(state.report.headline.total_est_cost)
    } else {
        "n/a".to_string()
    };

    let cards = [
        SummaryCard::new(
            "Sessions",
            state.report.headline.total_sessions.to_string(),
            "tracked",
        ),
        SummaryCard::new(
            "Tokens",
            fmt::tokens(state.report.headline.grand_total),
            "total",
        ),
        SummaryCard::new("Cost", cost_value, "estimated"),
        SummaryCard::new(
            "Top 3",
            format!("{}%", state.report.concentration.top_3_sessions_pct),
            "of tokens",
        ),
        SummaryCard::new("CTX", context_count.to_string(), "hot"),
        SummaryCard::new("Loops", loop_count.to_string(), "repeat"),
    ];

    let chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Ratio(1, 6),
            Constraint::Ratio(1, 6),
            Constraint::Ratio(1, 6),
            Constraint::Ratio(1, 6),
            Constraint::Ratio(1, 6),
            Constraint::Ratio(1, 6),
        ])
        .split(area);

    for (chunk, card) in chunks.iter().zip(cards.iter()) {
        render_summary_card(frame, *chunk, card);
    }
}

fn render_dashboard_body(frame: &mut Frame, area: Rect, state: &AppState) {
    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(45), Constraint::Percentage(55)])
        .split(area);
    let left = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(5), Constraint::Min(7)])
        .split(columns[0]);

    render_cost_signals(frame, left[0], state);
    render_hotspots(frame, left[1], state);
    render_selected_hotspot(frame, columns[1], state);
}

fn render_cost_signals(frame: &mut Frame, area: Rect, state: &AppState) {
    let block = soft_block("Cost signals");
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let main_driver = state
        .report
        .cost_drivers
        .first()
        .map(|driver| driver.title.as_str())
        .unwrap_or("No dominant driver");
    let secondary = secondary_driver_label(&state.report.cost_drivers);
    let lines = vec![
        Line::from(vec![
            Span::styled("Top 3 ", label_style()),
            Span::styled(
                format!("{}%", state.report.concentration.top_3_sessions_pct),
                primary_metric_style(),
            ),
            Span::styled(" of tokens", Style::default().fg(palette::TEXT)),
        ]),
        Line::from(vec![
            Span::styled("Focus ", label_style()),
            Span::styled(
                meter(state.report.concentration.top_3_sessions_pct, 100, 10),
                Style::default().fg(palette::WARNING),
            ),
        ]),
        Line::from(vec![
            Span::styled("Main ", label_style()),
            Span::styled(main_driver.to_string(), Style::default().fg(palette::TEXT)),
        ]),
        Line::from(vec![
            Span::styled("Next ", label_style()),
            Span::styled(secondary, Style::default().fg(palette::SECONDARY_TEXT)),
        ]),
    ];

    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}

fn render_hotspots(frame: &mut Frame, area: Rect, state: &AppState) {
    let block = panel_block("Hotspots", state.active_pane == ActivePane::Hotspots);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let visible_rows = hotspot_visible_rows(inner);
    let bar_width = hotspot_bar_width(inner);
    let (start, window) = hotspot_window(state, visible_rows);
    if window.is_empty() {
        frame.render_widget(
            Paragraph::new("No sessions match the active filter.")
                .style(Style::default().fg(palette::MUTED)),
            inner,
        );
        return;
    }
    let max_tokens = window
        .iter()
        .filter_map(|idx| state.report.sessions.get(*idx))
        .map(|session| session.total_tokens)
        .max()
        .unwrap_or(0);
    let items: Vec<ListItem> = window
        .iter()
        .enumerate()
        .map(|(row, idx)| {
            hotspot_item(
                state,
                *idx,
                start + row + 1,
                max_tokens,
                bar_width,
                state
                    .visible_sessions()
                    .get(state.session_selection)
                    .is_some_and(|selected| selected == idx),
            )
        })
        .collect();

    let selected = window
        .iter()
        .position(|idx| {
            state
                .visible_sessions()
                .get(state.session_selection)
                .is_some_and(|selected| selected == idx)
        })
        .unwrap_or(0);

    let list = List::new(items).highlight_symbol("▌ ").highlight_style(
        Style::default()
            .fg(palette::SELECT_TEXT)
            .bg(palette::SELECT_BG)
            .add_modifier(Modifier::BOLD),
    );
    let mut list_state = ListState::default();
    if !window.is_empty() {
        list_state.select(Some(selected));
    }
    frame.render_stateful_widget(list, inner, &mut list_state);
}

fn render_selected_hotspot(frame: &mut Frame, area: Rect, state: &AppState) {
    let block = panel_block("Selected hotspot", false);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let Some(session) = state.selected_session() else {
        frame.render_widget(
            Paragraph::new("No hotspot selected.").style(Style::default().fg(palette::MUTED)),
            inner,
        );
        return;
    };

    let cost = if session.est_cost > 0.0 {
        fmt::cost(session.est_cost)
    } else {
        "-".to_string()
    };
    let mut lines = vec![
        section_header("Session overview"),
        Line::from(vec![
            Span::styled(clip_right(&session.session_id, 12), primary_metric_style()),
            Span::raw("  "),
            Span::styled(
                session
                    .repo
                    .as_deref()
                    .map(|repo| clip_right(repo, 20))
                    .unwrap_or_else(|| "-".to_string()),
                Style::default().fg(palette::SECONDARY_TEXT),
            ),
        ]),
        Line::from(vec![
            Span::styled("Tokens ", label_style()),
            Span::styled(fmt::tokens(session.total_tokens), primary_metric_style()),
            Span::raw("   "),
            Span::styled("Cost ", label_style()),
            Span::styled(cost, primary_metric_style()),
            Span::styled("  Cache ", label_style()),
            Span::styled(
                meter(session.cache_read_pct, 100, 8),
                Style::default().fg(cache_tone(session.cache_read_pct)),
            ),
            Span::raw(" "),
            Span::styled(
                format!("{}%", session.cache_read_pct),
                Style::default().fg(cache_tone(session.cache_read_pct)),
            ),
        ]),
        Line::from(compact_badges(session.flags, 4)),
        Line::default(),
        section_header("Why it matters"),
        why_session_line(session),
        structured_why_detail(session),
    ];

    if let Some((turn_num, tokens, signals, tools)) = &session.biggest_turn {
        lines.push(Line::default());
        lines.push(section_header("Largest turn"));
        lines.push(Line::from(vec![
            Span::styled("Turn ", label_style()),
            Span::styled(format!("#{turn_num}"), primary_metric_style()),
        ]));
        lines.push(Line::from(vec![
            Span::styled("Tokens ", label_style()),
            Span::styled(fmt::tokens(*tokens), Style::default().fg(palette::WARNING)),
        ]));
        lines.push(Line::from(vec![
            Span::styled("Tools ", label_style()),
            Span::styled(clip_right(tools, 42), Style::default().fg(palette::TEXT)),
        ]));
        lines.push(Line::from(signal_badges(signals)));
    }

    if !session.top_tools.is_empty() {
        if inner.height > 10 {
            lines.push(section_header("Tool mix"));
            lines.extend(tool_distribution_lines(session, 3));
        } else {
            lines.push(Line::from(vec![
                Span::styled("Tool dist ", label_style()),
                Span::styled(
                    compact_tool_distribution(session, 3),
                    Style::default().fg(palette::TEXT),
                ),
            ]));
        }
    }

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, inner.height as usize)).wrap(Wrap { trim: true }),
        inner,
    );
}

fn render_action_center(frame: &mut Frame, area: Rect, state: &AppState) {
    let block = panel_block(
        "Action center",
        state.active_pane == ActivePane::Recommendations,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let sections = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(2), Constraint::Min(4)])
        .split(inner);
    let lower = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(56), Constraint::Percentage(44)])
        .split(sections[1]);

    render_findings_strip(frame, sections[0], state);
    render_recommendations(frame, lower[0], state);
    render_selected_action(frame, lower[1], state);
}

fn render_findings_strip(frame: &mut Frame, area: Rect, state: &AppState) {
    let spans: Vec<Span> = if state.report.key_findings.is_empty() {
        vec![Span::styled(
            "No key findings",
            Style::default().fg(palette::MUTED),
        )]
    } else {
        state
            .report
            .key_findings
            .iter()
            .take(2)
            .enumerate()
            .flat_map(|(idx, finding)| {
                let mut spans = vec![
                    Span::styled("● ", Style::default().fg(palette::ACCENT)),
                    Span::styled(clip_right(finding, 40), Style::default().fg(palette::TEXT)),
                ];
                if idx == 0 {
                    spans.push(Span::raw("   "));
                }
                spans
            })
            .collect()
    };
    frame.render_widget(
        Paragraph::new(Line::from(spans)).wrap(Wrap { trim: true }),
        area,
    );
}

fn render_recommendations(frame: &mut Frame, area: Rect, state: &AppState) {
    if state.report.recommendations.is_empty() {
        frame.render_widget(
            Paragraph::new("No triggered recommendations.")
                .style(Style::default().fg(palette::MUTED)),
            area,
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
                    priority_gap(rec.priority),
                    Span::styled(
                        clip_right(&rec.snippet_title, 24),
                        Style::default()
                            .fg(palette::TEXT)
                            .add_modifier(Modifier::BOLD),
                    ),
                ]),
                Line::from(vec![
                    Span::raw("       "),
                    Span::styled(
                        clip_right(&rec.evidence, area.width.saturating_sub(9) as usize),
                        Style::default().fg(palette::SECONDARY_TEXT),
                    ),
                ]),
            ])
        })
        .collect();

    let list = List::new(items).highlight_symbol("▌ ").highlight_style(
        Style::default()
            .fg(palette::SELECT_TEXT)
            .bg(palette::SELECT_BG)
            .add_modifier(Modifier::BOLD),
    );
    let mut list_state = ListState::default();
    list_state.select(Some(state.recommendation_selection));
    frame.render_stateful_widget(list, area, &mut list_state);
}

fn render_selected_action(frame: &mut Frame, area: Rect, state: &AppState) {
    let Some(rec) = state.selected_recommendation() else {
        frame.render_widget(
            Paragraph::new("Select an action to inspect details.")
                .style(Style::default().fg(palette::MUTED)),
            area,
        );
        return;
    };

    let lines = vec![
        Line::from(vec![
            priority_badge(rec.priority),
            Span::raw(" "),
            Span::styled(
                clip_right(&rec.snippet_title, 24),
                Style::default()
                    .fg(palette::TEXT)
                    .add_modifier(Modifier::BOLD),
            ),
        ]),
        detail_line("Why", &rec.reason),
        detail_line("Action", &rec.action),
        detail_line("Snippet", &rec.snippet_title),
    ];

    frame.render_widget(
        Paragraph::new(truncate_lines(lines, area.height as usize)).wrap(Wrap { trim: true }),
        area,
    );
}

fn render_summary_card(frame: &mut Frame, area: Rect, card: &SummaryCard) {
    let tone = match card.label {
        "Top 3" => palette::WARNING,
        "CTX" => palette::ALERT,
        "Loops" => palette::CAUTION,
        _ => palette::ACCENT,
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(tone))
        .title(Span::styled(
            card.label,
            Style::default().fg(palette::MUTED),
        ));
    let lines = vec![
        Line::from(vec![
            Span::styled(
                format!("{:<8}", card.label),
                Style::default().fg(palette::MUTED),
            ),
            Span::styled(
                card.value.clone(),
                Style::default().fg(tone).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::from(Span::styled(
            card.detail.clone(),
            Style::default().fg(palette::MUTED),
        )),
    ];
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

fn render_footer(frame: &mut Frame, area: Rect, state: &AppState) {
    let line = Line::from(vec![
        hotkey("j/k"),
        Span::styled(" move  ", Style::default().fg(palette::MUTED)),
        hotkey("Tab"),
        Span::styled(" switch pane  ", Style::default().fg(palette::MUTED)),
        hotkey("f"),
        Span::styled(
            format!(" filter:{}  ", state.filter.label()),
            Style::default().fg(palette::MUTED),
        ),
        hotkey("s"),
        Span::styled(
            format!(" sort:{}  ", state.sort.label()),
            Style::default().fg(palette::MUTED),
        ),
        hotkey("q"),
        Span::styled(" quit", Style::default().fg(palette::MUTED)),
    ]);
    frame.render_widget(Paragraph::new(line).alignment(Alignment::Center), area);
}

fn panel_block(title: &str, active: bool) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(if active {
            BorderType::Rounded
        } else {
            BorderType::Plain
        })
        .border_style(Style::default().fg(if active {
            palette::ACCENT
        } else {
            palette::BORDER
        }))
        .title(Span::styled(
            title,
            Style::default()
                .fg(if active {
                    palette::ACCENT
                } else {
                    palette::TEXT
                })
                .add_modifier(Modifier::BOLD),
        ))
}

fn soft_block(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(palette::SUBTLE_BORDER))
        .title(Span::styled(
            title,
            Style::default()
                .fg(palette::MUTED)
                .add_modifier(Modifier::BOLD),
        ))
}

fn hotspot_item(
    state: &AppState,
    idx: usize,
    rank: usize,
    max_tokens: u64,
    bar_width: usize,
    is_selected: bool,
) -> ListItem<'static> {
    let session = &state.report.sessions[idx];
    let cost = if session.est_cost > 0.0 {
        fmt::cost(session.est_cost)
    } else {
        "-".to_string()
    };
    let flags = hotspot_badges(session.flags);
    let rank_width = state.visible_sessions().len().max(9).to_string().len() + 1;
    let tokens = clip_right(&fmt::tokens(session.total_tokens), 6);
    let cost = clip_right(&cost, 7);
    let base_style = if is_selected {
        Style::default()
    } else {
        Style::default().fg(palette::DIM)
    };
    let rank_style = if rank <= 3 {
        Style::default()
            .fg(palette::WARNING)
            .add_modifier(Modifier::BOLD)
    } else {
        base_style
    };
    let line_one = Line::from(vec![
        Span::styled(
            format!("#{:>rank_width$}", rank, rank_width = rank_width - 1),
            rank_style,
        ),
        Span::raw(" "),
        Span::styled(
            format!("{:<8}", clip_right(&session.session_id, 8)),
            if rank <= 3 {
                Style::default()
                    .fg(palette::TEXT)
                    .add_modifier(Modifier::BOLD)
            } else {
                base_style
            },
        ),
        Span::raw(" "),
        Span::styled(format!("{:>7}", cost), base_style),
        Span::raw(" "),
        Span::styled(format!("{:>6}", tokens), base_style),
        Span::raw(" "),
        Span::styled(format!("{:>3}%", session.cache_read_pct), base_style),
    ]);
    let line_two = Line::from(vec![
        Span::styled("     ", base_style),
        styled_hotspot_flags(&flags, rank <= 3, is_selected),
        Span::raw(" "),
        Span::styled(
            meter(session.total_tokens, max_tokens, bar_width),
            if rank <= 3 {
                Style::default().fg(palette::WARNING)
            } else {
                Style::default().fg(palette::ACCENT)
            },
        ),
    ]);

    ListItem::new(vec![line_one, line_two]).style(base_style)
}

fn hotspot_window(state: &AppState, visible_rows: usize) -> (usize, Vec<usize>) {
    if state.visible_sessions().is_empty() || visible_rows == 0 {
        return (0, Vec::new());
    }

    let len = state.visible_sessions().len();
    let selected = state.session_selection.min(len - 1);
    let half = visible_rows / 2;
    let mut start = selected.saturating_sub(half);
    if start + visible_rows > len {
        start = len.saturating_sub(visible_rows);
    }
    let end = (start + visible_rows).min(len);
    (start, state.visible_sessions()[start..end].to_vec())
}

fn hotspot_visible_rows(inner: Rect) -> usize {
    (inner.height as usize / 2).max(1)
}

fn hotspot_bar_width(inner: Rect) -> usize {
    inner.width.saturating_sub(16).clamp(12, 24) as usize
}

fn secondary_driver_label(drivers: &[CostDriver]) -> String {
    let joined = drivers
        .iter()
        .skip(1)
        .take(2)
        .map(|driver| driver.title.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if joined.is_empty() {
        "none".to_string()
    } else {
        joined
    }
}

fn why_session_line(session: &SessionAnalysis) -> Line<'static> {
    let text = if session.flags.context_heavy {
        "Context reload dominates this hotspot."
    } else if session.flags.read_heavy {
        "Read-heavy exploration is driving this hotspot."
    } else if session.flags.repeated_loop {
        "Repeated validation loops are inflating spend."
    } else if session.flags.expensive {
        "This session sits in the expensive tail."
    } else {
        "This session remains one of the top filtered hotspots."
    };
    Line::from(Span::styled(text, Style::default().fg(palette::TEXT)))
}

fn structured_why_detail(session: &SessionAnalysis) -> Line<'static> {
    let detail = if session.flags.context_heavy {
        format!("Cache reuse {}%", session.cache_read_pct)
    } else if session.flags.read_heavy {
        "Pattern: broad reading before edits".to_string()
    } else if session.flags.repeated_loop {
        "Pattern: repeated validation commands".to_string()
    } else if session.flags.expensive {
        "Pattern: expensive token outlier".to_string()
    } else {
        format!("Cache reuse {}%", session.cache_read_pct)
    };
    Line::from(vec![
        Span::styled("Detail ", label_style()),
        Span::styled(detail, Style::default().fg(palette::SECONDARY_TEXT)),
    ])
}

fn detail_line(label: &str, value: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{label:<7}"), label_style()),
        Span::styled(clip_right(value, 40), Style::default().fg(palette::TEXT)),
    ])
}

fn chip(label: &str, value: &str, color: Color) -> Span<'static> {
    Span::styled(
        format!("{label}:{value}"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

fn hotkey(value: &str) -> Span<'static> {
    Span::styled(
        value.to_string(),
        Style::default()
            .fg(palette::ACCENT)
            .add_modifier(Modifier::BOLD),
    )
}

fn label_style() -> Style {
    Style::default().fg(palette::MUTED)
}

fn primary_metric_style() -> Style {
    Style::default()
        .fg(palette::TEXT)
        .add_modifier(Modifier::BOLD)
}

fn section_header(title: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            title.to_string(),
            Style::default()
                .fg(palette::ACCENT)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(
            " ----------------------",
            Style::default().fg(palette::SUBTLE_BORDER),
        ),
    ])
}

fn compact_badges(flags: SessionFlags, limit: usize) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for badge in badge_specs(flags).into_iter().take(limit) {
        spans.push(badge_span(badge.short, badge.color));
        spans.push(Span::raw(" "));
    }
    if spans.is_empty() {
        spans.push(Span::styled(
            "No flags",
            Style::default().fg(palette::MUTED),
        ));
    } else {
        spans.pop();
    }
    spans
}

fn hotspot_badges(flags: SessionFlags) -> String {
    let mut parts = Vec::new();
    if flags.context_heavy {
        parts.push("C");
    }
    if flags.read_heavy {
        parts.push("R");
    }
    if flags.repeated_loop {
        parts.push("L");
    }
    if flags.bash_heavy {
        parts.push("B");
    }
    if flags.expensive && parts.is_empty() {
        parts.push("E");
    }
    if parts.is_empty() {
        "-".to_string()
    } else {
        parts.join("/")
    }
}

fn styled_hotspot_flags(flags: &str, top_rank: bool, is_selected: bool) -> Span<'static> {
    let color = if is_selected {
        palette::SELECT_TEXT
    } else if top_rank {
        palette::WARNING
    } else {
        palette::SECONDARY_TEXT
    };
    Span::styled(format!("{:<10}", flags), Style::default().fg(color))
}

fn signal_badges(signals: &[String]) -> Vec<Span<'static>> {
    if signals.is_empty() {
        return vec![Span::styled(
            "No turn flags",
            Style::default().fg(palette::MUTED),
        )];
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

fn priority_badge(priority: Priority) -> Span<'static> {
    match priority {
        Priority::High => badge_span("HIGH", palette::ALERT),
        Priority::Medium => badge_span("MED", palette::CAUTION),
    }
}

fn priority_gap(priority: Priority) -> Span<'static> {
    match priority {
        Priority::High => Span::raw(" "),
        Priority::Medium => Span::raw("  "),
    }
}

fn badge_span(label: &str, color: Color) -> Span<'static> {
    Span::styled(
        format!("[{label}]"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

fn badge_specs(flags: SessionFlags) -> Vec<BadgeSpec> {
    let mut badges = Vec::new();
    if flags.context_heavy {
        badges.push(BadgeSpec {
            short: "CTX",
            color: palette::ALERT,
        });
    }
    if flags.read_heavy {
        badges.push(BadgeSpec {
            short: "READ",
            color: palette::CAUTION,
        });
    }
    if flags.repeated_loop {
        badges.push(BadgeSpec {
            short: "LOOP",
            color: palette::LOOP,
        });
    }
    if flags.bash_heavy {
        badges.push(BadgeSpec {
            short: "BASH",
            color: palette::BASH,
        });
    }
    if flags.expensive {
        badges.push(BadgeSpec {
            short: "EXP",
            color: palette::WARNING,
        });
    }
    badges
}

fn meter(value: u64, max: u64, width: usize) -> String {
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

fn cache_tone(cache_read_pct: u64) -> Color {
    if cache_read_pct >= 85 {
        palette::ALERT
    } else if cache_read_pct >= 60 {
        palette::CAUTION
    } else {
        palette::ACCENT
    }
}

fn truncate_lines(lines: Vec<Line<'static>>, max_lines: usize) -> Vec<Line<'static>> {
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

fn compact_tool_distribution(session: &SessionAnalysis, limit: usize) -> String {
    let max_count = session
        .top_tools
        .iter()
        .map(|tool| tool.count)
        .max()
        .unwrap_or(1);
    session
        .top_tools
        .iter()
        .take(limit)
        .map(|tool| {
            format!(
                "{} {} {}",
                clip_right(&tool.name, 4),
                meter(tool.count as u64, max_count as u64, 4),
                tool.count
            )
        })
        .collect::<Vec<_>>()
        .join("  ")
}

fn tool_distribution_lines(session: &SessionAnalysis, limit: usize) -> Vec<Line<'static>> {
    let max_count = session
        .top_tools
        .iter()
        .map(|tool| tool.count)
        .max()
        .unwrap_or(1);
    session
        .top_tools
        .iter()
        .take(limit)
        .map(|tool| {
            Line::from(vec![
                Span::styled(
                    format!("{:<5}", clip_right(&tool.name, 5)),
                    Style::default().fg(palette::TEXT),
                ),
                Span::styled(
                    format!("{:>2}", tool.count),
                    Style::default().fg(palette::SECONDARY_TEXT),
                ),
                Span::raw(" "),
                Span::styled(
                    meter(tool.count as u64, max_count as u64, 14),
                    Style::default().fg(palette::ACCENT),
                ),
            ])
        })
        .collect()
}

fn clip_right(value: &str, width: usize) -> String {
    let clipped: String = value.chars().take(width).collect();
    if clipped.is_empty() {
        "-".to_string()
    } else {
        clipped
    }
}

struct SummaryCard {
    label: &'static str,
    value: String,
    detail: String,
}

impl SummaryCard {
    fn new(label: &'static str, value: String, detail: &str) -> Self {
        Self {
            label,
            value,
            detail: detail.to_string(),
        }
    }
}

struct BadgeSpec {
    short: &'static str,
    color: Color,
}

mod palette {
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

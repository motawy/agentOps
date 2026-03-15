use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

use crate::analysis::recommendations::Priority;
use crate::cli::summary::SessionFlags;

// --- Palette ---

pub(crate) mod palette {
    use ratatui::style::Color;

    pub const BG: Color = Color::Rgb(16, 22, 36);
    pub const HIGHLIGHT_BG: Color = Color::Rgb(30, 50, 75);
    pub const ACCENT: Color = Color::Cyan;
    pub const ALERT: Color = Color::LightRed;
    pub const BASH: Color = Color::LightBlue;
    pub const BORDER: Color = Color::DarkGray;
    pub const CAUTION: Color = Color::Yellow;
    pub const DIM: Color = Color::Rgb(140, 140, 140);
    pub const MUTED: Color = Color::Gray;
    pub const SECONDARY_TEXT: Color = Color::DarkGray;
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

/// Outlined badge: `[LABEL]` with colored text, no background.
pub(crate) fn badge_span(label: &str, color: Color) -> Span<'static> {
    Span::styled(
        format!("[{label}]"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    )
}

/// Flag colors for outlined badges.
mod flag_color {
    use ratatui::style::Color;
    pub const CTX: Color = Color::LightRed;
    pub const READ: Color = Color::Yellow;
    pub const BASH: Color = Color::Cyan;
    pub const LOOP: Color = Color::Indexed(208); // orange
    pub const EXP: Color = Color::Magenta;
    pub const EDIT: Color = Color::Cyan;
}

/// Render session flags as outlined `[LABEL]` badges.
pub(crate) fn flag_badges(flags: SessionFlags) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    if flags.context_heavy {
        spans.push(badge_span("CTX", flag_color::CTX));
        spans.push(Span::raw(" "));
    }
    if flags.read_heavy {
        spans.push(badge_span("READ", flag_color::READ));
        spans.push(Span::raw(" "));
    }
    if flags.bash_heavy {
        spans.push(badge_span("BASH", flag_color::BASH));
        spans.push(Span::raw(" "));
    }
    if flags.repeated_loop {
        spans.push(badge_span("LOOP", flag_color::LOOP));
        spans.push(Span::raw(" "));
    }
    if flags.expensive {
        spans.push(badge_span("EXP", flag_color::EXP));
        spans.push(Span::raw(" "));
    }
    if spans.is_empty() {
        spans.push(Span::styled("-", Style::default().fg(palette::MUTED)));
    } else {
        spans.pop(); // remove trailing space
    }
    spans
}

/// Render turn-level signal strings as outlined badges.
pub(crate) fn signal_badges(signals: &[String]) -> Vec<Span<'static>> {
    if signals.is_empty() {
        return vec![Span::styled("-", Style::default().fg(palette::MUTED))];
    }
    let mut spans = Vec::new();
    for signal in signals.iter().take(4) {
        let (label, color) = if signal.contains("context-heavy") {
            ("CTX", flag_color::CTX)
        } else if signal.contains("read-heavy") {
            ("READ", flag_color::READ)
        } else if signal.contains("bash-heavy") {
            ("BASH", flag_color::BASH)
        } else if signal.contains("repeated") {
            ("LOOP", flag_color::LOOP)
        } else if signal.contains("expensive") {
            ("EXP", flag_color::EXP)
        } else if signal.contains("edit-heavy") {
            ("EDIT", flag_color::EDIT)
        } else {
            let l = clip_right(signal, 8);
            spans.push(badge_span(&l, palette::SECONDARY_TEXT));
            spans.push(Span::raw(" "));
            continue;
        };
        spans.push(badge_span(label, color));
        spans.push(Span::raw(" "));
    }
    if !spans.is_empty() {
        spans.pop();
    }
    spans
}

pub(crate) fn priority_badge(priority: Priority) -> Span<'static> {
    match priority {
        Priority::High => badge_span("HIGH", palette::ALERT),
        Priority::Medium => badge_span("MED", palette::CAUTION),
    }
}

/// Proportional token bar using `█` characters.
pub(crate) fn token_bar(tokens: u64, max_tokens: u64, rank: usize) -> Span<'static> {
    const BAR_MAX: usize = 20;

    if tokens == 0 || max_tokens == 0 {
        return Span::raw("");
    }

    let filled = ((tokens as f64 / max_tokens as f64) * BAR_MAX as f64).round() as usize;
    if filled == 0 {
        return Span::raw("");
    }
    let filled = filled.min(BAR_MAX);

    let color = match rank {
        1 => Color::Indexed(214), // amber
        2 | 3 => Color::Cyan,
        _ => Color::Indexed(242), // dim gray
    };

    Span::styled("█".repeat(filled), Style::default().fg(color))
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

#[allow(dead_code)]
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

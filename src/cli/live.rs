use anyhow::Result;
use std::io::{self, Write};
use std::path::Path;

use crate::fmt;
use crate::models::event::EventType;
use crate::models::session::Session;
use crate::store::SqliteStore;
use crate::transcript;
use crate::turns;

// ANSI helpers
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const RESET: &str = "\x1b[0m";
const REVERSE: &str = "\x1b[7m";

pub fn run(store: &SqliteStore, raw: bool) -> Result<()> {
    loop {
        print!("\x1b[2J\x1b[H");
        io::stdout().flush()?;

        let active = store.get_active_sessions()?;

        if active.is_empty() {
            println!(
                "{REVERSE}{BOLD} agentops live {RESET}  {}",
                chrono::Utc::now().format("%H:%M:%S")
            );
            println!();
            println!("  No active sessions.");
            println!();
            println!("{DIM}  Waiting for activity...{RESET}");
        } else if raw {
            render_raw(store, &active)?;
        } else {
            render_turns(store, &active)?;
        }

        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

fn render_turns(store: &SqliteStore, active: &[Session]) -> Result<()> {
    let session_label = if active.len() == 1 {
        "1 session".to_string()
    } else {
        format!("{} sessions", active.len())
    };
    println!(
        "{REVERSE}{BOLD} agentops live {RESET}  {session_label}  {}",
        chrono::Utc::now().format("%H:%M:%S")
    );
    println!();

    for session in active {
        render_session_block(store, session)?;
    }

    Ok(())
}

fn render_session_block(store: &SqliteStore, session: &Session) -> Result<()> {
    let id_short = &session.session_id[..session.session_id.len().min(8)];
    let repo = session
        .repo_path
        .as_deref()
        .and_then(|r| r.rsplit('/').next())
        .unwrap_or("-");
    let elapsed = (chrono::Utc::now() - session.started_at).num_seconds();

    // Session header
    println!(
        "  {BOLD}┌─ {id_short}  {repo}  ({}) ─{RESET}",
        fmt::duration(elapsed),
    );

    // Token count if transcript available
    if let Some(ref tp) = session.transcript_path {
        if let Ok(usage) = transcript::read_usage(Path::new(tp)) {
            let total = usage.total_tokens();
            if total > 0 {
                let cache_pct = if total > 0 {
                    (usage.cache_read_input_tokens as f64 / total as f64 * 100.0) as u64
                } else {
                    0
                };
                let cache_note = if cache_pct >= 80 {
                    format!("  {DIM}({cache_pct}% cache read){RESET}")
                } else {
                    String::new()
                };
                println!(
                    "  {BOLD}│{RESET}  {DIM}Tokens: {} total  ({} in, {} out){cache_note}{RESET}",
                    fmt::tokens(total),
                    fmt::tokens(
                        usage.input_tokens
                            + usage.cache_creation_input_tokens
                            + usage.cache_read_input_tokens
                    ),
                    fmt::tokens(usage.output_tokens),
                );
            }
        }
    }

    // Get turn data
    let turn_count = store.count_turns(&session.session_id).unwrap_or(0) as usize;
    let recent = store.get_recent_events_for_session(&session.session_id, 200)?;
    let all_turns = turns::extract_turns(&recent);

    // Show recent completed turns (last 3)
    let completed: Vec<&turns::Turn> = all_turns.iter().filter(|t| t.is_complete()).collect();
    let recent_completed = if completed.len() > 3 {
        &completed[completed.len() - 3..]
    } else {
        &completed
    };

    if !recent_completed.is_empty() {
        println!("  {BOLD}│{RESET}");
        for turn in recent_completed {
            let dur = turn
                .duration_secs()
                .map(|s| fmt::duration(s))
                .unwrap_or_default();
            let time = turn.started_at.format("%H:%M:%S");

            let badges = format_badges(&turn.signal_labels());

            println!(
                "  {BOLD}│{RESET}  {DIM}#{:<3} {time}  {dur:>6}  {}{badges}{RESET}",
                turn.number,
                turn.tool_summary(),
            );
        }
    }

    // Current turn (the active one)
    if let Some(turn) = turns::current_turn(&recent, turn_count) {
        let turn_elapsed = (chrono::Utc::now() - turn.started_at).num_seconds();

        if turn.is_complete() {
            // Turn just completed, show as completed
            let dur = turn
                .duration_secs()
                .map(|s| fmt::duration(s))
                .unwrap_or_default();
            let badges = format_badges(&turn.signal_labels());
            println!("  {BOLD}│{RESET}");
            println!(
                "  {BOLD}│  #{:<3}{RESET} {BOLD}done{RESET}  {dur}  {}{}",
                turn.number,
                turn.tool_summary(),
                badges,
            );
        } else {
            let phase_badge = format_phase_badge(turn.phase());
            let badges = format_badges(&turn.signal_labels());

            println!("  {BOLD}│{RESET}");
            println!(
                "  {BOLD}│  #{:<3}{RESET} {phase_badge}  {}+  {}{}",
                turn.number,
                fmt::duration(turn_elapsed),
                turn.tool_summary(),
                badges,
            );

            // Last bash command
            if let Some(last) = turn.bash_commands.last() {
                let cmd_display = if last.len() > 60 {
                    format!("{}...", &last[..57])
                } else {
                    last.clone()
                };
                println!("  {BOLD}│{RESET}     {DIM}$ {cmd_display}{RESET}");
            }
        }
    } else {
        println!("  {BOLD}│{RESET}");
        println!("  {BOLD}│{RESET}  {DIM}Waiting for first prompt...{RESET}");
    }

    // Session footer
    println!(
        "  {BOLD}│{RESET}  {DIM}{} turns, {} events, {} tool calls{RESET}",
        turn_count, session.event_count, session.tool_call_count,
    );
    println!("  {BOLD}└─{RESET}");
    println!();

    Ok(())
}

fn format_phase_badge(phase: &str) -> String {
    let label = phase.to_uppercase();
    format!("{BOLD}{REVERSE} {label} {RESET}")
}

fn format_badges(signal_labels: &[String]) -> String {
    if signal_labels.is_empty() {
        return String::new();
    }
    let badges: Vec<String> = signal_labels
        .iter()
        .map(|label| {
            // Normalize to short badge names
            let badge = if label.starts_with("bash-heavy") {
                "BASH-HEAVY"
            } else if label.starts_with("edit-heavy") {
                "EDIT-HEAVY"
            } else if label.starts_with("read-only") {
                "READ-ONLY"
            } else if label.starts_with("repeated") {
                "REPEATED"
            } else if label.starts_with("expensive") {
                "EXPENSIVE"
            } else if label.starts_with("context-heavy") {
                "CONTEXT-HEAVY"
            } else {
                return format!(" {DIM}[{label}]{RESET}");
            };
            format!(" {BOLD}[{badge}]{RESET}")
        })
        .collect();
    badges.join("")
}

fn render_raw(store: &SqliteStore, active: &[Session]) -> Result<()> {
    println!(
        "{REVERSE}{BOLD} agentops live --raw {RESET}  {}",
        chrono::Utc::now().format("%H:%M:%S")
    );
    println!();

    for session in active {
        let id_short = &session.session_id[..session.session_id.len().min(8)];
        let repo = session
            .repo_path
            .as_deref()
            .and_then(|r| r.rsplit('/').next())
            .unwrap_or("-");
        println!("  {BOLD}{id_short}{RESET}  {repo}  {}", session.status);
    }
    println!();

    println!("  {BOLD}Recent events:{RESET}");
    let events = store.get_recent_events(20)?;
    for event in &events {
        let time = event.timestamp.format("%H:%M:%S");
        let detail = match (&event.event_type, event.tool_name.as_deref()) {
            (EventType::PreToolUse, Some(name)) => format!("tool started: {name}"),
            (EventType::PostToolUse, Some(name)) => format!("tool finished: {name}"),
            (EventType::UserPromptSubmit, _) => format!("{BOLD}prompt submitted{RESET}"),
            (EventType::PreCompact, _) => "compaction triggered".to_string(),
            (EventType::SessionStart, _) => format!("{BOLD}session started{RESET}"),
            (EventType::SessionEnd, _) => format!("{BOLD}session ended{RESET}"),
            (EventType::PreToolUse, None) => "tool started".to_string(),
            (EventType::PostToolUse, None) => "tool finished".to_string(),
            (EventType::Stop, _) => format!("{DIM}stop{RESET}"),
        };
        println!("  {DIM}[{time}]{RESET} {detail}");
    }

    Ok(())
}

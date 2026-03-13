use anyhow::Result;
use std::io::{self, Write};

use crate::fmt;
use crate::models::event::EventType;
use crate::store::SqliteStore;
use crate::turns;

pub fn run(store: &SqliteStore, raw: bool) -> Result<()> {
    loop {
        print!("\x1b[2J\x1b[H");
        io::stdout().flush()?;

        let active = store.get_active_sessions()?;

        if active.is_empty() {
            println!("agentops live");
            println!();
            println!("No active sessions.");
            println!();
            println!("Waiting for activity...");
        } else if raw {
            render_raw(store, &active)?;
        } else {
            render_turns(store, &active)?;
        }

        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

fn render_turns(
    store: &SqliteStore,
    active: &[crate::models::session::Session],
) -> Result<()> {
    println!("agentops live");
    println!();

    for session in active {
        let id_short = &session.session_id[..session.session_id.len().min(8)];
        let repo = session
            .repo_path
            .as_deref()
            .map(|r| fmt::ellipsize(r, 50))
            .unwrap_or_else(|| "-".to_string());

        let elapsed = (chrono::Utc::now() - session.started_at).num_minutes();
        println!("{id_short}  {repo}  (running {elapsed}m)");

        let turn_count = store.count_turns(&session.session_id).unwrap_or(0) as usize;
        let recent = store.get_recent_events_for_session(&session.session_id, 50)?;

        if let Some(turn) = turns::current_turn(&recent, turn_count) {
            let dur = if turn.is_complete() {
                turn.duration_secs()
                    .map(|s| fmt::duration(s))
                    .unwrap_or_default()
            } else {
                let elapsed = (chrono::Utc::now() - turn.started_at).num_seconds();
                format!("{}+", fmt::duration(elapsed))
            };

            let status = if turn.is_complete() {
                "done"
            } else {
                turn.phase()
            };

            println!(
                "  Turn #{} ({status}, {dur})  {}",
                turn.number,
                turn.tool_summary(),
            );

            if !turn.bash_commands.is_empty() {
                if let Some(last) = turn.bash_commands.last() {
                    println!("  Last: $ {last}");
                }
            }

            for label in turn.signal_labels() {
                println!("  * {label}");
            }
        } else {
            println!("  Waiting for first prompt...");
        }

        println!(
            "  Totals: {} events, {} tool calls",
            session.event_count, session.tool_call_count
        );
        println!();
    }

    Ok(())
}

fn render_raw(
    store: &SqliteStore,
    active: &[crate::models::session::Session],
) -> Result<()> {
    for session in active {
        println!("Session: {}", session.session_id);
        if let Some(ref repo) = session.repo_path {
            println!("Repo:    {repo}");
        }
        println!("Status:  {}", session.status);
        println!();
    }

    println!("Last actions:");
    let events = store.get_recent_events(20)?;
    for event in &events {
        let time = event.timestamp.format("%H:%M:%S");
        let detail = match (&event.event_type, event.tool_name.as_deref()) {
            (EventType::PreToolUse, Some(name)) => format!("tool started: {name}"),
            (EventType::PostToolUse, Some(name)) => format!("tool finished: {name}"),
            (EventType::UserPromptSubmit, _) => "prompt submitted".to_string(),
            (EventType::PreCompact, _) => "compaction triggered".to_string(),
            (EventType::SessionStart, _) => "session started".to_string(),
            (EventType::SessionEnd, _) => "session ended".to_string(),
            (EventType::PreToolUse, None) => "tool started".to_string(),
            (EventType::PostToolUse, None) => "tool finished".to_string(),
            (EventType::Stop, _) => "stop".to_string(),
        };
        println!("[{time}] {detail}");
    }

    Ok(())
}

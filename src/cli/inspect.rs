use anyhow::{bail, Result};
use std::path::Path;

use crate::fmt;
use crate::store::SqliteStore;
use crate::transcript;
use crate::turns;

pub fn run(store: &SqliteStore, session_id: &str, raw: bool) -> Result<()> {
    let matches = store.find_sessions(session_id)?;

    let session = match matches.len() {
        0 => bail!("no session found matching: {session_id}"),
        1 => matches.into_iter().next().unwrap(),
        n => {
            eprintln!("Ambiguous session ID \"{session_id}\" matches {n} sessions:\n");
            for s in &matches {
                let repo = s.repo_path.as_deref().unwrap_or("-");
                eprintln!("  {}  {}", s.session_id, repo);
            }
            eprintln!();
            bail!("provide a longer prefix to disambiguate");
        }
    };

    // -- header --
    println!("Session: {}", session.session_id);
    if let Some(ref repo) = session.repo_path {
        println!("Repo:    {repo}");
    }
    println!("Status:  {}", session.status);
    println!(
        "Started: {}",
        session.started_at.format("%Y-%m-%d %H:%M:%S")
    );
    if let Some(ended) = session.ended_at {
        let dur = ended - session.started_at;
        println!("Ended:   {}", ended.format("%Y-%m-%d %H:%M:%S"));
        println!("Duration: {}", fmt::duration(dur.num_seconds()));
    }

    // -- token usage --
    if let Some(ref tp) = session.transcript_path {
        if let Ok(usage) = transcript::read_usage(Path::new(tp)) {
            if let Some(ref model) = usage.model {
                println!("Model:   {model}");
            }
            println!();
            println!(
                "Tokens:  {} total ({} out, {} cache write, {} cache read)",
                fmt::tokens(usage.total_tokens()),
                fmt::tokens(usage.output_tokens),
                fmt::tokens(usage.cache_creation_input_tokens),
                fmt::tokens(usage.cache_read_input_tokens),
            );
        }
    }

    // -- load events and build turns --
    let events = store.get_events_for_session(&session.session_id)?;

    // Tool totals
    let tool_totals: Vec<(String, usize)> = {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for e in &events {
            if e.event_type == crate::models::event::EventType::PreToolUse {
                if let Some(ref name) = e.tool_name {
                    *counts.entry(name.clone()).or_default() += 1;
                }
            }
        }
        let mut v: Vec<_> = counts.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1));
        v
    };

    let tool_str = if tool_totals.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = tool_totals
            .iter()
            .map(|(name, count)| format!("{count} {name}"))
            .collect();
        format!(" ({})", parts.join(", "))
    };

    let turn_list = turns::extract_turns(&events);
    println!(
        "Activity: {} events across {} turns{}",
        events.len(),
        turn_list.len(),
        tool_str,
    );

    if raw {
        // -- raw timeline --
        println!();
        println!("Timeline:");
        for event in &events {
            let time = event.timestamp.format("%H:%M:%S");
            let detail = match &event.tool_name {
                Some(name) => format!("{}: {name}", event.event_type),
                None => event.event_type.to_string(),
            };
            println!("  [{time}] {detail}");
        }
        return Ok(());
    }

    // -- turn summaries --
    if !turn_list.is_empty() {
        println!();
        println!("Turns:");
        for turn in &turn_list {
            let time = turn.started_at.format("%H:%M:%S");
            let dur = turn
                .duration_secs()
                .map(|s| fmt::duration(s))
                .unwrap_or_else(|| "...".to_string());

            let signals: String = if turn.signals.is_empty() {
                String::new()
            } else {
                let labels: Vec<String> = turn.signal_labels();
                format!("  * {}", labels.join(", "))
            };

            println!(
                "  #{:<3} {}  {:>6}  {}{}",
                turn.number,
                time,
                dur,
                turn.tool_summary(),
                signals,
            );

            // Show bash commands for interesting turns (capped at 3)
            if !turn.bash_commands.is_empty() && turn.tools.get("Bash").copied().unwrap_or(0) >= 2
            {
                let show = turn.bash_commands.len().min(3);
                for cmd in &turn.bash_commands[..show] {
                    println!("             $ {cmd}");
                }
                if turn.bash_commands.len() > 3 {
                    println!(
                        "             ... and {} more",
                        turn.bash_commands.len() - 3
                    );
                }
            }
        }
    }

    // -- aggregate signals --
    let flagged: Vec<_> = turn_list
        .iter()
        .filter(|t| !t.signals.is_empty())
        .collect();

    if !flagged.is_empty() {
        println!();
        println!("Signals:");
        for turn in flagged {
            for label in turn.signal_labels() {
                println!("  Turn #{}: {label}", turn.number);
            }
        }
    }

    Ok(())
}

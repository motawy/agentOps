use anyhow::{bail, Result};
use std::path::Path;

use crate::fmt;
use crate::pricing;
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

    // -- transcript analysis (tokens + per-turn usage) --
    let pricing_config = pricing::load().ok();
    let mut analysis: Option<transcript::TranscriptAnalysis> = None;
    let mut session_model: Option<String> = None;

    if let Some(ref tp) = session.transcript_path {
        if let Ok(a) = transcript::analyze(Path::new(tp)) {
            let usage = &a.total;
            session_model = usage.model.clone();

            if let Some(ref m) = usage.model {
                println!("Model:   {m}");
            }

            println!();
            println!(
                "Tokens:  {} total ({} in, {} out, {} cache write, {} cache read)",
                fmt::tokens(usage.total_tokens()),
                fmt::tokens(usage.input_tokens),
                fmt::tokens(usage.output_tokens),
                fmt::tokens(usage.cache_creation_input_tokens),
                fmt::tokens(usage.cache_read_input_tokens),
            );

            if let Some(ref config) = pricing_config {
                if let Some(profile) = config.profile_for(session_model.as_deref()) {
                    let est = profile.estimate(
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_creation_input_tokens,
                        usage.cache_read_input_tokens,
                    );
                    println!(
                        "Est. cost: {} ({} pricing)",
                        fmt::cost(est),
                        profile.name,
                    );
                }
            }

            analysis = Some(a);
        }
    }

    // -- load events and build turns --
    let events = store.get_events_for_session(&session.session_id)?;

    // Tool totals
    let tool_totals: Vec<(String, usize)> = {
        let mut counts: std::collections::HashMap<String, usize> =
            std::collections::HashMap::new();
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

    // -- per-turn token attribution --
    // Map transcript turn groups to hook-derived turns by ordinal position.
    // When the transcript has more turns than hooks (common when hooks were
    // wired mid-session or compaction created extra boundaries), skip the
    // earliest transcript turns — they predate hook capture.
    let per_turn = analysis.as_ref().map(|a| &a.per_turn);
    let offset = per_turn
        .map(|pts| pts.len().saturating_sub(turn_list.len()))
        .unwrap_or(0);

    let turn_tokens: Vec<Option<&transcript::TurnUsage>> = per_turn
        .map(|pts| {
            turn_list
                .iter()
                .enumerate()
                .map(|(i, _)| pts.get(i + offset))
                .collect()
        })
        .unwrap_or_else(|| vec![None; turn_list.len()]);

    // Compute mean tokens for expensive-turn detection
    let turn_token_totals: Vec<u64> = turn_tokens
        .iter()
        .map(|tu| tu.map(|t| t.total_tokens()).unwrap_or(0))
        .collect();
    let mean_tokens = if !turn_token_totals.is_empty() {
        let sum: u64 = turn_token_totals.iter().sum();
        sum / turn_token_totals.len() as u64
    } else {
        0
    };

    let profile = pricing_config
        .as_ref()
        .and_then(|c| c.profile_for(session_model.as_deref()));

    // -- turn summaries --
    if !turn_list.is_empty() {
        println!();
        println!("Turns:");
        for (i, turn) in turn_list.iter().enumerate() {
            let time = turn.started_at.format("%H:%M:%S");
            let dur = turn
                .duration_secs()
                .map(|s| fmt::duration(s))
                .unwrap_or_else(|| "...".to_string());

            // Token/cost info for this turn
            let token_str = if let Some(tu) = turn_tokens[i] {
                let total = tu.total_tokens();
                let cost_str = if let Some(p) = profile {
                    let est = p.estimate(
                        tu.input_tokens,
                        tu.output_tokens,
                        tu.cache_creation_input_tokens,
                        tu.cache_read_input_tokens,
                    );
                    format!("  ~{}", fmt::cost(est))
                } else {
                    String::new()
                };
                format!("  ~{}{}", fmt::tokens(total), cost_str)
            } else {
                String::new()
            };

            // Signals (including expensive turn)
            let mut signal_parts: Vec<String> = turn.signal_labels();
            let turn_total = turn_token_totals[i];
            if mean_tokens > 0 && turn_total > mean_tokens * 3 && turn_total > 100_000 {
                signal_parts.push("expensive turn".to_string());
            }
            let signals = if signal_parts.is_empty() {
                String::new()
            } else {
                format!("  * {}", signal_parts.join(", "))
            };

            println!(
                "  #{:<3} {}  {:>6}  {}{}{}",
                turn.number, time, dur, turn.tool_summary(), token_str, signals,
            );

            // Show bash commands for interesting turns (capped at 3)
            if !turn.bash_commands.is_empty()
                && turn.tools.get("Bash").copied().unwrap_or(0) >= 2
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

        // Note if turn counts diverged
        if let Some(pts) = per_turn {
            if pts.len() != turn_list.len() {
                println!();
                println!(
                    "  Note: {} transcript turns mapped to {} hook turns (partial attribution)",
                    pts.len(),
                    turn_list.len(),
                );
            }
        }
    }

    // -- aggregate signals --
    let mut flagged: Vec<(usize, Vec<String>)> = Vec::new();
    for (i, turn) in turn_list.iter().enumerate() {
        let mut labels = turn.signal_labels();
        let turn_total = turn_token_totals[i];
        if mean_tokens > 0 && turn_total > mean_tokens * 3 && turn_total > 100_000 {
            labels.push(format!(
                "expensive turn (~{}, {:.0}x avg)",
                fmt::tokens(turn_total),
                turn_total as f64 / mean_tokens as f64,
            ));
        }
        if !labels.is_empty() {
            flagged.push((turn.number, labels));
        }
    }

    if !flagged.is_empty() {
        println!();
        println!("Signals:");
        for (num, labels) in &flagged {
            for label in labels {
                println!("  Turn #{num}: {label}");
            }
        }
    }

    // -- disclaimer --
    if pricing_config.is_some() && analysis.is_some() {
        println!();
        println!("Costs estimated from ~/.agentops/pricing.json. Not official billing.");
    }

    Ok(())
}

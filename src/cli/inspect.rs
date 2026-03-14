use anyhow::{bail, Result};
use serde_json::json;
use std::path::Path;

use crate::fmt;
use crate::pricing;
use crate::store::SqliteStore;
use crate::transcript;
use crate::turns;

const IDLE_GAP_THRESHOLD_SECS: i64 = 600; // 10 minutes

pub fn run(store: &SqliteStore, session_id: &str, raw: bool, json: bool) -> Result<()> {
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

    // -- collect data --

    // Transcript analysis
    let pricing_config = pricing::load().ok();
    let mut analysis: Option<transcript::TranscriptAnalysis> = None;
    let mut session_model: Option<String> = None;
    let mut session_total_tokens: u64 = 0;
    let mut session_cache_read: u64 = 0;
    let session_output: u64;
    let mut session_est_cost: f64 = 0.0;
    let mut token_breakdown: Option<serde_json::Value> = None;

    if let Some(ref tp) = session.transcript_path {
        if let Ok(a) = transcript::analyze(Path::new(tp)) {
            let usage = &a.total;
            session_model = usage.model.clone();
            session_total_tokens = usage.total_tokens();
            session_cache_read = usage.cache_read_input_tokens;
            session_output = usage.output_tokens;

            token_breakdown = Some(json!({
                "input": usage.input_tokens,
                "output": usage.output_tokens,
                "cache_creation": usage.cache_creation_input_tokens,
                "cache_read": usage.cache_read_input_tokens,
                "total": session_total_tokens,
            }));

            if let Some(ref config) = pricing_config {
                if let Some(profile) = config.profile_for(session_model.as_deref()) {
                    session_est_cost = profile.estimate(
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_creation_input_tokens,
                        usage.cache_read_input_tokens,
                    );
                }
            }

            // Need session_output for cache insights
            let _ = session_output;
            analysis = Some(a);
        } else {
            session_output = 0;
        }
    } else {
        session_output = 0;
    }

    // Events and turns
    let events = store.get_events_for_session(&session.session_id)?;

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

    let turn_list = turns::extract_turns(&events);

    // Per-turn token attribution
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

    // -- JSON output --
    if json {
        let turns_json: Vec<serde_json::Value> = turn_list
            .iter()
            .enumerate()
            .map(|(i, turn)| {
                let mut turn_cost = 0.0;
                let tokens_val = if let Some(tu) = turn_tokens[i] {
                    if let Some(p) = profile {
                        turn_cost = p.estimate(
                            tu.input_tokens,
                            tu.output_tokens,
                            tu.cache_creation_input_tokens,
                            tu.cache_read_input_tokens,
                        );
                    }
                    json!({
                        "input": tu.input_tokens,
                        "output": tu.output_tokens,
                        "cache_creation": tu.cache_creation_input_tokens,
                        "cache_read": tu.cache_read_input_tokens,
                        "total": turn_token_totals[i],
                    })
                } else {
                    serde_json::Value::Null
                };

                json!({
                    "number": turn.number,
                    "started_at": turn.started_at.to_rfc3339(),
                    "ended_at": turn.ended_at.map(|t| t.to_rfc3339()),
                    "duration_secs": turn.duration_secs(),
                    "phase": turn.phase(),
                    "tools": turn.tools,
                    "tokens": tokens_val,
                    "estimated_cost_usd": turn_cost,
                    "signals": turn.signal_labels(),
                    "bash_commands": turn.bash_commands,
                })
            })
            .collect();

        let obj = json!({
            "session_id": session.session_id,
            "repo": session.repo_path,
            "status": session.status.to_string(),
            "started_at": session.started_at.to_rfc3339(),
            "ended_at": session.ended_at.map(|t| t.to_rfc3339()),
            "duration_secs": session.ended_at.map(|e| (e - session.started_at).num_seconds()),
            "model": session_model,
            "tokens": token_breakdown,
            "estimated_cost_usd": session_est_cost,
            "events": events.len(),
            "tool_totals": tool_totals.iter().map(|(n, c)| json!({"name": n, "count": c})).collect::<Vec<_>>(),
            "turns": turns_json,
        });
        println!("{}", serde_json::to_string_pretty(&obj)?);
        return Ok(());
    }

    // -- text output --

    // Header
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

    // Transcript token info
    if let Some(ref a) = analysis {
        let usage = &a.total;
        if let Some(ref m) = session_model {
            println!("Model:   {m}");
        }

        println!();
        println!(
            "Tokens:  {} total ({} in, {} out, {} cache write, {} cache read)",
            fmt::tokens(session_total_tokens),
            fmt::tokens(usage.input_tokens),
            fmt::tokens(usage.output_tokens),
            fmt::tokens(usage.cache_creation_input_tokens),
            fmt::tokens(usage.cache_read_input_tokens),
        );

        // Cache profile insight
        if session_total_tokens > 0 {
            let cache_read_pct =
                (session_cache_read as f64 / session_total_tokens as f64 * 100.0) as u64;
            if cache_read_pct >= 80 {
                println!(
                    "         Cache read was {cache_read_pct}% of total — high context reuse"
                );
            }
            if session_total_tokens > 10_000 && session_output * 20 < session_total_tokens {
                let output_pct_f =
                    session_output as f64 / session_total_tokens as f64 * 100.0;
                let pct_str = if output_pct_f < 1.0 {
                    "<1%".to_string()
                } else {
                    format!("{:.0}%", output_pct_f)
                };
                println!(
                    "         Output was {pct_str} of tokens — most cost was context loading"
                );
            }
        }

        if let Some(ref config) = pricing_config {
            if let Some(p) = config.profile_for(session_model.as_deref()) {
                println!(
                    "Est. cost: {} ({} pricing)",
                    fmt::cost(session_est_cost),
                    p.name,
                );
            }
        }
    }

    // Activity line (turns first, then events)
    let tool_str = if tool_totals.is_empty() {
        String::new()
    } else {
        let parts: Vec<String> = tool_totals
            .iter()
            .map(|(name, count)| format!("{count} {name}"))
            .collect();
        format!(" ({})", parts.join(", "))
    };

    println!(
        "Activity: {} turns, {} events{}",
        turn_list.len(),
        events.len(),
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

    // -- per-turn summaries --
    let mut idle_gaps: Vec<(usize, i64)> = Vec::new();
    let mut max_turn_cost: (usize, f64) = (0, 0.0);

    if !turn_list.is_empty() {
        println!();
        println!("Turns:");
        for (i, turn) in turn_list.iter().enumerate() {
            // Idle gap detection
            if i > 0 {
                let prev_end = turn_list[i - 1]
                    .ended_at
                    .unwrap_or(turn_list[i - 1].started_at);
                let gap_secs = (turn.started_at - prev_end).num_seconds();
                if gap_secs >= IDLE_GAP_THRESHOLD_SECS {
                    println!("  --- idle {} ---", fmt::duration(gap_secs));
                    idle_gaps.push((turn.number, gap_secs));
                }
            }

            let time = turn.started_at.format("%H:%M:%S");
            let dur = turn
                .duration_secs()
                .map(|s| fmt::duration(s))
                .unwrap_or_else(|| "open".to_string());

            // Token/cost info for this turn
            let turn_total = turn_token_totals[i];
            let mut turn_cost: f64 = 0.0;
            let token_str = if let Some(tu) = turn_tokens[i] {
                if turn_total == 0 {
                    "  (unmapped)".to_string()
                } else {
                    let cost_str = if let Some(p) = profile {
                        turn_cost = p.estimate(
                            tu.input_tokens,
                            tu.output_tokens,
                            tu.cache_creation_input_tokens,
                            tu.cache_read_input_tokens,
                        );
                        format!("  ~{}", fmt::cost(turn_cost))
                    } else {
                        String::new()
                    };
                    format!("  ~{}{}", fmt::tokens(turn_total), cost_str)
                }
            } else {
                String::new()
            };

            if turn_cost > max_turn_cost.1 {
                max_turn_cost = (turn.number, turn_cost);
            }

            // Signals (including expensive turn)
            let mut signal_parts: Vec<String> = turn.signal_labels();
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

    // -- takeaways --
    let mut takeaways: Vec<String> = Vec::new();

    // Cost concentration
    if session_est_cost > 0.0 && max_turn_cost.1 > 0.0 {
        let pct = (max_turn_cost.1 / session_est_cost * 100.0) as u64;
        if pct >= 40 {
            takeaways.push(format!(
                "Turn #{} dominated session cost ({pct}%, {})",
                max_turn_cost.0,
                fmt::cost(max_turn_cost.1),
            ));
        }
    }

    // Idle gaps
    if !idle_gaps.is_empty() {
        let total_idle: i64 = idle_gaps.iter().map(|(_, s)| *s).sum();
        takeaways.push(format!(
            "Session had {} idle gap{} ({} total) — likely resumed",
            idle_gaps.len(),
            if idle_gaps.len() == 1 { "" } else { "s" },
            fmt::duration(total_idle),
        ));
    }

    // Cache-read dominated
    if session_total_tokens > 0 {
        let cache_read_pct =
            (session_cache_read as f64 / session_total_tokens as f64 * 100.0) as u64;
        if cache_read_pct >= 80 {
            takeaways.push(format!(
                "Cache read was {cache_read_pct}% of tokens — cost was mostly context reuse, not new generation"
            ));
        }
    }

    // Bash-heavy session
    let total_bash: usize = tool_totals
        .iter()
        .filter(|(n, _)| n == "Bash")
        .map(|(_, c)| *c)
        .sum();
    let total_tools: usize = tool_totals.iter().map(|(_, c)| *c).sum();
    if total_bash > 0 && total_tools > 0 && total_bash * 2 > total_tools {
        takeaways.push("Session was bash-heavy".to_string());
    }

    // Repeated command loops
    let has_repeated = turn_list
        .iter()
        .any(|t| t.signals.iter().any(|s| matches!(s, turns::Signal::RepeatedBash(_, _))));
    if has_repeated {
        takeaways.push("Repeated command loops detected".to_string());
    }

    // Read-only turns
    let read_only_count = turn_list
        .iter()
        .filter(|t| {
            t.signals
                .iter()
                .any(|s| matches!(s, turns::Signal::ReadHeavyNoEdits(_)))
        })
        .count();
    if read_only_count > 0 {
        takeaways.push(format!(
            "{read_only_count} read-only turn{} (exploration without edits)",
            if read_only_count == 1 { "" } else { "s" },
        ));
    }

    if !takeaways.is_empty() {
        println!();
        println!("Takeaways:");
        for t in &takeaways {
            println!("  - {t}");
        }
    }

    // -- disclaimer --
    if pricing_config.is_some() && analysis.is_some() {
        println!();
        println!("Costs estimated from ~/.agentops/pricing.json. Not official billing.");
    }

    Ok(())
}

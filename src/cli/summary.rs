use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::path::Path;

use crate::fmt;
use crate::pricing;
use crate::store::SqliteStore;
use crate::transcript;
use crate::turns;

/// Per-session analysis used by the summary view.
struct SessionAnalysis {
    session_id: String,
    repo: Option<String>,
    total_tokens: u64,
    est_cost: f64,
    cache_read_pct: u64,
    /// (turn_number, tokens, signals, tool_summary)
    biggest_turn: Option<(usize, u64, Vec<String>, String)>,
}

pub fn run(store: &SqliteStore, since: Option<DateTime<Utc>>, json: bool) -> Result<()> {
    let s = store.summary(since)?;

    let pricing_config = pricing::load().ok();

    // -- per-session analysis --
    let mut total_input: u64 = 0;
    let mut total_output: u64 = 0;
    let mut total_cache_create: u64 = 0;
    let mut total_cache_read: u64 = 0;
    let mut sessions_with_tokens: u64 = 0;
    let mut total_est_cost: f64 = 0.0;
    let mut analyses: Vec<SessionAnalysis> = Vec::new();
    // (session_id, turn_number, tokens, signals, tool_summary)
    let mut all_turns: Vec<(String, usize, u64, Vec<String>, String)> = Vec::new();
    let mut repo_tokens: std::collections::HashMap<String, u64> =
        std::collections::HashMap::new();

    for (session_id, tp) in &s.transcript_paths {
        if let Ok(analysis) = transcript::analyze(Path::new(tp)) {
            let usage = &analysis.total;
            let total = usage.total_tokens();
            if total == 0 {
                continue;
            }

            total_input += usage.input_tokens;
            total_output += usage.output_tokens;
            total_cache_create += usage.cache_creation_input_tokens;
            total_cache_read += usage.cache_read_input_tokens;
            sessions_with_tokens += 1;

            let est = pricing_config
                .as_ref()
                .and_then(|c| c.profile_for(usage.model.as_deref()))
                .map(|p| {
                    p.estimate(
                        usage.input_tokens,
                        usage.output_tokens,
                        usage.cache_creation_input_tokens,
                        usage.cache_read_input_tokens,
                    )
                })
                .unwrap_or(0.0);
            total_est_cost += est;

            let repo = s
                .most_active
                .iter()
                .find(|(id, _, _)| id == session_id)
                .and_then(|(_, r, _)| r.clone());

            if let Some(ref r) = repo {
                *repo_tokens.entry(r.clone()).or_default() += total;
            }

            let cache_read_pct = if total > 0 {
                (usage.cache_read_input_tokens as f64 / total as f64 * 100.0) as u64
            } else {
                0
            };

            // Per-turn analysis: pair transcript turns with hook turns
            let events = store.get_events_for_session(session_id).unwrap_or_default();
            let turn_list = turns::extract_turns(&events);
            let per_turn = &analysis.per_turn;
            let offset = per_turn.len().saturating_sub(turn_list.len());

            let mut biggest_turn: Option<(usize, u64, Vec<String>, String)> = None;

            for (i, turn) in turn_list.iter().enumerate() {
                let turn_tokens = per_turn
                    .get(i + offset)
                    .map(|tu| tu.total_tokens())
                    .unwrap_or(0);

                if turn_tokens == 0 {
                    continue;
                }

                let mut signals = turn.signal_labels();
                // Check for expensive turn relative to session mean
                let mean = if !turn_list.is_empty() {
                    total / turn_list.len() as u64
                } else {
                    0
                };
                if mean > 0 && turn_tokens > mean * 3 && turn_tokens > 100_000 {
                    signals.push("expensive turn".to_string());
                }
                // Cache-heavy signal for individual turns
                if let Some(tu) = per_turn.get(i + offset) {
                    let turn_total = tu.total_tokens();
                    if turn_total > 0 {
                        let cr_pct =
                            (tu.cache_read_input_tokens as f64 / turn_total as f64 * 100.0) as u64;
                        if cr_pct >= 85 {
                            signals.push("context-heavy".to_string());
                        }
                    }
                }

                let tool_summary = turn.tool_summary();

                all_turns.push((
                    session_id.clone(),
                    turn.number,
                    turn_tokens,
                    signals.clone(),
                    tool_summary.clone(),
                ));

                if biggest_turn
                    .as_ref()
                    .map(|(_, t, _, _)| turn_tokens > *t)
                    .unwrap_or(true)
                {
                    biggest_turn = Some((turn.number, turn_tokens, signals, tool_summary));
                }
            }

            analyses.push(SessionAnalysis {
                session_id: session_id.clone(),
                repo,
                total_tokens: total,
                est_cost: est,
                cache_read_pct,
                biggest_turn,
            });
        }
    }

    // Sort sessions by tokens (primary metric)
    analyses.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
    // Sort all turns by tokens
    all_turns.sort_by(|a, b| b.2.cmp(&a.2));

    if json {
        return render_json(
            &s,
            &analyses,
            &all_turns,
            total_input,
            total_output,
            total_cache_create,
            total_cache_read,
            sessions_with_tokens,
            total_est_cost,
            &repo_tokens,
        );
    }

    // -- text output --
    if let Some(ref dt) = since {
        println!("Since: {}", dt.format("%Y-%m-%d %H:%M"));
        println!();
    }

    println!(
        "Sessions:   {} total ({} running, {} finished)",
        s.total_sessions, s.running_sessions, s.finished_sessions
    );
    println!("Events:     {}", s.total_events);
    println!("Tool calls: {}", s.total_tool_calls);

    if sessions_with_tokens > 0 {
        let grand_total = total_input + total_output + total_cache_create + total_cache_read;
        println!();
        println!("Token usage ({sessions_with_tokens} sessions with transcript data):");
        println!("  input:          {:>10}", fmt::tokens(total_input));
        println!("  output:         {:>10}", fmt::tokens(total_output));
        println!("  cache creation: {:>10}", fmt::tokens(total_cache_create));
        println!("  cache read:     {:>10}", fmt::tokens(total_cache_read));
        println!("  total:          {:>10}", fmt::tokens(grand_total));

        if pricing_config.is_some() && total_est_cost > 0.0 {
            println!("  est. cost:      {:>10}", fmt::cost(total_est_cost));
        }
    }

    if !s.top_tools.is_empty() {
        println!();
        println!("Top tools:");
        for (tool, count) in &s.top_tools {
            println!("  {:>6}  {tool}", count);
        }
    }

    if !s.top_repos.is_empty() {
        println!();
        println!("Top repos:");
        for (repo, count) in &s.top_repos {
            let tokens_str = repo_tokens
                .get(repo)
                .filter(|t| **t > 0)
                .map(|t| format!("  {}", fmt::tokens(*t)))
                .unwrap_or_default();
            println!(
                "  {:>6}  {}{}",
                count,
                fmt::ellipsize(repo, 50),
                tokens_str,
            );
        }
    }

    // -- biggest sessions by tokens --
    if !analyses.is_empty() {
        println!();
        println!("Biggest sessions by tokens:");
        for sa in analyses.iter().take(5) {
            let id_short = &sa.session_id[..sa.session_id.len().min(8)];
            let repo_display = sa
                .repo
                .as_deref()
                .map(|r| fmt::ellipsize(r, 30))
                .unwrap_or_else(|| "-".to_string());
            let cost_str = if sa.est_cost > 0.0 {
                format!("  ~{}", fmt::cost(sa.est_cost))
            } else {
                String::new()
            };
            let cache_str = if sa.cache_read_pct >= 80 {
                format!("  ({}% cache read)", sa.cache_read_pct)
            } else {
                String::new()
            };

            println!(
                "  {:<10} {:>10}{}{}  {}",
                id_short,
                fmt::tokens(sa.total_tokens),
                cost_str,
                cache_str,
                repo_display,
            );

            // Show dominant turn for this session
            if let Some((turn_num, turn_tokens, ref signals, ref tools)) = sa.biggest_turn {
                let pct = if sa.total_tokens > 0 {
                    (turn_tokens as f64 / sa.total_tokens as f64 * 100.0) as u64
                } else {
                    0
                };
                let signal_str = if signals.is_empty() {
                    String::new()
                } else {
                    format!("  [{}]", signals.join(", "))
                };
                println!(
                    "             └ turn #{turn_num}: {} ({pct}% of session)  {tools}{signal_str}",
                    fmt::tokens(turn_tokens),
                );
            }
        }
    }

    // -- biggest individual turns across all sessions --
    if all_turns.len() > 1 {
        println!();
        println!("Biggest turns by tokens:");
        for (session_id, turn_num, tokens, signals, tools) in all_turns.iter().take(5) {
            let id_short = &session_id[..session_id.len().min(8)];
            let signal_str = if signals.is_empty() {
                String::new()
            } else {
                format!("  [{}]", signals.join(", "))
            };
            println!(
                "  {:<10} #{:<3} {:>10}  {tools}{signal_str}",
                id_short,
                turn_num,
                fmt::tokens(*tokens),
            );
        }
    }

    // -- disclaimer --
    if pricing_config.is_some() && total_est_cost > 0.0 {
        println!();
        println!("Costs estimated from ~/.agentops/pricing.json. Not official billing.");
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn render_json(
    s: &crate::store::Summary,
    analyses: &[SessionAnalysis],
    all_turns: &[(String, usize, u64, Vec<String>, String)],
    total_input: u64,
    total_output: u64,
    total_cache_create: u64,
    total_cache_read: u64,
    sessions_with_tokens: u64,
    total_est_cost: f64,
    repo_tokens: &std::collections::HashMap<String, u64>,
) -> Result<()> {
    let grand_total = total_input + total_output + total_cache_create + total_cache_read;

    let sessions_json: Vec<serde_json::Value> = analyses
        .iter()
        .take(10)
        .map(|sa| {
            let bt = sa.biggest_turn.as_ref().map(|(num, tokens, signals, tools)| {
                json!({
                    "turn_number": num,
                    "tokens": tokens,
                    "signals": signals,
                    "tools": tools,
                })
            });
            json!({
                "session_id": sa.session_id,
                "repo": sa.repo,
                "total_tokens": sa.total_tokens,
                "estimated_cost_usd": sa.est_cost,
                "cache_read_pct": sa.cache_read_pct,
                "biggest_turn": bt,
            })
        })
        .collect();

    let turns_json: Vec<serde_json::Value> = all_turns
        .iter()
        .take(10)
        .map(|(sid, num, tokens, signals, tools)| {
            json!({
                "session_id": sid,
                "turn_number": num,
                "tokens": tokens,
                "signals": signals,
                "tools": tools,
            })
        })
        .collect();

    let top_tools_json: Vec<serde_json::Value> = s
        .top_tools
        .iter()
        .map(|(t, c)| json!({"name": t, "count": c}))
        .collect();
    let top_repos_json: Vec<serde_json::Value> = s
        .top_repos
        .iter()
        .map(|(r, c)| {
            let tokens = repo_tokens.get(r).copied().unwrap_or(0);
            json!({"path": r, "events": c, "tokens": tokens})
        })
        .collect();

    let obj = json!({
        "sessions": {
            "total": s.total_sessions,
            "running": s.running_sessions,
            "finished": s.finished_sessions,
        },
        "events": s.total_events,
        "tool_calls": s.total_tool_calls,
        "tokens": {
            "input": total_input,
            "output": total_output,
            "cache_creation": total_cache_create,
            "cache_read": total_cache_read,
            "total": grand_total,
            "sessions_with_data": sessions_with_tokens,
        },
        "estimated_cost_usd": total_est_cost,
        "top_tools": top_tools_json,
        "top_repos": top_repos_json,
        "biggest_sessions_by_tokens": sessions_json,
        "biggest_turns_by_tokens": turns_json,
    });
    println!("{}", serde_json::to_string_pretty(&obj)?);
    Ok(())
}

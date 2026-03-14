use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::path::Path;

use crate::fmt;
use crate::pricing;
use crate::store::SqliteStore;
use crate::transcript;

pub fn run(store: &SqliteStore, since: Option<DateTime<Utc>>, json: bool) -> Result<()> {
    let s = store.summary(since)?;

    let pricing_config = pricing::load().ok();

    // -- token usage and cost --
    let mut total_input: u64 = 0;
    let mut total_output: u64 = 0;
    let mut total_cache_create: u64 = 0;
    let mut total_cache_read: u64 = 0;
    let mut sessions_with_tokens: u64 = 0;
    let mut total_est_cost: f64 = 0.0;
    // (session_id, repo, total_tokens, est_cost)
    let mut per_session: Vec<(String, Option<String>, u64, f64)> = Vec::new();
    // (repo, total_tokens, est_cost)
    let mut repo_costs: std::collections::HashMap<String, (u64, f64)> =
        std::collections::HashMap::new();

    for (session_id, tp) in &s.transcript_paths {
        if let Ok(usage) = transcript::read_usage(Path::new(tp)) {
            let total = usage.total_tokens();
            if total > 0 {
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
                    let entry = repo_costs.entry(r.clone()).or_default();
                    entry.0 += total;
                    entry.1 += est;
                }

                per_session.push((session_id.clone(), repo, total, est));
            }
        }
    }

    if json {
        let grand_total = total_input + total_output + total_cache_create + total_cache_read;
        let mut by_cost = per_session.clone();
        by_cost.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        let top_by_cost: Vec<serde_json::Value> = by_cost
            .iter()
            .take(5)
            .map(|(id, repo, tokens, cost)| {
                json!({"session_id": id, "repo": repo, "tokens": tokens, "estimated_cost_usd": cost})
            })
            .collect();

        let top_tools_json: Vec<serde_json::Value> = s.top_tools.iter()
            .map(|(t, c)| json!({"name": t, "count": c}))
            .collect();
        let top_repos_json: Vec<serde_json::Value> = s.top_repos.iter()
            .map(|(r, c)| {
                let cost = repo_costs.get(r).map(|(_, c)| *c).unwrap_or(0.0);
                json!({"path": r, "events": c, "estimated_cost_usd": cost})
            })
            .collect();
        let most_active_json: Vec<serde_json::Value> = s.most_active.iter()
            .map(|(id, repo, count)| json!({"session_id": id, "repo": repo, "events": count}))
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
            "most_active_sessions": most_active_json,
            "top_sessions_by_cost": top_by_cost,
        });
        println!("{}", serde_json::to_string_pretty(&obj)?);
        return Ok(());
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
            println!();
            println!("Estimated total cost: {}", fmt::cost(total_est_cost));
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
            let cost_str = repo_costs
                .get(repo)
                .filter(|(_, c)| *c > 0.0)
                .map(|(_, c)| format!("  ~{}", fmt::cost(*c)))
                .unwrap_or_default();
            println!(
                "  {:>6}  {}{}",
                count,
                fmt::ellipsize(repo, 50),
                cost_str
            );
        }
    }

    if !s.most_active.is_empty() {
        println!();
        println!("Most active sessions:");
        for (id, repo, count) in &s.most_active {
            let id_short = &id[..id.len().min(8)];
            let repo_display = repo
                .as_deref()
                .map(|r| fmt::ellipsize(r, 45))
                .unwrap_or_else(|| "-".to_string());
            println!("  {:<10} {:>5} events  {}", id_short, count, repo_display);
        }
    }

    // Top sessions by estimated cost (more useful than by raw tokens)
    if per_session.iter().any(|(_, _, _, c)| *c > 0.0) {
        let mut by_cost = per_session.clone();
        by_cost.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        println!();
        println!("Top sessions by estimated cost:");
        for (id, repo, tokens, cost) in by_cost.iter().take(5) {
            let id_short = &id[..id.len().min(8)];
            let repo_display = repo
                .as_deref()
                .map(|r| fmt::ellipsize(r, 35))
                .unwrap_or_else(|| "-".to_string());
            println!(
                "  {:<10} {:>7}  {:>10}  {}",
                id_short,
                fmt::cost(*cost),
                fmt::tokens(*tokens),
                repo_display,
            );
        }
    } else if per_session.len() > 1 {
        // Fallback: show by tokens if no cost data
        let mut by_tokens = per_session;
        by_tokens.sort_by(|a, b| b.2.cmp(&a.2));
        println!();
        println!("Top sessions by tokens:");
        for (id, repo, total, _) in by_tokens.iter().take(5) {
            let id_short = &id[..id.len().min(8)];
            let repo_display = repo
                .as_deref()
                .map(|r| fmt::ellipsize(r, 45))
                .unwrap_or_else(|| "-".to_string());
            println!(
                "  {:<10} {:>10}  {}",
                id_short,
                fmt::tokens(*total),
                repo_display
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

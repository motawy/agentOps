use anyhow::Result;
use std::path::Path;

use crate::fmt;
use crate::store::SqliteStore;
use crate::transcript;

pub fn run(store: &SqliteStore) -> Result<()> {
    let s = store.summary()?;

    println!(
        "Sessions:   {} total ({} running, {} finished)",
        s.total_sessions, s.running_sessions, s.finished_sessions
    );
    println!("Events:     {}", s.total_events);
    println!("Tool calls: {}", s.total_tool_calls);

    // -- token usage --
    let mut total_input: u64 = 0;
    let mut total_output: u64 = 0;
    let mut total_cache_create: u64 = 0;
    let mut total_cache_read: u64 = 0;
    let mut sessions_with_tokens: u64 = 0;
    // (session_id, repo, total_tokens)
    let mut per_session: Vec<(String, Option<String>, u64)> = Vec::new();

    for (session_id, tp) in &s.transcript_paths {
        if let Ok(usage) = transcript::read_usage(Path::new(tp)) {
            let total = usage.total_tokens();
            if total > 0 {
                total_input += usage.input_tokens;
                total_output += usage.output_tokens;
                total_cache_create += usage.cache_creation_input_tokens;
                total_cache_read += usage.cache_read_input_tokens;
                sessions_with_tokens += 1;

                let repo = s
                    .most_active
                    .iter()
                    .find(|(id, _, _)| id == session_id)
                    .and_then(|(_, r, _)| r.clone());
                per_session.push((session_id.clone(), repo, total));
            }
        }
    }

    if sessions_with_tokens > 0 {
        let grand_total = total_input + total_output + total_cache_create + total_cache_read;
        println!();
        println!("Token usage ({sessions_with_tokens} sessions with transcript data):");
        println!("  input:          {:>10}", fmt::tokens(total_input));
        println!("  output:         {:>10}", fmt::tokens(total_output));
        println!("  cache creation: {:>10}", fmt::tokens(total_cache_create));
        println!("  cache read:     {:>10}", fmt::tokens(total_cache_read));
        println!("  total:          {:>10}", fmt::tokens(grand_total));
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
            println!("  {:>6}  {}", count, fmt::ellipsize(repo, 60));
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

    if per_session.len() > 1 {
        per_session.sort_by(|a, b| b.2.cmp(&a.2));
        println!();
        println!("Top sessions by tokens:");
        for (id, repo, total) in per_session.iter().take(5) {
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

    Ok(())
}

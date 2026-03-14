use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;

use crate::analysis::recommendations::{self, NotableTurn, PatternData, Recommendation};
use crate::fmt;
use crate::pricing;
use crate::store::SqliteStore;
use crate::transcript;
use crate::turns;

const IDLE_GAP_THRESHOLD_SECS: i64 = 600; // 10 minutes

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

/// Cross-session aggregate pattern counts.
#[derive(Default)]
struct PatternCounts {
    sessions_analyzed: u64,
    context_heavy_sessions: u64,  // ≥80% cache read
    sessions_with_idle_gaps: u64, // ≥1 idle gap ≥10min
    sessions_with_repeats: u64,   // ≥1 repeated command loop
    sessions_bash_heavy: u64,     // bash >50% of tool calls

    total_turns_analyzed: u64,
    expensive_turns: u64,         // >3x mean AND >100k
    expensive_bash_heavy: u64,    // expensive + bash-heavy
    expensive_read_heavy: u64,    // expensive + read-heavy
    expensive_edit_heavy: u64,    // expensive + edit-heavy
    expensive_context_heavy: u64, // expensive + ≥85% cache read
    read_heavy_turns: u64,        // all read-heavy turns

    /// command → count across sessions (only commands repeated ≥3x in a turn)
    repeated_commands: HashMap<String, u64>,

    avg_cache_read_pct: f64, // running sum, divided at render time
}

pub fn run(
    store: &SqliteStore,
    since: Option<DateTime<Utc>>,
    json: bool,
    explain: bool,
    emit_claude_md: bool,
) -> Result<()> {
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
    let mut repo_tokens: HashMap<String, u64> = HashMap::new();
    let mut patterns = PatternCounts::default();
    let mut notable_turns: Vec<NotableTurn> = Vec::new();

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

            // -- aggregate pattern tracking for this session --
            patterns.sessions_analyzed += 1;
            patterns.avg_cache_read_pct += cache_read_pct as f64;

            if cache_read_pct >= 80 {
                patterns.context_heavy_sessions += 1;
            }

            // Per-turn analysis: pair transcript turns with hook turns
            let events = store.get_events_for_session(session_id).unwrap_or_default();
            let turn_list = turns::extract_turns(&events);
            let per_turn = &analysis.per_turn;
            let offset = per_turn.len().saturating_sub(turn_list.len());

            let mean_tokens_per_turn = if !turn_list.is_empty() {
                total / turn_list.len() as u64
            } else {
                0
            };

            let mut session_has_idle_gap = false;
            let mut session_has_repeats = false;
            let mut session_total_bash: usize = 0;
            let mut session_total_tools: usize = 0;
            let mut biggest_turn: Option<(usize, u64, Vec<String>, String)> = None;

            for (i, turn) in turn_list.iter().enumerate() {
                let turn_tokens = per_turn
                    .get(i + offset)
                    .map(|tu| tu.total_tokens())
                    .unwrap_or(0);

                // Idle gap detection
                if i > 0 {
                    let prev_end = turn_list[i - 1]
                        .ended_at
                        .unwrap_or(turn_list[i - 1].started_at);
                    let gap_secs = (turn.started_at - prev_end).num_seconds();
                    if gap_secs >= IDLE_GAP_THRESHOLD_SECS {
                        session_has_idle_gap = true;
                    }
                }

                // Aggregate tool counts for bash-heavy detection
                let turn_bash = turn.tools.get("Bash").copied().unwrap_or(0);
                let turn_tools: usize = turn.tools.values().sum();
                session_total_bash += turn_bash;
                session_total_tools += turn_tools;

                // Track repeated commands
                let mut turn_repeated_commands: Vec<(String, usize)> = Vec::new();
                for signal in &turn.signals {
                    if let turns::Signal::RepeatedBash(cmd, count) = signal {
                        session_has_repeats = true;
                        // Normalize command for cross-session counting
                        let normalized = normalize_command(cmd);
                        *patterns.repeated_commands.entry(normalized.clone()).or_default() += 1;
                        turn_repeated_commands.push((normalized, *count));
                    }
                }

                if turn_tokens == 0 {
                    continue;
                }

                patterns.total_turns_analyzed += 1;

                let mut signals = turn.signal_labels();
                let is_expensive =
                    mean_tokens_per_turn > 0 && turn_tokens > mean_tokens_per_turn * 3 && turn_tokens > 100_000;
                if is_expensive {
                    signals.push("expensive turn".to_string());
                }

                // Cache-heavy signal for individual turns
                let turn_cache_read_pct = per_turn
                    .get(i + offset)
                    .map(|tu| {
                        let tt = tu.total_tokens();
                        if tt > 0 {
                            (tu.cache_read_input_tokens as f64 / tt as f64 * 100.0) as u64
                        } else {
                            0
                        }
                    })
                    .unwrap_or(0);
                let is_turn_context_heavy = turn_cache_read_pct >= 85;
                if is_turn_context_heavy {
                    signals.push("context-heavy".to_string());
                }

                // Classify expensive turns by behavior
                if is_expensive {
                    patterns.expensive_turns += 1;
                    let has_signal = |prefix: &str| {
                        turn.signal_labels()
                            .iter()
                            .any(|l| l.starts_with(prefix))
                    };
                    if has_signal("bash-heavy") {
                        patterns.expensive_bash_heavy += 1;
                    }
                    if has_signal("read-only") {
                        patterns.expensive_read_heavy += 1;
                    }
                    if has_signal("edit-heavy") {
                        patterns.expensive_edit_heavy += 1;
                    }
                    if is_turn_context_heavy {
                        patterns.expensive_context_heavy += 1;
                    }
                }

                let turn_read = turn.tools.get("Read").copied().unwrap_or(0);
                let turn_edit = turn.tools.get("Edit").copied().unwrap_or(0);

                if turn
                    .signals
                    .iter()
                    .any(|s| matches!(s, turns::Signal::ReadHeavyNoEdits(_)))
                {
                    patterns.read_heavy_turns += 1;
                }

                let tool_summary = turn.tool_summary();

                all_turns.push((
                    session_id.clone(),
                    turn.number,
                    turn_tokens,
                    signals.clone(),
                    tool_summary.clone(),
                ));

                // Collect notable turns for recommendation evidence
                let is_notable = is_expensive
                    || (turn_read >= 3 && turn_edit == 0)
                    || !turn_repeated_commands.is_empty()
                    || is_turn_context_heavy;

                if is_notable {
                    notable_turns.push(NotableTurn {
                        session_id: session_id.clone(),
                        turn_number: turn.number,
                        tokens: turn_tokens,
                        reads: turn_read,
                        edits: turn_edit,
                        bash_count: turn_bash,
                        cache_read_pct: turn_cache_read_pct,
                        is_expensive,
                        repeated_commands: turn_repeated_commands,
                    });
                }

                if biggest_turn
                    .as_ref()
                    .map(|(_, t, _, _)| turn_tokens > *t)
                    .unwrap_or(true)
                {
                    biggest_turn = Some((turn.number, turn_tokens, signals, tool_summary));
                }
            }

            if session_has_idle_gap {
                patterns.sessions_with_idle_gaps += 1;
            }
            if session_has_repeats {
                patterns.sessions_with_repeats += 1;
            }
            if session_total_tools > 0 && session_total_bash * 2 > session_total_tools {
                patterns.sessions_bash_heavy += 1;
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

    // -- build recommendations --
    let mut top_repeated: Vec<(String, u64)> = patterns
        .repeated_commands
        .iter()
        .filter(|(_, c)| **c >= 2)
        .map(|(cmd, count)| (cmd.clone(), *count))
        .collect();
    top_repeated.sort_by(|a, b| b.1.cmp(&a.1));

    let pattern_data = PatternData {
        sessions_analyzed: patterns.sessions_analyzed,
        context_heavy_sessions: patterns.context_heavy_sessions,
        sessions_with_repeats: patterns.sessions_with_repeats,
        sessions_with_idle_gaps: patterns.sessions_with_idle_gaps,
        expensive_turns: patterns.expensive_turns,
        expensive_read_heavy: patterns.expensive_read_heavy,
        expensive_context_heavy: patterns.expensive_context_heavy,
        read_heavy_turns: patterns.read_heavy_turns,
        avg_cache_read_pct: patterns.avg_cache_read_pct,
        repeated_commands: top_repeated,
        notable_turns,
    };

    let recs = recommendations::detect(&pattern_data);

    // -- emit-claude-md: print only snippets and exit --
    if emit_claude_md {
        render_emit_claude_md(&recs);
        return Ok(());
    }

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
            &patterns,
            &recs,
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

    // -- key findings --
    let grand_total = total_input + total_output + total_cache_create + total_cache_read;
    let findings = generate_key_findings(&analyses, grand_total, &patterns);
    if !findings.is_empty() {
        println!();
        println!("Key findings:");
        for f in &findings {
            println!("  - {f}");
        }
    }

    // -- observed patterns (metrics only) --
    render_patterns(&patterns);

    // -- recommendations --
    render_recommendations(&recs);

    // -- AI explanation --
    if explain {
        let payload = build_explain_payload(
            &all_turns,
            total_input,
            total_output,
            total_cache_create,
            total_cache_read,
            sessions_with_tokens,
            &patterns,
            since,
            &recs,
        );
        run_explain(&payload);
    }

    // -- disclaimer --
    if pricing_config.is_some() && total_est_cost > 0.0 {
        println!();
        println!("Costs estimated from ~/.agentops/pricing.json. Not official billing.");
    }

    Ok(())
}

/// Generate key findings: high-level conclusions from the data.
fn generate_key_findings(
    analyses: &[SessionAnalysis],
    grand_total: u64,
    patterns: &PatternCounts,
) -> Vec<String> {
    let mut findings = Vec::new();
    let n = patterns.sessions_analyzed;
    if n < 2 {
        return findings;
    }

    // Token concentration
    if analyses.len() >= 3 && grand_total > 0 {
        let top_n = 3.min(analyses.len());
        let top_tokens: u64 = analyses.iter().take(top_n).map(|a| a.total_tokens).sum();
        let pct = (top_tokens as f64 / grand_total as f64 * 100.0) as u64;
        if pct >= 70 {
            findings.push(format!(
                "{}% of tokens came from {} sessions.",
                pct, top_n,
            ));
        }
    }

    // Dominant cost driver
    let avg_cache = if n > 0 {
        (patterns.avg_cache_read_pct / n as f64) as u64
    } else {
        0
    };
    if avg_cache >= 70 {
        findings.push(format!(
            "Context dominates cost: avg {}% of tokens are cache reads.",
            avg_cache,
        ));
    }

    // Expensive turn pattern
    if patterns.expensive_turns >= 2 {
        if patterns.expensive_read_heavy * 2 >= patterns.expensive_turns
            && patterns.expensive_read_heavy >= 2
        {
            findings.push(
                "Most expensive turns were read-heavy (exploration without edits).".to_string(),
            );
        } else if patterns.expensive_context_heavy * 2 >= patterns.expensive_turns
            && patterns.expensive_context_heavy >= 2
        {
            findings.push(
                "Most expensive turns were context-heavy (accumulated session state).".to_string(),
            );
        }
    }

    findings
}

fn render_patterns(p: &PatternCounts) {
    if p.sessions_analyzed < 2 {
        return;
    }

    let n = p.sessions_analyzed;

    // Collect pattern lines (only show non-zero)
    let mut lines: Vec<String> = Vec::new();

    if p.context_heavy_sessions > 0 {
        lines.push(format!(
            "{}/{n} sessions were context-heavy (>=80% cache read)",
            p.context_heavy_sessions,
        ));
    }
    if p.sessions_bash_heavy > 0 {
        lines.push(format!(
            "{}/{n} sessions were bash-heavy (>50% tool calls were Bash)",
            p.sessions_bash_heavy,
        ));
    }
    if p.sessions_with_repeats > 0 {
        lines.push(format!(
            "{}/{n} sessions had repeated command loops",
            p.sessions_with_repeats,
        ));
    }
    if p.sessions_with_idle_gaps > 0 {
        lines.push(format!(
            "{}/{n} sessions had idle gaps (>=10min between turns)",
            p.sessions_with_idle_gaps,
        ));
    }
    if p.read_heavy_turns > 0 {
        lines.push(format!(
            "{} read-heavy turn{} across sessions",
            p.read_heavy_turns,
            if p.read_heavy_turns == 1 { "" } else { "s" },
        ));
    }

    if p.expensive_turns > 0 {
        let mut breakdown: Vec<String> = Vec::new();
        if p.expensive_context_heavy > 0 {
            breakdown.push(format!("{} context-heavy", p.expensive_context_heavy));
        }
        if p.expensive_bash_heavy > 0 {
            breakdown.push(format!("{} bash-heavy", p.expensive_bash_heavy));
        }
        if p.expensive_read_heavy > 0 {
            breakdown.push(format!("{} read-heavy", p.expensive_read_heavy));
        }
        if p.expensive_edit_heavy > 0 {
            breakdown.push(format!("{} edit-heavy", p.expensive_edit_heavy));
        }
        let detail = if breakdown.is_empty() {
            String::new()
        } else {
            format!(" ({})", breakdown.join(", "))
        };
        lines.push(format!(
            "{} expensive turn{}{detail}",
            p.expensive_turns,
            if p.expensive_turns == 1 { "" } else { "s" },
        ));
    }

    // Average cache read
    if n > 0 {
        let avg = (p.avg_cache_read_pct / n as f64) as u64;
        if avg > 0 {
            lines.push(format!("Avg cache read ratio: {avg}%"));
        }
    }

    // Top repeated commands across sessions
    let mut top_cmds: Vec<(&String, &u64)> = p
        .repeated_commands
        .iter()
        .filter(|(_, count)| **count >= 2) // only cross-session repeats
        .collect();
    top_cmds.sort_by(|a, b| b.1.cmp(a.1));

    if lines.is_empty() && top_cmds.is_empty() {
        return;
    }

    println!();
    println!("Observed patterns:");
    for line in &lines {
        println!("  {line}");
    }

    if !top_cmds.is_empty() {
        println!("  Most repeated commands:");
        for (cmd, count) in top_cmds.iter().take(3) {
            println!("    {count}x  {cmd}");
        }
    }
}

fn render_recommendations(recs: &[Recommendation]) {
    if recs.is_empty() {
        return;
    }

    println!();
    println!("Recommendations:");

    for (i, rec) in recs.iter().enumerate() {
        println!();
        println!("  #{} ({} priority)", i + 1, rec.priority);
        println!();
        println!("  Problem:");
        println!("    {}", rec.rationale);
        println!();
        println!("  Evidence:");
        for ev in &rec.evidence {
            println!("    {ev}");
        }
        println!();
        println!("  CLAUDE.md snippet ({}):", rec.snippet_title);
        for line in rec.snippet_body.lines() {
            println!("    {line}");
        }
    }
}

fn render_emit_claude_md(recs: &[Recommendation]) {
    if recs.is_empty() {
        println!("No recommendations. Analyzed patterns did not trigger any playbooks.");
        return;
    }

    println!("Suggested additions to CLAUDE.md");
    println!("--------------------------------");

    for rec in recs {
        println!();
        for line in rec.snippet_body.lines() {
            println!("{line}");
        }
    }
}

// -- AI explanation via `claude -p` --

const EXPLAIN_TIMEOUT_SECS: u64 = 15;

const EXPLAIN_SYSTEM_PROMPT: &str = "\
Analyze Claude Code usage metrics. 1-4 bullets, each with:
  Pattern: <observed fact with numbers>
  Why: <why it may matter>
  Try: <one action>
Plain text only. No markdown/bold. Hedged language only (may, likely, worth trying). \
Do not repeat already_recommended items. Cite only payload facts. Under 150 words.";

#[allow(clippy::too_many_arguments)]
fn build_explain_payload(
    all_turns: &[(String, usize, u64, Vec<String>, String)],
    total_input: u64,
    total_output: u64,
    total_cache_create: u64,
    total_cache_read: u64,
    sessions_with_tokens: u64,
    patterns: &PatternCounts,
    since: Option<DateTime<Utc>>,
    recs: &[Recommendation],
) -> serde_json::Value {
    let n = patterns.sessions_analyzed;

    let period = since
        .map(|dt| format!("since {}", dt.format("%Y-%m-%d")))
        .unwrap_or_else(|| "all time".to_string());

    let fmt_ratio = |count: u64| format!("{count}/{n}");

    let biggest_turns_json: Vec<serde_json::Value> = all_turns
        .iter()
        .take(3)
        .map(|(sid, num, tokens, signals, tools)| {
            let id_short = &sid[..sid.len().min(8)];
            json!({
                "session": id_short,
                "turn": num,
                "tokens": tokens,
                "signals": signals,
                "tools": tools,
            })
        })
        .collect();

    let mut top_repeated: Vec<(&String, &u64)> = patterns
        .repeated_commands
        .iter()
        .filter(|(_, c)| **c >= 2)
        .collect();
    top_repeated.sort_by(|a, b| b.1.cmp(a.1));
    let repeated_json: Vec<serde_json::Value> = top_repeated
        .iter()
        .take(3)
        .map(|(cmd, count)| json!({"command": cmd, "sessions": count}))
        .collect();

    let already_recommended: Vec<String> = recs
        .iter()
        .map(|r| format!("{}: {}", r.snippet_title, r.rationale))
        .collect();

    let avg_cache = if n > 0 {
        (patterns.avg_cache_read_pct / n as f64) as u64
    } else {
        0
    };

    let grand_total = total_input + total_output + total_cache_create + total_cache_read;
    let cache_read_pct = if grand_total > 0 {
        (total_cache_read as f64 / grand_total as f64 * 100.0) as u64
    } else {
        0
    };

    json!({
        "period": period,
        "sessions": sessions_with_tokens,
        "total_tokens": grand_total,
        "cache_read_pct": cache_read_pct,
        "patterns": {
            "context_heavy": fmt_ratio(patterns.context_heavy_sessions),
            "bash_heavy": fmt_ratio(patterns.sessions_bash_heavy),
            "repeats": fmt_ratio(patterns.sessions_with_repeats),
            "idle_gaps": fmt_ratio(patterns.sessions_with_idle_gaps),
            "avg_cache_read_pct": avg_cache,
            "expensive_turns": patterns.expensive_turns,
            "read_heavy_turns": patterns.read_heavy_turns,
        },
        "top_repeated_commands": repeated_json,
        "biggest_turns": biggest_turns_json,
        "already_recommended": already_recommended,
    })
}

fn run_explain(payload: &serde_json::Value) {
    use std::io::Write;

    let prompt = format!(
        "Metrics:\n{}",
        serde_json::to_string(payload).unwrap_or_default()
    );

    // Show loading indicator before spawning
    print!("\nAI analysis: generating...");
    let _ = std::io::stdout().flush();

    let mut child = match std::process::Command::new("claude")
        .arg("-p")
        .arg("--model")
        .arg("sonnet")
        .arg("--system-prompt")
        .arg(EXPLAIN_SYSTEM_PROMPT)
        .arg("--tools")
        .arg("")
        .arg("--disable-slash-commands")
        .arg("--setting-sources")
        .arg("")
        .env_remove("CLAUDECODE")
        .env_remove("CLAUDE_CODE_SSE_PORT")
        .env_remove("CLAUDE_CODE_ENTRYPOINT")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            clear_loading_line();
            eprintln!("AI analysis unavailable: failed to launch `claude`: {e}");
            return;
        }
    };

    // Write prompt to stdin, then close to signal EOF
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }

    // Save pid before moving child into the wait thread.
    // wait_with_output() drains stdout+stderr concurrently, which avoids
    // the pipe-buffer deadlock that a try_wait() poll loop would hit.
    let child_pid = child.id();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(child.wait_with_output());
    });

    let timeout = std::time::Duration::from_secs(EXPLAIN_TIMEOUT_SECS);
    match rx.recv_timeout(timeout) {
        Ok(Ok(output)) => {
            clear_loading_line();

            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stderr = stderr.trim();
                eprint!("AI analysis unavailable: `claude` exited with {}", output.status);
                if !stderr.is_empty() {
                    eprintln!(" ({stderr})");
                } else {
                    eprintln!();
                }
                return;
            }

            let text = String::from_utf8_lossy(&output.stdout);
            let text = text.trim();
            if text.is_empty() {
                eprintln!("AI analysis unavailable: empty response");
                return;
            }

            println!("AI analysis:");
            for line in text.lines() {
                println!("  {line}");
            }
        }
        Ok(Err(e)) => {
            clear_loading_line();
            eprintln!("AI analysis unavailable: {e}");
        }
        Err(_) => {
            // Timed out — kill via the saved pid
            let _ = std::process::Command::new("kill")
                .args(["-9", &child_pid.to_string()])
                .status();
            clear_loading_line();
            eprintln!(
                "AI analysis unavailable: timed out after {EXPLAIN_TIMEOUT_SECS}s"
            );
        }
    }
}

/// Clear the "generating..." loading line
fn clear_loading_line() {
    use std::io::Write;
    // \r returns to start of line, \x1b[2K clears entire line
    print!("\r\x1b[2K");
    let _ = std::io::stdout().flush();
}


/// Normalize a bash command for cross-session comparison.
/// Strips path prefixes and truncation markers to group equivalent commands.
fn normalize_command(cmd: &str) -> String {
    let cmd = cmd.trim_end_matches("...");
    // Strip common path prefixes to group e.g. `/home/user/.cargo/bin/cargo build` → `cargo build`
    if let Some(idx) = cmd.rfind('/') {
        cmd[idx + 1..].to_string()
    } else {
        cmd.to_string()
    }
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
    repo_tokens: &HashMap<String, u64>,
    patterns: &PatternCounts,
    recs: &[Recommendation],
) -> Result<()> {
    let grand_total = total_input + total_output + total_cache_create + total_cache_read;

    let sessions_json: Vec<serde_json::Value> = analyses
        .iter()
        .take(10)
        .map(|sa| {
            let bt = sa
                .biggest_turn
                .as_ref()
                .map(|(num, tokens, signals, tools)| {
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

    let n = patterns.sessions_analyzed;
    let avg_cache = if n > 0 {
        (patterns.avg_cache_read_pct / n as f64) as u64
    } else {
        0
    };

    let mut top_repeated: Vec<(&String, &u64)> = patterns
        .repeated_commands
        .iter()
        .filter(|(_, c)| **c >= 2)
        .collect();
    top_repeated.sort_by(|a, b| b.1.cmp(a.1));
    let repeated_json: Vec<serde_json::Value> = top_repeated
        .iter()
        .take(5)
        .map(|(cmd, count)| json!({"command": cmd, "sessions": count}))
        .collect();

    let recommendations_json: Vec<serde_json::Value> = recs
        .iter()
        .map(|r| {
            json!({
                "kind": format!("{}", r.kind),
                "priority": format!("{}", r.priority),
                "evidence": r.evidence,
                "rationale": r.rationale,
                "snippet_title": r.snippet_title,
                "snippet_body": r.snippet_body,
            })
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
        "patterns": {
            "sessions_analyzed": n,
            "context_heavy_sessions": patterns.context_heavy_sessions,
            "sessions_with_idle_gaps": patterns.sessions_with_idle_gaps,
            "sessions_with_repeats": patterns.sessions_with_repeats,
            "sessions_bash_heavy": patterns.sessions_bash_heavy,
            "avg_cache_read_pct": avg_cache,
            "expensive_turns": patterns.expensive_turns,
            "expensive_bash_heavy": patterns.expensive_bash_heavy,
            "expensive_read_heavy": patterns.expensive_read_heavy,
            "expensive_edit_heavy": patterns.expensive_edit_heavy,
            "expensive_context_heavy": patterns.expensive_context_heavy,
            "read_heavy_turns": patterns.read_heavy_turns,
            "top_repeated_commands": repeated_json,
        },
        "recommendations": recommendations_json,
    });
    println!("{}", serde_json::to_string_pretty(&obj)?);
    Ok(())
}

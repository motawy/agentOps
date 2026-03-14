use anyhow::Result;
use chrono::{DateTime, Utc};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;

use crate::analysis::recommendations::{self, NotableTurn, PatternData, Priority, Recommendation};
use crate::fmt;
use crate::pricing;
use crate::store::SqliteStore;
use crate::transcript;
use crate::turns;

const IDLE_GAP_THRESHOLD_SECS: i64 = 600; // 10 minutes

/// Per-session analysis used by the summary view.
pub(crate) struct SessionAnalysis {
    pub(crate) session_id: String,
    pub(crate) repo: Option<String>,
    pub(crate) total_tokens: u64,
    pub(crate) est_cost: f64,
    pub(crate) cache_read_pct: u64,
    pub(crate) flags: SessionFlags,
    pub(crate) top_tools: Vec<SessionToolUsage>,
    /// (turn_number, tokens, signals, tool_summary)
    pub(crate) biggest_turn: Option<(usize, u64, Vec<String>, String)>,
}

pub(crate) struct SessionToolUsage {
    pub(crate) name: String,
    pub(crate) count: usize,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct SessionFlags {
    pub(crate) context_heavy: bool,
    pub(crate) read_heavy: bool,
    pub(crate) bash_heavy: bool,
    pub(crate) repeated_loop: bool,
    pub(crate) expensive: bool,
}

pub(crate) struct TurnAnalysis {
    pub(crate) session_id: String,
    pub(crate) turn_number: usize,
    pub(crate) tokens: u64,
    pub(crate) signals: Vec<String>,
    pub(crate) tool_summary: String,
    pub(crate) cache_read_pct: u64,
    pub(crate) read_count: usize,
    pub(crate) edit_count: usize,
    pub(crate) repeated_commands: Vec<(String, usize)>,
    pub(crate) is_expensive: bool,
    pub(crate) is_read_heavy: bool,
    pub(crate) is_context_heavy: bool,
    pub(crate) is_repeated_loop: bool,
}

pub(crate) struct ConcentrationMetrics {
    pub(crate) top_3_sessions_pct: u64,
    pub(crate) top_5_turns_pct: u64,
    pub(crate) median_session_tokens: u64,
    pub(crate) max_session_tokens: u64,
    pub(crate) median_turn_tokens: u64,
    pub(crate) max_turn_tokens: u64,
    pub(crate) top_3_sessions_cost_pct: Option<u64>,
}

pub(crate) struct CostDriver {
    pub(crate) title: String,
    pub(crate) why: String,
    pub(crate) evidence: String,
    pub(crate) score: u64,
}

pub(crate) struct HeadlineMetrics {
    pub(crate) total_sessions: i64,
    pub(crate) running_sessions: i64,
    pub(crate) finished_sessions: i64,
    pub(crate) total_events: i64,
    pub(crate) total_tool_calls: i64,
    pub(crate) total_input: u64,
    pub(crate) total_output: u64,
    pub(crate) total_cache_create: u64,
    pub(crate) total_cache_read: u64,
    pub(crate) grand_total: u64,
    pub(crate) sessions_with_tokens: u64,
    pub(crate) total_est_cost: f64,
}

pub(crate) struct ToolUsage {
    pub(crate) name: String,
    pub(crate) count: i64,
}

pub(crate) struct RepoUsage {
    pub(crate) path: String,
    pub(crate) event_count: i64,
    pub(crate) tokens: u64,
}

pub(crate) struct SummaryReport {
    pub(crate) since: Option<DateTime<Utc>>,
    pub(crate) headline: HeadlineMetrics,
    pub(crate) top_tools: Vec<ToolUsage>,
    pub(crate) top_repos: Vec<RepoUsage>,
    pub(crate) sessions: Vec<SessionAnalysis>,
    pub(crate) turns: Vec<TurnAnalysis>,
    pub(crate) key_findings: Vec<String>,
    pub(crate) concentration: ConcentrationMetrics,
    pub(crate) observed_patterns: Vec<String>,
    pub(crate) cost_drivers: Vec<CostDriver>,
    pub(crate) recommendations: Vec<Recommendation>,
    pub(crate) pricing_enabled: bool,
}

struct CompactRecommendation {
    priority: Priority,
    title: String,
    why: String,
    action: String,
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
    context_heavy_session_tokens: u64,
    read_heavy_turn_tokens: u64,
    repeated_loop_turn_tokens: u64,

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
    let report = build_report(store, since)?;

    if emit_claude_md {
        render_emit_claude_md(&report.recommendations);
        return Ok(());
    }

    if json {
        return render_json(&report);
    }

    if explain {
        let ai_notes = fetch_ai_notes(&report);
        render_detailed_report(&report, &ai_notes);
    } else {
        render_compact_report(&report);
    }

    if report.pricing_enabled && report.headline.total_est_cost > 0.0 {
        println!();
        println!("Costs estimated from ~/.agentops/pricing.json. Not official billing.");
    }

    Ok(())
}

pub(crate) fn build_report(
    store: &SqliteStore,
    since: Option<DateTime<Utc>>,
) -> Result<SummaryReport> {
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
    let mut all_turns: Vec<TurnAnalysis> = Vec::new();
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
                patterns.context_heavy_session_tokens += total;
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
            let mut session_has_read_heavy = false;
            let mut session_has_expensive = false;
            let mut session_total_bash: usize = 0;
            let mut session_total_tools: usize = 0;
            let mut biggest_turn: Option<(usize, u64, Vec<String>, String)> = None;
            let tool_totals = session_tool_totals(&events);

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
                        *patterns
                            .repeated_commands
                            .entry(normalized.clone())
                            .or_default() += 1;
                        turn_repeated_commands.push((normalized, *count));
                    }
                }

                if turn_tokens == 0 {
                    continue;
                }

                patterns.total_turns_analyzed += 1;

                let mut signals = turn.signal_labels();
                let is_expensive = mean_tokens_per_turn > 0
                    && turn_tokens > mean_tokens_per_turn * 3
                    && turn_tokens > 100_000;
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
                    session_has_expensive = true;
                    let has_signal =
                        |prefix: &str| turn.signal_labels().iter().any(|l| l.starts_with(prefix));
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
                let is_read_heavy = turn
                    .signals
                    .iter()
                    .any(|s| matches!(s, turns::Signal::ReadHeavyNoEdits(_)));
                let is_repeated_loop = !turn_repeated_commands.is_empty();

                if is_read_heavy {
                    patterns.read_heavy_turns += 1;
                    patterns.read_heavy_turn_tokens += turn_tokens;
                    session_has_read_heavy = true;
                }

                if is_repeated_loop {
                    patterns.repeated_loop_turn_tokens += turn_tokens;
                }

                let tool_summary = turn.tool_summary();

                all_turns.push(TurnAnalysis {
                    session_id: session_id.clone(),
                    turn_number: turn.number,
                    tokens: turn_tokens,
                    signals: signals.clone(),
                    tool_summary: tool_summary.clone(),
                    cache_read_pct: turn_cache_read_pct,
                    read_count: turn_read,
                    edit_count: turn_edit,
                    repeated_commands: turn_repeated_commands.clone(),
                    is_expensive,
                    is_read_heavy,
                    is_context_heavy: is_turn_context_heavy,
                    is_repeated_loop,
                });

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
            let session_bash_heavy =
                session_total_tools > 0 && session_total_bash * 2 > session_total_tools;
            if session_bash_heavy {
                patterns.sessions_bash_heavy += 1;
            }

            analyses.push(SessionAnalysis {
                session_id: session_id.clone(),
                repo,
                total_tokens: total,
                est_cost: est,
                cache_read_pct,
                flags: SessionFlags {
                    context_heavy: cache_read_pct >= 80,
                    read_heavy: session_has_read_heavy,
                    bash_heavy: session_bash_heavy,
                    repeated_loop: session_has_repeats,
                    expensive: session_has_expensive,
                },
                top_tools: tool_totals,
                biggest_turn,
            });
        }
    }

    // Sort sessions by tokens (primary metric)
    analyses.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
    // Sort all turns by tokens
    all_turns.sort_by(|a, b| b.tokens.cmp(&a.tokens));

    // -- build recommendations --
    let mut top_repeated: Vec<(String, u64)> = patterns
        .repeated_commands
        .iter()
        .filter(|(_, c)| **c >= 2)
        .map(|(cmd, count)| (cmd.clone(), *count))
        .collect();
    top_repeated.sort_by(|a, b| b.1.cmp(&a.1));
    let grand_total = total_input + total_output + total_cache_create + total_cache_read;

    let pattern_data = PatternData {
        sessions_analyzed: patterns.sessions_analyzed,
        total_tokens: grand_total,
        context_heavy_sessions: patterns.context_heavy_sessions,
        context_heavy_session_tokens: patterns.context_heavy_session_tokens,
        sessions_with_repeats: patterns.sessions_with_repeats,
        repeated_loop_turn_tokens: patterns.repeated_loop_turn_tokens,
        expensive_turns: patterns.expensive_turns,
        expensive_read_heavy: patterns.expensive_read_heavy,
        expensive_context_heavy: patterns.expensive_context_heavy,
        read_heavy_turns: patterns.read_heavy_turns,
        read_heavy_turn_tokens: patterns.read_heavy_turn_tokens,
        repeated_commands: top_repeated,
        notable_turns,
    };

    let recs = recommendations::detect(&pattern_data);
    let concentration = compute_concentration_metrics(&analyses, &all_turns, grand_total);
    let drivers = rank_cost_drivers(&analyses, &all_turns, grand_total, &patterns);
    let findings = generate_key_findings(&drivers, &concentration);
    let observed_patterns = collect_observed_patterns(&patterns);

    Ok(SummaryReport {
        since,
        headline: HeadlineMetrics {
            total_sessions: s.total_sessions,
            running_sessions: s.running_sessions,
            finished_sessions: s.finished_sessions,
            total_events: s.total_events,
            total_tool_calls: s.total_tool_calls,
            total_input,
            total_output,
            total_cache_create,
            total_cache_read,
            grand_total,
            sessions_with_tokens,
            total_est_cost,
        },
        top_tools: s
            .top_tools
            .iter()
            .map(|(name, count)| ToolUsage {
                name: name.clone(),
                count: *count,
            })
            .collect(),
        top_repos: s
            .top_repos
            .iter()
            .map(|(path, event_count)| RepoUsage {
                path: path.clone(),
                event_count: *event_count,
                tokens: repo_tokens.get(path).copied().unwrap_or(0),
            })
            .collect(),
        sessions: analyses,
        turns: all_turns,
        key_findings: findings,
        concentration,
        observed_patterns,
        cost_drivers: drivers,
        recommendations: recs,
        pricing_enabled: pricing_config.is_some(),
    })
}

fn session_tool_totals(events: &[crate::models::event::Event]) -> Vec<SessionToolUsage> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for event in events {
        if event.event_type == crate::models::event::EventType::PreToolUse {
            if let Some(ref name) = event.tool_name {
                *counts.entry(name.clone()).or_default() += 1;
            }
        }
    }

    let mut tools: Vec<SessionToolUsage> = counts
        .into_iter()
        .map(|(name, count)| SessionToolUsage { name, count })
        .collect();
    tools.sort_by(|a, b| b.count.cmp(&a.count));
    tools.truncate(5);
    tools
}

fn render_compact_report(report: &SummaryReport) {
    render_report_header(report);
    render_token_usage(report);
    render_top_tools(&report.top_tools);
    render_top_repos(&report.top_repos);
    render_biggest_sessions(&report.sessions[..report.sessions.len().min(5)]);
    render_key_findings(&report.key_findings);
    render_compact_recommendations(&report.recommendations);
}

fn render_detailed_report(report: &SummaryReport, ai_notes: &[AiNote]) {
    render_report_header(report);
    render_token_usage(report);
    render_top_tools(&report.top_tools);
    render_top_repos(&report.top_repos);
    render_biggest_sessions(&report.sessions[..report.sessions.len().min(5)]);
    render_biggest_turns(&report.turns[..report.turns.len().min(5)]);
    render_key_findings(&report.key_findings);
    render_cost_concentration(&report.concentration, report.headline.total_est_cost);
    render_observed_patterns(&report.observed_patterns);
    render_cost_drivers(&report.cost_drivers);
    render_recommendations(&report.recommendations);
    render_ai_notes(ai_notes);
}

fn render_report_header(report: &SummaryReport) {
    if let Some(ref dt) = report.since {
        println!("Since: {}", dt.format("%Y-%m-%d %H:%M"));
        println!();
    }

    println!(
        "Sessions:   {} total ({} running, {} finished)",
        report.headline.total_sessions,
        report.headline.running_sessions,
        report.headline.finished_sessions
    );
    println!("Events:     {}", report.headline.total_events);
    println!("Tool calls: {}", report.headline.total_tool_calls);
}

fn render_token_usage(report: &SummaryReport) {
    if report.headline.sessions_with_tokens == 0 {
        return;
    }

    println!();
    println!(
        "Token usage ({} sessions with transcript data):",
        report.headline.sessions_with_tokens
    );
    println!(
        "  input:          {:>10}",
        fmt::tokens(report.headline.total_input)
    );
    println!(
        "  output:         {:>10}",
        fmt::tokens(report.headline.total_output)
    );
    println!(
        "  cache creation: {:>10}",
        fmt::tokens(report.headline.total_cache_create)
    );
    println!(
        "  cache read:     {:>10}",
        fmt::tokens(report.headline.total_cache_read)
    );
    println!(
        "  total:          {:>10}",
        fmt::tokens(report.headline.grand_total)
    );

    if report.pricing_enabled && report.headline.total_est_cost > 0.0 {
        println!(
            "  est. cost:      {:>10}",
            fmt::cost(report.headline.total_est_cost)
        );
    }
}

fn render_top_tools(top_tools: &[ToolUsage]) {
    if top_tools.is_empty() {
        return;
    }

    println!();
    println!("Top tools:");
    for tool in top_tools {
        println!("  {:>6}  {}", tool.count, tool.name);
    }
}

fn render_top_repos(top_repos: &[RepoUsage]) {
    if top_repos.is_empty() {
        return;
    }

    println!();
    println!("Top repos:");
    for repo in top_repos {
        let tokens_str = if repo.tokens > 0 {
            format!("  {}", fmt::tokens(repo.tokens))
        } else {
            String::new()
        };
        println!(
            "  {:>6}  {}{}",
            repo.event_count,
            fmt::ellipsize(&repo.path, 50),
            tokens_str
        );
    }
}

fn render_biggest_sessions(sessions: &[SessionAnalysis]) {
    if sessions.is_empty() {
        return;
    }

    println!();
    println!("Biggest sessions:");
    for session in sessions {
        let id_short = &session.session_id[..session.session_id.len().min(8)];
        let repo_display = session
            .repo
            .as_deref()
            .map(|r| fmt::ellipsize(r, 30))
            .unwrap_or_else(|| "-".to_string());
        let cost_str = if session.est_cost > 0.0 {
            format!("  ~{}", fmt::cost(session.est_cost))
        } else {
            String::new()
        };
        let cache_str = if session.cache_read_pct >= 80 {
            format!("  ({}% cache read)", session.cache_read_pct)
        } else {
            String::new()
        };

        println!(
            "  {:<10} {:>10}{}{}  {}",
            id_short,
            fmt::tokens(session.total_tokens),
            cost_str,
            cache_str,
            repo_display,
        );

        if let Some((turn_num, turn_tokens, ref signals, ref tools)) = session.biggest_turn {
            let pct = if session.total_tokens > 0 {
                (turn_tokens as f64 / session.total_tokens as f64 * 100.0) as u64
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

fn render_biggest_turns(turns: &[TurnAnalysis]) {
    if turns.is_empty() {
        return;
    }

    println!();
    println!("Biggest turns:");
    for turn in turns {
        let id_short = &turn.session_id[..turn.session_id.len().min(8)];
        let signal_str = if turn.signals.is_empty() {
            String::new()
        } else {
            format!("  [{}]", turn.signals.join(", "))
        };
        println!(
            "  {:<10} #{:<3} {:>10}  {}{}",
            id_short,
            turn.turn_number,
            fmt::tokens(turn.tokens),
            turn.tool_summary,
            signal_str,
        );
    }
}

fn render_key_findings(findings: &[String]) {
    if findings.is_empty() {
        return;
    }

    println!();
    println!("Key findings:");
    for finding in findings {
        println!("  - {finding}");
    }
}

fn render_compact_recommendations(recs: &[Recommendation]) {
    let compact = compact_recommendations(recs);
    if compact.is_empty() {
        return;
    }

    println!();
    println!("Recommendations:");
    for (i, rec) in compact.iter().enumerate() {
        println!(
            "  #{} {:<6} {}",
            i + 1,
            format!("{}", rec.priority),
            rec.title
        );
        println!("      Why: {}", rec.why);
        println!("      Action: {}", rec.action);
        println!();
    }
}

fn compact_recommendations(recs: &[Recommendation]) -> Vec<CompactRecommendation> {
    recs.iter()
        .map(|rec| CompactRecommendation {
            priority: rec.priority,
            title: rec.snippet_title.clone(),
            why: rec.evidence.clone(),
            action: rec.action.clone(),
        })
        .collect()
}

fn render_observed_patterns(lines: &[String]) {
    if lines.is_empty() {
        return;
    }

    println!();
    println!("Observed patterns:");
    for line in lines {
        println!("  {line}");
    }
}

fn render_ai_notes(ai_notes: &[AiNote]) {
    if ai_notes.is_empty() {
        return;
    }

    println!();
    println!("AI notes:");
    for (i, note) in ai_notes.iter().take(2).enumerate() {
        println!("  {}. {}", i + 1, note.title);
        println!("     Evidence: {}", note.evidence);
        println!("     Suggestion: {}", note.suggestion);
    }
}

/// Generate key findings: high-level conclusions from the data.
fn generate_key_findings(
    drivers: &[CostDriver],
    concentration: &ConcentrationMetrics,
) -> Vec<String> {
    let mut findings = Vec::new();
    if concentration.max_session_tokens == 0 {
        return findings;
    }

    if concentration.top_3_sessions_pct >= 70 {
        findings.push(format!(
            "Top 3 sessions account for {}% of total tokens.",
            concentration.top_3_sessions_pct
        ));
    }

    if let Some(primary) = drivers.first() {
        findings.push(match primary.title.as_str() {
            "Context-heavy sessions" => {
                "The largest cost driver was long context-heavy sessions, not output size."
                    .to_string()
            }
            "Exploration-heavy turns" => {
                "The largest cost driver was read-heavy exploration before edits began."
                    .to_string()
            }
            "Repeated validation loops" => {
                "The largest cost driver was repeated validation work rather than new implementation."
                    .to_string()
            }
            _ => format!("The largest cost driver was {}.", primary.title.to_lowercase()),
        });
    }

    if drivers.len() > 1 {
        let secondary: Vec<&str> = drivers
            .iter()
            .skip(1)
            .take(2)
            .map(|driver| match driver.title.as_str() {
                "Context-heavy sessions" => "context-heavy sessions",
                "Exploration-heavy turns" => "read-heavy exploration",
                "Repeated validation loops" => "repeated validation loops",
                _ => driver.title.as_str(),
            })
            .collect();

        if !secondary.is_empty() {
            findings.push(format!(
                "{} were secondary waste sources.",
                join_labels(&secondary)
            ));
        }
    }

    findings.truncate(3);
    findings
}

fn join_labels(labels: &[&str]) -> String {
    match labels {
        [] => String::new(),
        [one] => capitalize_label(one),
        [first, second] => format!("{} and {}", capitalize_label(first), second),
        _ => {
            let mut items = labels.to_vec();
            let last = items.pop().unwrap();
            format!("{} and {}", capitalize_label(&items.join(", ")), last)
        }
    }
}

fn capitalize_label(label: &str) -> String {
    let mut chars = label.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

fn compute_concentration_metrics(
    analyses: &[SessionAnalysis],
    all_turns: &[TurnAnalysis],
    grand_total: u64,
) -> ConcentrationMetrics {
    let session_tokens: Vec<u64> = analyses.iter().map(|a| a.total_tokens).collect();
    let turn_tokens: Vec<u64> = all_turns.iter().map(|t| t.tokens).collect();
    let total_est_cost: f64 = analyses.iter().map(|a| a.est_cost).sum();
    let top_3_cost: f64 = analyses.iter().take(3).map(|a| a.est_cost).sum();

    ConcentrationMetrics {
        top_3_sessions_pct: pct_of(
            analyses.iter().take(3).map(|a| a.total_tokens).sum(),
            grand_total,
        ),
        top_5_turns_pct: pct_of(
            all_turns.iter().take(5).map(|t| t.tokens).sum(),
            grand_total,
        ),
        median_session_tokens: median(&session_tokens),
        max_session_tokens: session_tokens.into_iter().max().unwrap_or(0),
        median_turn_tokens: median(&turn_tokens),
        max_turn_tokens: turn_tokens.into_iter().max().unwrap_or(0),
        top_3_sessions_cost_pct: if total_est_cost > 0.0 {
            Some(((top_3_cost / total_est_cost) * 100.0) as u64)
        } else {
            None
        },
    }
}

fn median(values: &[u64]) -> u64 {
    if values.is_empty() {
        return 0;
    }

    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 0 {
        (sorted[mid - 1] + sorted[mid]) / 2
    } else {
        sorted[mid]
    }
}

fn pct_of(part: u64, total: u64) -> u64 {
    if total == 0 {
        0
    } else {
        ((part as f64 / total as f64) * 100.0) as u64
    }
}

fn render_cost_concentration(concentration: &ConcentrationMetrics, total_est_cost: f64) {
    if concentration.max_session_tokens == 0 && concentration.max_turn_tokens == 0 {
        return;
    }

    println!();
    println!("Cost concentration:");
    println!(
        "  Top 3 sessions: {}% of total tokens",
        concentration.top_3_sessions_pct
    );
    println!(
        "  Top 5 turns:    {}% of total tokens",
        concentration.top_5_turns_pct
    );
    println!(
        "  Median session: {} vs max {}",
        fmt::tokens(concentration.median_session_tokens),
        fmt::tokens(concentration.max_session_tokens),
    );
    println!(
        "  Median turn:    {} vs max {}",
        fmt::tokens(concentration.median_turn_tokens),
        fmt::tokens(concentration.max_turn_tokens),
    );
    if total_est_cost > 0.0 {
        if let Some(cost_pct) = concentration.top_3_sessions_cost_pct {
            println!("  Top 3 sessions: {}% of estimated cost", cost_pct);
        }
    }
}

fn collect_observed_patterns(p: &PatternCounts) -> Vec<String> {
    if p.sessions_analyzed < 2 {
        return Vec::new();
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

    for (cmd, count) in top_cmds.iter().take(3) {
        lines.push(format!("Repeated command across sessions: {count}x  {cmd}"));
    }

    lines
}

fn rank_cost_drivers(
    analyses: &[SessionAnalysis],
    all_turns: &[TurnAnalysis],
    grand_total: u64,
    patterns: &PatternCounts,
) -> Vec<CostDriver> {
    let mut drivers = Vec::new();

    if patterns.context_heavy_session_tokens > 0 {
        let mut top_sessions: Vec<&SessionAnalysis> =
            analyses.iter().filter(|s| s.cache_read_pct >= 80).collect();
        top_sessions.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
        let example = top_sessions
            .iter()
            .take(1)
            .map(|s| {
                format!(
                    "{} ({} tokens, {}% cache read)",
                    &s.session_id[..s.session_id.len().min(8)],
                    fmt::tokens(s.total_tokens),
                    s.cache_read_pct
                )
            })
            .next();

        drivers.push(CostDriver {
            title: "Context-heavy sessions".to_string(),
            why: "dominant source of token spend in this dataset.".to_string(),
            evidence: format!(
                "{}/{} sessions were context-heavy; those sessions accounted for {} of total tokens{}",
                patterns.context_heavy_sessions,
                patterns.sessions_analyzed,
                format!("{}%", pct_of(patterns.context_heavy_session_tokens, grand_total)),
                if let Some(example) = &example {
                    format!("; largest example was {example}.")
                } else {
                    ".".to_string()
                }
            ),
            score: patterns.context_heavy_session_tokens,
        });
    }

    if patterns.read_heavy_turn_tokens > 0 {
        let examples = all_turns
            .iter()
            .filter(|t| t.is_read_heavy)
            .take(3)
            .map(|t| {
                format!(
                    "{}#{} ({} tokens, {} reads, {} edits)",
                    &t.session_id[..t.session_id.len().min(8)],
                    t.turn_number,
                    fmt::tokens(t.tokens),
                    t.read_count,
                    t.edit_count
                )
            })
            .collect::<Vec<_>>();

        drivers.push(CostDriver {
            title: "Exploration-heavy turns".to_string(),
            why: "large read-only turns consumed significant tokens without edits.".to_string(),
            evidence: if let Some(example) = examples.first() {
                format!(
                    "{} read-heavy turns consumed {}; largest was {}.",
                    patterns.read_heavy_turns,
                    fmt::tokens(patterns.read_heavy_turn_tokens),
                    example,
                )
            } else {
                format!(
                    "{} read-heavy turns consumed {}.",
                    patterns.read_heavy_turns,
                    fmt::tokens(patterns.read_heavy_turn_tokens)
                )
            },
            score: patterns.read_heavy_turn_tokens,
        });
    }

    if patterns.repeated_loop_turn_tokens > 0 {
        let mut repeated: Vec<(&String, &u64)> = patterns
            .repeated_commands
            .iter()
            .filter(|(_, c)| **c >= 2)
            .collect();
        repeated.sort_by(|a, b| b.1.cmp(a.1));
        let command_evidence = repeated
            .iter()
            .take(3)
            .map(|(cmd, count)| format!("{count}x {cmd}"))
            .collect::<Vec<_>>();

        drivers.push(CostDriver {
            title: "Repeated validation loops".to_string(),
            why: "recurring but smaller source of waste.".to_string(),
            evidence: if let Some(command) = command_evidence.first() {
                format!(
                    "Repeated-command turns consumed {} across {} sessions; most repeated command was {}.",
                    fmt::tokens(patterns.repeated_loop_turn_tokens),
                    patterns.sessions_with_repeats,
                    command,
                )
            } else {
                format!(
                    "Repeated-command turns consumed {} across {} sessions.",
                    fmt::tokens(patterns.repeated_loop_turn_tokens),
                    patterns.sessions_with_repeats
                )
            },
            score: patterns.repeated_loop_turn_tokens,
        });
    }

    drivers.sort_by(|a, b| b.score.cmp(&a.score));
    drivers
}

fn render_cost_drivers(drivers: &[CostDriver]) {
    if drivers.is_empty() {
        return;
    }

    println!();
    println!("Cost drivers:");
    for (i, driver) in drivers.iter().enumerate() {
        println!("  {}. {}", i + 1, driver.title);
        println!("     Why: {}", driver.why);
        println!("     Evidence: {}", driver.evidence);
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
        println!("  Recommendation #{} ({} priority)", i + 1, rec.priority);
        println!("  Problem:");
        println!("    {}", rec.problem);
        println!("  Evidence:");
        println!("    {}", rec.evidence);
        println!("  Impact:");
        println!("    {}", rec.impact);
        println!("  Action:");
        println!("    {}", rec.action);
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
        println!("### {}", rec.snippet_title);
        println!("Reason: {}", rec.reason);
        println!();
        for line in rec.snippet_body.lines() {
            println!("{line}");
        }
    }
}

// -- AI explanation via `claude -p` --

const EXPLAIN_TIMEOUT_SECS: u64 = 15;

const EXPLAIN_SYSTEM_PROMPT: &str = "\
Generate optional AI notes for a Claude Code optimization report.
Return JSON only: {\"notes\":[{\"title\":\"...\",\"evidence\":\"...\",\"suggestion\":\"...\"}]}
Rules:
- Return at most 2 notes.
- Return an empty notes array if you cannot add value beyond the deterministic findings.
- Each note must build on the supplied findings/drivers, not restate them.
- Each note must include one concrete operational suggestion.
- Use decisive wording. Do not use: may, might, consider, worth trying, could.
- Cite only facts present in the payload.
- Keep each field to one sentence.";

fn build_explain_payload(report: &SummaryReport) -> serde_json::Value {
    let period = report
        .since
        .map(|dt| format!("since {}", dt.format("%Y-%m-%d")))
        .unwrap_or_else(|| "all time".to_string());

    let biggest_turns_json: Vec<serde_json::Value> = report
        .turns
        .iter()
        .take(3)
        .map(|turn| {
            let id_short = &turn.session_id[..turn.session_id.len().min(8)];
            json!({
                "session": id_short,
                "turn": turn.turn_number,
                "tokens": turn.tokens,
                "cache_read_pct": turn.cache_read_pct,
                "signals": &turn.signals,
                "tools": &turn.tool_summary,
            })
        })
        .collect();

    let top_sessions_json: Vec<serde_json::Value> = report
        .sessions
        .iter()
        .take(3)
        .map(|session| {
            json!({
                "session": &session.session_id[..session.session_id.len().min(8)],
                "tokens": session.total_tokens,
                "cache_read_pct": session.cache_read_pct,
                "estimated_cost_usd": session.est_cost,
            })
        })
        .collect();

    let repeated_json: Vec<serde_json::Value> = report
        .observed_patterns
        .iter()
        .filter(|line| line.starts_with("Repeated command across sessions:"))
        .take(3)
        .map(|line| json!({ "line": line }))
        .collect();

    let recommendations_json: Vec<serde_json::Value> = report
        .recommendations
        .iter()
        .map(|r| {
            json!({
                "title": &r.snippet_title,
                "reason": &r.reason,
                "problem": &r.problem,
                "impact": &r.impact,
                "action": &r.action,
            })
        })
        .collect();

    let cache_read_pct = if report.headline.grand_total > 0 {
        (report.headline.total_cache_read as f64 / report.headline.grand_total as f64 * 100.0)
            as u64
    } else {
        0
    };

    json!({
        "period": period,
        "sessions": report.headline.sessions_with_tokens,
        "total_tokens": report.headline.grand_total,
        "cache_read_pct": cache_read_pct,
        "findings": report.key_findings,
        "concentration": {
            "top_3_sessions_pct": report.concentration.top_3_sessions_pct,
            "top_5_turns_pct": report.concentration.top_5_turns_pct,
            "median_session_tokens": report.concentration.median_session_tokens,
            "max_session_tokens": report.concentration.max_session_tokens,
            "median_turn_tokens": report.concentration.median_turn_tokens,
            "max_turn_tokens": report.concentration.max_turn_tokens,
        },
        "patterns": report.observed_patterns,
        "top_sessions": top_sessions_json,
        "top_repeated_commands": repeated_json,
        "biggest_turns": biggest_turns_json,
        "cost_drivers": report.cost_drivers.iter().map(|d| {
            json!({
                "title": &d.title,
                "why": &d.why,
                "evidence": &d.evidence,
            })
        }).collect::<Vec<_>>(),
        "recommendations": recommendations_json,
    })
}

#[derive(serde::Deserialize)]
struct ExplainResponse {
    #[serde(default)]
    notes: Vec<AiNote>,
}

#[derive(serde::Deserialize)]
struct AiNote {
    title: String,
    evidence: String,
    suggestion: String,
}

fn fetch_ai_notes(report: &SummaryReport) -> Vec<AiNote> {
    use std::io::Write;

    if report.cost_drivers.is_empty()
        || (report.concentration.top_3_sessions_pct < 70
            && report.cost_drivers.iter().all(|d| d.score < 100_000))
    {
        return Vec::new();
    }

    let payload = build_explain_payload(report);
    let prompt = format!(
        "Metrics:\n{}",
        serde_json::to_string(&payload).unwrap_or_default()
    );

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
        Err(_) => return Vec::new(),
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
            if !output.status.success() {
                return Vec::new();
            }

            let text = String::from_utf8_lossy(&output.stdout);
            let text = text.trim();
            if text.is_empty() {
                return Vec::new();
            }

            let response: ExplainResponse = match serde_json::from_str(text) {
                Ok(response) => response,
                Err(_) => {
                    return Vec::new();
                }
            };

            response.notes.into_iter().take(2).collect()
        }
        Ok(Err(_)) => Vec::new(),
        Err(_) => {
            // Timed out — kill via the saved pid
            let _ = std::process::Command::new("kill")
                .args(["-9", &child_pid.to_string()])
                .status();
            Vec::new()
        }
    }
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

fn render_json(report: &SummaryReport) -> Result<()> {
    let sessions_json: Vec<serde_json::Value> = report
        .sessions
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
                "session_id": &sa.session_id,
                "repo": &sa.repo,
                "total_tokens": sa.total_tokens,
                "estimated_cost_usd": sa.est_cost,
                "cache_read_pct": sa.cache_read_pct,
                "biggest_turn": bt,
            })
        })
        .collect();

    let turns_json: Vec<serde_json::Value> = report
        .turns
        .iter()
        .take(10)
        .map(|turn| {
            json!({
                "session_id": &turn.session_id,
                "turn_number": turn.turn_number,
                "tokens": turn.tokens,
                "signals": &turn.signals,
                "tools": &turn.tool_summary,
                "cache_read_pct": turn.cache_read_pct,
                "read_count": turn.read_count,
                "edit_count": turn.edit_count,
                "repeated_commands": &turn.repeated_commands,
                "is_expensive": turn.is_expensive,
                "is_read_heavy": turn.is_read_heavy,
                "is_context_heavy": turn.is_context_heavy,
                "is_repeated_loop": turn.is_repeated_loop,
            })
        })
        .collect();

    let top_tools_json: Vec<serde_json::Value> = report
        .top_tools
        .iter()
        .map(|tool| json!({"name": tool.name, "count": tool.count}))
        .collect();
    let top_repos_json: Vec<serde_json::Value> = report
        .top_repos
        .iter()
        .map(|repo| json!({"path": repo.path, "events": repo.event_count, "tokens": repo.tokens}))
        .collect();

    let recommendations_json: Vec<serde_json::Value> = report
        .recommendations
        .iter()
        .map(|r| {
            json!({
                "kind": format!("{}", r.kind),
                "priority": format!("{}", r.priority),
                "reason": &r.reason,
                "problem": &r.problem,
                "evidence": &r.evidence,
                "impact": &r.impact,
                "action": &r.action,
                "snippet_title": &r.snippet_title,
                "snippet_body": &r.snippet_body,
            })
        })
        .collect();

    let drivers_json: Vec<serde_json::Value> = report
        .cost_drivers
        .iter()
        .enumerate()
        .map(|(i, d)| {
            json!({
                "rank": i + 1,
                "title": &d.title,
                "why": &d.why,
                "evidence": &d.evidence,
                "score_tokens": d.score,
            })
        })
        .collect();

    let obj = json!({
        "sessions": {
            "total": report.headline.total_sessions,
            "running": report.headline.running_sessions,
            "finished": report.headline.finished_sessions,
        },
        "events": report.headline.total_events,
        "tool_calls": report.headline.total_tool_calls,
        "tokens": {
            "input": report.headline.total_input,
            "output": report.headline.total_output,
            "cache_creation": report.headline.total_cache_create,
            "cache_read": report.headline.total_cache_read,
            "total": report.headline.grand_total,
            "sessions_with_data": report.headline.sessions_with_tokens,
        },
        "estimated_cost_usd": report.headline.total_est_cost,
        "top_tools": top_tools_json,
        "top_repos": top_repos_json,
        "biggest_sessions_by_tokens": sessions_json,
        "biggest_turns_by_tokens": turns_json,
        "key_findings": report.key_findings,
        "cost_concentration": {
            "top_3_sessions_pct": report.concentration.top_3_sessions_pct,
            "top_5_turns_pct": report.concentration.top_5_turns_pct,
            "median_session_tokens": report.concentration.median_session_tokens,
            "max_session_tokens": report.concentration.max_session_tokens,
            "median_turn_tokens": report.concentration.median_turn_tokens,
            "max_turn_tokens": report.concentration.max_turn_tokens,
            "top_3_sessions_cost_pct": report.concentration.top_3_sessions_cost_pct,
        },
        "observed_patterns": report.observed_patterns,
        "cost_drivers": drivers_json,
        "recommendations": recommendations_json,
    });
    println!("{}", serde_json::to_string_pretty(&obj)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, total_tokens: u64, cache_read_pct: u64, est_cost: f64) -> SessionAnalysis {
        SessionAnalysis {
            session_id: id.to_string(),
            repo: None,
            total_tokens,
            est_cost,
            cache_read_pct,
            flags: SessionFlags::default(),
            top_tools: Vec::new(),
            biggest_turn: None,
        }
    }

    fn turn(
        session_id: &str,
        turn_number: usize,
        tokens: u64,
        is_read_heavy: bool,
        is_context_heavy: bool,
        is_repeated_loop: bool,
    ) -> TurnAnalysis {
        TurnAnalysis {
            session_id: session_id.to_string(),
            turn_number,
            tokens,
            signals: Vec::new(),
            tool_summary: "(no tools)".to_string(),
            cache_read_pct: if is_context_heavy { 90 } else { 10 },
            read_count: if is_read_heavy { 5 } else { 0 },
            edit_count: if is_read_heavy { 0 } else { 1 },
            repeated_commands: if is_repeated_loop {
                vec![("cargo test".to_string(), 3)]
            } else {
                Vec::new()
            },
            is_expensive: tokens >= 100_000,
            is_read_heavy,
            is_context_heavy,
            is_repeated_loop,
        }
    }

    #[test]
    fn concentration_metrics_capture_skew() {
        let analyses = vec![
            session("s1", 10_000_000, 95, 40.0),
            session("s2", 3_000_000, 92, 12.0),
            session("s3", 1_000_000, 20, 3.0),
            session("s4", 100_000, 10, 0.2),
        ];
        let turns = vec![
            turn("s1", 1, 4_000_000, false, true, false),
            turn("s1", 2, 2_000_000, true, false, false),
            turn("s2", 1, 1_000_000, false, true, false),
            turn("s3", 1, 500_000, false, false, true),
            turn("s4", 1, 100_000, false, false, false),
        ];

        let metrics = compute_concentration_metrics(&analyses, &turns, 14_100_000);
        assert_eq!(metrics.top_3_sessions_pct, 99);
        assert_eq!(metrics.top_5_turns_pct, 53);
        assert_eq!(metrics.median_session_tokens, 2_000_000);
        assert_eq!(metrics.max_session_tokens, 10_000_000);
        assert_eq!(metrics.median_turn_tokens, 1_000_000);
        assert_eq!(metrics.max_turn_tokens, 4_000_000);
        assert_eq!(metrics.top_3_sessions_cost_pct, Some(99));
    }

    #[test]
    fn cost_drivers_are_ranked_by_token_impact() {
        let analyses = vec![
            session("ctx-1", 7_000_000, 95, 30.0),
            session("ctx-2", 3_000_000, 91, 12.0),
            session("explore", 1_000_000, 20, 3.0),
        ];
        let turns = vec![
            turn("ctx-1", 1, 3_000_000, false, true, false),
            turn("explore", 1, 1_500_000, true, false, false),
            turn("loop", 2, 600_000, false, false, true),
        ];

        let patterns = PatternCounts {
            sessions_analyzed: 5,
            context_heavy_sessions: 2,
            sessions_with_idle_gaps: 0,
            sessions_with_repeats: 2,
            sessions_bash_heavy: 0,
            total_turns_analyzed: 0,
            expensive_turns: 3,
            expensive_bash_heavy: 0,
            expensive_read_heavy: 1,
            expensive_edit_heavy: 0,
            expensive_context_heavy: 2,
            read_heavy_turns: 1,
            context_heavy_session_tokens: 10_000_000,
            read_heavy_turn_tokens: 1_500_000,
            repeated_loop_turn_tokens: 600_000,
            repeated_commands: HashMap::from([
                ("cargo test".to_string(), 2),
                ("cargo build".to_string(), 2),
            ]),
            avg_cache_read_pct: 350.0,
        };

        let drivers = rank_cost_drivers(&analyses, &turns, 12_000_000, &patterns);
        assert_eq!(drivers[0].title, "Context-heavy sessions");
        assert_eq!(drivers[1].title, "Exploration-heavy turns");
        assert_eq!(drivers[2].title, "Repeated validation loops");
    }
}

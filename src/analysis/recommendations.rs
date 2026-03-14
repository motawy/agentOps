use crate::fmt;

#[derive(Debug)]
pub enum RecommendationKind {
    ExplorationControl,
    CommandLoopControl,
    SessionCompaction,
}

impl std::fmt::Display for RecommendationKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecommendationKind::ExplorationControl => write!(f, "Exploration control"),
            RecommendationKind::CommandLoopControl => write!(f, "Command loop control"),
            RecommendationKind::SessionCompaction => write!(f, "Session compaction"),
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Clone, Copy)]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Priority::High => write!(f, "High"),
            Priority::Medium => write!(f, "Medium"),
            Priority::Low => write!(f, "Low"),
        }
    }
}

pub struct Recommendation {
    pub kind: RecommendationKind,
    pub priority: Priority,
    pub evidence: Vec<String>,
    pub rationale: String,
    pub snippet_title: String,
    pub snippet_body: String,
}

/// A notable turn used as evidence for recommendations.
pub struct NotableTurn {
    pub session_id: String,
    pub turn_number: usize,
    pub tokens: u64,
    pub reads: usize,
    pub edits: usize,
    pub bash_count: usize,
    pub cache_read_pct: u64,
    pub is_expensive: bool,
    pub repeated_commands: Vec<(String, usize)>,
}

/// Input data for the recommendation engine.
pub struct PatternData {
    pub sessions_analyzed: u64,
    pub context_heavy_sessions: u64,
    pub sessions_with_repeats: u64,
    pub sessions_with_idle_gaps: u64,
    pub expensive_turns: u64,
    pub expensive_read_heavy: u64,
    pub expensive_context_heavy: u64,
    pub read_heavy_turns: u64,
    pub avg_cache_read_pct: f64,
    pub repeated_commands: Vec<(String, u64)>,
    pub notable_turns: Vec<NotableTurn>,
}

/// Detect recommendations from pattern data.
/// Only produces recommendations when >=2 sessions have been analyzed.
pub fn detect(data: &PatternData) -> Vec<Recommendation> {
    if data.sessions_analyzed < 2 {
        return Vec::new();
    }

    let mut recs = Vec::new();
    detect_exploration_heavy(data, &mut recs);
    detect_command_loops(data, &mut recs);
    detect_context_heavy(data, &mut recs);

    recs.sort_by(|a, b| a.priority.cmp(&b.priority));
    recs
}

fn detect_exploration_heavy(data: &PatternData, recs: &mut Vec<Recommendation>) {
    if data.expensive_read_heavy < 2 && data.read_heavy_turns < 3 {
        return;
    }

    let mut evidence = Vec::new();

    // Find most illustrative read-heavy turns (sorted by tokens, biggest first)
    let mut read_heavy: Vec<&NotableTurn> = data
        .notable_turns
        .iter()
        .filter(|t| t.reads >= 3 && t.edits == 0)
        .collect();
    read_heavy.sort_by(|a, b| b.tokens.cmp(&a.tokens));

    for turn in read_heavy.iter().take(3) {
        let sid = &turn.session_id[..turn.session_id.len().min(8)];
        evidence.push(format!(
            "Session {} turn #{} used {} tokens with {} reads and no edits.",
            sid,
            turn.turn_number,
            fmt::tokens(turn.tokens),
            turn.reads,
        ));
    }

    if evidence.is_empty() {
        evidence.push(format!(
            "{} read-heavy turns detected across {} sessions.",
            data.read_heavy_turns, data.sessions_analyzed,
        ));
    }

    recs.push(Recommendation {
        kind: RecommendationKind::ExplorationControl,
        priority: if data.expensive_read_heavy >= 2 {
            Priority::High
        } else {
            Priority::Medium
        },
        evidence,
        rationale: "Exploration-heavy turns consume tokens reading files without producing edits. \
                    A working-set protocol directs the agent to scope relevant files before implementation."
            .to_string(),
        snippet_title: "Working-set protocol".to_string(),
        snippet_body: SNIPPET_WORKING_SET.to_string(),
    });
}

fn detect_command_loops(data: &PatternData, recs: &mut Vec<Recommendation>) {
    if data.sessions_with_repeats < 2 {
        return;
    }

    let mut evidence = Vec::new();

    // Cross-session repeated commands
    for (cmd, count) in &data.repeated_commands {
        if *count >= 2 {
            evidence.push(format!(
                "\"{}\" repeated across {} sessions.",
                cmd, count,
            ));
            if evidence.len() >= 3 {
                break;
            }
        }
    }

    // Per-turn repeated commands as supplementary evidence
    for turn in &data.notable_turns {
        if evidence.len() >= 4 {
            break;
        }
        for (cmd, count) in &turn.repeated_commands {
            if *count >= 3 {
                let sid = &turn.session_id[..turn.session_id.len().min(8)];
                evidence.push(format!(
                    "Session {} turn #{}: \"{}\" ran {}x.",
                    sid, turn.turn_number, cmd, count,
                ));
                break;
            }
        }
    }

    if evidence.is_empty() {
        evidence.push(format!(
            "{}/{} sessions had repeated command loops.",
            data.sessions_with_repeats, data.sessions_analyzed,
        ));
    }

    recs.push(Recommendation {
        kind: RecommendationKind::CommandLoopControl,
        priority: if data.sessions_with_repeats * 2 >= data.sessions_analyzed {
            Priority::High
        } else {
            Priority::Medium
        },
        evidence,
        rationale: "Repeated command loops burn tokens re-running the same build or test \
                    without meaningful changes between runs."
            .to_string(),
        snippet_title: "Command rerun protocol".to_string(),
        snippet_body: SNIPPET_COMMAND_RERUN.to_string(),
    });
}

fn detect_context_heavy(data: &PatternData, recs: &mut Vec<Recommendation>) {
    let n = data.sessions_analyzed;
    let trigger = (data.context_heavy_sessions >= 2 && data.context_heavy_sessions * 2 >= n)
        || data.expensive_context_heavy >= 2;

    if !trigger {
        return;
    }

    let mut evidence = Vec::new();

    if data.context_heavy_sessions > 0 {
        evidence.push(format!(
            "{}/{} sessions were context-heavy (>=80% cache read).",
            data.context_heavy_sessions, n,
        ));
    }

    if data.expensive_context_heavy > 0 && data.expensive_turns > 0 {
        let pct =
            (data.expensive_context_heavy as f64 / data.expensive_turns as f64 * 100.0) as u64;
        evidence.push(format!(
            "{}% of expensive turns were dominated by cached context.",
            pct,
        ));
    }

    let avg = if n > 0 {
        (data.avg_cache_read_pct / n as f64) as u64
    } else {
        0
    };
    if avg >= 70 {
        evidence.push(format!("Average cache read ratio: {}%.", avg));
    }

    recs.push(Recommendation {
        kind: RecommendationKind::SessionCompaction,
        priority: if data.expensive_context_heavy >= 2 {
            Priority::High
        } else {
            Priority::Medium
        },
        evidence,
        rationale: "Large context windows drive token cost through cache reads on every turn. \
                    Session handoff reduces accumulated context by starting fresh with a compact summary."
            .to_string(),
        snippet_title: "Session handoff protocol".to_string(),
        snippet_body: SNIPPET_SESSION_HANDOFF.to_string(),
    });
}

const SNIPPET_WORKING_SET: &str = "\
## Working-set protocol

For non-trivial tasks:

1. Identify the subsystem and likely entry points.
2. Build a working set of 2-6 relevant files.
3. Summarize the working set before editing.
4. Prefer staying within that working set during implementation.
5. Only expand the working set when implementation proves it incomplete.

Avoid repeated full-file exploration once a working set exists.";

const SNIPPET_COMMAND_RERUN: &str = "\
## Command rerun protocol

Before re-running the same build/test command:

1. Check whether the previous output already answers the question.
2. Re-run only after a meaningful code change.
3. If re-running, state briefly what changed and what is being validated.

Do not loop on the same command without a new reason.";

const SNIPPET_SESSION_HANDOFF: &str = "\
## Session handoff protocol

When context becomes large or the task changes phase:

Create a compact handoff summary containing:

- task goal
- files inspected or changed
- current hypothesis
- unresolved issue
- next step

Start the next phase from this summary instead of carrying the full context forward.";

#[cfg(test)]
mod tests {
    use super::*;

    fn base_data() -> PatternData {
        PatternData {
            sessions_analyzed: 5,
            context_heavy_sessions: 0,
            sessions_with_repeats: 0,
            sessions_with_idle_gaps: 0,
            expensive_turns: 0,
            expensive_read_heavy: 0,
            expensive_context_heavy: 0,
            read_heavy_turns: 0,
            avg_cache_read_pct: 0.0,
            repeated_commands: Vec::new(),
            notable_turns: Vec::new(),
        }
    }

    fn make_read_heavy_turn(session_id: &str, turn: usize, tokens: u64, reads: usize) -> NotableTurn {
        NotableTurn {
            session_id: session_id.to_string(),
            turn_number: turn,
            tokens,
            reads,
            edits: 0,
            bash_count: 0,
            cache_read_pct: 50,
            is_expensive: tokens > 100_000,
            repeated_commands: Vec::new(),
        }
    }

    #[test]
    fn no_recommendations_below_two_sessions() {
        let mut data = base_data();
        data.sessions_analyzed = 1;
        data.expensive_read_heavy = 5; // would trigger if enough sessions
        assert!(detect(&data).is_empty());
    }

    #[test]
    fn exploration_triggers_on_expensive_read_heavy() {
        let mut data = base_data();
        data.expensive_read_heavy = 2;
        data.notable_turns.push(make_read_heavy_turn("sess-aaa", 2, 500_000, 15));
        data.notable_turns.push(make_read_heavy_turn("sess-bbb", 1, 300_000, 8));

        let recs = detect(&data);
        assert!(recs
            .iter()
            .any(|r| matches!(r.kind, RecommendationKind::ExplorationControl)));

        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::ExplorationControl))
            .unwrap();
        assert_eq!(rec.priority, Priority::High);
        assert_eq!(rec.evidence.len(), 2);
        assert!(rec.evidence[0].contains("sess-aaa"));
    }

    #[test]
    fn exploration_triggers_on_many_read_heavy_turns() {
        let mut data = base_data();
        data.read_heavy_turns = 4;
        // No notable turns with detail — should produce fallback evidence
        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::ExplorationControl));
        assert!(rec.is_some());
        assert_eq!(rec.unwrap().priority, Priority::Medium);
        assert!(rec.unwrap().evidence[0].contains("4 read-heavy turns"));
    }

    #[test]
    fn exploration_does_not_trigger_below_threshold() {
        let mut data = base_data();
        data.expensive_read_heavy = 1;
        data.read_heavy_turns = 2;
        let recs = detect(&data);
        assert!(!recs
            .iter()
            .any(|r| matches!(r.kind, RecommendationKind::ExplorationControl)));
    }

    #[test]
    fn command_loops_trigger_on_repeated_sessions() {
        let mut data = base_data();
        data.sessions_with_repeats = 3;
        data.repeated_commands = vec![
            ("cargo test".to_string(), 3),
            ("cargo build".to_string(), 2),
        ];

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::CommandLoopControl));
        assert!(rec.is_some());
        assert_eq!(rec.unwrap().priority, Priority::High); // 3/5 >= 5/2
        assert!(rec.unwrap().evidence[0].contains("cargo test"));
    }

    #[test]
    fn command_loops_does_not_trigger_below_threshold() {
        let mut data = base_data();
        data.sessions_with_repeats = 1;
        let recs = detect(&data);
        assert!(!recs
            .iter()
            .any(|r| matches!(r.kind, RecommendationKind::CommandLoopControl)));
    }

    #[test]
    fn context_heavy_triggers_on_majority() {
        let mut data = base_data();
        data.context_heavy_sessions = 4;
        data.avg_cache_read_pct = 400.0; // avg = 80%

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::SessionCompaction));
        assert!(rec.is_some());
        assert!(rec.unwrap().evidence[0].contains("4/5"));
    }

    #[test]
    fn context_heavy_triggers_on_expensive_context() {
        let mut data = base_data();
        data.context_heavy_sessions = 1; // not majority
        data.expensive_context_heavy = 3;
        data.expensive_turns = 4;

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::SessionCompaction));
        assert!(rec.is_some());
        assert_eq!(rec.unwrap().priority, Priority::High);
        assert!(rec.unwrap().evidence.iter().any(|e| e.contains("75%")));
    }

    #[test]
    fn context_heavy_does_not_trigger_below_threshold() {
        let mut data = base_data();
        data.context_heavy_sessions = 1;
        data.expensive_context_heavy = 1;
        let recs = detect(&data);
        assert!(!recs
            .iter()
            .any(|r| matches!(r.kind, RecommendationKind::SessionCompaction)));
    }

    #[test]
    fn recommendations_sorted_by_priority() {
        let mut data = base_data();
        data.sessions_with_repeats = 2; // Medium priority (2/5 < 5/2)
        data.expensive_read_heavy = 3; // High priority

        let recs = detect(&data);
        assert!(recs.len() >= 2);
        // High should come before Medium
        assert_eq!(recs[0].priority, Priority::High);
    }

    #[test]
    fn evidence_is_sorted_by_tokens() {
        let mut data = base_data();
        data.expensive_read_heavy = 2;
        data.notable_turns.push(make_read_heavy_turn("small-sess", 1, 100_000, 5));
        data.notable_turns.push(make_read_heavy_turn("big-sess-x", 3, 4_400_000, 22));

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::ExplorationControl))
            .unwrap();
        // Biggest turn (4.4M) should be listed first
        assert!(rec.evidence[0].contains("big-sess"));
    }

    #[test]
    fn snippets_are_non_empty() {
        let mut data = base_data();
        data.expensive_read_heavy = 2;
        data.sessions_with_repeats = 2;
        data.context_heavy_sessions = 3;

        let recs = detect(&data);
        for rec in &recs {
            assert!(!rec.snippet_title.is_empty());
            assert!(!rec.snippet_body.is_empty());
            assert!(rec.snippet_body.contains("##"));
        }
    }
}

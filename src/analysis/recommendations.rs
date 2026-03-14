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
}

impl std::fmt::Display for Priority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Priority::High => write!(f, "High"),
            Priority::Medium => write!(f, "Medium"),
        }
    }
}

pub struct Recommendation {
    pub kind: RecommendationKind,
    pub priority: Priority,
    pub reason: String,
    pub problem: String,
    pub evidence: String,
    pub impact: String,
    pub action: String,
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
}

/// Input data for the recommendation engine.
pub struct PatternData {
    pub sessions_analyzed: u64,
    pub total_tokens: u64,
    pub context_heavy_sessions: u64,
    pub context_heavy_session_tokens: u64,
    pub sessions_with_repeats: u64,
    pub repeated_loop_turn_tokens: u64,
    pub expensive_turns: u64,
    pub expensive_read_heavy: u64,
    pub expensive_context_heavy: u64,
    pub read_heavy_turns: u64,
    pub read_heavy_turn_tokens: u64,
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

    // Find most illustrative read-heavy turns (sorted by tokens, biggest first)
    let mut read_heavy: Vec<&NotableTurn> = data
        .notable_turns
        .iter()
        .filter(|t| t.reads >= 3 && t.edits == 0)
        .collect();
    read_heavy.sort_by(|a, b| b.tokens.cmp(&a.tokens));

    let evidence = if let Some(turn) = read_heavy.first() {
        let sid = &turn.session_id[..turn.session_id.len().min(8)];
        format!(
            "{} read-heavy turns consumed {} total; largest was {}#{} with {} reads and no edits.",
            data.read_heavy_turns,
            fmt::tokens(data.read_heavy_turn_tokens),
            sid,
            turn.turn_number,
            turn.reads,
        )
    } else {
        format!(
            "{} read-heavy turns consumed {} total.",
            data.read_heavy_turns,
            fmt::tokens(data.read_heavy_turn_tokens),
        )
    };

    recs.push(Recommendation {
        kind: RecommendationKind::ExplorationControl,
        priority: if data.expensive_read_heavy >= 2 {
            Priority::High
        } else {
            Priority::Medium
        },
        reason: if data.expensive_read_heavy >= 2 {
            "triggered because multiple expensive turns were read-heavy.".to_string()
        } else {
            "triggered because read-heavy exploration appeared repeatedly across sessions."
                .to_string()
        },
        problem: "Exploration-heavy turns spend tokens reading broadly without converting that work into edits."
            .to_string(),
        evidence,
        impact: if data.expensive_read_heavy >= 2 {
            format!(
                "This was a major secondary cost driver: {} expensive read-heavy turns consumed substantial token volume before edits started.",
                data.expensive_read_heavy,
            )
        } else {
            format!(
                "This was a meaningful secondary waste source and likely slowed time-to-edit as well as token spend."
            )
        },
        action: "Adopt a working-set protocol before implementation."
            .to_string(),
        snippet_title: "Working-set protocol".to_string(),
        snippet_body: SNIPPET_WORKING_SET.to_string(),
    });
}

fn detect_command_loops(data: &PatternData, recs: &mut Vec<Recommendation>) {
    if data.sessions_with_repeats < 2 {
        return;
    }

    let evidence = if let Some((cmd, count)) = data.repeated_commands.first() {
        format!(
            "Repeated-command turns consumed {} across {} sessions; most repeated command was \"{}\" ({} sessions).",
            fmt::tokens(data.repeated_loop_turn_tokens),
            data.sessions_with_repeats,
            cmd,
            count,
        )
    } else {
        format!(
            "Repeated-command turns consumed {} across {} sessions.",
            fmt::tokens(data.repeated_loop_turn_tokens),
            data.sessions_with_repeats,
        )
    };

    recs.push(Recommendation {
        kind: RecommendationKind::CommandLoopControl,
        priority: if data.sessions_with_repeats * 2 >= data.sessions_analyzed {
            Priority::High
        } else {
            Priority::Medium
        },
        reason: "triggered because the same validation commands repeated across multiple sessions."
            .to_string(),
        problem: "Repeated validation loops re-spend tokens on the same build or test command without new information."
            .to_string(),
        evidence,
        impact: format!(
            "This is a recurring but smaller waste source: {}/{} sessions showed repeated command loops.",
            data.sessions_with_repeats, data.sessions_analyzed
        ),
        action: "Require a stated reason before re-running the same build or test command."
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

    let context_pct = if data.total_tokens > 0 {
        (data.context_heavy_session_tokens as f64 / data.total_tokens as f64 * 100.0) as u64
    } else {
        0
    };
    let evidence = format!(
        "{}/{} sessions were context-heavy; those sessions accounted for {} of total tokens.",
        data.context_heavy_sessions,
        n,
        pct_label(context_pct),
    );

    recs.push(Recommendation {
        kind: RecommendationKind::SessionCompaction,
        priority: if data.expensive_context_heavy >= 2 {
            Priority::High
        } else {
            Priority::Medium
        },
        reason: if data.expensive_context_heavy >= 2 {
            "triggered because expensive turns were dominated by cached context.".to_string()
        } else {
            "triggered because context-heavy sessions account for a large share of analyzed runs."
                .to_string()
        },
        problem: "Long-running sessions are carrying too much accumulated context, so each new turn reloads expensive cached state."
            .to_string(),
        evidence,
        impact: if data.expensive_context_heavy >= 2 {
            format!(
                "This was the main cost driver: {} of {} expensive turns were context-heavy.",
                data.expensive_context_heavy, data.expensive_turns
            )
        } else {
            format!(
                "This was the dominant source of spend in this dataset: {}/{} sessions were context-heavy.",
                data.context_heavy_sessions, data.sessions_analyzed
            )
        },
        action: "Start a fresh session after major phase changes or large context growth."
            .to_string(),
        snippet_title: "Session handoff protocol".to_string(),
        snippet_body: SNIPPET_SESSION_HANDOFF.to_string(),
    });
}

fn pct_label(pct: u64) -> String {
    format!("{pct}%")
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
            total_tokens: 1_000_000,
            context_heavy_sessions: 0,
            context_heavy_session_tokens: 0,
            sessions_with_repeats: 0,
            repeated_loop_turn_tokens: 0,
            expensive_turns: 0,
            expensive_read_heavy: 0,
            expensive_context_heavy: 0,
            read_heavy_turns: 0,
            read_heavy_turn_tokens: 0,
            repeated_commands: Vec::new(),
            notable_turns: Vec::new(),
        }
    }

    fn make_read_heavy_turn(
        session_id: &str,
        turn: usize,
        tokens: u64,
        reads: usize,
    ) -> NotableTurn {
        NotableTurn {
            session_id: session_id.to_string(),
            turn_number: turn,
            tokens,
            reads,
            edits: 0,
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
        data.read_heavy_turns = 2;
        data.read_heavy_turn_tokens = 800_000;
        data.notable_turns
            .push(make_read_heavy_turn("sess-aaa", 2, 500_000, 15));
        data.notable_turns
            .push(make_read_heavy_turn("sess-bbb", 1, 300_000, 8));

        let recs = detect(&data);
        assert!(recs
            .iter()
            .any(|r| matches!(r.kind, RecommendationKind::ExplorationControl)));

        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::ExplorationControl))
            .unwrap();
        assert_eq!(rec.priority, Priority::High);
        assert!(rec.evidence.contains("2 read-heavy turns"));
        assert!(rec.evidence.contains("sess-aaa"));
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
        assert!(rec.unwrap().evidence.contains("4 read-heavy turns"));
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
        data.repeated_loop_turn_tokens = 600_000;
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
        assert!(rec.unwrap().evidence.contains("cargo test"));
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
        data.context_heavy_session_tokens = 800_000;

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::SessionCompaction));
        assert!(rec.is_some());
        assert!(rec.unwrap().evidence.contains("4/5"));
    }

    #[test]
    fn context_heavy_triggers_on_expensive_context() {
        let mut data = base_data();
        data.context_heavy_sessions = 1; // not majority
        data.expensive_context_heavy = 3;
        data.expensive_turns = 4;
        data.context_heavy_session_tokens = 700_000;

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::SessionCompaction));
        assert!(rec.is_some());
        assert_eq!(rec.unwrap().priority, Priority::High);
        assert!(rec.unwrap().impact.contains("3 of 4"));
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
        data.read_heavy_turns = 2;
        data.read_heavy_turn_tokens = 4_500_000;
        data.notable_turns
            .push(make_read_heavy_turn("small-sess", 1, 100_000, 5));
        data.notable_turns
            .push(make_read_heavy_turn("big-sess-x", 3, 4_400_000, 22));

        let recs = detect(&data);
        let rec = recs
            .iter()
            .find(|r| matches!(r.kind, RecommendationKind::ExplorationControl))
            .unwrap();
        // Biggest turn (4.4M) should be listed first
        assert!(rec.evidence.contains("big-sess"));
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

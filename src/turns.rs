use std::collections::HashMap;

use chrono::{DateTime, Utc};

use crate::models::event::{Event, EventType};

pub struct Turn {
    pub number: usize,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
    pub tools: HashMap<String, usize>,
    pub bash_commands: Vec<String>,
    pub files_touched: Vec<String>,
    pub signals: Vec<Signal>,
}

pub enum Signal {
    BashHeavy(usize),
    EditHeavy(usize),
    ReadHeavyNoEdits(usize),
    RepeatedBash(String, usize),
}

impl Turn {
    pub fn duration_secs(&self) -> Option<i64> {
        self.ended_at
            .map(|end| (end - self.started_at).num_seconds())
    }

    pub fn is_complete(&self) -> bool {
        self.ended_at.is_some()
    }

    /// Short description of the dominant activity.
    pub fn phase(&self) -> &'static str {
        if self.tools.is_empty() {
            if self.ended_at.is_some() {
                return "responded";
            }
            return "thinking";
        }
        let bash = self.tools.get("Bash").copied().unwrap_or(0);
        let edit = self.tools.get("Edit").copied().unwrap_or(0);
        let write = self.tools.get("Write").copied().unwrap_or(0);
        let read = self.tools.get("Read").copied().unwrap_or(0);

        if edit + write > bash + read {
            "editing"
        } else if bash > edit + read {
            "running commands"
        } else if read > edit + bash {
            "exploring"
        } else {
            "working"
        }
    }

    /// Compact tool summary string like "Edit:6 Bash:3 Read:2"
    pub fn tool_summary(&self) -> String {
        if self.tools.is_empty() {
            return "(no tools)".to_string();
        }
        let mut pairs: Vec<_> = self.tools.iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(a.1));
        pairs
            .iter()
            .map(|(name, count)| format!("{name}:{count}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Signal descriptions for display.
    pub fn signal_labels(&self) -> Vec<String> {
        self.signals
            .iter()
            .map(|s| match s {
                Signal::BashHeavy(n) => format!("bash-heavy ({n} calls)"),
                Signal::EditHeavy(n) => format!("edit-heavy ({n} edits)"),
                Signal::ReadHeavyNoEdits(n) => format!("read-only ({n} reads, no edits)"),
                Signal::RepeatedBash(cmd, n) => format!("repeated: {cmd} ({n}x)"),
            })
            .collect()
    }
}

impl std::fmt::Display for Signal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Signal::BashHeavy(n) => write!(f, "bash-heavy ({n} calls)"),
            Signal::EditHeavy(n) => write!(f, "edit-heavy ({n} edits)"),
            Signal::ReadHeavyNoEdits(n) => write!(f, "read-only ({n} reads, no edits)"),
            Signal::RepeatedBash(cmd, n) => write!(f, "repeated: {cmd} ({n}x)"),
        }
    }
}

/// Build turns from a chronological event list.
/// A turn starts at UserPromptSubmit and ends at Stop.
pub fn extract_turns(events: &[Event]) -> Vec<Turn> {
    let mut turns = Vec::new();
    let mut current: Option<Turn> = None;

    for event in events {
        match &event.event_type {
            EventType::UserPromptSubmit => {
                if let Some(mut turn) = current.take() {
                    compute_signals(&mut turn);
                    turns.push(turn);
                }
                current = Some(Turn {
                    number: turns.len() + 1,
                    started_at: event.timestamp,
                    ended_at: None,
                    tools: HashMap::new(),
                    bash_commands: Vec::new(),
                    files_touched: Vec::new(),
                    signals: Vec::new(),
                });
            }
            EventType::PreToolUse => {
                if let Some(ref mut turn) = current {
                    if let Some(ref name) = event.tool_name {
                        *turn.tools.entry(name.clone()).or_default() += 1;

                        if name == "Bash" {
                            if let Some(cmd) = extract_bash_command(&event.raw_payload) {
                                turn.bash_commands.push(cmd);
                            }
                        }
                        if matches!(name.as_str(), "Read" | "Write" | "Edit") {
                            if let Some(path) = extract_file_path(&event.raw_payload) {
                                if !turn.files_touched.contains(&path) {
                                    turn.files_touched.push(path);
                                }
                            }
                        }
                    }
                }
            }
            EventType::Stop => {
                if let Some(ref mut turn) = current {
                    turn.ended_at = Some(event.timestamp);
                    compute_signals(turn);
                    turns.push(current.take().unwrap());
                }
            }
            _ => {}
        }
    }

    if let Some(mut turn) = current {
        compute_signals(&mut turn);
        turns.push(turn);
    }

    turns
}

/// Build a partial turn from the tail of an event list (for live view).
/// Finds the last UserPromptSubmit and builds a turn from there.
pub fn current_turn(events: &[Event], turn_number: usize) -> Option<Turn> {
    let last_prompt = events
        .iter()
        .rposition(|e| e.event_type == EventType::UserPromptSubmit)?;

    let mut turn = Turn {
        number: turn_number,
        started_at: events[last_prompt].timestamp,
        ended_at: None,
        tools: HashMap::new(),
        bash_commands: Vec::new(),
        files_touched: Vec::new(),
        signals: Vec::new(),
    };

    for event in &events[last_prompt..] {
        match &event.event_type {
            EventType::PreToolUse => {
                if let Some(ref name) = event.tool_name {
                    *turn.tools.entry(name.clone()).or_default() += 1;
                    if name == "Bash" {
                        if let Some(cmd) = extract_bash_command(&event.raw_payload) {
                            turn.bash_commands.push(cmd);
                        }
                    }
                }
            }
            EventType::Stop => {
                turn.ended_at = Some(event.timestamp);
            }
            _ => {}
        }
    }

    compute_signals(&mut turn);
    Some(turn)
}

fn compute_signals(turn: &mut Turn) {
    let bash = turn.tools.get("Bash").copied().unwrap_or(0);
    let edit = turn.tools.get("Edit").copied().unwrap_or(0);
    let read = turn.tools.get("Read").copied().unwrap_or(0);

    if bash >= 4 {
        turn.signals.push(Signal::BashHeavy(bash));
    }
    if edit >= 4 {
        turn.signals.push(Signal::EditHeavy(edit));
    }
    if read >= 3 && edit == 0 {
        turn.signals.push(Signal::ReadHeavyNoEdits(read));
    }

    let mut cmd_counts: HashMap<&str, usize> = HashMap::new();
    for cmd in &turn.bash_commands {
        *cmd_counts.entry(cmd.as_str()).or_default() += 1;
    }
    for (cmd, count) in cmd_counts {
        if count >= 3 {
            turn.signals
                .push(Signal::RepeatedBash(cmd.to_string(), count));
        }
    }
}

fn extract_bash_command(raw: &Option<serde_json::Value>) -> Option<String> {
    let cmd = raw.as_ref()?.get("tool_input")?.get("command")?.as_str()?;
    if cmd.len() > 80 {
        Some(format!("{}...", &cmd[..77]))
    } else {
        Some(cmd.to_string())
    }
}

fn extract_file_path(raw: &Option<serde_json::Value>) -> Option<String> {
    raw.as_ref()?
        .get("tool_input")?
        .get("file_path")?
        .as_str()
        .map(|s| s.to_string())
}

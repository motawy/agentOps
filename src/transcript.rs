use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::io::BufRead;
use std::path::Path;

/// Aggregated token usage from a transcript file.
#[derive(Debug, Default)]
pub struct TranscriptUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
    pub assistant_messages: u64,
    pub model: Option<String>,
}

impl TranscriptUsage {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_creation_input_tokens
            + self.cache_read_input_tokens
    }
}

/// Per-turn token usage. All assistant messages within a turn are aggregated.
#[derive(Debug, Default)]
pub struct TurnUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_creation_input_tokens: u64,
    pub cache_read_input_tokens: u64,
}

impl TurnUsage {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens
            + self.output_tokens
            + self.cache_creation_input_tokens
            + self.cache_read_input_tokens
    }
}

/// Full transcript analysis: aggregate totals + per-turn breakdown.
pub struct TranscriptAnalysis {
    pub total: TranscriptUsage,
    pub per_turn: Vec<TurnUsage>,
}

/// Single-pass transcript analysis. Groups assistant messages into turns
/// using real user prompts (not tool results) as boundaries.
///
/// A "real user prompt" is a transcript entry with type="user" whose content
/// contains at least one "text" block. Tool result entries (type="user" with
/// only tool_result content) do NOT start new turns — they're mid-turn
/// tool responses.
///
/// Within each turn, assistant messages are deduplicated by message.id
/// (streaming produces multiple entries; last wins).
pub fn analyze(path: &Path) -> Result<TranscriptAnalysis> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("could not open transcript: {}", path.display()))?;
    let reader = std::io::BufReader::new(file);

    let mut turns: Vec<TurnUsage> = Vec::new();
    // Current turn's assistant messages: message_id -> usage (dedup)
    let mut current_msgs: HashMap<String, UsageFields> = HashMap::new();
    let mut in_turn = false;
    let mut model_counts: HashMap<String, usize> = HashMap::new();
    // All unique messages for aggregate total (message_id -> usage)
    let mut all_msgs: HashMap<String, UsageFields> = HashMap::new();

    for line in reader.lines() {
        let line = line?;
        let entry: TranscriptEntry = match serde_json::from_str(&line) {
            Ok(e) => e,
            Err(_) => continue,
        };

        // Real user prompt = turn boundary
        if is_user_prompt(&entry) {
            if in_turn {
                turns.push(aggregate_group(&current_msgs));
                current_msgs.clear();
            }
            in_turn = true;
            continue;
        }

        if entry.entry_type != "assistant" {
            continue;
        }

        let Some(message) = entry.message else {
            continue;
        };
        let Some(msg_id) = message.id else { continue };
        let Some(usage) = message.usage else { continue };

        if let Some(ref model) = message.model {
            *model_counts.entry(model.clone()).or_default() += 1;
        }

        // Track for aggregate total
        all_msgs.insert(msg_id.clone(), usage.clone());

        // Track for current turn
        if in_turn {
            current_msgs.insert(msg_id, usage);
        }
    }

    // Flush last turn
    if in_turn {
        turns.push(aggregate_group(&current_msgs));
    }

    // Build aggregate from all unique messages
    let mut total = TranscriptUsage::default();
    for usage in all_msgs.values() {
        total.input_tokens += usage.input_tokens.unwrap_or(0);
        total.output_tokens += usage.output_tokens.unwrap_or(0);
        total.cache_creation_input_tokens += usage.cache_creation_input_tokens.unwrap_or(0);
        total.cache_read_input_tokens += usage.cache_read_input_tokens.unwrap_or(0);
        total.assistant_messages += 1;
    }
    total.model = model_counts
        .into_iter()
        .max_by_key(|(_, c)| *c)
        .map(|(m, _)| m);

    Ok(TranscriptAnalysis {
        total,
        per_turn: turns,
    })
}

/// Convenience: aggregate usage only (used by summary).
pub fn read_usage(path: &Path) -> Result<TranscriptUsage> {
    Ok(analyze(path)?.total)
}

/// Check if a transcript entry is a real user prompt (not a tool result).
/// Real prompts have content with at least one "text" block.
/// Tool result messages have only "tool_result" blocks.
fn is_user_prompt(entry: &TranscriptEntry) -> bool {
    if entry.entry_type != "user" {
        return false;
    }
    let Some(ref message) = entry.message else {
        return false;
    };
    if let Some(ref content) = message.content {
        if let Some(arr) = content.as_array() {
            return arr
                .iter()
                .any(|block| block.get("type").and_then(|t| t.as_str()) == Some("text"));
        }
    }
    // No content or not an array — treat as boundary to be safe
    true
}

fn aggregate_group(msgs: &HashMap<String, UsageFields>) -> TurnUsage {
    let mut tu = TurnUsage::default();
    for usage in msgs.values() {
        tu.input_tokens += usage.input_tokens.unwrap_or(0);
        tu.output_tokens += usage.output_tokens.unwrap_or(0);
        tu.cache_creation_input_tokens += usage.cache_creation_input_tokens.unwrap_or(0);
        tu.cache_read_input_tokens += usage.cache_read_input_tokens.unwrap_or(0);
    }
    tu
}

// -- internal deserialization types --

#[derive(Deserialize)]
struct TranscriptEntry {
    #[serde(rename = "type")]
    entry_type: String,
    message: Option<MessageEntry>,
}

#[derive(Deserialize)]
struct MessageEntry {
    id: Option<String>,
    model: Option<String>,
    usage: Option<UsageFields>,
    content: Option<serde_json::Value>,
}

#[derive(Deserialize, Clone)]
struct UsageFields {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
}

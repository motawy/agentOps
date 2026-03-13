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

/// Reads a Claude Code transcript JSONL file and computes token usage.
///
/// Deduplicates by message.id (streaming produces multiple entries per message)
/// and takes the last occurrence of each message ID for correct final counts.
pub fn read_usage(path: &Path) -> Result<TranscriptUsage> {
    let file = std::fs::File::open(path)
        .with_context(|| format!("could not open transcript: {}", path.display()))?;
    let reader = std::io::BufReader::new(file);

    // message_id -> (usage fields, model)
    let mut by_msg: HashMap<String, (UsageFields, Option<String>)> = HashMap::new();

    for line in reader.lines() {
        let line = line?;
        let entry: TranscriptEntry = match serde_json::from_str(&line) {
            Ok(e) => e,
            Err(_) => continue,
        };

        if entry.entry_type != "assistant" {
            continue;
        }

        let Some(message) = entry.message else {
            continue;
        };
        let Some(msg_id) = message.id else {
            continue;
        };
        let Some(usage) = message.usage else {
            continue;
        };

        by_msg.insert(msg_id, (usage, message.model));
    }

    let mut result = TranscriptUsage::default();
    let mut model_counts: HashMap<String, usize> = HashMap::new();

    for (usage, model) in by_msg.values() {
        result.input_tokens += usage.input_tokens.unwrap_or(0);
        result.output_tokens += usage.output_tokens.unwrap_or(0);
        result.cache_creation_input_tokens += usage.cache_creation_input_tokens.unwrap_or(0);
        result.cache_read_input_tokens += usage.cache_read_input_tokens.unwrap_or(0);
        result.assistant_messages += 1;
        if let Some(m) = model {
            *model_counts.entry(m.clone()).or_default() += 1;
        }
    }

    // Most common model
    result.model = model_counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|(model, _)| model);

    Ok(result)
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
}

#[derive(Deserialize, Clone)]
struct UsageFields {
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_creation_input_tokens: Option<u64>,
    cache_read_input_tokens: Option<u64>,
}

use anyhow::{bail, Context, Result};
use chrono::Utc;
use serde::Deserialize;
use std::path::PathBuf;
use uuid::Uuid;

use crate::models::event::{Event, EventType};
use crate::store::SqliteStore;

/// Common fields extracted from Claude Code hook payloads.
/// Additional data is preserved in raw_payload.
#[derive(Debug, Deserialize)]
struct HookPayload {
    session_id: Option<String>,
    #[serde(default)]
    tool_name: Option<String>,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    transcript_path: Option<String>,
}

/// Reads a single hook event from stdin, stores it, and exits.
///
/// Expected usage from Claude Code hook config:
///   agentops ingest --hook-type PreToolUse
///
/// The hook payload (JSON) is read from stdin.
pub fn run(store: &SqliteStore, hook_type: &str) -> Result<()> {
    let event_type: EventType = hook_type
        .parse()
        .map_err(|e: String| anyhow::anyhow!(e))?;

    let raw: serde_json::Value =
        serde_json::from_reader(std::io::stdin().lock()).context("failed to read JSON from stdin")?;

    // Dump raw payload to debug log so we can validate hook shape assumptions
    log_raw_payload(hook_type, &raw);

    let payload: HookPayload =
        serde_json::from_value(raw.clone()).context("failed to parse hook payload")?;

    let session_id = match payload.session_id {
        Some(id) if !id.is_empty() => id,
        _ => bail!(
            "missing or empty session_id in hook payload for {hook_type}.\n\
             Raw payload: {}",
            serde_json::to_string_pretty(&raw).unwrap_or_default()
        ),
    };

    let now = Utc::now();

    let event = Event {
        id: Uuid::new_v4().to_string(),
        session_id: session_id.clone(),
        timestamp: now,
        event_type: event_type.clone(),
        tool_name: payload.tool_name,
        cwd: payload.cwd.clone(),
        raw_payload: Some(raw),
    };

    store.insert_event(&event)?;
    store.upsert_session(
        &session_id,
        payload.cwd.as_deref(),
        payload.transcript_path.as_deref(),
        &event_type,
        &now,
    )?;

    Ok(())
}

/// Appends the raw hook payload to ~/.agentops/hook-debug.log.
/// This is intentionally always-on for now so we can validate
/// real Claude Code hook shapes during early development.
fn log_raw_payload(hook_type: &str, raw: &serde_json::Value) {
    let Ok(home) = std::env::var("HOME") else {
        return;
    };
    let log_path = PathBuf::from(home).join(".agentops").join("hook-debug.log");
    let _ = std::fs::create_dir_all(log_path.parent().unwrap());
    let line = format!(
        "[{}] {}: {}\n",
        Utc::now().to_rfc3339(),
        hook_type,
        raw,
    );
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .and_then(|mut f| {
            use std::io::Write;
            f.write_all(line.as_bytes())
        });
}

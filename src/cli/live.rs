use anyhow::Result;
use std::io::{self, Write};

use crate::models::event::EventType;
use crate::store::SqliteStore;

/// Polls the store and renders active session activity in a loop.
pub fn run(store: &SqliteStore) -> Result<()> {
    loop {
        // Clear screen
        print!("\x1b[2J\x1b[H");
        io::stdout().flush()?;

        let active = store.get_active_sessions()?;

        if active.is_empty() {
            println!("agentops live -- no active sessions\n");
            println!("Waiting for events...");
        } else {
            for session in &active {
                println!("Session: {}", session.session_id);
                if let Some(ref repo) = session.repo_path {
                    println!("Repo:    {}", repo);
                }
                println!("Status:  {}", session.status);
                println!();
            }

            println!("Last actions:");
            let events = store.get_recent_events(20)?;
            for event in &events {
                let time = event.timestamp.format("%H:%M:%S");
                let detail = format_event_detail(&event.event_type, event.tool_name.as_deref());
                println!("[{time}] {detail}");
            }
        }

        std::thread::sleep(std::time::Duration::from_secs(2));
    }
}

fn format_event_detail(event_type: &EventType, tool_name: Option<&str>) -> String {
    match (event_type, tool_name) {
        (EventType::PreToolUse, Some(name)) => format!("tool started: {name}"),
        (EventType::PostToolUse, Some(name)) => format!("tool finished: {name}"),
        (EventType::UserPromptSubmit, _) => "prompt submitted".to_string(),
        (EventType::PreCompact, _) => "compaction triggered".to_string(),
        (EventType::SessionStart, _) => "session started".to_string(),
        (EventType::SessionEnd, _) => "session ended".to_string(),
        (EventType::PreToolUse, None) => "tool started".to_string(),
        (EventType::PostToolUse, None) => "tool finished".to_string(),
        (EventType::Stop, _) => "stop".to_string(),
    }
}

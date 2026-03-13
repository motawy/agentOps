use anyhow::{bail, Result};

use crate::store::SqliteStore;

pub fn run(store: &SqliteStore, session_id: &str) -> Result<()> {
    let matches = store.find_sessions(session_id)?;

    let session = match matches.len() {
        0 => bail!("no session found matching: {session_id}"),
        1 => matches.into_iter().next().unwrap(),
        n => {
            eprintln!("Ambiguous session ID \"{session_id}\" matches {n} sessions:\n");
            for s in &matches {
                let repo = s.repo_path.as_deref().unwrap_or("-");
                eprintln!("  {}  {}", s.session_id, repo);
            }
            eprintln!();
            bail!("provide a longer prefix to disambiguate");
        }
    };

    println!("Session: {}", session.session_id);
    if let Some(ref repo) = session.repo_path {
        println!("Repo:    {repo}");
    }
    println!("Status:  {}", session.status);
    println!(
        "Started: {}",
        session.started_at.format("%Y-%m-%d %H:%M:%S")
    );
    if let Some(ended) = session.ended_at {
        let dur = ended - session.started_at;
        println!("Ended:   {}", ended.format("%Y-%m-%d %H:%M:%S"));
        println!("Duration: {}m", dur.num_minutes());
    }
    println!();
    println!("Events:     {}", session.event_count);
    println!("Tool calls: {}", session.tool_call_count);

    let events = store.get_events_for_session(&session.session_id)?;
    if !events.is_empty() {
        println!();
        println!("Timeline:");
        for event in &events {
            let time = event.timestamp.format("%H:%M:%S");
            let detail = match &event.tool_name {
                Some(name) => format!("{}: {name}", event.event_type),
                None => event.event_type.to_string(),
            };
            println!("  [{time}] {detail}");
        }
    }

    Ok(())
}

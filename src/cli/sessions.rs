use anyhow::Result;

use crate::store::SqliteStore;

pub fn run(store: &SqliteStore) -> Result<()> {
    let sessions = store.list_sessions()?;

    if sessions.is_empty() {
        println!("No sessions recorded yet.");
        return Ok(());
    }

    println!(
        "{:<12} {:<30} {:<10} {:<8} {:<8}",
        "ID", "Repo", "Status", "Events", "Tools"
    );
    println!("{}", "-".repeat(70));

    for s in &sessions {
        let id_short = truncate(&s.session_id, 10);
        let repo = s.repo_path.as_deref().unwrap_or("-");
        let repo_short = truncate_left(repo, 28);

        println!(
            "{:<12} {:<30} {:<10} {:<8} {:<8}",
            id_short, repo_short, s.status, s.event_count, s.tool_call_count,
        );
    }

    Ok(())
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() > max {
        &s[..max]
    } else {
        s
    }
}

/// Show the rightmost `max` characters (useful for paths).
fn truncate_left(s: &str, max: usize) -> &str {
    if s.len() > max {
        &s[s.len() - max..]
    } else {
        s
    }
}

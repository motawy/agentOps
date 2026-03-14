mod analysis;
mod cli;
mod fmt;
mod ingest;
mod models;
mod pricing;
mod store;
mod transcript;
mod tui;
mod turns;

use anyhow::Result;
use chrono::{Duration, Utc};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "agentops")]
#[command(about = "Personal observability for Claude Code sessions")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Watch live session activity
    Live {
        /// Show raw event stream instead of turn-based view
        #[arg(long)]
        raw: bool,
    },

    /// List recent sessions
    Sessions,

    /// Inspect a specific session
    Inspect {
        /// Session ID (or prefix)
        session_id: String,
        /// Show raw event timeline instead of turn summaries
        #[arg(long)]
        raw: bool,
        /// Output as JSON
        #[arg(long)]
        json: bool,
    },

    /// Show usage summary across all sessions
    Summary {
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Ask Claude to interpret patterns and suggest optimizations
        #[arg(long)]
        explain: bool,
        /// Print only recommended CLAUDE.md snippets
        #[arg(long)]
        emit_claude_md: bool,
        /// Only include sessions since this date (YYYY-MM-DD)
        #[arg(long)]
        since: Option<String>,
        /// Shorthand for --since today
        #[arg(long)]
        today: bool,
        /// Shorthand for --since 7 days ago
        #[arg(long)]
        week: bool,
        /// Shorthand for --since 30 days ago
        #[arg(long, name = "month")]
        month: bool,
    },

    /// Interactive terminal UI
    Tui {
        /// Only include sessions since this date (YYYY-MM-DD)
        #[arg(long)]
        since: Option<String>,
        /// Shorthand for --since today
        #[arg(long)]
        today: bool,
        /// Shorthand for --since 7 days ago
        #[arg(long)]
        week: bool,
        /// Shorthand for --since 30 days ago
        #[arg(long, name = "month")]
        month: bool,
    },

    /// Ingest a hook event from stdin
    Ingest {
        /// Hook event type (SessionStart, PreToolUse, PostToolUse, etc.)
        #[arg(long)]
        hook_type: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let store = store::SqliteStore::open_default()?;

    match cli.command {
        Commands::Live { raw } => cli::live::run(&store, raw),
        Commands::Sessions => cli::sessions::run(&store),
        Commands::Inspect {
            session_id,
            raw,
            json,
        } => cli::inspect::run(&store, &session_id, raw, json),
        Commands::Summary {
            json,
            explain,
            emit_claude_md,
            since,
            today,
            week,
            month,
        } => {
            let since_dt = if today {
                Some(
                    Utc::now()
                        .date_naive()
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                        .and_utc(),
                )
            } else if week {
                Some(Utc::now() - Duration::days(7))
            } else if month {
                Some(Utc::now() - Duration::days(30))
            } else if let Some(ref s) = since {
                Some(
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc())
                        .unwrap_or_else(|_| {
                            eprintln!("Invalid date format: {s} (expected YYYY-MM-DD)");
                            std::process::exit(1);
                        }),
                )
            } else {
                None
            };
            cli::summary::run(&store, since_dt, json, explain, emit_claude_md)
        }
        Commands::Tui {
            since,
            today,
            week,
            month,
        } => {
            let since_dt = if today {
                Some(
                    Utc::now()
                        .date_naive()
                        .and_hms_opt(0, 0, 0)
                        .unwrap()
                        .and_utc(),
                )
            } else if week {
                Some(Utc::now() - Duration::days(7))
            } else if month {
                Some(Utc::now() - Duration::days(30))
            } else if let Some(ref s) = since {
                Some(
                    chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
                        .map(|d| d.and_hms_opt(0, 0, 0).unwrap().and_utc())
                        .unwrap_or_else(|_| {
                            eprintln!("Invalid date format: {s} (expected YYYY-MM-DD)");
                            std::process::exit(1);
                        }),
                )
            } else {
                None
            };
            tui::run(&store, since_dt)
        }
        Commands::Ingest { hook_type } => ingest::hook::run(&store, &hook_type),
    }
}

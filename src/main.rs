mod cli;
mod fmt;
mod ingest;
mod models;
mod pricing;
mod store;
mod transcript;
mod turns;

use anyhow::Result;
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
    },

    /// Show usage summary across all sessions
    Summary,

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
        Commands::Inspect { session_id, raw } => cli::inspect::run(&store, &session_id, raw),
        Commands::Summary => cli::summary::run(&store),
        Commands::Ingest { hook_type } => ingest::hook::run(&store, &hook_type),
    }
}

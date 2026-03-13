mod cli;
mod ingest;
mod models;
mod store;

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
    Live,

    /// List recent sessions
    Sessions,

    /// Inspect a specific session
    Inspect {
        /// Session ID (or prefix)
        session_id: String,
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
        Commands::Live => cli::live::run(&store),
        Commands::Sessions => cli::sessions::run(&store),
        Commands::Inspect { session_id } => cli::inspect::run(&store, &session_id),
        Commands::Ingest { hook_type } => ingest::hook::run(&store, &hook_type),
    }
}

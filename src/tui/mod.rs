mod render;
mod state;

use anyhow::Result;
use chrono::{DateTime, Utc};
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen,
};
use ratatui::backend::CrosstermBackend;
use ratatui::Terminal;
use std::io;
use std::time::Duration;

use crate::cli::summary;
use crate::store::SqliteStore;
use state::{AppState, View};

pub fn run(store: &SqliteStore, since: Option<DateTime<Utc>>) -> Result<()> {
    let report = summary::build_report(store, since)?;
    let mut state = AppState::new(report);
    let mut pending_snippet: Option<String> = None;

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_app(&mut terminal, &mut state, &mut pending_snippet);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    // Print pending snippet to stderr if clipboard copy failed
    if let Some(snippet) = pending_snippet {
        eprintln!("\n--- CLAUDE.md snippet (clipboard copy failed) ---\n{}\n---", snippet);
    }

    result
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &mut AppState,
    pending_snippet: &mut Option<String>,
) -> Result<()> {
    loop {
        terminal.draw(|frame| render::draw(frame, state))?;

        if !event::poll(Duration::from_millis(200))? {
            continue;
        }

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        match &state.view {
            View::Overview => match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Tab => state.toggle_section(),
                KeyCode::Char('j') | KeyCode::Down => state.next(),
                KeyCode::Char('k') | KeyCode::Up => state.previous(),
                KeyCode::Char('f') => state.cycle_filter(),
                KeyCode::Char('s') => state.cycle_sort(),
                KeyCode::Enter => state.enter_detail(),
                _ => {}
            },
            View::SessionDetail(_) => match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Esc => state.exit_detail(),
                KeyCode::Char('j') | KeyCode::Down => {
                    state.turn_scroll_offset = state.turn_scroll_offset.saturating_add(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    state.turn_scroll_offset = state.turn_scroll_offset.saturating_sub(1);
                }
                _ => {}
            },
            View::RecommendationDetail(idx) => match key.code {
                KeyCode::Char('q') => return Ok(()),
                KeyCode::Esc => state.exit_detail(),
                KeyCode::Char('j') | KeyCode::Down => {
                    state.rec_scroll_offset = state.rec_scroll_offset.saturating_add(1);
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    state.rec_scroll_offset = state.rec_scroll_offset.saturating_sub(1);
                }
                KeyCode::Char('y') => {
                    if let Some(rec) = state.report.recommendations.get(*idx) {
                        match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(rec.snippet_body.clone())) {
                            Ok(_) => { *pending_snippet = None; }
                            Err(_) => { *pending_snippet = Some(rec.snippet_body.clone()); }
                        }
                    }
                }
                _ => {}
            },
        }
    }
}

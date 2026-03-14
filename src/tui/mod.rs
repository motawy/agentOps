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
use state::{ActivePane, AppState};

pub fn run(store: &SqliteStore, since: Option<DateTime<Utc>>) -> Result<()> {
    let report = summary::build_report(store, since)?;
    let mut state = AppState::new(report);

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let result = run_app(&mut terminal, &mut state);

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    result
}

fn run_app(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    state: &mut AppState,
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

        match key.code {
            KeyCode::Char('q') => return Ok(()),
            KeyCode::Tab => state.next_pane(),
            KeyCode::Char('j') | KeyCode::Down => state.next(),
            KeyCode::Char('k') | KeyCode::Up => state.previous(),
            KeyCode::Char('f') => state.cycle_filter(),
            KeyCode::Char('s') => state.cycle_sort(),
            KeyCode::Char('h') => state.active_pane = ActivePane::Hotspots,
            KeyCode::Char('l') => state.active_pane = ActivePane::Recommendations,
            _ => {}
        }
    }
}

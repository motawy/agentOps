pub(crate) mod overview;
pub(crate) mod recommend;
pub(crate) mod session;
pub(crate) mod shared;

use ratatui::Frame;
use ratatui::style::Style;
use ratatui::widgets::Block;
use crate::tui::render::shared::palette;
use crate::tui::state::{AppState, View};

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    // Dark blue background across the entire TUI
    frame.render_widget(
        Block::default().style(Style::default().bg(palette::BG)),
        frame.area(),
    );

    match state.view {
        View::Overview => overview::draw(frame, state),
        View::SessionDetail(idx) => session::draw(frame, state, idx),
        View::RecommendationDetail(idx) => recommend::draw(frame, state, idx),
    }
}

pub(crate) mod overview;
pub(crate) mod recommend;
pub(crate) mod session;
pub(crate) mod shared;

use ratatui::Frame;
use crate::tui::state::{AppState, View};

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    match state.view {
        View::Overview => overview::draw(frame, state),
        View::SessionDetail(idx) => session::draw(frame, state, idx),
        View::RecommendationDetail(idx) => recommend::draw(frame, state, idx),
    }
}

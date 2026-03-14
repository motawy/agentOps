pub(crate) mod overview;
pub(crate) mod recommend;
pub(crate) mod session;
pub(crate) mod shared;

use ratatui::Frame;
use crate::tui::state::AppState;

pub(crate) fn draw(frame: &mut Frame, state: &AppState) {
    // Temporary: will be replaced with View dispatch in Task 5
    overview::draw(frame, state);
}

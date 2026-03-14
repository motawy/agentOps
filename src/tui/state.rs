use crate::analysis::recommendations::Recommendation;
use crate::cli::summary::{SessionAnalysis, SessionFlags, SummaryReport};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum View {
    Overview,
    SessionDetail(usize),        // session_selection index at time of entry
    RecommendationDetail(usize), // recommendation_selection index at time of entry
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveSection {
    Hotspots,
    Recommendations,
}

impl ActiveSection {
    pub(crate) fn toggle(self) -> Self {
        match self {
            Self::Hotspots => Self::Recommendations,
            Self::Recommendations => Self::Hotspots,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionFilter {
    All,
    ContextHeavy,
    ReadHeavy,
    RepeatedLoop,
    Expensive,
}

impl SessionFilter {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::All => Self::ContextHeavy,
            Self::ContextHeavy => Self::ReadHeavy,
            Self::ReadHeavy => Self::RepeatedLoop,
            Self::RepeatedLoop => Self::Expensive,
            Self::Expensive => Self::All,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::ContextHeavy => "context-heavy",
            Self::ReadHeavy => "read-heavy",
            Self::RepeatedLoop => "repeated-loop",
            Self::Expensive => "expensive",
        }
    }

    fn matches(self, flags: SessionFlags) -> bool {
        match self {
            Self::All => true,
            Self::ContextHeavy => flags.context_heavy,
            Self::ReadHeavy => flags.read_heavy,
            Self::RepeatedLoop => flags.repeated_loop,
            Self::Expensive => flags.expensive,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionSort {
    TotalTokens,
    EstimatedCost,
    CacheReadPct,
}

impl SessionSort {
    pub(crate) fn next(self) -> Self {
        match self {
            Self::TotalTokens => Self::EstimatedCost,
            Self::EstimatedCost => Self::CacheReadPct,
            Self::CacheReadPct => Self::TotalTokens,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::TotalTokens => "tokens",
            Self::EstimatedCost => "cost",
            Self::CacheReadPct => "cache%",
        }
    }
}

pub(crate) struct AppState {
    pub(crate) report: SummaryReport,
    pub(crate) view: View,
    pub(crate) active_section: ActiveSection,
    pub(crate) turn_scroll_offset: usize,
    pub(crate) rec_scroll_offset: usize,
    pub(crate) filter: SessionFilter,
    pub(crate) sort: SessionSort,
    pub(crate) session_selection: usize,
    pub(crate) recommendation_selection: usize,
    visible_sessions: Vec<usize>,
}

impl AppState {
    pub(crate) fn new(report: SummaryReport) -> Self {
        let mut state = Self {
            report,
            view: View::Overview,
            active_section: ActiveSection::Hotspots,
            turn_scroll_offset: 0,
            rec_scroll_offset: 0,
            filter: SessionFilter::All,
            sort: SessionSort::TotalTokens,
            session_selection: 0,
            recommendation_selection: 0,
            visible_sessions: Vec::new(),
        };
        state.refresh_sessions();
        state
    }

    pub(crate) fn toggle_section(&mut self) {
        self.active_section = self.active_section.toggle();
    }

    pub(crate) fn cycle_filter(&mut self) {
        self.filter = self.filter.next();
        self.refresh_sessions();
    }

    pub(crate) fn cycle_sort(&mut self) {
        self.sort = self.sort.next();
        self.refresh_sessions();
    }

    pub(crate) fn next(&mut self) {
        match self.active_section {
            ActiveSection::Recommendations => {
                if !self.report.recommendations.is_empty() {
                    self.recommendation_selection = (self.recommendation_selection + 1)
                        .min(self.report.recommendations.len() - 1);
                }
            }
            ActiveSection::Hotspots => {
                if !self.visible_sessions.is_empty() {
                    self.session_selection =
                        (self.session_selection + 1).min(self.visible_sessions.len() - 1);
                }
            }
        }
    }

    pub(crate) fn previous(&mut self) {
        match self.active_section {
            ActiveSection::Recommendations => {
                self.recommendation_selection = self.recommendation_selection.saturating_sub(1);
            }
            ActiveSection::Hotspots => {
                self.session_selection = self.session_selection.saturating_sub(1);
            }
        }
    }

    pub(crate) fn enter_detail(&mut self) {
        match self.active_section {
            ActiveSection::Hotspots => {
                if self.selected_session().is_some() {
                    self.turn_scroll_offset = 0;
                    self.view = View::SessionDetail(self.session_selection);
                }
            }
            ActiveSection::Recommendations => {
                if self.selected_recommendation().is_some() {
                    self.rec_scroll_offset = 0;
                    self.view = View::RecommendationDetail(self.recommendation_selection);
                }
            }
        }
    }

    pub(crate) fn exit_detail(&mut self) {
        self.view = View::Overview;
    }

    pub(crate) fn scroll_turns_down(&mut self) {
        if let View::SessionDetail(idx) = self.view {
            let max = self.session_turns(idx).len().saturating_sub(1);
            self.turn_scroll_offset = self.turn_scroll_offset.saturating_add(1).min(max);
        }
    }

    pub(crate) fn scroll_turns_up(&mut self) {
        self.turn_scroll_offset = self.turn_scroll_offset.saturating_sub(1);
    }

    pub(crate) fn scroll_recs_down(&mut self) {
        if let View::RecommendationDetail(idx) = self.view {
            let max = self.contributing_sessions(idx).len().saturating_sub(1);
            self.rec_scroll_offset = self.rec_scroll_offset.saturating_add(1).min(max);
        }
    }

    pub(crate) fn scroll_recs_up(&mut self) {
        self.rec_scroll_offset = self.rec_scroll_offset.saturating_sub(1);
    }

    pub(crate) fn visible_sessions(&self) -> &[usize] {
        &self.visible_sessions
    }

    pub(crate) fn selected_session(&self) -> Option<&SessionAnalysis> {
        let idx = *self.visible_sessions.get(self.session_selection)?;
        self.report.sessions.get(idx)
    }

    pub(crate) fn selected_recommendation(&self) -> Option<&Recommendation> {
        self.report
            .recommendations
            .get(self.recommendation_selection)
    }

    pub(crate) fn selected_session_at(
        &self,
        selection_idx: usize,
    ) -> Option<&crate::cli::summary::SessionAnalysis> {
        let idx = *self.visible_sessions.get(selection_idx)?;
        self.report.sessions.get(idx)
    }

    pub(crate) fn session_turns(
        &self,
        session_idx: usize,
    ) -> Vec<&crate::cli::summary::TurnAnalysis> {
        let Some(real_idx) = self.visible_sessions.get(session_idx) else {
            return Vec::new();
        };
        let Some(session) = self.report.sessions.get(*real_idx) else {
            return Vec::new();
        };
        let mut turns: Vec<_> = self
            .report
            .turns
            .iter()
            .filter(|t| t.session_id == session.session_id)
            .collect();
        turns.sort_by_key(|t| t.turn_number);
        turns
    }

    pub(crate) fn contributing_sessions(
        &self,
        rec_idx: usize,
    ) -> Vec<&crate::cli::summary::SessionAnalysis> {
        use crate::analysis::recommendations::RecommendationKind;
        let Some(rec) = self.report.recommendations.get(rec_idx) else {
            return Vec::new();
        };
        let mut sessions: Vec<_> = self
            .report
            .sessions
            .iter()
            .filter(|s| match rec.kind {
                RecommendationKind::SessionCompaction => s.flags.context_heavy,
                RecommendationKind::ExplorationControl => s.flags.read_heavy,
                RecommendationKind::CommandLoopControl => s.flags.repeated_loop,
            })
            .collect();
        sessions.sort_by(|a, b| b.total_tokens.cmp(&a.total_tokens));
        sessions
    }

    pub(crate) fn related_recommendation(
        &self,
        session_idx: usize,
    ) -> Option<&crate::analysis::recommendations::Recommendation> {
        use crate::analysis::recommendations::RecommendationKind;
        let real_idx = *self.visible_sessions.get(session_idx)?;
        let session = self.report.sessions.get(real_idx)?;
        self.report.recommendations.iter().find(|rec| match rec.kind {
            RecommendationKind::SessionCompaction => session.flags.context_heavy,
            RecommendationKind::ExplorationControl => session.flags.read_heavy,
            RecommendationKind::CommandLoopControl => session.flags.repeated_loop,
        })
    }

    pub(crate) fn max_visible_tokens(&self) -> u64 {
        self.visible_sessions
            .iter()
            .filter_map(|idx| self.report.sessions.get(*idx))
            .map(|s| s.total_tokens)
            .max()
            .unwrap_or(0)
    }

    fn refresh_sessions(&mut self) {
        self.visible_sessions = self
            .report
            .sessions
            .iter()
            .enumerate()
            .filter(|(_, session)| self.filter.matches(session.flags))
            .map(|(idx, _)| idx)
            .collect();

        self.visible_sessions.sort_by(|a, b| {
            let left = &self.report.sessions[*a];
            let right = &self.report.sessions[*b];
            match self.sort {
                SessionSort::TotalTokens => right.total_tokens.cmp(&left.total_tokens),
                SessionSort::EstimatedCost => right
                    .est_cost
                    .partial_cmp(&left.est_cost)
                    .unwrap_or(std::cmp::Ordering::Equal),
                SessionSort::CacheReadPct => right.cache_read_pct.cmp(&left.cache_read_pct),
            }
        });

        if self.visible_sessions.is_empty() {
            self.session_selection = 0;
        } else if self.session_selection >= self.visible_sessions.len() {
            self.session_selection = self.visible_sessions.len() - 1;
        }
    }
}

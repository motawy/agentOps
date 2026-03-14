use crate::analysis::recommendations::Recommendation;
use crate::cli::summary::{SessionAnalysis, SessionFlags, SummaryReport};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActivePane {
    Hotspots,
    Recommendations,
}

impl ActivePane {
    pub(crate) fn next(self) -> Self {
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
    pub(crate) active_pane: ActivePane,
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
            active_pane: ActivePane::Hotspots,
            filter: SessionFilter::All,
            sort: SessionSort::TotalTokens,
            session_selection: 0,
            recommendation_selection: 0,
            visible_sessions: Vec::new(),
        };
        state.refresh_sessions();
        state
    }

    pub(crate) fn next_pane(&mut self) {
        self.active_pane = self.active_pane.next();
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
        match self.active_pane {
            ActivePane::Recommendations => {
                if !self.report.recommendations.is_empty() {
                    self.recommendation_selection = (self.recommendation_selection + 1)
                        .min(self.report.recommendations.len() - 1);
                }
            }
            ActivePane::Hotspots => {
                if !self.visible_sessions.is_empty() {
                    self.session_selection =
                        (self.session_selection + 1).min(self.visible_sessions.len() - 1);
                }
            }
        }
    }

    pub(crate) fn previous(&mut self) {
        match self.active_pane {
            ActivePane::Recommendations => {
                self.recommendation_selection = self.recommendation_selection.saturating_sub(1);
            }
            ActivePane::Hotspots => {
                self.session_selection = self.session_selection.saturating_sub(1);
            }
        }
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

use crate::cost::Usd;
use crate::trial::SessionSpent;

/// A scorer's session that started at noon on 17 November 2026 and cost `money`.
pub fn scorer_session(money: Option<Usd>) -> SessionSpent {
    SessionSpent {
        started_at: "2026-11-17T12:00:00Z".parse().expect("a time"),
        money,
    }
}

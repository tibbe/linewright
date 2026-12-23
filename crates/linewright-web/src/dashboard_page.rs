//! The Dashboard: what every session cost by stage over a window of UTC
//! days, which its address names.

use std::sync::Arc;

use askama::Template;
use askama_web::WebTemplate;
use axum::extract::RawQuery;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::NaiveDate;

use linewright_core::dashboard::{CostByStage, Window};
use linewright_shell::actions;

use super::caller::{Reader, Watch};
use super::cost_chart::{self, CostChart};
use super::shell::{self, Area, Frame, Navigation, Place};
use super::{Page, events, render};

/// The window the address's query names in its first `window`, or `7d`
/// where it names none the Dashboard has.
fn window_of(query: Option<&str>) -> Window {
    form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "window")
        .and_then(|(_, value)| Window::parse(&value))
        .unwrap_or_default()
}

/// The page of `window` and where its stream is.
fn page(window: Window, navigation: Navigation) -> Page {
    Page::new(
        Place::Navigation(Area::Dashboard),
        format!("/events/dashboard?window={}", window.value()),
        navigation,
    )
}

/// The Cost by stage card: its header, and its chart or why there is none.
struct CostCard {
    window: Window,
    shown: Result<Shown, String>,
}

/// What the card shows of a window's figures.
struct Shown {
    total: String,
    /// The count of ended records without a cost, where there are any.
    without_cost: Option<u32>,
    /// The plot's accessible name, such as "Cost by stage, last 7 days:
    /// $42.18".
    plot_name: String,
    chart: CostChart,
}

impl CostCard {
    /// The card of `window`'s figures, or of why they did not read.
    fn of(window: Window, figures: Result<&CostByStage, String>) -> Self {
        CostCard {
            window,
            shown: figures.map(|figures| {
                let total = figures.total().to_string();
                Shown {
                    plot_name: format!("Cost by stage, {}: {total}", window.label().to_lowercase()),
                    total,
                    without_cost: Some(figures.without_cost()).filter(|&count| count > 0),
                    chart: cost_chart::chart(figures, today_of(figures)),
                }
            }),
        }
    }

    /// The windows of the selector, each with whether it is this card's.
    fn windows(&self) -> Vec<(Window, bool)> {
        Window::ALL
            .into_iter()
            .map(|window| (window, window == self.window))
            .collect()
    }
}

/// The day `figures`' window ends with, the current UTC day as they were
/// read.
fn today_of(figures: &CostByStage) -> NaiveDate {
    figures
        .buckets()
        .last()
        .expect("a window has a bucket for each of its days")
        .last()
}

/// The card of `window`, and the status the page answers with.
async fn card(reader: &Reader, window: Window) -> (StatusCode, CostCard) {
    let Reader { permit, sources } = reader;
    match actions::get_dashboard(permit, sources, window).await {
        Ok(dashboard) => (
            StatusCode::OK,
            CostCard::of(window, Ok(&dashboard.cost_by_stage)),
        ),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            CostCard::of(window, Err(format!("{e:#}"))),
        ),
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "dashboard.html")]
struct DashboardPage {
    page: Page,
    frame: Frame,
    card: CostCard,
}

#[derive(Template)]
#[template(path = "dashboard_cost_by_stage.html")]
struct CostByStageRegion<'a> {
    card: &'a CostCard,
}

pub(super) async fn dashboard_page(
    reader: Reader,
    RawQuery(query): RawQuery,
    navigation: Navigation,
) -> Response {
    let window = window_of(query.as_deref());
    let (status, card) = card(&reader, window).await;
    let page = DashboardPage {
        page: page(window, navigation),
        frame: Frame::of(&reader.permit, &reader.sources).await,
        card,
    };
    (status, page).into_response()
}

/// The Dashboard's regions: the shell's and the card, drawn again as
/// sessions spend.
pub(super) async fn dashboard_events(
    reader: Reader,
    watch: Watch,
    RawQuery(query): RawQuery,
    navigation: Navigation,
) -> Response {
    let window = window_of(query.as_deref());
    let reader = Arc::new(reader);
    let regions = move || {
        let reader = reader.clone();
        async move {
            let frame = Frame::of(&reader.permit, &reader.sources).await;
            let mut regions = shell::regions(&frame, &page(window, navigation));
            let (_, card) = card(&reader, window).await;
            regions.push(("cost-by-stage", render(&CostByStageRegion { card: &card })));
            regions
        }
    };
    events(regions, watch)
}

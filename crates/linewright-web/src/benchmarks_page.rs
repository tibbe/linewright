//! The benchmarks page: a row per benchmark, narrowed by its filters, and the
//! New benchmark dialog that makes one.

use std::sync::Arc;

use askama::Template;
use askama_web::WebTemplate;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use tracing::warn;

use linewright_core::access::{Permit, Read};
use linewright_core::actions::CreateError;
use linewright_core::actions::{
    self, Action, BenchmarkRow, BenchmarksFilters, BenchmarksScreen, benchmark_taken,
};
use linewright_core::api::Sources;
use linewright_core::benchmarks::MakeError;
use linewright_core::name::Name;
use linewright_core::pipeline::StageName;
use linewright_core::task::{Target, WHOLE_PIPELINE};

use super::buttons::ScreenButton;
use super::caller::{Asking, Reader};
use super::html::{self, Html};
use super::making::{self, Answer, Field, FieldRefusals, Form, MadeShown, Making, Refusal};
use super::pages::{PageHref, Pages, PagesShown, Requested};
use super::shell::{self, Area, Frame, Navigation, Place};
use super::table::{Align, TableRows, View};
use super::write::Write;
use super::{Page, benchmark_path, benchmark_run_path, events, given, render, with_filters};

/// What the page's address carries: the filters and the page of the table.
#[derive(Deserialize)]
pub(super) struct BenchmarksQuery {
    #[serde(flatten)]
    filters: FilterQuery,
    #[serde(default)]
    page: Requested,
}

/// The filters as the page's address carries them, an empty one leaving the
/// list unnarrowed by it.
#[derive(Deserialize)]
struct FilterQuery {
    #[serde(default)]
    name: String,
    #[serde(default)]
    target: String,
}

/// The narrowing the filters ask for.
struct Narrowing {
    /// Trimmed, to fill the filters in again.
    fields: FilterQuery,
    narrowed: Result<BenchmarksFilters, String>,
    /// The page of the table the address asks for.
    page: Requested,
}

impl Narrowing {
    fn of(query: &BenchmarksQuery) -> Narrowing {
        let fields = &query.filters;
        let fields = FilterQuery {
            name: fields.name.trim().to_string(),
            target: fields.target.trim().to_string(),
        };
        let narrowed = given(&fields.target)
            .map(str::parse::<Target>)
            .transpose()
            .map(|target| BenchmarksFilters::new(Some(&fields.name), target));
        Narrowing {
            fields,
            narrowed,
            page: query.page,
        }
    }

    /// The fields given and the page `page`, as the query of `path`.
    fn path(&self, path: &str, page: Requested) -> String {
        let FilterQuery { name, target } = &self.fields;
        with_filters(
            path,
            &[("name", name), ("target", target), ("page", &page.field())],
        )
    }

    /// Where the link to page `page` of the table leads.
    fn href(&self, page: Requested) -> PageHref {
        PageHref::at(self.path("/benchmarks", page))
    }
}

/// The filters, filled in as the reader left them.
struct Filters {
    name: String,
    /// "Whole pipeline", then each stage that a benchmark has as its target,
    /// in the order of their names, each with whether it is chosen.
    targets: Vec<(String, bool)>,
}

impl Filters {
    /// The filters as `fields` fill them, of the benchmarks' `targets`.
    fn of(fields: &FilterQuery, targets: &[Target]) -> Filters {
        let mut stages: Vec<&Target> = targets
            .iter()
            .filter(|target| target.stage().is_some())
            .collect();
        stages.sort();
        stages.dedup();
        Filters {
            name: fields.name.clone(),
            targets: std::iter::once(&Target::Pipeline)
                .chain(stages)
                .map(|target| {
                    let shown = target.to_string();
                    let chosen = fields.target == shown;
                    (shown, chosen)
                })
                .collect(),
        }
    }
}

/// The targets of every benchmark, unnarrowed, for the Target filter: none
/// where they cannot be read, which the table says.
async fn targets(permit: &Permit<Read>, sources: &Sources) -> Vec<Target> {
    actions::list_benchmarks(permit, sources, &BenchmarksFilters::default())
        .await
        .map(|screen| {
            screen
                .benchmarks
                .into_iter()
                .map(|row| row.listed.benchmark.target)
                .collect()
        })
        .unwrap_or_default()
}

/// A benchmark's row.
struct Row {
    name: Name,
    target: Target,
    view: View,
    /// Its latest benchmark run, if it has one.
    last: Option<LastBenchmarkRun>,
}

/// A benchmark's latest benchmark run.
struct LastBenchmarkRun {
    href: String,
    /// When it was launched.
    launched: Html,
}

impl Row {
    fn of(row: BenchmarkRow) -> Row {
        let benchmark = row.listed.benchmark;
        Row {
            view: View {
                href: benchmark_path(benchmark.id),
                name: format!("benchmark {}", benchmark.name),
            },
            name: benchmark.name,
            target: benchmark.target,
            last: row.last_benchmark_run.map(|last| LastBenchmarkRun {
                href: benchmark_run_path(last.id),
                launched: html::time(last.launched_at),
            }),
        }
    }
}

/// A column of the table of benchmarks, the first naming each row.
#[derive(Clone, Copy)]
enum BenchmarksColumn {
    Name,
    Target,
    LastBenchmarkRun,
    /// "View", linking to the benchmark's Benchmark.
    View,
}

impl BenchmarksColumn {
    const ALL: [BenchmarksColumn; 4] = [
        BenchmarksColumn::Name,
        BenchmarksColumn::Target,
        BenchmarksColumn::LastBenchmarkRun,
        BenchmarksColumn::View,
    ];

    fn head(self) -> &'static str {
        match self {
            BenchmarksColumn::Name => "Benchmark",
            BenchmarksColumn::Target => "Target",
            BenchmarksColumn::LastBenchmarkRun => "Last benchmark run",
            BenchmarksColumn::View => "",
        }
    }

    /// How the column's head and cells align.
    fn align(self) -> Align {
        match self {
            BenchmarksColumn::Name
            | BenchmarksColumn::Target
            | BenchmarksColumn::LastBenchmarkRun
            | BenchmarksColumn::View => Align::Start,
        }
    }
}

/// A page of the benchmarks the filters keep, by name, with the pages under
/// them, or why they are not listed.
enum BenchmarksShown {
    Table {
        rows: TableRows<Row>,
        pages: Option<PagesShown>,
    },
    Unlisted(String),
}

/// The New benchmark dialog's fields.
pub(super) struct NewBenchmarkFields {
    name: String,
    /// The target chosen, as it shows.
    target: String,
    /// The targets that "Target" offers, as they show: "Whole pipeline",
    /// then the agent stages and groups of the pipeline that `serve` last
    /// could use, in the order of the pipeline file.
    targets: Vec<String>,
}

impl NewBenchmarkFields {
    /// The fields as the dialog opens, offering `stages` beside the whole
    /// pipeline, which "Target" starts on.
    fn blank(stages: &[StageName]) -> NewBenchmarkFields {
        NewBenchmarkFields {
            name: String::new(),
            target: WHOLE_PIPELINE.to_owned(),
            targets: making::targets_offered(stages),
        }
    }
}

impl Form for NewBenchmarkFields {
    type Field = NewBenchmarkField;
}

/// A field of the New benchmark dialog.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum NewBenchmarkField {
    Name,
    Target,
}

impl Field for NewBenchmarkField {
    fn required(&self) -> bool {
        match self {
            NewBenchmarkField::Name | NewBenchmarkField::Target => true,
        }
    }
}

impl Default for NewBenchmarkFields {
    fn default() -> NewBenchmarkFields {
        NewBenchmarkFields::blank(&[])
    }
}

#[derive(Template, WebTemplate)]
#[template(path = "benchmarks.html")]
struct BenchmarksPage {
    page: Page,
    frame: Frame,
    filters: Filters,
    benchmarks: BenchmarksShown,
    new_benchmark: Making<NewBenchmarkFields>,
}

#[derive(Template)]
#[template(path = "benchmarks_table.html")]
struct BenchmarksRegion<'a> {
    benchmarks: &'a BenchmarksShown,
}

/// What the New benchmark dialog's form holds.
#[derive(Template)]
#[template(path = "new_benchmark.html")]
pub(super) struct NewBenchmarkForm {
    new_benchmark: Making<NewBenchmarkFields>,
}

/// The benchmarks the narrowing keeps, by name, or why they are not listed, and
/// the status the page answers with.
async fn listed(
    permit: &Permit<Read>,
    sources: &Sources,
    narrowing: &Narrowing,
) -> (StatusCode, BenchmarksShown) {
    let narrowed = match &narrowing.narrowed {
        Ok(narrowed) => narrowed,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                BenchmarksShown::Unlisted(e.clone()),
            );
        }
    };
    match actions::list_benchmarks(permit, sources, narrowed).await {
        Ok(BenchmarksScreen { benchmarks }) => {
            let pages = Pages::of(benchmarks.len(), narrowing.page);
            let rows = TableRows::of(
                pages.shows(benchmarks).into_iter().map(Row::of).collect(),
                "benchmarks",
            );
            let pages = pages.shown("benchmarks", |page| narrowing.href(page));
            (StatusCode::OK, BenchmarksShown::Table { rows, pages })
        }
        Err(e) => {
            let error = format!("{e:#}");
            warn!(error, "reading the benchmarks failed");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                BenchmarksShown::Unlisted(error),
            )
        }
    }
}

/// The benchmarks page, its stream's narrowed as `narrowing` says, with
/// "New" among the screen's buttons.
fn page(narrowing: &Narrowing, navigation: Navigation) -> Page {
    Page::new(
        Place::Navigation(Area::Benchmarks),
        narrowing.path("/events/benchmarks", narrowing.page),
        navigation,
    )
    .buttons(vec![ScreenButton::New {
        dialog: NEW_BENCHMARK,
        action: Action::CreateBenchmark,
    }])
}

/// The id of the New benchmark dialog.
const NEW_BENCHMARK: &str = "new-benchmark";

pub(super) async fn benchmarks_page(
    Reader { permit, sources }: Reader,
    Query(query): Query<BenchmarksQuery>,
    navigation: Navigation,
) -> Response {
    let narrowing = Narrowing::of(&query);
    let (status, benchmarks) = listed(&permit, &sources, &narrowing).await;
    let stages = actions::pipeline_stages(&permit, &sources);
    let page = BenchmarksPage {
        page: page(&narrowing, navigation),
        frame: Frame::of(&permit, &sources).await,
        filters: Filters::of(&narrowing.fields, &targets(&permit, &sources).await),
        benchmarks,
        new_benchmark: Making::of(NewBenchmarkFields::blank(&stages)),
    };
    (status, page).into_response()
}

/// The benchmarks page's regions: the shell's, and the benchmarks the filters
/// keep.
pub(super) async fn benchmarks_events(
    Reader { permit, sources }: Reader,
    watch: super::caller::Watch,
    Query(query): Query<BenchmarksQuery>,
    navigation: Navigation,
) -> Response {
    let narrowing = Arc::new(Narrowing::of(&query));
    let regions = move || {
        let (permit, sources) = (permit.clone(), sources.clone());
        let narrowing = narrowing.clone();
        async move {
            let frame = Frame::of(&permit, &sources).await;
            let mut regions = shell::regions(&frame, &page(&narrowing, navigation));
            let (_, benchmarks) = listed(&permit, &sources, &narrowing).await;
            regions.push((
                "benchmarks",
                render(&BenchmarksRegion {
                    benchmarks: &benchmarks,
                }),
            ));
            regions
        }
    };
    events(regions, watch)
}

/// What the New benchmark dialog's form sends, a field it lacks being empty.
#[derive(Deserialize)]
struct MakeForm {
    #[serde(default)]
    name: String,
    #[serde(default)]
    target: String,
}

impl MakeForm {
    /// The name and target it sends, or the refusal of each field that does
    /// not hold one.
    fn checked(&self) -> Result<(Name, Target), FieldRefusals<NewBenchmarkField>> {
        let name = making::parse_name(&self.name);
        let target = making::parse_target(&self.target);
        match (name, target) {
            (Ok(name), Ok(target)) => Ok((name, target)),
            (Err(name), Ok(_)) => Err(FieldRefusals::of(NewBenchmarkField::Name, name)),
            (Ok(_), Err(target)) => Err(FieldRefusals::of(NewBenchmarkField::Target, target)),
            (Err(name), Err(target)) => Err(FieldRefusals::of(NewBenchmarkField::Name, name)
                .and(NewBenchmarkField::Target, target)),
        }
    }
}

/// Makes the benchmark the form in `body` names, and answers with the dialog's
/// form: as it starts once made, or as sent with why it was refused.
/// Refused, writing nothing, unless the browser shows the request came from
/// the web UI's own pages.
pub(super) async fn make_benchmark(
    State(sources): State<Sources>,
    asking: Asking,
    uri: Uri,
    body: Bytes,
) -> Answer<NewBenchmarkForm> {
    const WRITE: Write = Write::MakeBenchmark;
    let sent = WRITE.read_form::<MakeForm>(&body);
    let given = sent
        .as_ref()
        .ok()
        .map(|form| (form.name.clone(), form.target.clone()));
    let fields = |stages: &[StageName]| {
        let blank = NewBenchmarkFields::blank(stages);
        match &given {
            Some((name, target)) => NewBenchmarkFields {
                name: name.clone(),
                target: target.clone(),
                ..blank
            },
            None => blank,
        }
    };
    let refuse = |status, refusal, stages: &[StageName]| Answer::Refused {
        status,
        form: NewBenchmarkForm {
            new_benchmark: Making::refused(fields(stages), refusal),
        },
    };
    let (permit, form) = match WRITE.permit_with(Action::CreateBenchmark, &asking, &uri, sent) {
        Ok(permitted) => permitted,
        Err(refused) => {
            let (status, why) = refused.into_parts();
            return refuse(status, Refusal::Whole(why), &[]);
        }
    };
    let stages = actions::pipeline_stages(&permit.clone().into(), &sources);
    let (name, target) = match form.checked() {
        Ok(checked) => checked,
        Err(refusals) => {
            return refuse(
                StatusCode::UNPROCESSABLE_ENTITY,
                Refusal::Fields(refusals),
                &stages,
            );
        }
    };
    match actions::create_benchmark(&permit, &sources, &name, &target).await {
        Ok(_) => Answer::Made {
            blank: NewBenchmarkForm {
                new_benchmark: Making::of(NewBenchmarkFields::blank(&stages)),
            },
            shown: MadeShown::OnScreen,
        },
        Err(e) => {
            let (status, refusal) = match &e {
                CreateError::Make(MakeError::Taken(taken)) => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Refusal::Fields(FieldRefusals::of(
                        NewBenchmarkField::Name,
                        benchmark_taken(taken),
                    )),
                ),
                CreateError::NotPolled | CreateError::NoSuchStage(_) => (
                    StatusCode::UNPROCESSABLE_ENTITY,
                    Refusal::Fields(FieldRefusals::of(NewBenchmarkField::Target, e.said())),
                ),
                CreateError::Make(MakeError::Failed(e)) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Refusal::Whole(format!("{e:#}")),
                ),
            };
            refuse(status, refusal, &stages)
        }
    }
}

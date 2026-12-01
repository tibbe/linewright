//! The store's events by name, with the filters that each takes, and
//! whether an event fits them.

use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};

use crate::store::json::{EventJson, NonEmpty};
use crate::workflow_run::{AttemptConclusion, Conclusion};

/// An event of the store, by its name in a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EventName {
    WorkitemLabeled,
    WorkitemAssigned,
    WorkitemCommented,
    PrMerged,
    PrFeedback,
    PrConflict,
    WorkflowRunCompleted,
}

impl EventName {
    pub const ALL: [EventName; 7] = [
        EventName::WorkitemLabeled,
        EventName::WorkitemAssigned,
        EventName::WorkitemCommented,
        EventName::PrMerged,
        EventName::PrFeedback,
        EventName::PrConflict,
        EventName::WorkflowRunCompleted,
    ];

    /// Its name, such as `workitem.labeled`.
    pub fn name(self) -> &'static str {
        match self {
            EventName::WorkitemLabeled => "workitem.labeled",
            EventName::WorkitemAssigned => "workitem.assigned",
            EventName::WorkitemCommented => "workitem.commented",
            EventName::PrMerged => "pr.merged",
            EventName::PrFeedback => "pr.feedback",
            EventName::PrConflict => "pr.conflict",
            EventName::WorkflowRunCompleted => "workflow-run.completed",
        }
    }

    /// The event named `name`, or `None` where no event has that name.
    pub fn from_name(name: &str) -> Option<EventName> {
        EventName::ALL
            .into_iter()
            .find(|event| event.name() == name)
    }

    /// The filters that the event takes.
    pub fn filters(self) -> &'static [FilterName] {
        match self {
            EventName::WorkitemLabeled
            | EventName::WorkitemAssigned
            | EventName::WorkitemCommented => &[FilterName::Labels],
            EventName::PrMerged => &[FilterName::Paths],
            EventName::PrFeedback | EventName::PrConflict => &[],
            EventName::WorkflowRunCompleted => &[
                FilterName::Workflows,
                FilterName::Branches,
                FilterName::Conclusions,
            ],
        }
    }

    /// The name of `event`, or `None` for a time of a schedule.
    pub fn of(event: &EventJson) -> Option<EventName> {
        Some(match event {
            EventJson::WorkitemLabeled { .. } => EventName::WorkitemLabeled,
            EventJson::WorkitemAssigned { .. } => EventName::WorkitemAssigned,
            EventJson::WorkitemCommented { .. } => EventName::WorkitemCommented,
            EventJson::PrMerged { .. } => EventName::PrMerged,
            EventJson::PrFeedback { .. } => EventName::PrFeedback,
            EventJson::PrConflict => EventName::PrConflict,
            EventJson::WorkflowRunCompleted(_) => EventName::WorkflowRunCompleted,
            EventJson::Schedule { .. } => return None,
        })
    }
}

impl std::fmt::Display for EventName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A filter of an event, by its key in an entry of `on`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FilterName {
    Labels,
    Paths,
    Workflows,
    Branches,
    Conclusions,
}

impl FilterName {
    pub const ALL: [FilterName; 5] = [
        FilterName::Labels,
        FilterName::Paths,
        FilterName::Workflows,
        FilterName::Branches,
        FilterName::Conclusions,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FilterName::Labels => "labels",
            FilterName::Paths => "paths",
            FilterName::Workflows => "workflows",
            FilterName::Branches => "branches",
            FilterName::Conclusions => "conclusions",
        }
    }

    /// The filter named `name`, or `None` where no event takes one so named.
    pub fn from_name(name: &str) -> Option<FilterName> {
        FilterName::ALL.into_iter().find(|f| f.name() == name)
    }
}

impl std::fmt::Display for FilterName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Globs of paths in the repository, where `*` matches within one part of a
/// path and `**` across parts.
#[derive(Clone, Debug)]
pub struct Globs {
    patterns: Vec<String>,
    set: GlobSet,
}

/// A pattern that is not a glob, with the parser's error.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct GlobError {
    pub pattern: String,
    pub error: String,
}

impl Globs {
    /// The globs of `patterns`.
    ///
    /// # Errors
    ///
    /// The first pattern that is not a glob.
    pub fn new(patterns: Vec<String>) -> Result<Globs, GlobError> {
        let mut set = GlobSetBuilder::new();
        for pattern in &patterns {
            set.add(glob(pattern)?);
        }
        let set = set.build().map_err(|e| GlobError {
            pattern: patterns.join(", "),
            error: e.kind().to_string(),
        })?;
        Ok(Globs { patterns, set })
    }

    pub fn patterns(&self) -> &[String] {
        &self.patterns
    }

    /// Whether one of the globs matches `path`.
    pub fn matches(&self, path: &str) -> bool {
        self.set.is_match(path)
    }
}

fn glob(pattern: &str) -> Result<Glob, GlobError> {
    GlobBuilder::new(pattern)
        .literal_separator(true)
        .build()
        .map_err(|e| GlobError {
            pattern: pattern.to_string(),
            error: e.kind().to_string(),
        })
}

impl PartialEq for Globs {
    fn eq(&self, other: &Globs) -> bool {
        self.patterns == other.patterns
    }
}

impl Eq for Globs {}

/// The filters of an entry of `on`, each `None` where the entry leaves it
/// out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    pub labels: Option<Vec<String>>,
    pub paths: Option<Globs>,
    pub workflows: Option<Vec<String>>,
    pub branches: Option<Vec<String>>,
    pub conclusions: Option<Vec<Conclusion>>,
}

impl Filters {
    fn given(&self) -> impl Iterator<Item = FilterName> {
        [
            (FilterName::Labels, self.labels.is_some()),
            (FilterName::Paths, self.paths.is_some()),
            (FilterName::Workflows, self.workflows.is_some()),
            (FilterName::Branches, self.branches.is_some()),
            (FilterName::Conclusions, self.conclusions.is_some()),
        ]
        .into_iter()
        .filter_map(|(name, given)| given.then_some(name))
    }
}

/// An event by its name, with the filters that the event takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventFilter {
    WorkitemLabeled {
        labels: Option<Vec<String>>,
    },
    WorkitemAssigned {
        labels: Option<Vec<String>>,
    },
    WorkitemCommented {
        labels: Option<Vec<String>>,
    },
    PrMerged {
        paths: Option<Globs>,
    },
    PrFeedback,
    PrConflict,
    WorkflowRunCompleted {
        workflows: Option<Vec<String>>,
        branches: Option<Vec<String>>,
        conclusions: Option<Vec<Conclusion>>,
    },
}

/// What the store shows of an event's item, beyond the event itself, that a
/// filter reads.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts<'a> {
    /// The labels of the issue that the event is about.
    pub labels: &'a [String],
    /// The paths of the files that the merged pull request changed.
    pub changed: &'a [String],
}

impl EventFilter {
    /// The event `name` with `filters`.
    ///
    /// # Errors
    ///
    /// The filters given that `name` does not take, in [`FilterName::ALL`]'s
    /// order.
    pub fn new(name: EventName, filters: Filters) -> Result<EventFilter, NonEmpty<FilterName>> {
        let refused: Vec<FilterName> = filters
            .given()
            .filter(|filter| !name.filters().contains(filter))
            .collect();
        if let Some(refused) = NonEmpty::from_vec(refused) {
            return Err(refused);
        }
        let Filters {
            labels,
            paths,
            workflows,
            branches,
            conclusions,
        } = filters;
        Ok(match name {
            EventName::WorkitemLabeled => EventFilter::WorkitemLabeled { labels },
            EventName::WorkitemAssigned => EventFilter::WorkitemAssigned { labels },
            EventName::WorkitemCommented => EventFilter::WorkitemCommented { labels },
            EventName::PrMerged => EventFilter::PrMerged { paths },
            EventName::PrFeedback => EventFilter::PrFeedback,
            EventName::PrConflict => EventFilter::PrConflict,
            EventName::WorkflowRunCompleted => EventFilter::WorkflowRunCompleted {
                workflows,
                branches,
                conclusions,
            },
        })
    }

    pub fn name(&self) -> EventName {
        match self {
            EventFilter::WorkitemLabeled { .. } => EventName::WorkitemLabeled,
            EventFilter::WorkitemAssigned { .. } => EventName::WorkitemAssigned,
            EventFilter::WorkitemCommented { .. } => EventName::WorkitemCommented,
            EventFilter::PrMerged { .. } => EventName::PrMerged,
            EventFilter::PrFeedback => EventName::PrFeedback,
            EventFilter::PrConflict => EventName::PrConflict,
            EventFilter::WorkflowRunCompleted { .. } => EventName::WorkflowRunCompleted,
        }
    }

    /// Whether `event`, about an item that the store shows as `facts`, is
    /// this event and fits each of its filters. A filter left out fits
    /// everything.
    pub fn fits(&self, event: &EventJson, facts: Facts<'_>) -> bool {
        if EventName::of(event) != Some(self.name()) {
            return false;
        }
        match self {
            EventFilter::WorkitemLabeled { labels } => {
                let EventJson::WorkitemLabeled { label, .. } = event else {
                    return false;
                };
                labels.as_ref().is_none_or(|labels| {
                    has_each(labels, std::slice::from_ref(label)) && has_each(facts.labels, labels)
                })
            }
            EventFilter::WorkitemAssigned { labels }
            | EventFilter::WorkitemCommented { labels } => labels
                .as_ref()
                .is_none_or(|labels| has_each(facts.labels, labels)),
            EventFilter::PrMerged { paths } => paths
                .as_ref()
                .is_none_or(|globs| facts.changed.iter().any(|path| globs.matches(path))),
            EventFilter::PrFeedback | EventFilter::PrConflict => true,
            EventFilter::WorkflowRunCompleted {
                workflows,
                branches,
                conclusions,
            } => {
                let EventJson::WorkflowRunCompleted(run) = event else {
                    return false;
                };
                one_of(workflows.as_deref(), Some(&run.workflow))
                    && one_of(branches.as_deref(), run.branch.as_ref())
                    && one_of(
                        conclusions.as_deref(),
                        match &run.conclusion {
                            AttemptConclusion::Known(conclusion) => Some(conclusion),
                            AttemptConclusion::Other(_) => None,
                        },
                    )
            }
        }
    }
}

/// Whether `has` holds each label of `each`, matching names regardless of
/// case, as GitHub does
/// (<https://docs.github.com/en/issues/using-labels-and-milestones-to-track-work/managing-labels>).
fn has_each(has: &[String], each: &[String]) -> bool {
    each.iter()
        .all(|label| has.iter().any(|had| had.eq_ignore_ascii_case(label)))
}

fn one_of<T: PartialEq>(filter: Option<&[T]>, value: Option<&T>) -> bool {
    filter.is_none_or(|values| value.is_some_and(|value| values.contains(value)))
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;
    use crate::domain::{Login, Timestamp};
    use crate::store::json::{CommentJson, WorkflowRunJson};

    fn strings(values: &[&str]) -> Vec<String> {
        values
            .iter()
            .map(std::string::ToString::to_string)
            .collect()
    }

    fn labeled(label: &str) -> EventJson {
        EventJson::WorkitemLabeled {
            label: label.into(),
            actor: Login::new("alice"),
        }
    }

    fn with_labels(labels: &[String]) -> Facts<'_> {
        Facts {
            labels,
            changed: &[],
        }
    }

    fn filter(name: EventName, filters: Filters) -> EventFilter {
        EventFilter::new(name, filters).unwrap()
    }

    fn labels(values: &[&str]) -> Filters {
        Filters {
            labels: Some(strings(values)),
            ..Filters::default()
        }
    }

    #[test_log::test]
    fn the_events_are_known_by_their_names() {
        let names: Vec<&str> = EventName::ALL.iter().map(|e| e.name()).collect();
        assert_eq!(
            names,
            [
                "workitem.labeled",
                "workitem.assigned",
                "workitem.commented",
                "pr.merged",
                "pr.feedback",
                "pr.conflict",
                "workflow-run.completed"
            ]
        );
        for name in names {
            assert_eq!(EventName::from_name(name).unwrap().name(), name);
        }
        assert_eq!(EventName::from_name("schedule"), None);
        assert_eq!(EventName::from_name("issue.labeled"), None);
    }

    #[test_log::test]
    fn an_event_takes_only_its_own_filters() {
        assert_eq!(
            EventFilter::new(
                EventName::PrFeedback,
                Filters {
                    labels: Some(vec![]),
                    workflows: Some(vec![]),
                    ..Filters::default()
                }
            ),
            Err(NonEmpty::new(
                FilterName::Labels,
                vec![FilterName::Workflows]
            ))
        );
        assert_eq!(
            EventFilter::new(
                EventName::WorkitemAssigned,
                Filters {
                    paths: Some(Globs::new(strings(&["docs/**"])).unwrap()),
                    ..Filters::default()
                }
            ),
            Err(NonEmpty::new(FilterName::Paths, vec![]))
        );
        assert_eq!(
            EventFilter::new(
                EventName::WorkflowRunCompleted,
                Filters {
                    conclusions: Some(vec![Conclusion::Failure]),
                    ..Filters::default()
                }
            )
            .map(|f| f.name()),
            Ok(EventName::WorkflowRunCompleted)
        );
    }

    #[test_log::test]
    fn workitem_labeled_fits_where_the_issue_has_each_label_and_the_one_given_is_among_them() {
        let entry = filter(
            EventName::WorkitemLabeled,
            labels(&["ready-for-agent", "linewright:designed"]),
        );
        let both = strings(&["bug", "ready-for-agent", "linewright:designed"]);
        let one = strings(&["ready-for-agent"]);

        assert!(entry.fits(&labeled("ready-for-agent"), with_labels(&both)));
        assert!(entry.fits(&labeled("linewright:designed"), with_labels(&both)));
        assert!(!entry.fits(&labeled("bug"), with_labels(&both)));
        assert!(!entry.fits(&labeled("ready-for-agent"), with_labels(&one)));
    }

    #[test_log::test]
    fn a_label_fits_whatever_the_case_of_its_name() {
        let entry = filter(EventName::WorkitemLabeled, labels(&["Ready-For-Agent"]));
        let has = strings(&["ready-for-agent"]);

        assert!(entry.fits(&labeled("ready-for-agent"), with_labels(&has)));
        assert!(
            filter(EventName::WorkitemAssigned, labels(&["NEEDS-INFO"])).fits(
                &EventJson::WorkitemAssigned {
                    actor: Login::new("alice")
                },
                with_labels(&strings(&["needs-info"]))
            )
        );
    }

    #[test_log::test]
    fn workitem_assigned_and_commented_fit_where_the_issue_has_each_label() {
        let comment = EventJson::WorkitemCommented {
            comment: CommentJson {
                id: "IC_1".into(),
                url: "https://github.com/owner/widgets/issues/1#issuecomment-1".into(),
                author: Login::new("alice"),
                body: "Here are the steps.".into(),
                created_at: Timestamp::default(),
            },
        };
        let assigned = EventJson::WorkitemAssigned {
            actor: Login::new("alice"),
        };
        let has = strings(&["needs-info", "bug"]);
        let lacks = strings(&["bug"]);

        for (name, event) in [
            (EventName::WorkitemCommented, &comment),
            (EventName::WorkitemAssigned, &assigned),
        ] {
            let entry = filter(name, labels(&["needs-info"]));
            assert!(entry.fits(event, with_labels(&has)), "{name}");
            assert!(!entry.fits(event, with_labels(&lacks)), "{name}");
        }
    }

    #[test_log::test]
    fn pr_merged_fits_where_it_changed_a_file_that_a_glob_matches() {
        let entry = filter(
            EventName::PrMerged,
            Filters {
                paths: Some(Globs::new(strings(&["specs/**", "*.md"])).unwrap()),
                ..Filters::default()
            },
        );
        let merged = EventJson::PrMerged {
            actor: Login::new("alice"),
        };
        let fits = |changed: &[&str]| {
            let changed = strings(changed);
            entry.fits(
                &merged,
                Facts {
                    labels: &[],
                    changed: &changed,
                },
            )
        };

        assert!(fits(&["src/main.rs", "specs/store/item.schema.json"]));
        assert!(fits(&["README.md"]));
        assert!(!fits(&["docs/README.md"]));
        assert!(!fits(&["src/main.rs"]));
        assert!(!fits(&[]));
    }

    #[test_log::test]
    fn a_pattern_that_is_not_a_glob_is_refused_with_the_parsers_error() {
        let error = Globs::new(strings(&["docs/**", "src/[a-"])).unwrap_err();

        assert_eq!(error.pattern, "src/[a-");
        assert!(
            error.error.contains("unclosed character class"),
            "{error:?}"
        );
    }

    fn completed(workflow: &str, branch: Option<&str>, conclusion: AttemptConclusion) -> EventJson {
        EventJson::WorkflowRunCompleted(WorkflowRunJson {
            workflow: workflow.into(),
            attempt: NonZeroU32::MIN,
            conclusion,
            commit: "0123456789abcdef0123456789abcdef01234567".into(),
            url: "https://github.com/owner/widgets/actions/runs/1/attempts/1".into(),
            branch: branch.map(str::to_string),
        })
    }

    #[test_log::test]
    fn workflow_run_completed_fits_each_filter_by_one_of_its_values() {
        let entry = filter(
            EventName::WorkflowRunCompleted,
            Filters {
                workflows: Some(strings(&["CI", "Nightly"])),
                branches: Some(strings(&["main"])),
                conclusions: Some(vec![Conclusion::Failure, Conclusion::TimedOut]),
                ..Filters::default()
            },
        );
        let failure = AttemptConclusion::Known(Conclusion::Failure);
        let fits = |event: EventJson| entry.fits(&event, Facts::default());

        assert!(fits(completed("CI", Some("main"), failure.clone())));
        assert!(fits(completed(
            "Nightly",
            Some("main"),
            AttemptConclusion::Known(Conclusion::TimedOut)
        )));
        assert!(!fits(completed("Lint", Some("main"), failure.clone())));
        assert!(!fits(completed("CI", Some("dev"), failure.clone())));
        assert!(!fits(completed("CI", None, failure)));
        assert!(!fits(completed(
            "CI",
            Some("main"),
            AttemptConclusion::Known(Conclusion::Success)
        )));
        assert!(!fits(completed(
            "CI",
            Some("main"),
            AttemptConclusion::Other("unheard_of".into())
        )));
    }

    #[test_log::test]
    fn an_omitted_filter_fits_everything() {
        let none: &[String] = &[];
        let anything = strings(&["anything"]);
        assert!(
            filter(EventName::WorkitemLabeled, Filters::default())
                .fits(&labeled("anything"), with_labels(&anything))
        );
        assert!(
            filter(EventName::WorkitemAssigned, Filters::default()).fits(
                &EventJson::WorkitemAssigned {
                    actor: Login::new("alice")
                },
                with_labels(none)
            )
        );
        assert!(filter(EventName::PrMerged, Filters::default()).fits(
            &EventJson::PrMerged {
                actor: Login::new("alice")
            },
            Facts::default()
        ));
        assert!(
            filter(EventName::WorkflowRunCompleted, Filters::default()).fits(
                &completed("Lint", None, AttemptConclusion::Other("unheard_of".into())),
                Facts::default()
            )
        );
        assert!(
            filter(EventName::PrConflict, Filters::default())
                .fits(&EventJson::PrConflict, Facts::default())
        );
    }

    #[test_log::test]
    fn an_event_fits_no_filter_of_another_event_nor_does_a_schedule() {
        let schedule = EventJson::Schedule {
            schedule: "0 6 * * 1".into(),
            time: Timestamp::default(),
        };
        for name in EventName::ALL {
            let entry = filter(name, Filters::default());
            assert!(!entry.fits(&schedule, Facts::default()), "{name}");
        }
        assert!(
            !filter(EventName::PrFeedback, Filters::default())
                .fits(&EventJson::PrConflict, Facts::default())
        );
        assert!(
            !filter(EventName::WorkitemAssigned, Filters::default())
                .fits(&labeled("bug"), Facts::default())
        );
    }
}

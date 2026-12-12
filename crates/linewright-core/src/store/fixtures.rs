//! GitHub's recorded answers that the tests of more than one crate read.

pub const GRAPHQL_ISSUE_TYPES_AND_MERGE_METHODS: &str =
    include_str!("fixtures/graphql-issue-types-and-merge-methods.json");
/// The check runs on #1155's head, `105fad6`, one page of all 14.
pub const REST_CHECK_RUNS_1155: &str = include_str!("fixtures/rest-check-runs-1155.json");
pub const REST_ISSUE_1130_BLOCKED_BY: &str =
    include_str!("fixtures/rest-issue-1130-blocked-by.json");
pub const REST_ISSUE_1130_COMMENTS: &str = include_str!("fixtures/rest-issue-1130-comments.json");
pub const REST_ISSUE_1130: &str = include_str!("fixtures/rest-issue-1130.json");
pub const REST_ISSUE_1155_BLOCKED_BY: &str =
    include_str!("fixtures/rest-issue-1155-blocked-by.json");
pub const REST_ISSUE_1155_COMMENTS: &str = include_str!("fixtures/rest-issue-1155-comments.json");
pub const REST_ISSUE_1155: &str = include_str!("fixtures/rest-issue-1155.json");
pub const REST_ISSUE_1158_BLOCKED_BY: &str =
    include_str!("fixtures/rest-issue-1158-blocked-by.json");
pub const REST_ISSUE_1158_COMMENTS: &str = include_str!("fixtures/rest-issue-1158-comments.json");
pub const REST_ISSUE_1158_PARENT: &str = include_str!("fixtures/rest-issue-1158-parent.json");
pub const REST_ISSUE_1158: &str = include_str!("fixtures/rest-issue-1158.json");
pub const REST_PULL_1155: &str = include_str!("fixtures/rest-pull-1155.json");
/// The combined status of #1155's head, `105fad6`, which has no statuses.
pub const REST_STATUS_1155: &str = include_str!("fixtures/rest-status-1155.json");
pub const REST_REPOSITORY: &str = include_str!("fixtures/rest-repository.json");
pub const REST_RULES_MAIN: &str = include_str!("fixtures/rest-rules-main.json");
pub const REST_USER: &str = include_str!("fixtures/rest-user.json");
/// The workflow runs whose head is #1155's head, `105fad6`: one page of
/// its one run, of CI on `pull_request`, whose check suite has all 14 of
/// its check runs.
pub const REST_WORKFLOW_RUNS_1155: &str = include_str!("fixtures/rest-workflow-runs-1155.json");
pub const WORKFLOW_RUN_FORK_MAIN: &str = include_str!("fixtures/workflow-run-fork-main.json");
pub const WORKFLOW_RUN_RE_RUN_THREE_TIMES: &str =
    include_str!("fixtures/workflow-run-re-run-three-times.json");

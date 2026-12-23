# Store

A maintainer needs a catalog of the repository activity that can start a run and
the writes an agent can request. Linewright defines those building blocks
against an abstract store—the repository's issues, pull requests, branches and
checks—using store-neutral names rather than GitHub-specific API terms, and maps
them onto GitHub.

For example, a maintainer wants triage to re-run whenever a reporter replies on
an issue awaiting details. They look up `issue_commented`, see that its
`labels` filter restricts matches to issues with a specific label, and add
a filtered `issue_commented` entry to `on` in `pipeline.yaml`.

## User Stories

1. As a maintainer, I want a complete reference of the events that start runs
   and the outputs agents can request, so that I know what building blocks are
   available for my pipeline.
2. As a maintainer, I want to know what event and item data Linewright passes
   to an agent when a run starts, so that I can write effective prompts.
3. As an operator, I want pipeline events and outputs to use store-neutral
   names rather than GitHub-specific ones, so that pipelines are not tied to
   GitHub vocabulary.
4. As a maintainer, I want one event when all of a pull request's checks have
   finished, so that a run can fix a failure or merge the pull request without
   my pipeline tracking each check.

## Items

An item is an issue or pull request that a run works on
([Run lifecycle](runs.md#run-lifecycle)).

Linewright represents issues, pull requests and the items a run holds as JSON
objects defined by built-in schemas; repositories do not copy these schemas
into `.linewright/`.

| Object | Schema |
| --- | --- |
| Issue | [`store/issue.schema.json`](store/issue.schema.json) |
| Pull request | [`store/pull-request.schema.json`](store/pull-request.schema.json) |
| Items held by a run: its issue, its pull request or both | [`store/item.schema.json`](store/item.schema.json) |

## Events

An event is a store change or scheduled occurrence that can start a run
([Starting events](pipeline.md#starting-events)).

| Event | Occurs when | Filter keys | Run item |
| --- | --- | --- | --- |
| `issue_created` | An issue is opened | `labels`, `assignees`, `authors`, `keywords`, `states`, `skip_bots` | The issue |
| `issue_labeled` | A label is added to an issue, including when the issue is opened | `labels`, `assignees`, `authors`, `states`, `skip_bots` | The issue |
| `issue_assigned` | An account is assigned to an issue | `labels`, `assignees`, `authors`, `states`, `skip_bots` | The issue |
| `issue_commented` | A comment is posted on an issue | `labels`, `authors`, `keywords`, `states`, `skip_bots` | The issue |
| `issue_mentioned` | An issue's body or title, or a comment on it, mentions an account or team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | The issue |
| `issue_closed` | An issue is closed | `labels`, `assignees`, `authors`, `states`, `skip_bots` | The issue |
| `pull_request_opened` | A pull request is opened | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `keywords`, `states`, `skip_bots` | The pull request |
| `pull_request_ready` | A draft pull request is marked ready for review | Same as `pull_request_opened` | The pull request |
| `pull_request_reopened` | A closed pull request is reopened | Same as `pull_request_opened` | The pull request |
| `pull_request_synchronized` | Commits are pushed to a pull request's branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states`, `skip_bots` | The pull request |
| `pull_request_labeled` | A label is added to a pull request | Same as `pull_request_synchronized` | The pull request |
| `pull_request_closed` | A pull request is closed without merging | Same as `pull_request_synchronized` | The pull request |
| `pull_request_merged` | A pull request is merged | Same as `pull_request_synchronized` | The pull request |
| `pull_request_enqueued` | A pull request is added to the merge queue | Same as `pull_request_synchronized` | The pull request |
| `pull_request_dequeued` | A pull request leaves the merge queue unmerged | Same as `pull_request_synchronized` | The pull request |
| `pull_request_conflicted` | A pull request develops a conflict with its base branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | The pull request |
| `pull_request_checks_completed` | The checks on a pull request's head commit settle | `conclusions`, `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | The pull request |
| `pull_request_assigned` | An account is assigned to a pull request | `labels`, `assignees`, `authors`, `states`, `skip_bots` | The pull request |
| `pull_request_commented` | A top-level comment (outside a review) is posted on a pull request | `labels`, `authors`, `keywords`, `states`, `skip_bots` | The pull request |
| `pull_request_mentioned` | A pull request's title or body, a comment on it or a review on it mentions an account or team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | The pull request |
| `pull_request_review_requested` | A pull request review is requested from an account or team | `reviewers`, `reviewer_teams`, `authors`, `states`, `skip_bots` | The pull request |
| `pull_request_review_submitted` | A review is submitted on a pull request | `mentioned`, `labels`, `review_states`, `authors`, `keywords`, `states`, `skip_bots` | The pull request |
| `push` | Commits are pushed to a branch | `branches`, `paths`, `skip_bots` | None |
| `check_suite_completed` | A check suite completes | `conclusions`, `branches`, `labels`, `authors`, `skip_bots` | The linked pull request, if any |
| `workflow_run_completed` | A workflow run attempt completes | `conclusions`, `branches`, `workflows`, `labels`, `authors`, `skip_bots` | The linked pull request, if any |
| `commit_status` | A commit receives a `success`, `failure` or `error` status | `states`, `contexts`, `skip_bots` | None |
| `cron_fired` | An `on` entry's cron schedule comes due ([Starting events](pipeline.md#starting-events)) | None | None |

- **Filters.** An entry's `filter` maps filter keys to matching rules. An event
  matches the entry when every specified key matches. Omitted keys, empty lists
  and empty mappings match every event.
- **Matchers.** Each filter key (except `skip_bots`) takes either a list or a
  mapping with `in`, `not_in` or both, where `in` and `not_in` are lists. A bare
  list is shorthand for `in`. `in` matches when at least one of its values
  matches, and `not_in` matches when none of its values matches. No value may
  appear in both `in` and `not_in`.

  | Filter key | Allowed values | Matches against |
  | --- | --- | --- |
  | `labels` | Label names | Any label on the item |
  | `assignees` | Account logins | Any account assigned to the item |
  | `authors` | Account logins | The account that opened the item |
  | `mentioned` | Account logins and `ORG/TEAM` team slugs | Any account or team mentioned in the new text |
  | `reviewers` | Account logins | Any account from whom a review is requested |
  | `reviewer_teams` | Team slugs | Any team from which a review is requested |
  | `keywords` | Strings | Case-insensitive substring of the new text |
  | `review_states` | `approved`, `changes_requested`, `commented` | The submitted review's state |
  | `base_branches` | Branch names | The pull request's target base branch |
  | `branches` | Branch names | The pushed branch, or the head branch of the check suite or workflow run |
  | `paths` | Path globs | Any file changed by the pull request or push |
  | `pr_numbers` | Whole numbers | The pull request's number |
  | `workflows` | Workflow names | The workflow run's workflow name |
  | `conclusions` on `pull_request_checks_completed` | `success`, `failure` | The checks' conclusion |
  | `conclusions` on any other event | GitHub conclusion strings, such as `success`, `failure` or `cancelled` | The conclusion of the check suite or workflow run attempt |
  | `states` on `commit_status` | `success`, `failure`, `error` | The commit status state, matched case-insensitively |
  | `states` on any other event | `open`, `closed` | The item's state after the event |
  | `contexts` | Status context names, such as `ci/build` | The commit status name, matched case-insensitively |

- **`labels` on label events.** On `issue_labeled` and `pull_request_labeled`,
  `in` matches the newly added label, while `not_in` matches all labels on the
  item.
- **Path globs.** Each glob in `paths` matches a file's full path from the
  repository root. Matching is case-sensitive, treats a leading dot as an
  ordinary character, and allows only `**` to match `/`.

  | Pattern | Matches |
  | --- | --- |
  | `*` | Any sequence of non-`/` characters, including empty |
  | `**` (as a full path segment) | Zero or more path segments |
  | `?` | Any single non-`/` character |
  | `[abc]`, `[a-z]` | Any single character in the set or range |
  | `[!abc]` | Any single character not in the set |
  | `{a,b}` | Either alternative |
  | `\` before a character | That literal character |
  | Any other character | That literal character |

  For example, `README.md` matches only at the repository root, `docs/**`
  matches every file below `docs`, and `**/*.md` matches every Markdown file. A
  leading `!` does not negate a glob; use `not_in` to exclude paths.
- **New text.** `keywords` and `mentioned` inspect only the new text introduced
  by the event: the title and body of a newly opened item, the body of a new
  comment, or the body and inline review comment bodies of a submitted review.
  Edits do not count as new text.
- **Mentions in reviews.** A review whose text mentions an account or team
  produces at most one `pull_request_mentioned` event. A reply in a review
  thread counts as a review in the `commented` state.
- **`skip_bots`.** `skip_bots` takes a single value rather than a matcher:
  `all` (default) excludes events caused by bot accounts or Linewright's own
  account, `self` excludes only events caused by Linewright's own account, and
  `none` matches events from any account.
- **Linewright's own writes.** Changes made by Linewright's own account—such as
  adding a label or merging a pull request via an output—produce events like
  any other change. The entry's `skip_bots` setting determines whether those
  events start a run.
- **Linked pull requests on CI events.** A check suite or workflow run has an
  associated pull request only when the store links exactly one pull request to
  it. Its `labels` and `authors` filters check that pull request; when no
  single pull request is linked, `labels` and `authors` match nothing.
- **Merge conflicts.** `pull_request_conflicted` fires once per conflicting
  pair of pull request head commit and base branch commit.
- **Settled checks.** The checks on a commit have settled when all of the
  following conditions are met:
  - At least one check on the commit has reported (a commit with no checks has
    not settled).
  - No check on the commit is still running.
  - Every check required by the base branch has reported. If Linewright cannot
    read which checks the base branch requires, the checks do not settle.
  - No store CI run on the commit is incomplete or waiting for approval to run.
- **Completed checks.** `pull_request_checks_completed` occurs when the checks
  on the head commit of an open pull request settle. The checks' conclusion is
  `failure` if any check failed, and `success` if none failed. The event occurs
  once per head commit. It occurs again for the same commit only when that
  commit's checks settle with a different conclusion from the previous one,
  such as after a person re-runs a failed check.
- **Failed checks.** A `pull_request_checks_completed` event with the
  conclusion `failure` lists every failed check in name order, with the same
  details as a check on the pull request item ([Items](#items)). For each
  failed check that a store CI job reported, the event also includes a log
  excerpt: the 100 lines of the job's log that end at its last error line, or
  the last 100 lines when the log has no error line. A failed check has no log
  excerpt in the event when Linewright cannot read the job's log.
- **Replaced head commits.** `pull_request_conflicted` and
  `pull_request_checks_completed` each report on one head commit. When the pull
  request's head commit changes while such an event waits to start a run
  ([One run at a time](runs.md#one-run-at-a-time)), Linewright drops the event.
- **Event payload.** Linewright passes the starting event as a JSON object
  defined by [`store/event.schema.json`](store/event.schema.json). The object
  records the event name and who caused it; label events also include the added
  label, and commit, check suite, workflow run and scheduled events include
  their identifying fields (such as the commit). A
  `pull_request_checks_completed` event includes the commit, the conclusion
  and the failed checks. Agents read remaining context
  from the run's item ([Contract](runs.md#contract)).
- **Existing repository state.** State already in the store when Linewright
  first observes a repository starts no runs; only later changes produce
  events. For example, an issue that already has a label starts nothing
  until that label is added again.
- **Changes while Linewright is stopped.** Any change still reflected in the
  store when Linewright starts again produces an event at that time, whereas a
  change undone before then produces no event. For workflow runs, the store
  retains only the latest attempt of each workflow per branch; for check
  suites, it retains only the latest completion.
- **Re-run check suites.** Re-running a check suite produces another completion
  and another `check_suite_completed` event.
- **Events that undo each other.** When one change undoes an earlier change
  before Linewright processes it—including between two polls—the earlier change
  is dropped and only the later change produces an event. For example, a pull
  request added to and then removed from the merge queue produces only
  `pull_request_dequeued`, and a pull request closed and then reopened produces
  only `pull_request_reopened`.
- **Duplicate notifications.** Observing or receiving notification of the same
  store change twice produces only one event.
- **Check suite and workflow run branches.** The branch of a check suite or
  workflow run is the head branch GitHub reports for it. A check suite or
  workflow run on a commit from a fork has no branch.

## Outputs

An output is a store write that an agent requests in its stage result and that
Linewright applies. Each stage's `can` mapping defines which outputs its agent
may request and sets their options ([Results](pipeline.md#results)).

| Output | Effect | Required fields | Optional fields |
| --- | --- | --- | --- |
| `create_issue` | Creates an issue | `title`, `body` | `labels`, `fields`, `blocked_by`, `temporary_id` |
| `update_issue` | Updates an issue's state, title, body, labels, assignees or milestone | | `status`, `title`, `body`, `operation`, `labels`, `assignees`, `milestone`, `issue_number` |
| `close_issue` | Posts `body` as a comment on an issue and closes it | `body` | `state_reason`, `duplicate_of`, `issue_number` |
| `link_sub_issue` | Links one issue as a sub-issue of another | `parent_issue_number`, `sub_issue_number` | |
| `add_comment` | Posts (or edits) a comment on an issue or pull request | `body` | `item_number`, `comment_id` |
| `hide_comment` | Hides a comment | `comment_id` | `reason` |
| `add_labels` | Adds labels to an issue or pull request | `labels` | `item_number` |
| `remove_labels` | Removes labels from an issue or pull request | `labels` | `item_number` |
| `assign_milestone` | Assigns an issue to a milestone | `issue_number` | `milestone_number`, `milestone_title` |
| `assign_to_user` | Assigns accounts to an issue or pull request | `issue_number` | `assignees`, `assignee` |
| `unassign_from_user` | Unassigns accounts from an issue or pull request | | `issue_number`, `assignees`, `assignee` |
| `set_issue_type` | Sets an issue's type, or clears it when `issue_type` is empty | `issue_type` | `issue_number` |
| `set_issue_status` | Sets an issue's status | `status` | `issue_number`, `duplicate_of` |
| `set_issue_field` | Sets one field on an issue | `value` | `field_name`, `field_node_id`, `issue_number` |
| `create_pull_request` | Pushes the run's branch and opens a pull request to the default branch | `title`, `body` | `labels` |
| `push_to_pull_request_branch` | Pushes the run's branch to the pull request's branch | | `pull_request_number` |
| `update_pull_request` | Updates a pull request's title or description, or updates its branch from the base branch | | `title`, `body`, `operation`, `update_branch`, `pull_request_number` |
| `mark_pull_request_as_ready_for_review` | Marks a draft pull request ready for review, then posts `reason` as a comment | `reason` | `pull_request_number` |
| `close_pull_request` | Posts `body` as a comment on a pull request and closes it without merging | `body` | `pull_request_number` |
| `merge_pull_request` | Merges a pull request | | `merge_method`, `pull_request_number` |
| `add_reviewer` | Requests a pull request review from accounts or teams | | `reviewers`, `team_reviewers`, `pull_request_number` |
| `create_pull_request_review_comment` | Collects an inline comment on file lines for the stage's review | `path`, `line`, `body` | `start_line`, `side`, `pull_request_number` |
| `submit_pull_request_review` | Submits a pull request review together with any review comments from `create_pull_request_review_comment` | | `event`, `body`, `pull_request_number` |
| `reply_to_pull_request_review_comment` | Posts a reply to a review comment | `comment_id`, `body` | `pull_request_number` |
| `resolve_pull_request_review_thread` | Resolves a review thread | `thread_id` | |

- **Output fields.**
  [`store/outputs.schema.json`](store/outputs.schema.json) defines every
  output's fields under the output's name. Linewright accepts every value
  allowed by the stage's effective result schema.
- **`output_id` and `depends-on`.** Any output may also include `output_id` and
  `depends-on`. `output_id` is an agent-chosen identifier unique within the
  result, and `depends-on` references one `output_id` or a list of `output_id`s
  from the same result.

### Settings

In a stage's `can` mapping, each output accepts settings that constrain or
customize its behavior
([Permitted outputs](pipeline.md#permitted-outputs)). Every output accepts
`max`; the table below lists all settings.

| Setting | Purpose | Default | Applies to |
| --- | --- | --- | --- |
| `max` | Maximum occurrences of the output in one result (for `add_reviewer` and `assign_to_user`, maximum accounts and teams requested across occurrences) | `1`; `3` for `add_reviewer`; `5` for `hide_comment`, `add_labels`, `remove_labels`, `set_issue_type`, `set_issue_status` and `set_issue_field`; `10` for `close_pull_request` and the three review-comment and review-thread outputs | All outputs |
| `target` | Target item to modify: `triggering`, `"*"` or an item number | `triggering` | All outputs except `create_issue` and `create_pull_request` |
| `required-labels` | Labels that must all be present on the target item | None | Every output that modifies an existing item, except `hide_comment` and `link_sub_issue` |
| `parent-required-labels`, `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix` | Same as `required-labels` and `required-title-prefix`, applied separately to the parent issue and sub-issue | None | `link_sub_issue` |
| `allows-comment-ids` | Comment IDs the agent is allowed to edit via `comment_id` | None | `add_comment` |
| `required-title-prefix` | Prefix the target item's title must start with | None | Same outputs as `required-labels` |
| `required-author` | Login of the account that must have opened the pull request | None | `update_pull_request`, `push_to_pull_request_branch` |
| `allowed`, `blocked` | Name globs the agent may or may not specify (`blocked` takes precedence over `allowed`) | Any name | `add_labels`, `remove_labels`, `assign_to_user`, `unassign_from_user`; `allowed` only on `set_issue_type` and `set_issue_status` |
| `max-labels` | Maximum labels in a single `add_labels` output | `10` | `add_labels` |
| `create-if-missing` | Whether `add_labels` creates labels that do not yet exist in the repository | `false` | `add_labels` |
| `title-prefix` | Prefix prepended to the created item's title | None | `create_issue`, `create_pull_request` |
| `labels` | Additional labels applied to the created item alongside any requested by the agent | None | `create_issue`, `create_pull_request` |
| `assignees` | Accounts automatically assigned to the created issue | None | `create_issue` |
| `allowed-labels` | Labels the agent is permitted to request | Any | `create_issue` |
| `title`, `body`, `status` | Whether the agent may modify that field | `update_issue`: `false`; `update_pull_request`: `true` (`update_pull_request` has no `status` setting) | `update_issue`, `update_pull_request` |
| `operation` | Default `operation` when omitted by the agent | `update_issue`: `append`; `update_pull_request`: `replace` | `update_issue`, `update_pull_request` |
| `update-branch` | Whether the store updates the pull request branch from its base branch before applying other changes | `false` | `update_pull_request` |
| `allow-body` | Whether Linewright posts the agent's `body` as a comment | `true` | `close_issue`, `close_pull_request` |
| `comment` | Fallback comment posted when the agent omits `body` | None | `close_pull_request` |
| `state-reason` | Default `state_reason` when omitted by the agent | `completed` | `close_issue` |
| `allow-close`, `allow-reopen` | Whether `set_issue_status` may transition an open issue to closed or a closed issue to open | `false` | `set_issue_status` |
| `allowed-fields` | Issue fields the agent is permitted to set | Any | `set_issue_field` |
| `allowed-reasons` | Hide reasons the agent is permitted to specify | Any | `hide_comment` |
| `draft` | Whether Linewright opens the pull request as a draft | `true` | `create_pull_request` |
| `reviewers` | Accounts automatically requested as reviewers on the new pull request | None | `create_pull_request` |
| `auto-close-issue` | Whether to append "Fixes #N" to the description when the run's item is issue #N | `true` | `create_pull_request` |
| `if-no-changes` | Behavior when there are no commits to push: `warn`, `error` or `ignore` | `warn` | `create_pull_request`, `push_to_pull_request_branch` |
| `allowed-base-branches` | Required branch globs restricting which base branches a pull request may merge into | None | `merge_pull_request` |
| `allowed-branches` | Branch globs restricting which head branches a pull request may merge from | Any | `merge_pull_request` |
| `required-checks` | Check names that must have passed on the pull request's head commit in addition to base-branch rules | None | `merge_pull_request` |
| `required-approvers` | Account logins of which at least one must have approved the pull request's head commit | None | `merge_pull_request` |
| `allowed-reviewers`, `allowed-team-reviewers` | Accounts and teams the agent is permitted to request for review | Any | `add_reviewer` |
| `side` | Default diff side when omitted by the agent: `LEFT` or `RIGHT` | `RIGHT` | `create_pull_request_review_comment` |
| `allowed-events` | Review `event` values the agent is permitted to submit | All | `submit_pull_request_review` |

- **`target`.** With `triggering`, the output writes to the run's item, or to
  the run's pull request for pull request outputs. With an item number, it
  writes to that numbered item. In both cases, Linewright ignores any item
  number supplied by the agent. With `"*"`, the agent supplies the target item
  number.
- **`target` on `resolve_pull_request_review_thread`.** The agent supplies only
  `thread_id`, which identifies its own pull request. With `triggering` or an
  item number, the thread must belong to that pull request; with `"*"`, it may
  belong to any pull request in the repository. If `thread_id` matches no
  eligible thread, Linewright returns the result to the session
  ([Contract](runs.md#contract)).
- **Name globs.** `allowed` and `blocked` match full names case-insensitively.
  `*` matches any sequence of characters (including empty and `/`), while every
  other character matches itself. For example, `area/*` matches `area/ui` and
  `Area/UI/forms`, and `*[bot]` matches `dependabot[bot]`.
- **Branch globs.** `allowed-base-branches` and `allowed-branches` apply path
  glob syntax ([Events](#events)) to branch names. For example, `release/*`
  matches `release/1.x` but not `release/1.x/fixes`, whereas `release/**`
  matches both. Unlike file path globs, branch globs treat a leading `/`, a
  trailing `/` and a leading `!` as literal characters.
- **`max` on `assign_to_user` and `add_reviewer`.** Specifying the same account
  or team more than once for the same issue or pull request within one result
  counts once toward `max`.
- **`comment_id` on `add_comment`.** Setting `comment_id` replaces the body of
  that existing comment. Linewright accepts `comment_id` only when `target` is
  `"*"` and `allows-comment-ids` includes that ID.
- **`required-labels`, `required-title-prefix` and `required-author`.**
  Linewright skips any output whose target item does not satisfy these
  settings. A skipped output does not count as a failure.
- **`allow-close` and `allow-reopen`.** Without `allow-close`,
  `set_issue_status` cannot assign a status that closes an open issue; without
  `allow-reopen`, it cannot assign a status that reopens a closed issue.
  Linewright returns a result containing such an output to the session
  ([Contract](runs.md#contract)), treating issues created in the same result as
  open. If the issue's state changes in the store after that check, Linewright
  skips the output and records why.
- **`if-no-changes`.** `if-no-changes` controls what happens when the run's
  branch has nothing to push: `warn` performs no write, records a warning and
  marks the output done; `error` fails the output; and `ignore` behaves like
  `warn` without recording a warning.
- **`required-checks`.** A check name in `required-checks` has passed only when
  the pull request's head commit has at least one check with that name and every
  check with that name has passed. Only the latest run from each source counts.

### Applying outputs

After a stage ends, Linewright applies the outputs in the stage's result one at
a time. At each step, it selects the first output in the result list that is
ready. An output is ready once every output it depends on is done—meaning it
has succeeded, failed or been skipped.

- **Output dependencies.** An output depends on every output listed in its
  `depends-on` field. Any output that references a `temporary_id`, either in a
  field or as `#ID` in body text, also depends on the `create_issue` output
  with that `temporary_id`.
- **Bundled reviews and review comments.** A `submit_pull_request_review`
  output and the review comments from `create_pull_request_review_comment` run
  together as a single step in the output order. That step depends on every
  output that the review or any of its comments depends on, and any output that
  depends on the review or one of its comments depends on that step. When the
  result omits `submit_pull_request_review`, the step is placed at the end of
  the output list. If the step fails, the review and all of its comments fail.
- **Dependency cycles.** If outputs depend on each other in a cycle, Linewright
  returns the result to the session ([Contract](runs.md#contract)). An output
  depending on itself is a cycle, as is a review comment depending on the
  review that submits it.
- **Cycle grouping.** Two outputs belong to the same cycle group when each
  depends on the other, directly or through other outputs. An output that
  depends on itself and shares no cycle with another output forms a cycle group
  of one, while outputs not on any cycle belong to no cycle group. For cycle
  grouping, a review and its review comments count as their single combined
  step. Linewright reports one error reason per cycle group when returning the
  result.
- **Atomicity.** Linewright applies each output as a whole or not at all,
  except for `blocked_by` links on a newly created issue. If Linewright creates
  an issue and cannot then mark it as blocked, the created issue stays and
  Linewright records a warning on the run.
- **Continuing after failure.** When an output fails, Linewright continues with
  the remaining outputs. The run fails after all outputs are done
  ([Ending](runs.md#ending)).
- **Failed or skipped dependencies.** Linewright attempts an output only after
  every output it depends on has succeeded. If any dependency failed or was
  skipped, the dependent output fails immediately without being attempted.
- **`temporary_id`.** A `create_issue` output may define a `temporary_id`
  consisting of `lw_` followed by 3 to 8 letters or digits, unique within the
  result. That `temporary_id` can stand in for the new issue in `blocked_by`,
  in `sub_issue_number`, and in the item-number field of any output with
  `target: "*"` except `assign_to_user`. In body text, `#ID` also references
  the new issue, and Linewright rewrites `#ID` to `#` followed by the created
  issue's number.
- **Existing open pull requests.** When `create_pull_request` runs on a branch
  that already has an open pull request, Linewright adopts that pull request as
  the run's pull request.
- **Pushing branches.** `create_pull_request` and `push_to_pull_request_branch`
  update the store's branch to match the run's branch, including commits the
  agent rewrote.
- **Concurrent external commits.** A push never removes commits that someone
  else pushed to the branch after the run checked out or last pushed the
  branch. The store rejects such a push, and Linewright returns the result to
  the session ([Contract](runs.md#contract)).
- **Merging pull requests.** `merge_pull_request` merges a pull request only
  when all of the following conditions are met:
  - the pull request is not a draft;
  - it has no conflicts;
  - it has no review requesting changes;
  - it has no unresolved review threads;
  - it satisfies the output's settings;
  - the store permits merging it.

  If any condition is unmet, Linewright skips the merge and records why.
  Linewright merges the specific head commit it checked. An already-merged pull
  request counts as done.
- **Undetermined merges.** While the store has not determined whether it
  permits merging the pull request, Linewright reads the pull request again, up
  to 3 times, waiting 1, 2 and 4 seconds. If the permission is still
  undetermined after the last read, the store does not permit the merge.
- **Skipped merges.** After skipping a merge, Linewright adds the
  `ready-for-human` label to the pull request and comments on the pull
  request: "Linewright did not merge this pull request:
  REASONS." `REASONS` joins the reasons of the unmet conditions with "; ", in
  the order of the table below.

  | Unmet condition | Reason |
  | --- | --- |
  | The pull request is a draft | "it is a draft" |
  | It has conflicts | "it conflicts with its base branch" |
  | It has a review requesting changes | "a review requests changes" |
  | It has unresolved review threads | "it has unresolved review threads" |
  | The store does not permit merging it | "GitHub does not permit merging it" |

  Linewright adds no label and posts no comment in these cases:
  - The pull request does not satisfy the output's settings.
  - The store's permission is the only unmet condition, and the checks on the
    head commit have not settled ("Settled checks" under [Events](#events)).
  - Linewright's latest comment on the pull request is this comment with the
    same reasons, posted for the same head commit.
- **Merge method.** The agent specifies `merge`, `squash` or `rebase` in
  `merge_method`, defaulting to `merge` when omitted. The output fails if the
  repository disallows that merge method.
- **Updating a branch.** `update_pull_request` updates the pull request's
  branch when the agent sets `update_branch` to `true` or the stage's
  `update-branch` setting is `true`. The store merges the base branch into the
  pull request's branch directly without needing a local clone, and the run
  continues from the updated branch.
- **Submitting review comments.** Linewright posts review comments from
  `create_pull_request_review_comment` together with the stage's
  `submit_pull_request_review`, wherever `submit_pull_request_review` appears
  in the output list. If the result omits `submit_pull_request_review`,
  Linewright submits those comments as a review with no `event`. When
  `submit_pull_request_review` omits `event`, it defaults to `COMMENT`. A
  review requesting changes requires a `body`.
- **Hiding comments.** `hide_comment` defaults `reason` to `SPAM` when omitted.
  Linewright skips `hide_comment` if `allowed-reasons` excludes its reason.
- **Missing labels.** Any output that specifies a label missing from the
  repository fails, unless it is `add_labels` with `create-if-missing` enabled,
  which creates the label first.
- **Unknown issue types.** Specifying an `issue_type` that does not exist in
  the repository returns the result to the session
  ([Contract](runs.md#contract)).
- **Blocking issues.** Linewright marks each newly created issue as blocked by
  every issue listed in its `blocked_by` field
  ([Starting events](pipeline.md#starting-events)).
- **Linking sub-issues.** When `target` is `triggering`, `link_sub_issue` makes
  the specified issue a sub-issue of the run's item.

## GitHub mapping

GitHub is Linewright's store. The table below maps each store concept in this
area to its GitHub equivalent.

| Store concept | GitHub equivalent |
| --- | --- |
| Check | A check run or commit status on the pull request's head commit |
| Running check | A check run that has not completed, or a commit status of `pending` |
| Passed check | A check run that concluded `success`, `neutral` or `skipped`, or a commit status of `success` |
| Failed check | A check run that concluded `failure`, `cancelled`, `timed_out`, `action_required`, `startup_failure` or `stale`, or a commit status of `failure` or `error` |
| Check's description | A check run's output title, or a commit status's description |
| Check's source | A check run's GitHub App, or one shared source for check runs with no GitHub App. For a check run from a GitHub Actions workflow run, its source also includes the workflow and triggering event. All commit statuses share one source, distinct from any check run's source |
| Store CI job | A GitHub Actions job |
| Error line in a store CI job's log | A line containing `##[error]` |
| Required base-branch check | A required status check on the base branch, configured in rulesets or branch protection and matched by name |
| Store CI run | A GitHub Actions workflow run |
| Merge permitted by the store | GitHub reports that the pull request can be merged under its base branch's rules |
| Merge permission not yet determined by the store | GitHub reports the pull request's mergeability as unknown |
| Issue blocking another issue | GitHub issue dependencies |
| Sub-issue | GitHub sub-issues |
| Issue type | GitHub issue types |
| Review | A pull request review (GitHub posts a thread reply as a review of its own) |
| Review comment | An inline pull request review comment on file lines |
| Review thread | A pull request review thread |
| Merge conflict | GitHub reports that the pull request cannot be merged due to conflicts with its base branch |
| Store branch update | GitHub updates the pull request's branch by merging its base branch into it |
| Bot account | A GitHub account whose type is `Bot` |
| Issue status and issue field | GitHub issue statuses and issue fields |
| Milestone | GitHub milestones |
| Merge queue | GitHub merge queue |
| Check suite and commit status | GitHub check suites and commit statuses |

## Polling

Linewright polls GitHub on a fixed interval (`poll-interval`). When webhooks
are enabled, Linewright also processes GitHub webhook deliveries as they arrive
([Webhooks](webhooks.md)).

- **Poll cadence.** Each poll starts one `poll-interval` after the previous
  poll started.
- **No overlapping polls.** Only one poll runs at a time. When a poll takes
  longer than `poll-interval`, the next poll starts immediately after it
  finishes.
- **Polled data.** Each poll reads the issues and pull requests modified since
  the previous poll, along with the items held by runs in flight. Each poll
  also reads the pushes made and the workflow run attempts completed since the
  previous poll. Poll work does not grow with the rest of the repository.
- **CI reads.** Reading the check suites and commit statuses of one commit is
  a CI read. To produce `check_suite_completed` and `commit_status` events,
  polls read the check suites and commit statuses for two sets of commits: the
  head commit of every open pull request, and every commit pushed to a branch
  in the last 24 hours. A poll reads a commit in these sets in any of these
  cases:
  - a check suite or commit status on the commit is still running;
  - the commit has been in these sets for less than 10 minutes;
  - a workflow run attempt on the commit completed since the previous poll;
  - the commit's previous CI read was more than an hour ago.

  A check suite with no check runs does not count as still running.

  A push adds its commits to the set of commits pushed in the last 24 hours
  only when the push meets both of these conditions:
  - Linewright first observed the repository before the push;
  - an `on` entry used `check_suite_completed` or `commit_status` at the time
    of the push.
- **Pull request checks.** To produce `pull_request_checks_completed`, polls
  make CI reads for the head commit of every open pull request in the same
  cases. Such a CI read also reads the store CI runs on the commit, and
  Linewright reads the checks that each pull request's base branch requires.
  When the event's conclusion is `failure`, Linewright reads the logs of the
  failed store CI jobs once to fill the event ([Events](#events)).
- **Other commits.** Check suites and commit statuses on commits outside those
  two sets produce no events during polling, except when referenced by a
  webhook delivery ([Deliveries](webhooks.md#deliveries)).
- **Events without an `on` entry.** When no `on` entry uses an event, polls
  and deliveries skip reads needed only for that event. For example, polls
  skip CI reads when no `on` entry uses `check_suite_completed`,
  `commit_status` or `pull_request_checks_completed`. When an `on` entry starts
  using an event that no `on` entry used before, only later store changes
  produce that event.
- **Reaction time.** Without webhooks, Linewright starts acting on a store
  change within one `poll-interval` plus 10 seconds. For a change that must wait
  first—such as for an active run to finish or for a hold to lift—this bound is
  measured from the end of that wait. For a check suite, a commit status or a
  pull request's checks that wait for an hourly CI read, the bound is one hour
  plus one `poll-interval` plus 10 seconds. These bounds apply when all three
  conditions are met:
  - the repository has at most 100 open pull requests and 100 commits pushed in
    the last 24 hours;
  - the poll reads at most 100 changed issues, pull requests and branches;
  - GitHub responds to each request within 1 second.
- **Scaling above the bound.** With more data to read or slower responses from
  GitHub, the 10-second allowance grows proportionally.

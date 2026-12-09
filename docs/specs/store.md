# Store

Someone who writes a pipeline needs to know what they can build a pipeline
from. A pipeline is built from what can start a run, what an agent can have
written and what a run can wait for. This area is the list of those things. The
names in a pipeline do not say GitHub. The names name things that happen where
the work lives, such as when an issue gets a label. The names also name things
to write in that place, such as a pull request. Linewright calls that place the
store: the issues, pull requests, branches and checks of the repository.

For example, a maintainer wants triage to run again when a reporter answers a
question. The maintainer finds the event for a new comment on an issue,
`issue_commented`. The maintainer sees that the `labels` filter of that event
limits the event to the issues that have a label. The maintainer adds an entry
for the event to the `on` of the maintainer's pipeline.

## User Stories

1. As a maintainer, I want one list of what can start a run, what an agent
   can have written and what a run can wait for, so that I know what I can
   build a pipeline from.
2. As a maintainer, I want to know what Linewright tells an agent about the
   event that started the agent's run, so that I can write the agent's prompt.
3. As an operator, I want a pipeline's names not to say GitHub, so that a
   pipeline reads the same on another store.

## Items

An item is an issue or a pull request: what a run is about
([A run](runs.md#a-run)).

Each thing in this table is a JSON object, and a schema defines the object.
The schemas are Linewright's own, and a repository does not copy the schemas.

| What           | The schema                                                               |
| -------------- | ------------------------------------------------------------------------ |
| an issue       | [`store/issue.schema.json`](store/issue.schema.json)               |
| a pull request | [`store/pull-request.schema.json`](store/pull-request.schema.json) |
| what a run holds: its issue, its pull request or both | [`store/item.schema.json`](store/item.schema.json) |

## Events

An event is something that happens in the store and can start a run
([What starts a run](pipeline.md#what-starts-a-run)).

| Event | Happens when | Filter keys | The run's item |
| --- | --- | --- | --- |
| `issue_created` | an issue is opened | `labels`, `assignees`, `authors`, `keywords`, `states`, `skip_bots` | the issue |
| `issue_labeled` | an issue gets a label, or is opened with one | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the issue |
| `issue_assigned` | an account is assigned to an issue | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the issue |
| `issue_commented` | a comment is posted on an issue | `labels`, `authors`, `keywords`, `states`, `skip_bots` | the issue |
| `issue_mentioned` | the text of an issue, or a comment on the issue, mentions an account or a team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | the issue |
| `issue_closed` | an issue is closed | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the issue |
| `pull_request_opened` | a pull request is opened | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `keywords`, `states`, `skip_bots` | the pull request |
| `pull_request_ready` | a draft pull request is marked ready for review | as `pull_request_opened` | the pull request |
| `pull_request_reopened` | a closed pull request is opened again | as `pull_request_opened` | the pull request |
| `pull_request_synchronized` | commits are pushed to a pull request's branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states`, `skip_bots` | the pull request |
| `pull_request_labeled` | a pull request gets a label | as `pull_request_synchronized` | the pull request |
| `pull_request_closed` | a pull request is closed | as `pull_request_synchronized` | the pull request |
| `pull_request_merged` | a pull request is merged | as `pull_request_synchronized` | the pull request |
| `pull_request_enqueued` | a pull request is added to the merge queue | as `pull_request_synchronized` | the pull request |
| `pull_request_dequeued` | a pull request leaves the merge queue unmerged | as `pull_request_synchronized` | the pull request |
| `pull_request_conflicted` | a pull request comes to conflict with its base branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | the pull request |
| `pull_request_assigned` | an account is assigned to a pull request | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the pull request |
| `pull_request_commented` | a comment is posted on a pull request, outside a review | `labels`, `authors`, `keywords`, `states`, `skip_bots` | the pull request |
| `pull_request_mentioned` | the text of a pull request, a comment on the pull request or a review of the pull request mentions an account or a team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | the pull request |
| `pull_request_review_requested` | a review of a pull request is asked of an account or a team | `reviewers`, `reviewer_teams`, `authors`, `states`, `skip_bots` | the pull request |
| `pull_request_review_submitted` | a review is posted on a pull request | `mentioned`, `labels`, `review_states`, `authors`, `keywords`, `states`, `skip_bots` | the pull request |
| `push` | commits are pushed to a branch | `branches`, `paths`, `skip_bots` | none |
| `check_suite_completed` | a check suite completes | `conclusions`, `branches`, `labels`, `authors`, `skip_bots` | the pull request of the check suite, where the check suite has one |
| `workflow_run_completed` | an attempt of a workflow run completes | `conclusions`, `branches`, `workflows`, `labels`, `authors`, `skip_bots` | the pull request of the workflow run, where the workflow run has one |
| `commit_status` | a commit gets a status of success, failure or error | `states`, `contexts`, `skip_bots` | none |
| `cron_fired` | a time of the entry's schedule comes ([What starts a run](pipeline.md#what-starts-a-run)) | none | none |

- **A filter.** The `filter` of an entry maps each filter key to what that key
  must match. An event fits the entry where every key matches. A key that the
  filter leaves out matches everything. An empty list or an empty mapping
  also matches everything.
- **A matcher.** The value of a key is a list, or a mapping with `in`, `not_in`
  or both. Each of `in` and `not_in` is a list. A value that is a list is short
  for `in`. `in` matches where one of its values fits, and `not_in` matches
  where none of its values fits. No value is in both `in` and `not_in`.

  | Filter key | The values | Fits |
  | --- | --- | --- |
  | `labels` | label names | a label that the item has |
  | `assignees` | logins | an account that the item is assigned to |
  | `authors` | logins | the account that opened the item |
  | `mentioned` | logins, and team slugs as ORG/TEAM | an account or a team that the new text mentions |
  | `reviewers` | logins | an account that the review is asked of |
  | `reviewer_teams` | team slugs | a team that the review is asked of |
  | `keywords` | texts | a text that the new text holds, whatever its case |
  | `review_states` | `approved`, `changes_requested`, `commented` | the review's state |
  | `base_branches` | branch names | the branch that the pull request is to merge into |
  | `branches` | branch names | the branch that was pushed, or the head branch of the check suite or workflow run |
  | `paths` | globs of paths | a file that the pull request or the push changes |
  | `pr_numbers` | whole numbers | the pull request's number |
  | `workflows` | workflow names | the workflow run's workflow |
  | `conclusions` | the conclusions that GitHub gives, such as `success`, `failure` or `cancelled` | the conclusion of the check suite or of the attempt |
  | `states`, on `commit_status` | `success`, `failure`, `error` | the status, whatever its case |
  | `states`, on any other event | `open`, `closed` | the item's state after the event |
  | `contexts` | status names, such as `ci/build` | the status's name, whatever its case |

- **`labels` on a label event.** On `issue_labeled` and
  `pull_request_labeled`, `in` fits the label that the event adds, and
  `not_in` fits the labels that the item has.
- **A glob of paths.** A glob matches the whole path of a file, from the root
  of the repository. Case matters, and a leading dot is a character like any
  other. Only `**` matches `/`.

  | In a glob | Matches |
  | --- | --- |
  | `*` | any run of characters, the empty run included |
  | `**`, as a whole segment | any number of segments, none included |
  | `?` | one character |
  | `[abc]`, `[a-z]` | one character of the set or of the range |
  | `[!abc]` | one character that is not of the set |
  | `{a,b}` | one of the alternatives |
  | `\` before a character | that character itself |
  | any other character | itself |

  For example, `README.md` matches only the file at the root. `docs/**`
  matches every file below `docs`, and `**/*.md` matches every Markdown file.
  A leading `!` does not negate a glob: `not_in` excludes.
- **The new text.** This rule is for `keywords` and `mentioned`. The new text
  is the title and body of an item that is opened, the body of a comment, or
  the text of a review. The text of a review is the body of the review and the
  bodies of the review's review comments. An edit is no new text.
- **A review.** `pull_request_mentioned` happens once for a review whose text
  mentions an account or a team. A reply in a thread is a review, in the state
  `commented`.
- **`skip_bots`.** `skip_bots` takes one value, not a matcher. `all`, the
  default, fits no event that a bot or Linewright's own account causes.
  `self` fits no event that Linewright's own account causes. `none` fits
  every event.
- **Linewright's own writes.** A change that Linewright's own account makes
  is an event like any other. Examples are a label that an output adds and a
  pull request that an output merges. The `skip_bots` of an entry says
  whether the event starts a run.
- **The pull request of a check suite or a workflow run.** A check suite or a
  workflow run has a pull request where the store links exactly one pull
  request to that check suite or workflow run. `labels` and `authors` are of
  that pull request. Where there is no pull request, `labels` and `authors`
  match nothing.
- **A conflict.** `pull_request_conflicted` happens once for each pair of a
  head commit of the pull request and a commit of the base branch that
  conflict.
- **What an event carries.** What started a run is a JSON object. The object
  holds the name of the event and who caused the event. For a label event,
  the object also holds the label. An event about a commit, a check suite, a
  workflow run or a schedule also carries what identifies it, such as the
  commit.
  [`store/event.schema.json`](store/event.schema.json) defines each. The
  agent reads the rest from the run's item ([Contract](runs.md#contract)).
- **Already there.** What is in the store when Linewright first sees a
  repository starts no run. Only what happens after that time starts a run.
  For example, an issue that already holds a label starts nothing until the
  issue gets the label again.
- **While Linewright was not running.** A change that the store still shows
  when Linewright runs again is an event at that time. A change that was
  undone before that time is no event. For a workflow run, the store still
  shows only the latest attempt of each workflow on each branch. For a check
  suite, the store still shows only the latest completion.
- **A check suite that runs again** completes again, and that completion is
  an event too.
- **Events that undo each other.** Where one event undoes another, the earlier
  of the two is the change that was undone. The later of the two is an event.
  A pull request that enters the merge queue and then leaves the merge queue
  gives `pull_request_dequeued` alone. A pull request that is closed and then
  opened again gives `pull_request_reopened` alone. The same holds between
  two polls.
- **Told twice.** Something that Linewright is told of twice is one event.
- **A workflow run's branch** is the head branch that GitHub gives the
  workflow run. A workflow run for a fork's commit has no branch.

## Outputs

An output is a write to the store that an agent asks for in its result. The
`can` of a stage says which outputs the agent of the stage may ask for, with
the settings of each output ([Results](pipeline.md#results)). Linewright makes
the writes.

| Output | Linewright | The agent gives | May also give |
| --- | --- | --- | --- |
| `create_issue` | files an issue | `title`, `body` | `labels`, `fields`, `blocked_by`, `temporary_id` |
| `update_issue` | changes an issue's state, title, body, labels, assignees or milestone | | `status`, `title`, `body`, `operation`, `labels`, `assignees`, `milestone`, `issue_number` |
| `close_issue` | posts `body` as a comment on an issue, then closes the issue | `body` | `state_reason`, `duplicate_of`, `issue_number` |
| `link_sub_issue` | makes one issue a sub-issue of another | `parent_issue_number`, `sub_issue_number` | |
| `add_comment` | posts a comment on an issue or a pull request | `body` | `item_number`, `comment_id` |
| `hide_comment` | hides a comment | `comment_id` | `reason` |
| `add_labels` | adds labels to an issue or a pull request | `labels` | `item_number` |
| `remove_labels` | removes labels from an issue or a pull request | `labels` | `item_number` |
| `assign_milestone` | puts an issue in a milestone | `issue_number` | `milestone_number`, `milestone_title` |
| `assign_to_user` | assigns accounts to an issue or a pull request | `issue_number` | `assignees`, `assignee` |
| `unassign_from_user` | unassigns accounts from an issue or a pull request | | `issue_number`, `assignees`, `assignee` |
| `set_issue_type` | sets an issue's type, or clears it where `issue_type` is empty | `issue_type` | `issue_number` |
| `set_issue_status` | sets an issue's status | `status` | `issue_number`, `duplicate_of` |
| `set_issue_field` | sets one field of an issue | `value` | `field_name`, `field_node_id`, `issue_number` |
| `create_pull_request` | pushes the run's branch, and opens a pull request from that branch to the default branch | `title`, `body` | `labels` |
| `push_to_pull_request_branch` | pushes the run's branch to the pull request's branch | | `pull_request_number` |
| `update_pull_request` | changes a pull request's title or description, or brings the branch of the pull request up to date | | `title`, `body`, `operation`, `update_branch`, `pull_request_number` |
| `mark_pull_request_as_ready_for_review` | marks a draft pull request ready for review, then posts `reason` as a comment on the pull request | `reason` | `pull_request_number` |
| `close_pull_request` | posts `body` as a comment on a pull request, then closes the pull request without a merge | `body` | `pull_request_number` |
| `merge_pull_request` | merges a pull request | | `merge_method`, `pull_request_number` |
| `add_reviewer` | asks accounts or teams for a review of a pull request | | `reviewers`, `team_reviewers`, `pull_request_number` |
| `create_pull_request_review_comment` | holds a comment on lines of a file for the stage's review | `path`, `line`, `body` | `start_line`, `side`, `pull_request_number` |
| `submit_pull_request_review` | posts a review, with the comments that the stage holds for the review | | `event`, `body`, `pull_request_number` |
| `reply_to_pull_request_review_comment` | posts a reply to a review comment | `comment_id`, `body` | `pull_request_number` |
| `resolve_pull_request_review_thread` | resolves a review thread | `thread_id` | |

- **The fields.** [`store/outputs.schema.json`](store/outputs.schema.json)
  defines the fields of each output, under the output's name. Linewright can
  read each value that the result schema allows.
- **`output_id` and `depends-on`.** Each output may also give an `output_id`
  and `depends-on`. An `output_id` is a name of the agent's choice that is
  unique in the result. `depends-on` is the `output_id` of another output of
  the result, or a list of such `output_id`s.

### Settings

In a stage's `can`, each output has settings
([What an agent can have written](pipeline.md#what-an-agent-can-have-written)).
Each output takes `max`. The table gives the other settings.

| Setting | Says | Default | Outputs that take the setting |
| --- | --- | --- | --- |
| `max` | how many of the output the agent may ask for in one result; for `add_reviewer` and `assign_to_user`, how many accounts and teams the result may name with that output | 1; 3 for `add_reviewer`; 5 for `hide_comment`, `add_labels`, `remove_labels`, `set_issue_type`, `set_issue_status` and `set_issue_field`; 10 for `close_pull_request` and the three outputs on review comments and threads | all |
| `target` | which item the output writes to: `triggering`, `"*"` or a number | `triggering` | all but `create_issue` and `create_pull_request` |
| `required-labels` | labels, all of which the item must have | none | each output that writes to an item that is there, but for `hide_comment` and `link_sub_issue` |
| `parent-required-labels`, `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix` | as `required-labels` and `required-title-prefix`, for the parent and for the sub-issue | none | `link_sub_issue` |
| `allows-comment-ids` | the IDs of the comments that the agent may change, with `comment_id` | none | `add_comment` |
| `required-title-prefix` | how the item's title must start | none | as `required-labels` |
| `required-author` | the login of the account that must have opened the pull request | none | `update_pull_request`, `push_to_pull_request_branch` |
| `allowed`, `blocked` | globs of the names that the agent may give, and globs of the names that the agent may not give; `blocked` wins | any name | `add_labels`, `remove_labels`, `assign_to_user`, `unassign_from_user`; `allowed` alone on `set_issue_type` and `set_issue_status` |
| `max-labels` | how many labels one `add_labels` may give | 10 | `add_labels` |
| `create-if-missing` | whether `add_labels` creates a label that the repository lacks | `false` | `add_labels` |
| `title-prefix` | a text that Linewright puts before the title | none | `create_issue`, `create_pull_request` |
| `labels` | labels that the new item gets, beside the labels that the agent gives | none | `create_issue`, `create_pull_request` |
| `assignees` | accounts that Linewright assigns the new issue to | none | `create_issue` |
| `allowed-labels` | the labels that the agent may give | any | `create_issue` |
| `title`, `body`, `status` | whether the agent may change that field | `update_issue`: `false`; `update_pull_request`: `true`, and `update_pull_request` has no `status` | `update_issue`, `update_pull_request` |
| `operation` | the `operation` where the agent gives no `operation` | `update_issue`: `append`; `update_pull_request`: `replace` | `update_issue`, `update_pull_request` |
| `update-branch` | whether the store brings the branch up to date with its base before the other changes | `false` | `update_pull_request` |
| `allow-body` | whether Linewright posts the agent's `body` as a comment | `true` | `close_issue`, `close_pull_request` |
| `comment` | the comment where the agent gives no `body` | none | `close_pull_request` |
| `state-reason` | the `state_reason` where the agent gives no `state_reason` | `completed` | `close_issue` |
| `allow-close`, `allow-reopen` | whether a status may close an open issue, or open a closed one | `false` | `set_issue_status` |
| `allowed-fields` | the fields that the agent may set | any | `set_issue_field` |
| `allowed-reasons` | the reasons that the agent may give | any | `hide_comment` |
| `draft` | whether Linewright opens the pull request as a draft | `true` | `create_pull_request` |
| `reviewers` | accounts that Linewright asks for a review of the new pull request | none | `create_pull_request` |
| `auto-close-issue` | whether the description ends with "Fixes #N", where the run's item is the issue #N | `true` | `create_pull_request` |
| `if-no-changes` | what happens where there is nothing to push: `warn`, `error` or `ignore` | `warn` | `create_pull_request`, `push_to_pull_request_branch` |
| `allowed-base-branches` | globs of the branches that a pull request may merge into; the output needs this setting | none | `merge_pull_request` |
| `allowed-branches` | globs of the branches that a pull request may merge from | any | `merge_pull_request` |
| `required-checks` | names of checks that must have succeeded on the pull request's head, beside the checks that the branch's rules require | none | `merge_pull_request` |
| `required-approvers` | logins of which one must have approved the pull request's head | none | `merge_pull_request` |
| `allowed-reviewers`, `allowed-team-reviewers` | the accounts and the teams that the agent may ask | any | `add_reviewer` |
| `side` | the side of the diff where the agent gives no `side`: `LEFT` or `RIGHT` | `RIGHT` | `create_pull_request_review_comment` |
| `allowed-events` | the `event`s that the agent may give | all | `submit_pull_request_review` |

- **`target`.** With `triggering`, the output writes to the run's item, or
  to the run's pull request for an output on a pull request. With a number,
  the output writes to that item. In both cases, Linewright does not use a
  number that the agent gives. With `"*"`, the agent gives the item's number.
- **`target` of `resolve_pull_request_review_thread`.** The agent gives only
  the thread, and the thread names its pull request. With `triggering` or a
  number, the thread must be a thread of that pull request. With `"*"`, the
  thread can be a thread of any pull request of the repository. A `thread_id`
  that is no such thread goes back to the session
  ([Contract](runs.md#contract)).
- **A glob of names.** This rule is for `allowed` and `blocked`. A glob
  matches the whole name, whatever the case of the name. In a glob, `*`
  matches any run of characters, the empty run and `/` included. Every other
  character matches itself. For example, `area/*` matches `area/ui` and
  `Area/UI/forms`, and `*[bot]` matches `dependabot[bot]`.
- **A glob of branches.** This rule is for `allowed-base-branches` and
  `allowed-branches`. A glob of branches is a glob of paths
  ([Events](#events)), with the name of the branch as the path. For example,
  `release/*` matches `release/1.x` and does not match `release/1.x/fixes`.
  `release/**` matches both branches. In a glob of branches, a leading `/`, a
  trailing `/` and a leading `!` are characters like any other.
- **`max` of `assign_to_user` and `add_reviewer`.** An account or a team that
  the result names twice for the same issue or pull request counts once.
- **`comment_id` of `add_comment`.** With `comment_id`, the output puts `body`
  in place of the text of that comment. Linewright takes `comment_id` only
  where `target` is `"*"` and `allows-comment-ids` has the ID.
- **`required-labels`, `required-title-prefix` and `required-author`.**
  Linewright skips an output whose item does not fit these settings. A
  skipped output has not failed.
- **`allow-close` and `allow-reopen`.** Without `allow-close`, a
  `set_issue_status` cannot give an open issue a status that closes the issue.
  Without `allow-reopen`, a `set_issue_status` cannot give a closed issue a
  status that opens the issue. A result with such an output goes back to the
  session ([Contract](runs.md#contract)). An issue that the result files is
  open. Where the issue's state changes after that check, Linewright skips the
  output and records why.
- **`if-no-changes`.** `if-no-changes` says what happens where the run's
  branch has nothing to push. `warn` makes no write, and the output is done.
  `error` fails the output. `ignore` is the same as `warn`, but with no
  warning in the run's record.

### How Linewright makes the writes

After a stage ends, Linewright makes the outputs of the stage's result, one
after another. Each time, Linewright makes the first output of the list that is
ready. An output is ready when each output on which the output depends is done.
An output is done when the output has succeeded, failed or been skipped.

- **What an output depends on.** An output depends on each output that the
  output's `depends-on` names. An output that names a `temporary_id`, in a
  field or as `#ID` in a body, depends on the `create_issue` that has the
  `temporary_id`.
- **A review and the review's comments.** A `submit_pull_request_review` and
  the comments that the review posts are one step in the order. The step
  depends on each output on which the review or one of the comments depends.
  An output that depends on the review or on one of the comments depends on
  the step. Where the result has no `submit_pull_request_review`, the step is
  at the end of the list. Where the step fails, the review and each of the
  comments fail.
- **A cycle.** Where outputs depend on each other in a cycle, the result goes
  back to the session ([Contract](runs.md#contract)). An output that depends on
  itself is a cycle. A comment that depends on the review that posts the
  comment is also a cycle.
- **A group.** Two outputs are in one group when each of the two depends on
  the other, directly or through other outputs. An output that depends on
  itself, and is in a group with no other output, is a group of one. An output
  on no cycle is in no group. For a group, a review and the review's comments
  count as their step. The result goes back with one reason for each group.
- **Each output whole.** Linewright writes an output whole, or not at all,
  but for the links of a new issue. Where Linewright files the issue and
  cannot then mark the issue as blocked, the issue stays. The run's record
  then has a warning.
- **A failure stops no other output.** Where an output fails, Linewright
  goes on with the next output. The run fails after its outputs are done
  ([Ending](runs.md#ending)).
- **A dependency that does not succeed.** Linewright tries an output only
  after each output on which the output depends has succeeded. Where one of
  those outputs failed or was skipped, the output fails without a try.
- **`temporary_id`.** A `create_issue` can have a `temporary_id`. A
  `temporary_id` is `lw_` and 3 to 8 letters or digits, and is unique in the
  result. The `temporary_id` stands for the new issue in `blocked_by` and in
  `sub_issue_number`. The `temporary_id` also stands for the new issue in the
  number field of an output whose `target` is `"*"`, but for
  `assign_to_user`. As `#ID` in a body, the `temporary_id` also stands for the
  new issue, and Linewright writes that `#ID` as the issue's number.
- **An open pull request.** `create_pull_request` on a branch that has an
  open pull request takes that pull request as the run's pull request.
- **A push.** `create_pull_request` and `push_to_pull_request_branch` make
  the store's branch the same as the run's branch, with any commits that the
  agent rewrote.
- **Commits that someone else pushed.** A push does not remove a commit that
  someone else pushed to the branch after the run last pushed or took the
  branch.
  The store refuses such a push, and the result goes back to the session
  ([Contract](runs.md#contract)).
- **A merge.** `merge_pull_request` merges only a pull request that is not a
  draft and has no conflict. The pull request must also have no review that
  asks for changes and no unresolved review thread, and must fit the output's
  settings. Where the pull request does not meet these conditions, Linewright
  skips the merge and records why. The merge is of the head commit that
  Linewright checked. A pull request that is already merged is done.
- **The merge method.** The agent gives the merge method in `merge_method`:
  `merge`, `squash` or `rebase`. Where the agent leaves `merge_method` out,
  the merge method is `merge`. The output fails where the repository does not
  allow the method.
- **How a branch is brought up to date.** `update_pull_request` brings the
  branch up to date where the agent gives `update_branch` as `true`, or the
  `update-branch` setting is `true`. The store merges the base branch into
  the pull request's branch. The run needs no clone for this merge. The run
  goes on from the branch as the store left the branch.
- **The comments of a review.** Linewright posts the comments that
  `create_pull_request_review_comment` holds with the stage's
  `submit_pull_request_review`, wherever that output is in the list. Where the
  result has no `submit_pull_request_review`, Linewright posts the comments as
  a review with no `event`. `event` is
  `COMMENT` where the agent gives no `event`. A review that asks for changes
  needs a `body`.
- **A hidden comment.** The `reason` is `SPAM` where the agent gives no
  `reason`. Linewright skips a `hide_comment` whose reason `allowed-reasons`
  lacks.
- **A label that the repository does not have.** An output that gives such a
  label fails. With `create-if-missing`, `add_labels` creates the label first.
- **A type.** An `issue_type` that the repository does not have goes back to
  the session ([Contract](runs.md#contract)).
- **An issue's `blocked_by`.** Linewright marks the new issue as blocked by
  each issue in the `blocked_by` of the new issue
  ([What starts a run](pipeline.md#what-starts-a-run)).
- **A sub-issue.** With `target` `triggering`, `link_sub_issue` makes the
  issue a sub-issue of the run's item.

## What a run can wait for

A wait pauses its run until one of the things in this table happens in the
store ([Waits](pipeline.md#waits)).

| `wait` | Waits for | The outcomes |
| --- | --- | --- |
| `checks` | the checks on the wait's commit to settle | `passed`, `failed` |
| `merge-allowed` | the store to allow the pull request's merge at the wait's commit | `allowed`; `behind`, where the store would allow the merge if the branch were not behind the default branch |

- **The pull request.** A wait is for the run's pull request.
- **The commit.** A wait is about the head commit of the pull request when
  the wait starts. The wait ends only while that commit is the head.
- **Settled.** The checks on a commit have settled when all of these are
  true:
  - At least one check on the commit has reported. A commit with no check
    has not settled.
  - No check on the commit is still running.
  - Every check that the base branch requires has reported. Where Linewright
    cannot read which checks the base branch requires, the checks do not
    settle.
  - No run of the store's CI on the commit is unfinished, or waits for
    approval to run.
- **`checks`.** The wait ends as `failed` if a check failed, and as `passed`
  if no check failed.

## In GitHub

GitHub is the one store. This table gives what the words of this area mean in
GitHub.

| Word | In GitHub |
| --- | --- |
| a check | a check run or a commit status on the head commit of the pull request |
| a check that the base branch requires | a required status check of the base branch, in its rulesets or its branch protection, matched by name |
| a run of the store's CI | a GitHub Actions workflow run |
| the store allows the merge | GitHub reports that the pull request can be merged, under the rules of its base branch |
| one issue blocks another | GitHub's issue dependencies |
| a sub-issue | GitHub's sub-issues |
| an issue's type | GitHub's issue types |
| a review | a pull request review; GitHub posts a reply in a thread as a review of its own |
| a review comment | a comment of a pull request review, on lines of a file |
| a thread | a review thread of the pull request |
| a conflict | GitHub reports that the pull request cannot be merged because of conflicts with its base branch |
| the store brings a pull request's branch up to date | GitHub updates the pull request's branch, by a merge of its base branch |
| a bot | an account whose type GitHub gives as Bot |
| an issue's status, and a field of an issue | GitHub's issue statuses and issue fields |
| a milestone | GitHub's milestones |
| the merge queue | GitHub's merge queue |
| a check suite, a commit status | GitHub's check suites and commit statuses |

## How Linewright sees the store

Linewright polls GitHub at an interval (`poll-interval`). With webhooks on,
Linewright also acts on GitHub's deliveries as the deliveries arrive
([Webhooks](webhooks.md)).

- **The interval.** A poll starts one interval after the previous poll
  started.
- **One poll at a time.** When a poll takes longer than the interval, the next
  poll starts as soon as the long poll ends.
- **What a poll reads.** A poll reads the issues and pull requests that
  changed since the last poll, and what the runs in flight hold and wait for.
  A poll also reads the check suites and the commit statuses of two sets of
  commits. One set is the head of each open pull request. The other set is
  each commit pushed to a branch in the last day. A poll does not grow with
  the rest of the repository.
- **Any other commit.** A check suite or a status on a commit outside those
  two sets is no event, but for a commit that a delivery names
  ([Deliveries](webhooks.md#deliveries)).
- **Reaction time.** Without webhooks, Linewright starts to do what a change
  asks of Linewright at most one interval and 10 s after the change. A change
  that waits, such as for a run to end or for a hold, counts from the end of
  that wait. This bound holds under three conditions. The repository has at
  most 100 open pull requests and 100 commits pushed in the last day. A poll
  reads at most 100 issues, pull requests and branches that changed. GitHub
  answers each request within 1 s.
- **Beyond these conditions.** With more to read, or with slower answers from
  GitHub, the 10 s grows in proportion to them.

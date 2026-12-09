# Pipeline syntax

The syntax of a repository's pipeline: `.linewright/pipeline.yaml` on its
default branch, and the prompts and result schemas that it names.
[How Linewright works](how-it-works.md) explains what a pipeline is for, and
[`examples/default/`](../examples/default/) is a whole pipeline to start from.

```yaml
workers:
  implement:
    model: opus

on:
  - event: issue_labeled
    filter:
      labels: [ready-for-agent]
    then: implement

stages:
  implement:
    worker: implement
    prompt: prompts/implement.md
    result: results/implement.schema.json
    can:
      create_pull_request: { draft: true }
      add_comment: {}
    next:
      done:
        then: checks
      gave-up: {}
  checks:
    wait: checks
    deadline: 6h
    next:
      passed: {}
      failed: {}
```

## The files

- **`pipeline.yaml`** is YAML 1.2. Its keys are `workers`, `on` and `stages`.
  Any other key is a problem.
- **Paths.** Each prompt and result schema that the pipeline names is a path
  under `.linewright/`, such as `prompts/implement.md`.
- **`config.yaml`** holds the repository's settings
  ([Settings](settings.md#the-repositorys-file)).
- **Any other file** under `.linewright/` is a problem, unless it is hidden or
  the pipeline names it.
- **Which files a run uses.** Those on the default branch as the run starts, to
  its end. A failed run keeps the files that it started with. If the running
  release cannot use them, the run fails again on resume.
- **Files with a problem.** If the default branch has files that Linewright
  cannot use, `serve` keeps using the last files that it could use. Until the
  default branch fixes them, `lw status`, `lw explain`, the Server screen and a
  notice on every screen of the web UI name each file and its problem. A
  repository that has never had files that Linewright could use starts no run.
- **Problems.** `lw validate [DIR]` checks the files in DIR, `.linewright` by
  default, as `serve` would, without `serve` or the network. It prints each
  problem as `FILE: PROBLEM` and exits with status 1, or prints nothing and
  exits with status 0.
- **Names.** A worker's or a stage's name is lowercase letters and digits, in
  one or more parts joined by a single `-`, such as `fix-ci`, of at most 32
  characters. `end` is no stage's or worker's name.
- **Durations** are as in [Settings](settings.md#durations-and-times).

## `workers`

A mapping of each worker's name to its session settings.

### `workers.<worker_id>`

A mapping of session settings: `model`, `effort`, `session-timeout`,
`session-env` and `session-pass-env`
([Session settings](settings.md#session-settings)). A setting given here
overrides the whole pipeline's for the worker's sessions. `{}` sets none.

- Each worker is named by a stage, and each worker that a stage names is in
  `workers`.
- In one run, a worker has one session. The first stage of the run that names
  the worker starts it, and each later stage that names the worker goes on in
  it.

```yaml
workers:
  design:
    model: opus
    effort: high
    session-timeout: 2h
  implement: {}
```

## `on`

A list of entries. Each names an event and the stage that the run it starts
begins at. For each thing that happens, the first entry whose `event` and
`filter` fit starts a run, and no other entry does.

### `on[*].event`

Required. The name of one event ([Events](#events)).

### `on[*].filter`

A mapping of filter keys to what each must match. The keys that an entry takes
are its event's ([Events](#events), [Filter keys](#filter-keys)). An event fits
the entry where every key matches. A key that the filter leaves out matches
everything, and so does an empty list or an empty mapping. Without `filter`,
the entry is for every event of its name. `cron_fired` takes no `filter`.

Each key but `skip_bots` takes a matcher: a list, or a mapping with `in`,
`not_in` or both, each a list. A list is short for `in`. `in` matches where one
of its values fits, and `not_in` where none of them does. No value is in both.

```yaml
filter:
  labels: { in: [ready-for-agent], not_in: ["linewright:designed"] }
  states: [open]
```

### `on[*].filter.skip_bots`

One value: `all`, `self` or `none`. Default: `all`.

| Value | The entry takes no event caused by |
| --- | --- |
| `all` | a bot, or Linewright's own account |
| `self` | Linewright's own account |
| `none` | (it takes every event) |

### `on[*].schedule`

Required for `cron_fired`, and taken by no other event. A mapping with one key,
`cron`: a cron expression of five fields, in UTC. The entry starts its first
run at the first time of its expression after Linewright first reads the
entry. Where times passed while Linewright was not running, one run starts
when it runs again.

```yaml
on:
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: sweep
```

### `on[*].overlap`

What the entry does where its item is held by a run that works on it: `queue` or
`skip`. Default: `queue`. No event stops a run that works. A run at a wait holds
nothing, so an event on its item starts its run as on an item that no run holds.
For an entry whose run has no item, `overlap` applies while the entry's last run
works.

| Value | The event |
| --- | --- |
| `queue` | waits until the run that holds the item ends or comes to a wait, then starts its run |
| `skip` | starts no run |

### `on[*].then`

Required. The name of the stage that the run starts at: any stage, in a group
or not. A run that starts at a stage in groups is in each of them from that
stage on, in the first round of each loop among them.

## `stages`

A mapping of each stage's name to the stage. A stage's name is unique in the
pipeline, the stages of groups included. A stage is one of three kinds, told
apart by its keys:

| Kind | Keys |
| --- | --- |
| an agent stage | `worker`, `prompt`, `result`, `can`, `next` |
| a wait | `wait`, `deadline`, `next` |
| a group | `start`, `stages`, `loop`, `next` |

In each list of stages but a loop's own, no path of `then` leads from a stage
back to it.

### `stages.<stage_id>.worker`

Required, for an agent stage. The name of the stage's worker, in `workers`.

### `stages.<stage_id>.prompt`

Required, for an agent stage. The path of the prompt that the session is sent
for the stage ([Prompts](#prompts)).

### `stages.<stage_id>.result`

Required, for an agent stage. The path of the JSON Schema that the stage's
result matches ([Result schemas](#result-schemas)). Its outcomes are the
stage's outcomes.

### `stages.<stage_id>.can`

A mapping of the name of each output that the stage's agent may ask for to
that output's settings ([Outputs](#outputs),
[Output settings](#output-settings)). `{}` takes the default of each setting.
Without `can`, the agent may ask for no output: a result with the key
`outputs`, even `[]`, does not match the stage's schema.

```yaml
can:
  create_pull_request: { draft: true, if-no-changes: error }
  create_issue: { max: 5, labels: [ready-for-human] }
  add_comment: {}
```

An output is a problem in a stage that a run without what the output writes to
can reach. For example, `add_comment` is a problem in a stage that `cron_fired`
leads to (no item), and so is `create_pull_request` in a stage that
`pull_request_merged` leads to (no branch of its own).

### `stages.<stage_id>.next`

Required. A mapping with an entry for each of the stage's outcomes, and no
other. A group's outcomes are the outcomes with which its own stages end it.

### `stages.<stage_id>.next.<outcome>.then`

The name of the stage that follows the outcome, after Linewright has made the
outputs of the result. `end`, or no `then`, ends the run, or, in a group,
ends the group.

```yaml
next:
  designed:
    then: implement
  nothing-to-build: {}
```

### `stages.<stage_id>.wait`

Required, for a wait. What the run waits for: `checks` or `merge-allowed`
([Waits](#waits)). It gives the wait's outcomes.

### `stages.<stage_id>.deadline`

Required, for a wait. How long the wait lasts at most, as a duration. When it
passes, the run fails.

### `stages.<stage_id>.start`

Required, for a group. The name of the group's own stage that a run starts
with when it comes to the group. Where that stage is a group too, the run
starts at that group's `start`, and so on.

### `stages.<stage_id>.stages`

Required, for a group. A mapping of the group's own stages, as `stages` holds
them, of any kind: a group can hold groups. A `then` of a stage in the group
names a stage of the same group, or `end`, which ends the group. A stage
outside the group names the group, not a stage in it.

A group ends with the outcome of the stage that ended it, and its `next` says
what follows that outcome. An outcome that ends the group with no `then` in
the group's `next` ends the group around it too, with the same outcome, or the
run. A group has at least one outcome that ends it.

### `stages.<stage_id>.loop`

For a group, which makes it a loop. How many rounds the loop does at most: a
whole number, 1 or more. The first round starts as the run comes to the loop,
at its `start` or, for a run that starts in it, at another of its stages. Each
time the run comes back to the loop's `start`, the next round starts. The run
fails if the loop would start more rounds than `loop`. A run that comes to
the loop again counts its rounds from 1.

```yaml
implement:
  start: write
  stages:
    write:
      worker: implement
      prompt: prompts/implement.md
      result: results/implement.schema.json
      next:
        done:
          then: checks
        gave-up: {}
    checks:
      wait: checks
      deadline: 6h
      next:
        passed: {}
        failed:
          then: fix-checks
    fix-checks:
      loop: 2
      start: fix-ci
      stages:
        fix-ci:
          worker: fix-ci
          prompt: prompts/fix-ci.md
          result: results/fix-ci.schema.json
          can:
            push_to_pull_request_branch: {}
          next:
            done:
              then: checks-again
            gave-up: {}
        checks-again:
          wait: checks
          deadline: 6h
          next:
            passed: {}
            failed:
              then: fix-ci
      next:
        passed: {}
        gave-up: {}
  next:
    passed:
      then: ready
    gave-up: {}
```

Here `fix-checks` ends with `passed` or `gave-up`, and so does `implement`,
whose `next` leads to `ready` once the checks pass.

Earlier releases gave a loop one `then` for every outcome that ends it. A
pipeline file with a loop's `then` has a problem: give the loop a `next` with
an entry for each of those outcomes instead. `serve` brings the pipeline files
that it kept for runs and benchmark runs to this syntax as it upgrades.

## Prompts

A prompt is a text file. Linewright replaces these placeholders when it sends
the prompt to the session. Any other placeholder is a problem.

| Placeholder | Value |
| --- | --- |
| `{{facts}}` | facts about the run, such as the repository, its default branch, and where the session's attachments are |
| `{{item}}` | what the run holds, its issue, its pull request or both, as JSON ([`item.schema.json`](../crates/linewright-core/store/item.schema.json)) |
| `{{event}}` | what started the run, as JSON ([Events](#events), [`event.schema.json`](../crates/linewright-core/store/event.schema.json)) |

The values are read when the prompt is sent.

After the prompt, Linewright sends the stage's result schema, and asks for the
result as the session's last message: one JSON object, with no text or code
fence around it. A result that is anything else, or that does not match the
schema, goes back to the session with the reason, at most
[`result-retries`](settings.md#the-settings) times. A session that started work
in the background, such as checks or a sub-agent, gives its result once that
work has ended.

## Result schemas

A result schema is a JSON Schema (draft-07) of an object, or of several shapes
of object under `oneOf`.

- **`outcome`.** Each shape requires the key `outcome`, and gives its value as
  a `const`, or an `enum`, of strings. These values are the stage's outcomes.
  No value is in two shapes.
- **`outputs`.** Linewright adds the key `outputs` to each shape, from the
  stage's `can`: a list of objects, each with an output's name as its `type`,
  and that output's fields ([Outputs](#outputs)). Without `can`, each shape
  refuses the key. A schema that has the key `outputs` itself is a problem. A
  result without `outputs` asks for no write.
- **`$ref`.** A schema is one file: each `$ref` points to a part of that file,
  such as `#/definitions/summary`. A `$ref` that does not start with `#`, or
  that points to no part of the file, is a problem.
- **Other keys.** A result can hold keys other than `outcome` and `outputs`.
  Linewright keeps them with the result.

```json
{
  "outcome": "done",
  "outputs": [
    { "type": "create_pull_request", "title": "Add invoices", "body": "…", "output_id": "pr" },
    { "type": "add_comment", "body": "Opened a pull request.", "depends-on": "pr" }
  ]
}
```

## Events

What can start a run, under `on[*].event`. `{{event}}` always holds `event`, the
event's name, beside what the last column gives.

| Event | Happens when | Filter keys | The run's item | `{{event}}` also holds |
| --- | --- | --- | --- | --- |
| `issue_created` | an issue is opened | `labels`, `assignees`, `authors`, `keywords`, `states`, `skip_bots` | the issue | `actor` |
| `issue_labeled` | an issue gets a label, or is opened with one | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the issue | `label`, `actor` |
| `issue_assigned` | an account is assigned to an issue | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the issue | `actor` |
| `issue_commented` | a comment is posted on an issue | `labels`, `authors`, `keywords`, `states`, `skip_bots` | the issue | `actor` |
| `issue_mentioned` | an issue's text or a comment on it mentions an account or a team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | the issue | `actor` |
| `issue_closed` | an issue is closed | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the issue | `actor` |
| `pull_request_opened` | a pull request is opened | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `keywords`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_ready` | a draft pull request is marked ready for review | as `pull_request_opened` | the pull request | `actor` |
| `pull_request_reopened` | a closed pull request is opened again | as `pull_request_opened` | the pull request | `actor` |
| `pull_request_synchronized` | commits are pushed to a pull request's branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_labeled` | a pull request gets a label | as `pull_request_synchronized` | the pull request | `label`, `actor` |
| `pull_request_closed` | a pull request is closed without a merge | as `pull_request_synchronized` | the pull request | `actor` |
| `pull_request_merged` | a pull request is merged | as `pull_request_synchronized` | the pull request | `actor` |
| `pull_request_enqueued` | a pull request is added to the merge queue | as `pull_request_synchronized` | the pull request | `actor` |
| `pull_request_dequeued` | a pull request leaves the merge queue unmerged | as `pull_request_synchronized` | the pull request | `actor` |
| `pull_request_assigned` | an account is assigned to a pull request | `labels`, `assignees`, `authors`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_commented` | a comment is posted on a pull request, outside a review | `labels`, `authors`, `keywords`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_mentioned` | a pull request's text, a comment on it or a review of it mentions an account or a team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_review_requested` | a review of a pull request is asked of an account or a team | `reviewers`, `reviewer_teams`, `authors`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_review_submitted` | a review is posted on a pull request | `mentioned`, `labels`, `review_states`, `authors`, `keywords`, `states`, `skip_bots` | the pull request | `actor` |
| `pull_request_conflicted` | a pull request comes to conflict with its base branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | the pull request | nothing more |
| `push` | commits are pushed to a branch | `branches`, `paths`, `skip_bots` | none | `branch`, `commit`, `actor` |
| `check_suite_completed` | a check suite completes | `conclusions`, `branches`, `labels`, `authors`, `skip_bots` | its pull request, where it has one | `conclusion`, `commit`, `branch` (where there is one), `actor` |
| `workflow_run_completed` | an attempt of a workflow run completes | `conclusions`, `branches`, `workflows`, `labels`, `authors`, `skip_bots` | its pull request, where it has one | `workflow`, `attempt`, `conclusion`, `commit`, `url`, `branch` (where there is one), `actor` |
| `commit_status` | a commit gets a status of success, failure or error | `states`, `contexts`, `skip_bots` | none | `state`, `context`, `commit`, `actor` |
| `cron_fired` | a time of the entry's schedule comes ([`on[*].schedule`](#onschedule)) | none | none | `schedule`, `time` |

- **The pull request of a check suite or a workflow run** is the one pull
  request that GitHub links to it. Where GitHub links none, or more than one,
  the run has no item, and `labels` and `authors` match nothing.
- **`pull_request_conflicted`** happens once for each pair of a head commit of
  the pull request and a commit of its base branch that conflict.
- **A workflow run for a fork's commit** has no branch.

## Filter keys

What each filter key's values are, and what a value fits
([`on[*].filter`](#onfilter)).

| Filter key | Its values | Fits |
| --- | --- | --- |
| `labels` | label names | a label that the item has |
| `assignees` | logins | an account that the item is assigned to |
| `authors` | logins | the account that opened the item |
| `mentioned` | logins, and team slugs as `ORG/TEAM` | an account or a team that the new text mentions |
| `reviewers` | logins | an account that the review is asked of |
| `reviewer_teams` | team slugs | a team that the review is asked of |
| `keywords` | texts | a text that the new text holds, whatever its case |
| `review_states` | `approved`, `changes_requested`, `commented` | the review's state |
| `base_branches` | branch names | the branch that the pull request is to merge into |
| `branches` | branch names | the branch that was pushed, or the head branch of the check suite or workflow run |
| `paths` | globs of paths (see below) | a file that the pull request or the push changes |
| `pr_numbers` | whole numbers | the pull request's number |
| `workflows` | workflow names | the workflow run's workflow |
| `conclusions` | the conclusions that GitHub gives, such as `success`, `failure` or `cancelled` | the conclusion of the check suite or of the attempt |
| `states`, on `commit_status` | `success`, `failure`, `error` | the status, whatever its case |
| `states`, on any other event | `open`, `closed` | the item's state after the event |
| `contexts` | status names, such as `ci/build` | the status's name, whatever its case |
| `skip_bots` | `all`, `self`, `none` | see [`on[*].filter.skip_bots`](#onfilterskip_bots) |

- **`labels` on `issue_labeled` and `pull_request_labeled`.** `in` fits the
  label that the event adds, and `not_in` fits the labels that the item has.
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
  A glob that starts with `/` or `!`, ends with `/`, or has `**` beside
  another character in a segment is refused: a leading `!` does not negate a
  glob, as `not_in` excludes.
- **The new text,** for `keywords` and `mentioned`: the title and body of an
  item that is opened, the body of a comment, or the text of a review. The
  text of a review is its body and the bodies of its review comments. An edit
  is no new text.
- **A review.** `pull_request_mentioned` happens once for a review whose text
  mentions an account or a team. A reply in a thread is a review, in the state
  `commented`.

## Outputs

The writes that an agent can ask for in its result, under `outputs`. After the
stage ends, Linewright makes them one after another: each time, the first
output of the list whose dependencies are all done, so outputs that do not
depend on each other keep the order of the list. An output depends on the
outputs of its `depends-on`, and on the `create_issue` of each `temporary_id`
that it names, wherever they are in the list. It is tried only where those
succeeded. Where outputs depend on each other in a cycle, an output that
depends on itself included, no output is made, and the result goes back to the
session with one cycle for each group of outputs that depend on each other,
such as `` `outputs[0]` → `outputs[2]` → `outputs[0]` ``: the shortest that
starts at the group's first output in the list, and of two as short, the one
whose output is earlier in the list where they first differ.

A `submit_pull_request_review` and the review comments of its pull request are
one step, which takes the review's place in the list and depends on what each
of its outputs depends on. The review comments of a pull request that no review
is for are one step too, posted as a `COMMENT` review, which takes a place
after the end of the list. Where an output of a step fails or is skipped,
nothing is posted, and each output of the step fails. A review comment that
depends on its own review is a cycle. In a group, a step's outputs count as one,
and its cycle can go from one of them to another.

| Output | Linewright |
| --- | --- |
| [`create_issue`](#create_issue) | files an issue |
| [`update_issue`](#update_issue) | changes an issue's state, title, body, labels, assignees or milestone |
| [`close_issue`](#close_issue) | posts `body` as a comment on an issue, then closes the issue |
| [`link_sub_issue`](#link_sub_issue) | makes one issue a sub-issue of another |
| [`add_comment`](#add_comment) | posts a comment on an issue or a pull request |
| [`hide_comment`](#hide_comment) | hides a comment |
| [`add_labels`](#add_labels) | adds labels to an issue or a pull request |
| [`remove_labels`](#remove_labels) | removes labels from an issue or a pull request |
| [`assign_milestone`](#assign_milestone) | puts an issue in a milestone |
| [`assign_to_user`](#assign_to_user) | assigns accounts to an issue or a pull request |
| [`unassign_from_user`](#unassign_from_user) | unassigns accounts from an issue or a pull request |
| [`set_issue_type`](#set_issue_type) | sets an issue's type, or clears it where `issue_type` is empty |
| [`set_issue_status`](#set_issue_status) | sets an issue's status |
| [`set_issue_field`](#set_issue_field) | sets one field of an issue |
| [`create_pull_request`](#create_pull_request) | pushes the run's branch, and opens a pull request from it to the default branch |
| [`push_to_pull_request_branch`](#push_to_pull_request_branch) | pushes the run's branch to the pull request's branch |
| [`update_pull_request`](#update_pull_request) | changes a pull request's title or description, or brings its branch up to date |
| [`mark_pull_request_as_ready_for_review`](#mark_pull_request_as_ready_for_review) | marks a draft pull request ready for review, then posts `reason` as a comment on it |
| [`close_pull_request`](#close_pull_request) | posts `body` as a comment on a pull request, then closes it without a merge |
| [`merge_pull_request`](#merge_pull_request) | merges a pull request |
| [`add_reviewer`](#add_reviewer) | asks accounts or teams for a review of a pull request |
| [`create_pull_request_review_comment`](#create_pull_request_review_comment) | holds a comment on lines of a file for the stage's review |
| [`submit_pull_request_review`](#submit_pull_request_review) | posts a review, with the comments that the stage holds for it |
| [`reply_to_pull_request_review_comment`](#reply_to_pull_request_review_comment) | posts a reply to a review comment |
| [`resolve_pull_request_review_thread`](#resolve_pull_request_review_thread) | resolves a review thread |

Each output also takes these fields:

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `type` | yes | string | The output's name. |
| `output_id` | no | string | A name of the agent's choice for the output, unique in the result. |
| `depends-on` | no | string or a list of strings | The `output_id` of another output, or a list of them. Linewright tries the output only after each of them has succeeded. |

- **A number or a `temporary_id`.** Where a field takes "its number, or the
  `temporary_id` of an issue that a `create_issue` of the result files", a
  `create_issue` of the result gives the `temporary_id`: `lw_` and 3 to 8
  letters or digits, unique in the result. `#lw_ID` in a body is written as the
  new issue's number. The `create_issue` can be anywhere in the list, and is
  made first. A `temporary_id` that no `create_issue` of the result has sends
  the result back to the session.
- **A whole number.** A JSON number with no fraction, such as `12` or `12.0`,
  1 or more. A number as text, such as `"12"`, is not one.
- **The item's number.** Linewright takes a number that the agent gives, such as
  `issue_number`, only where the output's `target` is `"*"`
  ([Output settings](#output-settings)).

### `create_issue`

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `title` | yes | string | The title. |
| `body` | yes | string | The text, in Markdown. |
| `labels` | no | string or a list of strings | Label names. |
| `fields` | no | a list of objects | Issue fields to set on the new issue, each with a `name` and a `value`. |
| `blocked_by` | no | whole number or `temporary_id` or a list of them | The issues that block the new issue: one reference or a list, each a number or a `temporary_id`. |
| `temporary_id` | no | string | A name of the session's choosing for the issue that this output files. |

Linewright marks the new issue as blocked by each issue of `blocked_by`. Where
it files the issue and cannot then mark it, the issue stays, and the run's
record has a warning.

Settings ([Output settings](#output-settings)): `max`, `title-prefix`, `labels`,
`assignees`, `allowed-labels`. `max` is 1 unless set.

### `update_issue`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `status` | no | `open` or `closed` | The new state. |
| `title` | no | string | The title. |
| `body` | no | string | The text, in Markdown. |
| `issue_number` | no | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `operation` | no | `replace` or `append` or `prepend` or `replace-island` | Where `body` goes: in place of the old text, after it, before it, or in place of the part that an earlier `replace-island` wrote. |
| `labels` | no | a list of strings | Label names. |
| `assignees` | no | a list of strings | Logins. |
| `milestone` | no | whole number or null | The milestone's number, or null to remove the issue's milestone. Left out, the milestone is unchanged. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `title`, `body`, `status`,
`operation`. `max` is 1 unless set.

### `close_issue`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `body` | yes | string | The text, in Markdown. |
| `issue_number` | no | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `duplicate_of` | no | whole number | The issue that this one duplicates. |
| `state_reason` | no | `completed` or `not_planned` or `duplicate` | Why the issue is closed. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allow-body`, `state-reason`. `max`
is 1 unless set.

### `link_sub_issue`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `parent_issue_number` | yes | whole number or `temporary_id` | The parent: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `sub_issue_number` | yes | whole number or `temporary_id` | The sub-issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |

With `target` `triggering`, the sub-issue is made a sub-issue of the run's item.

Settings ([Output settings](#output-settings)): `max`, `target`,
`parent-required-labels`, `parent-title-prefix`, `sub-required-labels`,
`sub-title-prefix`. `max` is 1 unless set.

### `add_comment`

Writes to an issue
or a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `body` | yes | string | The text, in Markdown. |
| `item_number` | no | whole number or `temporary_id` | The issue or pull request: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `comment_id` | no | number or string | The comment's ID, as the session was given it. |

With `comment_id`, Linewright puts `body` in place of that comment's text. It
takes `comment_id` only where `target` is `"*"` and `allows-comment-ids` has the
ID.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allows-comment-ids`. `max` is 1
unless set.

### `hide_comment`

Writes to an issue or a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `comment_id` | yes | string | The comment's ID, as the session was given it. |
| `reason` | no | `SPAM` or `ABUSE` or `OFF_TOPIC` or `OUTDATED` or `RESOLVED` or `LOW_QUALITY` | The reason. |

`reason` is `SPAM` where the agent gives none. Linewright skips an output whose
reason `allowed-reasons` lacks.

Settings ([Output settings](#output-settings)): `max`, `target`,
`allowed-reasons`. `max` is 5 unless set.

### `add_labels`

Writes to an issue or a
pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `labels` | yes | a list of strings | Label names. |
| `item_number` | no | whole number or `temporary_id` | The issue or pull request: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |

A label that the repository does not have fails the output, unless
`create-if-missing` is `true`: then Linewright creates the label first.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed`, `blocked`, `max-labels`,
`create-if-missing`. `max` is 5 unless set.

### `remove_labels`

Writes to an issue
or a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `labels` | yes | a list of strings | Label names. |
| `item_number` | no | whole number or `temporary_id` | The issue or pull request: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed`, `blocked`. `max` is 5
unless set.

### `assign_milestone`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `issue_number` | yes | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `milestone_number` | no | whole number | The milestone's number. |
| `milestone_title` | no | string | The milestone's title. |

The agent gives `milestone_number` or `milestone_title`.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`. `max` is 1 unless set.

### `assign_to_user`

Writes to an issue
or a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `issue_number` | yes | whole number | The issue's or the pull request's number. |
| `assignees` | no | a list of strings | Logins. |
| `assignee` | no | string | One login. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed`, `blocked`. `max` is 1
unless set.

### `unassign_from_user`

Writes to an
issue or a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `issue_number` | no | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `assignees` | no | a list of strings | Logins. |
| `assignee` | no | string | One login. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed`, `blocked`. `max` is 1
unless set.

### `set_issue_type`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `issue_number` | no | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `issue_type` | yes | string | One of the repository's issue types, or empty for none. |

An `issue_type` that the repository does not have goes back to the session, with
the repository's types.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed`. `max` is 5 unless set.

### `set_issue_status`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `issue_number` | no | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `status` | yes | string | The new status, by its name. |
| `duplicate_of` | no | whole number | The issue that this one duplicates. |

A status that would close an open issue without `allow-close`, or open a
closed one without `allow-reopen`, sends the result back to the session, before
any output is made. An issue that a `create_issue` of the result files counts
as open. Where the issue is closed or opened after that check, the output is
skipped, and the run's record says why.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed`, `allow-close`,
`allow-reopen`. `max` is 5 unless set.

### `set_issue_field`

Writes to an issue.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `issue_number` | no | whole number or `temporary_id` | The issue: its number, or the `temporary_id` of an issue that a `create_issue` of the result files. |
| `field_name` | no | string | The field's name. |
| `field_node_id` | no | string | The field's ID. |
| `value` | yes | string | The field's value. |

The agent gives `field_name` or `field_node_id`. With `allowed-fields` set, it
gives `field_name`.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed-fields`. `max` is 5 unless
set.

### `create_pull_request`

Writes to the run's branch.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `title` | yes | string | The title. |
| `body` | yes | string | The text, in Markdown. |
| `labels` | no | a list of strings | Label names. |

On a branch that has an open pull request, Linewright takes that pull request as
the run's.

The push makes the branch on GitHub the same as the run's branch, with any
commits that the agent rewrote. It removes no commit that someone else pushed to
the branch after the run last pushed it: Linewright refuses such a push, and the
result goes back to the session.

Settings ([Output settings](#output-settings)): `max`, `title-prefix`, `labels`,
`draft`, `reviewers`, `auto-close-issue`, `if-no-changes`. `max` is 1 unless
set.

### `push_to_pull_request_branch`

Writes to a
pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `pull_request_number` | no | whole number | The pull request's number. |

The push follows the rules of [`create_pull_request`](#create_pull_request).

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `required-author`, `if-no-changes`.
`max` is 1 unless set.

### `update_pull_request`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `title` | no | string | The title. |
| `body` | no | string | The text, in Markdown. |
| `operation` | no | `replace` or `append` or `prepend` or `replace-island` | Where `body` goes: in place of the old text, after it, before it, or in place of the part that an earlier `replace-island` wrote. |
| `update_branch` | no | boolean | Whether to bring the branch up to date with its base. |
| `pull_request_number` | no | whole number | The pull request's number. |

Where `update_branch` or the `update-branch` setting is `true`, GitHub merges
the base branch into the pull request's branch, and the run goes on from the
branch as GitHub left it.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `required-author`, `title`, `body`,
`operation`, `update-branch`. `max` is 1 unless set.

### `mark_pull_request_as_ready_for_review`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `reason` | yes | string | The reason. |
| `pull_request_number` | no | whole number | The pull request's number. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`. `max` is 1 unless set.

### `close_pull_request`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `body` | yes | string | The text, in Markdown. |
| `pull_request_number` | no | whole number | The pull request's number. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allow-body`, `comment`. `max` is 10
unless set.

### `merge_pull_request`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `pull_request_number` | no | whole number | The pull request's number. |
| `merge_method` | no | `merge` or `squash` or `rebase` | How to merge. |

Linewright skips the merge, and records why, unless the pull request is not a
draft, has no conflict, no review that asks for changes and no unresolved review
thread, and fits the output's settings. It merges the
head commit that it checked. A pull request that is already merged is done.

`merge_method` is `merge` where the agent gives none. The output fails where the
repository does not allow the method.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed-base-branches`,
`allowed-branches`, `required-checks`, `required-approvers`. `max` is 1 unless
set.

### `add_reviewer`

Writes to a
pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `reviewers` | no | a list of strings | Logins. |
| `team_reviewers` | no | a list of strings | Team slugs. |
| `pull_request_number` | no | whole number | The pull request's number. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed-reviewers`,
`allowed-team-reviewers`. `max` is 3 unless set.

### `create_pull_request_review_comment`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `path` | yes | string | The file. |
| `line` | yes | whole number | The line, or the last line of several. |
| `body` | yes | string | The text, in Markdown. |
| `pull_request_number` | no | whole number | The pull request's number. |
| `start_line` | no | whole number | The first line, for a comment on several lines. |
| `side` | no | `LEFT` or `RIGHT` | The side of the diff. |

Linewright holds the comment for the stage's `submit_pull_request_review`. Where
the result has none, it posts the held comments, after the other outputs, as a
review whose `event` is `COMMENT`.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `side`. `max` is 10 unless set.

### `submit_pull_request_review`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `body` | no | string | The text, in Markdown. |
| `event` | no | `APPROVE` or `REQUEST_CHANGES` or `COMMENT` | What the review concludes. |
| `pull_request_number` | no | whole number | The pull request's number. |

Linewright posts the review with the comments that the stage's
`create_pull_request_review_comment` outputs hold, wherever it is in the list.
`event` is `COMMENT` where the agent gives none. A review that asks for changes
needs a `body`.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`, `allowed-events`. `max` is 1 unless
set.

### `reply_to_pull_request_review_comment`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `comment_id` | yes | number or string | The comment's ID, as the session was given it. |
| `body` | yes | string | The text, in Markdown. |
| `pull_request_number` | no | whole number | The pull request's number. |

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`. `max` is 10 unless set.

### `resolve_pull_request_review_thread`

Writes to a pull request.

| Field | Required | Type | Description |
| --- | --- | --- | --- |
| `thread_id` | yes | string | The thread's ID, as the session was given it. |

The thread is resolved on its own pull request. With `target` `triggering` or a
number, it must be a thread of that pull request; with `"*"`, of any pull
request of the repository. A `thread_id` that is no such thread sends the
result back to the session.

Settings ([Output settings](#output-settings)): `max`, `target`,
`required-labels`, `required-title-prefix`. `max` is 10 unless set.

## Output settings

The settings of an output, under `stages.<stage_id>.can.<output>`. Each output
takes `max`.

| Setting | Says | Default |
| --- | --- | --- |
| `max` | how many of the output the agent may ask for in one result; for `add_reviewer` and `assign_to_user`, how many accounts and teams it may name, an account or a team counted once for each issue or pull request that it names it for | under each output |
| `target` | which item the output writes to: `triggering` (the run's item, or its pull request for an output on a pull request), `"*"` (the item whose number the agent gives) or a number (that item) | `triggering` |
| `required-labels` | labels that the item must all have; Linewright skips an output whose item lacks one | none |
| `required-title-prefix` | how the item's title must start; Linewright skips an output whose item's title does not | none |
| `parent-required-labels`, `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix` | as `required-labels` and `required-title-prefix`, for the parent and for the sub-issue | none |
| `required-author` | the login of the account that must have opened the pull request; Linewright skips an output on a pull request that another account opened | none |
| `allows-comment-ids` | the IDs of the comments whose text the agent may replace, with `comment_id`, where `target` is `"*"` | none |
| `allowed`, `blocked` | globs of names (see below) that the agent may give, and of those that it may not; `blocked` wins | any name |
| `max-labels` | how many labels one `add_labels` may give | 10 |
| `create-if-missing` | whether a label that the repository lacks is created | `false` |
| `title-prefix` | a text put before the title | none |
| `labels` | labels that the new item gets, beside those that the agent gives | none |
| `assignees` | accounts that the new issue is assigned to | none |
| `allowed-labels` | the labels that the agent may give | any |
| `title`, `body`, `status` | whether the agent may change that field | `update_issue`: `false`; `update_pull_request`: `true` (it takes no `status`) |
| `operation` | the `operation` where the agent gives none | `update_issue`: `append`; `update_pull_request`: `replace` |
| `update-branch` | whether the pull request's branch is brought up to date with its base before the other changes | `false` |
| `allow-body` | whether the agent's `body` is posted as a comment | `true` |
| `comment` | the comment where the agent gives no `body`, or where `allow-body` is `false` | none |
| `state-reason` | the `state_reason` where the agent gives none: `completed`, `not_planned` or `duplicate` | `completed` |
| `allow-close`, `allow-reopen` | whether a status may close an open issue, or open a closed one | `false` |
| `allowed-fields` | the fields that the agent may set | any |
| `allowed-reasons` | the reasons that the agent may give: `SPAM`, `ABUSE`, `OFF_TOPIC`, `OUTDATED`, `RESOLVED`, `LOW_QUALITY` | any |
| `draft` | whether the pull request is opened as a draft | `true` |
| `reviewers` | accounts asked for a review of the new pull request | none |
| `auto-close-issue` | whether the description ends with "Fixes #N", where the run's item is the issue #N | `true` |
| `if-no-changes` | what happens where the run's branch has nothing to push: `warn` makes no write, and the output is done; `error` fails the output; `ignore` is as `warn`, with no warning in the run's record | `warn` |
| `allowed-base-branches` | globs of branches (see below) that a pull request may merge into; `merge_pull_request` needs it | none |
| `allowed-branches` | globs of branches (see below) that a pull request may merge from | any |
| `required-checks` | names of checks that must have succeeded on the pull request's head, beside those that the branch's rules require | none |
| `required-approvers` | logins of which one must have approved the pull request's head | none |
| `allowed-reviewers`, `allowed-team-reviewers` | the accounts and the teams that the agent may ask for a review | any |
| `side` | the side of the diff where the agent gives none: `LEFT` or `RIGHT` | `RIGHT` |
| `allowed-events` | the `event`s that the agent may give: `COMMENT`, `APPROVE`, `REQUEST_CHANGES` | all |

- **A glob of names,** for `allowed` and `blocked`: labels, logins, issue types
  and statuses. A glob matches the whole name, whatever the case of the name.
  `*` matches any run of characters, the empty run and `/` included. Every other
  character matches itself, `?` and `[` among them. For example, `area/*`
  matches `area/ui` and `Area/UI/forms`, `*[bot]` matches `dependabot[bot]`,
  and `a?c` does not match `abc`. The result schema holds the globs as the
  `pattern` of the names, so the agent sees them.
- **A glob of branches,** for `allowed-base-branches` and `allowed-branches`. It
  is a [glob of paths](#filter-keys), with the name of the branch as the path.
  For example, `release/*` matches `release/1.x` and does not match
  `release/1.x/fixes`; `release/**` matches both. A leading `/`, a trailing `/`
  and a leading `!` are characters like any other, so `!main` matches only the
  branch `!main`. A value that is no glob, or that has `**` beside another
  character in a segment, is refused.

A skipped output has not failed.

## Waits

What a wait can wait for, under `stages.<stage_id>.wait`. A wait is for the
run's pull request, and about its head commit when the run comes to the wait:
it ends only while that commit is the head.

| `wait` | Waits for | Its outcomes |
| --- | --- | --- |
| `checks` | the checks on the wait's commit to settle | `passed` where no check failed, `failed` where one did |
| `merge-allowed` | GitHub to allow the pull request's merge at the wait's commit, under the rules of its base branch | `allowed`; `behind`, where GitHub would allow the merge if the branch were not behind the default branch |

A check is a check run or a commit status on the commit. The checks on a commit
have settled when all of these are true:

- At least one check has reported. A commit with no check has not settled, so a
  pull request whose CI never starts waits until the deadline.
- No check is still running. A failed check does not end the wait while
  another still runs.
- Every check that the base branch requires, in its rulesets or its branch
  protection, has reported. Where Linewright cannot read which checks these
  are, the checks do not settle.
- No GitHub Actions workflow run on the commit is unfinished, or waits for
  approval to run.

A wait that passes its deadline fails the run with "the checks did not finish
within DEADLINE: WHY" or "the merge was not allowed within DEADLINE: WHY". WHY
is the first of these that fits:

| What the wait lacks | WHY |
| --- | --- |
| the wait's commit is no longer the head, as after someone else's push | "the head of the pull request is not COMMIT", where COMMIT is the wait's commit, as its ID in backticks |
| `checks`: the checks that the base branch requires could not be read | "the checks that the base branch requires could not be read: ERROR" |
| `checks`: no check has appeared | "no check has appeared" |
| `checks`: checks are running | their names, each in backticks, joined by ", " |
| `checks`: checks that the base branch requires have not reported | "LIST, which the base branch requires, have not reported", where LIST is their names, each in backticks, joined by ", " |
| `checks`: workflow runs have not finished | "LIST have not finished", where LIST is the names of their workflows, each in backticks, joined by ", " |
| `merge-allowed`: the pull request conflicts | "the pull request conflicts with the default branch" |
| `merge-allowed`: GitHub requires something | "GitHub requires LIST" |
| `merge-allowed`: GitHub has not said | "GitHub has not said whether the pull request can merge" |

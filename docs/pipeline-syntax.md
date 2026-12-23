# Pipeline syntax

Reference for `.linewright/pipeline.yaml` on the default branch and the prompt
and result schema files it references. For concepts, see
[How Linewright works](how-it-works.md). For a complete working pipeline, see
[`examples/default/`](../examples/default/).

```yaml
workers:
  implement:
    model: claude/opus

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

| Path | Purpose |
| --- | --- |
| `.linewright/pipeline.yaml` | Pipeline definition (YAML 1.2). Allowed top-level keys: `workers`, `on`, `stages`. |
| `.linewright/config.yaml` | Optional repository settings ([Settings](settings.md#the-repositorys-file)). |
| `.linewright/<path>` | Prompt files and JSON Schema result files referenced by `pipeline.yaml`. |

- **Unreferenced files:** Any non-hidden file under `.linewright/` other than
  `pipeline.yaml`, `config.yaml`, and files referenced by `pipeline.yaml` fails
  validation.
- **Run snapshot:** Each run reads `.linewright/` from the default branch when
  it starts and keeps those files until it ends, including across restarts and
  resumes.
- **Invalid files on the default branch:** If `.linewright/` on the default
  branch fails validation, `lw serve` continues using the last valid set of
  files and reports each invalid file in `lw status`, `lw explain`, and the web
  UI. A repository that has never had valid `.linewright/` files starts no runs.
- **Offline validation:** `lw validate [DIR]` (default `.linewright`) checks
  `pipeline.yaml`, referenced prompts and schemas, and `config.yaml` without
  `lw serve` or network access. It prints each error as `FILE: PROBLEM` and
  exits with `1`, or prints nothing and exits with `0`.
- **Identifiers:** Worker and stage names match `^[a-z0-9]+(-[a-z0-9]+)*$`, up
  to 32 characters. `end` is reserved and cannot name a worker or stage.
- **Durations:** Duration values use `s`, `m`, `h`, or `d` suffixes (such as
  `90s`, `30m`, `6h`, `7d`); see [Settings](settings.md#durations-and-times).

## Top-level keys

| Key | Type | Required | Description |
| --- | --- | --- | --- |
| [`workers`](#workers) | mapping | yes | Named worker definitions and their session settings. |
| [`on`](#on) | list of mappings | yes | Ordered event rules that start runs. |
| [`stages`](#stages) | mapping | yes | Named pipeline stages (agent stages, waits, and groups). |

## `workers`

Maps each worker ID to its session settings.

### `workers.<worker_id>`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `model` | `HARNESS/MODEL` | pipeline `model` | Harness and model for this worker's sessions, such as `claude/opus` or `antigravity/gemini-4-neon`. |
| `effort` | `low` \| `medium` \| `high` \| `xhigh` \| `max` | pipeline `effort` | Reasoning effort for this worker's sessions. |
| `session-timeout` | duration | pipeline `session-timeout` | Maximum active working time across all stages using this worker in one run. |
| `session-env` | mapping of string to string | `{}` | Literal environment variables set in this worker's sessions. |
| `session-pass-env` | list of strings | `[]` | Host variables (or `PREFIX*` patterns) requested for this worker's sessions. |

See [Session settings](settings.md#session-settings) for precedence and
environment-variable rules. Use `{}` to inherit all pipeline defaults.

- Every worker in `workers` must be referenced by at least one stage, and every
  worker referenced by a stage must appear in `workers`.
- Within a single run, a worker uses at most one session: the first stage using
  that worker starts the session, and later stages using the same worker
  continue in it.

```yaml
workers:
  design:
    model: claude/opus
    effort: high
    session-timeout: 2h
  implement: {}
```

## `on`

Ordered list of event rules. For each event occurrence, only the first entry
whose `event` and `filter` match starts a run.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| [`event`](#onevent) | string | yes | — | Event name ([Events](#events)). |
| [`filter`](#onfilter) | mapping | no | match all | Filter conditions for the event ([Filter keys](#filter-keys)). Disallowed on `cron_fired`. |
| [`schedule`](#onschedule) | mapping | for `cron_fired` | — | Cron schedule mapping (`{ cron: "..." }`). Allowed only on `cron_fired`. |
| [`overlap`](#onoverlap) | `queue` \| `skip` | no | `queue` | Behavior when an active run is already working on the target item (or `on` entry). |
| [`limit`](#onlimit) | integer ≥ 1 | no | no limit | Runs the entry may start on one item without a person acting on that item. Disallowed on `push`, `commit_status` and `cron_fired`. |
| [`then`](#onthen) | string | yes | — | Stage ID where the new run starts. |

### `on[*].event`

**Type:** string · **Required:** yes

Name of a supported store or schedule event ([Events](#events)).

### `on[*].filter`

**Type:** mapping · **Required:** no (disallowed on `cron_fired`)

Restricts which occurrences of `event` match. Only filter keys supported by the
entry's `event` are allowed ([Events](#events), [Filter keys](#filter-keys)). An
event matches when every specified filter key matches. Omitting `filter`, or
providing an empty list or mapping for a key, matches all values for that key.

Every filter key except `skip_bots` accepts a matcher in either form:

- A list of values (shorthand for `{ in: [...] }`).
- A mapping with `in` (matches if any value matches), `not_in` (matches if no
  value matches), or both. No value may appear in both `in` and `not_in`.

```yaml
filter:
  labels: { in: [ready-for-agent], not_in: ["linewright:designed"] }
  states: [open]
```

### `on[*].filter.skip_bots`

**Type:** `all` \| `self` \| `none` · **Default:** `all`

Controls whether events caused by bots or Linewright itself can match.

| Value | Ignored actors |
| --- | --- |
| `all` | Any bot account and Linewright's own account |
| `self` | Linewright's own account only |
| `none` | None (matches events from any actor) |

### `on[*].schedule`

**Type:** `{ cron: string }` · **Required:** on `cron_fired` (disallowed
elsewhere)

Five-field cron expression evaluated in UTC. The entry starts its first run at
the first scheduled time after Linewright first loads the entry. If one or more
scheduled times pass while Linewright is stopped, Linewright starts a single run
when it starts again.

```yaml
on:
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: sweep
```

### `on[*].overlap`

**Type:** `queue` \| `skip` · **Default:** `queue`

Governs what happens when an active run is already working on the target item
(or, for itemless runs, while the previous run from the same `on` entry is
working). Events never interrupt a working run. Runs paused at a wait do not
block new events on their item, so matching events start immediately.

| Value | Behavior |
| --- | --- |
| `queue` | Queues the event until the active run ends or enters a wait, then evaluates it. |
| `skip` | Drops the event without starting a run. |

At most one event per entry and item (or per entry, for itemless runs) waits
to start a run, whatever it waits for: a working run, a blocking issue, a hold
or a place under `max-runs`. A newer event for the same entry and item
replaces the waiting one. For `cron_fired`, a newer scheduled time replaces
the one that waits.

### `on[*].limit`

**Type:** integer ≥ 1 · **Required:** no (disallowed on `push`,
`commit_status` and `cron_fired`, whose runs have no item)

Caps how many runs the entry starts on one issue or pull request without a
person acting on it. Use it to end a loop such as a run that pushes, whose
failing checks start the next run.

- **Count.** For each item, Linewright counts the runs the entry started on it
  since a person last acted on the item, whatever their outcome.
- **A person's action.** Any issue or pull request event on the item, such as
  a comment, a review, a label or a push to the pull request's branch, by an
  account that is neither a bot nor Linewright's own. It counts whether or not
  an `on` entry matches it.
- **Reaching the limit.** When an event is about to start a run through the
  entry (for a waiting event, when its wait ends) and the count has reached
  `limit`, no run starts. Linewright adds `ready-for-human` to the item and
  comments once: "Linewright started 5 runs on this pull request from
  `pull_request_checks_completed`, which is the pipeline's limit. It starts no
  more runs from `pull_request_checks_completed` until a person acts on the
  pull request, such as by commenting."
- **Later events.** Further events through the entry on that item start no
  run, and add no comment or label, until a person acts on the item.
- **Events without an item.** A limit never refuses an event that has no item,
  such as a workflow run with no linked pull request.

The count belongs to the entry's `event`, `filter`, `schedule` and `then`, so
it survives reordering the entries of `on` or changing the entry's `overlap`
or `limit`.

```yaml
on:
  - event: pull_request_checks_completed
    filter:
      authors: [linewright-bot]
    limit: 5
    then: shepherd
```

### `on[*].then`

**Type:** string · **Required:** yes

Name of the stage where the run begins. May reference a top-level stage or a
stage nested inside one or more groups (entering round 1 of any enclosing
loops).

## `stages`

Maps each stage ID to a stage definition. Stage IDs must be unique across the
entire pipeline, including stages nested inside groups.

Every stage has one of three kinds, determined by its keys:

| Kind | Required keys | Optional keys |
| --- | --- | --- |
| **Agent stage** | `worker`, `prompt`, `result`, `next` | `can` |
| **Wait** | `wait`, `deadline`, `next` | — |
| **Group** | `start`, `stages`, `next` | `loop` |

Outside a group with `loop`, no sequence of `then` transitions may form a cycle
returning to the same stage.

### `stages.<stage_id>.worker`

**Stage kind:** agent stage · **Type:** string · **Required:** yes

Worker ID from [`workers`](#workers) whose session executes this stage.

### `stages.<stage_id>.prompt`

**Stage kind:** agent stage · **Type:** string · **Required:** yes

Path relative to `.linewright/` of the prompt template sent to the session
([Prompts](#prompts)).

### `stages.<stage_id>.result`

**Stage kind:** agent stage · **Type:** string · **Required:** yes

Path relative to `.linewright/` of the JSON Schema file validating the stage's
result ([Result schemas](#result-schemas)). Its allowed `outcome` values define
the stage's outcomes.

### `stages.<stage_id>.can`

**Stage kind:** agent stage · **Type:** mapping · **Required:** no

Maps each permitted output name to its settings mapping ([Outputs](#outputs),
[Output settings](#output-settings)). Use `{}` for an output's default settings.
When `can` is omitted, the stage may not request any outputs (any `outputs` key
in the result, even `[]`, fails schema validation).

```yaml
can:
  create_pull_request: { draft: true, if-no-changes: error }
  create_issue: { max: 5, labels: [ready-for-human] }
  add_comment: {}
```

Validation rejects any output (or wait) in a stage reachable from an `on` entry
whose run lacks what that output writes to—for example, `add_comment` (with
default `target: triggering`) in a stage reachable from `cron_fired` (no item),
or `create_pull_request` in a stage reachable from `pull_request_merged` (no
issue or PR branch).

### `stages.<stage_id>.next`

**Stage kind:** all · **Type:** mapping · **Required:** yes

Maps every allowed outcome of the stage to its transition mapping (`{}` or
`{ then: <stage_id> }`). Must include every allowed outcome of the stage and no
others. For a group, the allowed outcomes are the outcomes of child stages that
exit the group.

### `stages.<stage_id>.next.<outcome>.then`

**Type:** string · **Required:** no

Stage ID to run after Linewright applies any outputs from the stage result.
Omitting `then` (using `{}`) or setting `then: end` ends the run—or, inside a
group, exits that group with `<outcome>`.

```yaml
next:
  designed:
    then: implement
  nothing-to-build: {}
```

### `stages.<stage_id>.wait`

**Stage kind:** wait · **Type:** `checks` \| `merge-allowed` · **Required:** yes

Store condition to pause for ([Waits](#waits)). Determines the wait's allowed
outcomes.

### `stages.<stage_id>.deadline`

**Stage kind:** wait · **Type:** duration · **Required:** yes

Maximum duration to wait before failing the run.

### `stages.<stage_id>.start`

**Stage kind:** group · **Type:** string · **Required:** yes

Direct child stage in the group's `stages` where a run begins when entering the
group from outside. If that child stage is also a group, the run enters its
`start` stage recursively.

### `stages.<stage_id>.stages`

**Stage kind:** group · **Type:** mapping · **Required:** yes

Direct child stages belonging to the group (agent stages, waits, or nested
groups).

- Inside a group, a child stage's `then` may reference only a sibling stage in
  the same `stages` mapping or `end` (which exits the group).
- Outside a group, `then` must reference the group itself, never a child stage
  inside it.
- At least one child stage outcome must exit the group. When an outcome exits a
  group and that group's `next` has no `then` for it, the outcome exits the
  enclosing group (or ends the run) as well.

### `stages.<stage_id>.loop`

**Stage kind:** group · **Type:** integer (`>= 1`) · **Required:** no

Turns the group into a loop that may execute at most `loop` rounds per entry.

- Round 1 starts when the run enters the loop (at `start`, or directly at an
  inner stage via `on[*].then`).
- Each transition back to the loop's `start` stage starts the next round.
- If a transition would start round `loop + 1`, the run fails. Re-entering the
  loop later from outside resets the round count to `1`.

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

## Prompts

Prompt files are UTF-8 text templates. Linewright substitutes three placeholders
using fresh store values at the start of each stage; any other `{{...}}`
placeholder fails validation.

| Placeholder | Value |
| --- | --- |
| `{{facts}}` | Repository name (`OWNER/NAME`), default branch, and session attachments directory instructions. |
| `{{item}}` | Items currently worked on by the run (issue, pull request, or both) as formatted JSON ([`item.schema.json`](../crates/linewright-core/store/item.schema.json)). |
| `{{event}}` | Event that started the run as formatted JSON ([Events](#events), [`event.schema.json`](../crates/linewright-core/store/event.schema.json)). |

Linewright appends the stage's effective result schema to the prompt and
requires the agent's final turn message (after any background commands or
sub-agents finish) to be a standalone JSON object with no surrounding prose or
code fences. Invalid results are returned to the session with validation errors
up to [`result-retries`](settings.md#the-settings) times before failing the run.

## Result schemas

A result schema is a single-file JSON Schema (draft-07) defining either an
`object` or a `oneOf` list of object shapes.

- **`outcome`:** Every shape must require `outcome` and constrain it to a
  string `const` or string `enum`. Those strings form the stage's outcomes, and
  no outcome value may appear in more than one shape.
- **`outputs`:** Do not define `outputs` in the schema file (doing so fails
  validation). Linewright injects `outputs` automatically from the stage's `can`
  mapping—or forbids `outputs` when `can` is omitted. Omitting `outputs` in a
  stage result requests no GitHub writes.
- **`$ref`:** Every `$ref` must start with `#` and resolve to a target inside
  the same file (such as `#/definitions/summary`).
- **Additional properties:** Results may include custom keys alongside `outcome`
  and `outputs`; Linewright stores them with the stage record.

```json
{
  "outcome": "done",
  "outputs": [
    {
      "type": "create_pull_request",
      "title": "Add invoices",
      "body": "...",
      "output_id": "pr"
    },
    {
      "type": "add_comment",
      "body": "Opened a pull request.",
      "depends-on": "pr"
    }
  ]
}
```

## Events

Supported values for [`on[*].event`](#onevent). In `{{event}}`, every object
contains `"event": "<name>"` plus the fields in the final column.

| Event | Occurs when | Supported filter keys | Run item | Extra `{{event}}` fields |
| --- | --- | --- | --- | --- |
| `issue_created` | An issue is opened | `labels`, `assignees`, `authors`, `keywords`, `states`, `skip_bots` | issue | `actor` |
| `issue_labeled` | A label is added to an issue (including at creation) | `labels`, `assignees`, `authors`, `states`, `skip_bots` | issue | `label`, `actor` |
| `issue_assigned` | An account is assigned to an issue | `labels`, `assignees`, `authors`, `states`, `skip_bots` | issue | `actor` |
| `issue_commented` | A comment is posted on an issue | `labels`, `authors`, `keywords`, `states`, `skip_bots` | issue | `actor` |
| `issue_mentioned` | Issue text or a comment mentions an account or team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | issue | `actor` |
| `issue_closed` | An issue is closed | `labels`, `assignees`, `authors`, `states`, `skip_bots` | issue | `actor` |
| `pull_request_opened` | A pull request is opened | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `keywords`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_ready` | A draft pull request is marked ready for review | same as `pull_request_opened` | pull request | `actor` |
| `pull_request_reopened` | A closed pull request is reopened | same as `pull_request_opened` | pull request | `actor` |
| `pull_request_synchronized` | Commits are pushed to a pull request branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_labeled` | A label is added to a pull request | same as `pull_request_synchronized` | pull request | `label`, `actor` |
| `pull_request_closed` | A pull request is closed without merging | same as `pull_request_synchronized` | pull request | `actor` |
| `pull_request_merged` | A pull request is merged | same as `pull_request_synchronized` | pull request | `actor` |
| `pull_request_enqueued` | A pull request enters the merge queue | same as `pull_request_synchronized` | pull request | `actor` |
| `pull_request_dequeued` | A pull request leaves the merge queue unmerged | same as `pull_request_synchronized` | pull request | `actor` |
| `pull_request_assigned` | An account is assigned to a pull request | `labels`, `assignees`, `authors`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_commented` | A top-level issue comment is posted on a pull request | `labels`, `authors`, `keywords`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_mentioned` | Pull request text, comment, or review mentions an account or team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_review_requested` | Review is requested from an account or team | `reviewers`, `reviewer_teams`, `authors`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_review_submitted` | A pull request review is submitted | `mentioned`, `labels`, `review_states`, `authors`, `keywords`, `states`, `skip_bots` | pull request | `actor` |
| `pull_request_conflicted` | A pull request conflicts with its base branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | pull request | none |
| `pull_request_checks_completed` | The checks on a pull request's head commit settle | `conclusions`, `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | pull request | `commit`, `conclusion` (`success` or `failure`), `failed_checks` (each with `name`, and `description`, `url`, `job` and `log` when it has them) |
| `push` | Commits are pushed to a branch | `branches`, `paths`, `skip_bots` | none | `branch`, `commit`, `actor` |
| `check_suite_completed` | A check suite finishes | `conclusions`, `branches`, `labels`, `authors`, `skip_bots` | linked pull request, if unique | `conclusion`, `commit`, `branch` (optional), `actor` |
| `workflow_run_completed` | A workflow run attempt finishes | `conclusions`, `branches`, `workflows`, `labels`, `authors`, `skip_bots` | linked pull request, if unique | `workflow`, `attempt`, `conclusion`, `commit`, `url`, `branch` (optional), `actor` |
| `commit_status` | A commit receives a `success`, `failure`, or `error` status | `states`, `contexts`, `skip_bots` | none | `state`, `context`, `commit`, `actor` |
| `cron_fired` | [`on[*].schedule`](#onschedule) comes due | none | none | `schedule`, `time` |

- **Check suites and workflow runs:** The run's item is the single pull request
  linked by GitHub. When GitHub links zero or multiple pull requests, the run
  has no item and `labels` and `authors` never match. Workflow runs from forks
  omit `branch`.
- **`pull_request_conflicted`:** Fires at most once per `(head commit, base
  branch commit)` pair that conflicts. An event that waits to start a run is
  dropped once the pull request's head commit changes.
- **`pull_request_checks_completed`:** Fires when the checks on an open pull
  request's head commit have settled: at least one check has reported, none
  is still running, every check the base branch requires has reported, and no
  GitHub Actions workflow run on the commit is unfinished or waiting for
  approval. The conclusion is `failure` when any check failed, and `success`
  otherwise. It fires once per head commit, and again for that commit only
  when its checks settle with another conclusion, such as after a re-run.
  `failed_checks` lists the failed checks by name. A failed check that a
  GitHub Actions job reported has its job's ID in `job`, and in `log` the 100
  lines of the job's log that end at its last `##[error]` line, or its last
  100 lines when it has none; `log` is left out when the log can't be read.
  An event that waits to start a run is dropped once the pull request's head
  commit changes.
- **A new entry:** When an entry starts using an event that no entry used
  before, only what happens after Linewright reads the entry produces that
  event.

## Filter keys

Supported keys under [`on[*].filter`](#onfilter).

| Filter key | Value type | Matches |
| --- | --- | --- |
| `labels` | label names | Labels on the item (`in` on `*_labeled` matches the newly added label; `not_in` checks all labels on the item). |
| `assignees` | GitHub logins | Current assignees on the item. |
| `authors` | GitHub logins | Account that opened the item. |
| `mentioned` | GitHub logins or `ORG/TEAM` slugs | Accounts or teams mentioned in newly posted text. |
| `reviewers` | GitHub logins | Account requested for review. |
| `reviewer_teams` | team slugs | Team requested for review. |
| `keywords` | strings | Case-insensitive substring in newly posted text. |
| `review_states` | `approved` \| `changes_requested` \| `commented` | Submitted review state (thread replies count as `commented` reviews). |
| `base_branches` | branch names | Target base branch of the pull request. |
| `branches` | branch names | Pushed branch, or head branch of the check suite or workflow run. |
| `paths` | path globs (see below) | Any file modified by the pull request or push. |
| `pr_numbers` | positive integers | Pull request number. |
| `workflows` | workflow names | Workflow name of the workflow run. |
| `conclusions` (on `pull_request_checks_completed`) | `success` \| `failure` | Conclusion of the pull request's checks. |
| `conclusions` (all other events) | GitHub conclusion strings (such as `success`, `failure`, `cancelled`) | Check suite or workflow run attempt conclusion. |
| `states` (on `commit_status`) | `success` \| `failure` \| `error` | Commit status state (case-insensitive). |
| `states` (all other events) | `open` \| `closed` | Item state after the event. |
| `contexts` | status context strings (such as `ci/build`) | Commit status context name (case-insensitive). |
| `skip_bots` | `all` \| `self` \| `none` | See [`on[*].filter.skip_bots`](#onfilterskip_bots). |

- **Newly posted text (`keywords` and `mentioned`):** Inspects an opened item's
  title and body, a new comment's body, or a submitted review's body and inline
  comment bodies. Edits to existing text do not produce new-text matches, and a
  review produces at most one `pull_request_mentioned` event.
- **Path globs (`paths`):** Match full repository-relative file paths
  case-sensitively. Leading dots match like any other character, and only `**`
  matches `/`. Globs starting with `/` or `!`, ending with `/`, or combining
  `**` with other characters in one segment are invalid (use `not_in` to
  exclude paths).

  | Syntax | Matches |
  | --- | --- |
  | `*` | Any sequence of non-`/` characters (including empty) |
  | `**` (as a full path segment) | Zero or more path segments |
  | `?` | Any single non-`/` character |
  | `[abc]`, `[a-z]` | Any character in the set or range |
  | `[!abc]` | Any non-`/` character not in the set |
  | `{a,b}` | Any listed alternative |
  | `\c` | Literal character `c` |

## Outputs

Writes an agent can request in a stage result's `outputs` array, when permitted
by [`stages.<stage_id>.can`](#stagesstage_idcan).

### Execution order and dependencies

- **Sequential dependency order:** Linewright executes outputs one at a time,
  always picking the earliest output in the list whose dependencies have all
  succeeded. Independent outputs run in list order. An output depends on every
  `output_id` in its `depends-on` field and on the `create_issue` output of any
  `temporary_id` it references; if a dependency fails or is skipped, dependent
  outputs are skipped.
- **Cycle rejection:** Dependency cycles (including self-dependencies) are
  rejected before any output runs and returned to the session for correction.
- **Review batching:** A `submit_pull_request_review` output and all
  `create_pull_request_review_comment` outputs targeting the same pull request
  execute together as one atomic step at the review's list position (inheriting
  all dependencies of its constituent outputs). Review comments for a pull
  request with no `submit_pull_request_review` run together after the end of the
  list as a `COMMENT` review. If any constituent output in a review step fails
  or is skipped, nothing in that step is posted.

### Common fields and value types

Every output object accepts these fields alongside its own:

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `type` | string | yes | Output name (for example, `"create_issue"`). |
| `output_id` | string | no | Unique identifier within the result, referenced by `depends-on`. |
| `depends-on` | string or list of strings | no | One or more `output_id` values that must succeed before this output runs. |

- **Positive integers:** JSON integer values `>= 1` (such as `12`, never
  `"12"`).
- **`temporary_id`:** Placeholder ID matching `^lw_[A-Za-z0-9]{3,8}$` assigned
  by a `create_issue` output in the same result. That `create_issue` runs first,
  other outputs in the result can pass the `temporary_id` wherever an issue
  number or `temporary_id` is accepted, and `#lw_ID` in Markdown bodies is
  rewritten to `#<new-issue-number>`.
- **Target item numbers:** Explicit target fields such as `issue_number`,
  `item_number`, or `pull_request_number` are honored only when the output's
  `target` setting is `"*"` ([Output settings](#output-settings)).

### Output index

| Output | Target | Summary |
| --- | --- | --- |
| [`create_issue`](#create_issue) | repository | Create an issue |
| [`update_issue`](#update_issue) | issue | Update an issue's state, title, body, labels, assignees, or milestone |
| [`close_issue`](#close_issue) | issue | Comment on an issue and close it |
| [`link_sub_issue`](#link_sub_issue) | issue | Link an issue as a sub-issue of a parent issue |
| [`add_comment`](#add_comment) | issue or PR | Post or replace a comment |
| [`hide_comment`](#hide_comment) | issue or PR | Minimize a comment |
| [`add_labels`](#add_labels) | issue or PR | Add labels |
| [`remove_labels`](#remove_labels) | issue or PR | Remove labels |
| [`assign_milestone`](#assign_milestone) | issue | Assign an issue to a milestone |
| [`assign_to_user`](#assign_to_user) | issue or PR | Assign user accounts |
| [`unassign_from_user`](#unassign_from_user) | issue or PR | Unassign user accounts |
| [`set_issue_type`](#set_issue_type) | issue | Set or clear an issue's type |
| [`set_issue_status`](#set_issue_status) | issue | Set an issue's planning status |
| [`set_issue_field`](#set_issue_field) | issue | Set a custom issue field |
| [`create_pull_request`](#create_pull_request) | run branch | Push the run branch and open a pull request |
| [`push_to_pull_request_branch`](#push_to_pull_request_branch) | pull request | Push the run branch to a pull request branch |
| [`update_pull_request`](#update_pull_request) | pull request | Update a pull request's title, body, or base-branch merge |
| [`mark_pull_request_as_ready_for_review`](#mark_pull_request_as_ready_for_review) | pull request | Mark a draft pull request ready for review and comment |
| [`close_pull_request`](#close_pull_request) | pull request | Comment on a pull request and close it without merging |
| [`merge_pull_request`](#merge_pull_request) | pull request | Merge a pull request |
| [`add_reviewer`](#add_reviewer) | pull request | Request reviews from users or teams |
| [`create_pull_request_review_comment`](#create_pull_request_review_comment) | pull request | Buffer an inline diff comment for the stage's review |
| [`submit_pull_request_review`](#submit_pull_request_review) | pull request | Submit a pull request review with buffered diff comments |
| [`reply_to_pull_request_review_comment`](#reply_to_pull_request_review_comment) | pull request | Reply to an existing review comment |
| [`resolve_pull_request_review_thread`](#resolve_pull_request_review_thread) | pull request | Resolve a pull request review thread |

### `create_issue`

Creates an issue in the repository and marks it blocked by any issues listed in
`blocked_by` (recording a run warning if blocking links fail after creation).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `title` | string | yes | Issue title. |
| `body` | string | yes | Issue body in Markdown. |
| `labels` | string or list of strings | no | Labels to apply. |
| `fields` | list of `{ name: string, value: string \| number }` | no | Custom issue fields to set at creation. |
| `blocked_by` | positive integer, `temporary_id`, or list of them | no | Issues that block the new issue. |
| `temporary_id` | string (`lw_...`) | no | Result-local placeholder ID for referencing the new issue in other outputs. |

- **`can` settings:** `max` (default `1`), `title-prefix`, `labels`,
  `assignees`, `allowed-labels`.

### `update_issue`

Updates fields on an existing issue.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `status` | `open` \| `closed` | no | New issue state. |
| `title` | string | no | New issue title. |
| `body` | string | no | Markdown text to write using `operation`. |
| `issue_number` | positive integer or `temporary_id` | no | Target issue (when `target` is `"*"`). |
| `operation` | `replace` \| `append` \| `prepend` \| `replace-island` | no | How `body` modifies existing text (`replace-island` updates only the region written by an earlier `replace-island`). |
| `labels` | list of strings | no | Replacement label set. |
| `assignees` | list of strings | no | Replacement assignee logins. |
| `milestone` | positive integer or `null` | no | Milestone number, or `null` to clear (omitted leaves unchanged). |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `title`, `body`, `status`, `operation`.

### `close_issue`

Posts `body` as a comment on an issue and closes the issue.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `body` | string | yes | Closing comment in Markdown. |
| `issue_number` | positive integer or `temporary_id` | no | Target issue (when `target` is `"*"`). |
| `duplicate_of` | positive integer | no | Canonical issue number when closing as a duplicate. |
| `state_reason` | `completed` \| `not_planned` \| `duplicate` | no | Close reason. |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `allow-body`, `state-reason`.

### `link_sub_issue`

Links an issue as a sub-issue of another issue. With `target: triggering`,
`sub_issue_number` becomes a sub-issue of the run's item.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `parent_issue_number` | positive integer or `temporary_id` | yes | Parent issue. |
| `sub_issue_number` | positive integer or `temporary_id` | yes | Sub-issue to attach. |

- **`can` settings:** `max` (default `1`), `target`, `parent-required-labels`,
  `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix`.

### `add_comment`

Posts a comment on an issue or pull request, or replaces the text of
`comment_id` when `target` is `"*"` and `allows-comment-ids` includes that ID.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `body` | string | yes | Comment text in Markdown. |
| `item_number` | positive integer or `temporary_id` | no | Target issue or pull request (when `target` is `"*"`). |
| `comment_id` | number or string | no | Existing comment ID to edit in place. |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `allows-comment-ids`.

### `hide_comment`

Minimizes a comment on an issue or pull request. Skipped if `reason` is not
included in `allowed-reasons`.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `comment_id` | string | yes | Comment ID provided to the session. |
| `reason` | `SPAM` \| `ABUSE` \| `OFF_TOPIC` \| `OUTDATED` \| `RESOLVED` \| `LOW_QUALITY` | no | Minimize reason (defaults to `SPAM`). |

- **`can` settings:** `max` (default `5`), `target`, `allowed-reasons`.

### `add_labels`

Adds labels to an issue or pull request. Fails if a label does not exist unless
`create-if-missing` is `true` (which creates missing labels first).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `labels` | list of strings | yes | Label names to add. |
| `item_number` | positive integer or `temporary_id` | no | Target issue or pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `5`), `target`, `required-labels`,
  `required-title-prefix`, `allowed`, `blocked`, `max-labels`,
  `create-if-missing`.

### `remove_labels`

Removes labels from an issue or pull request.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `labels` | list of strings | yes | Label names to remove. |
| `item_number` | positive integer or `temporary_id` | no | Target issue or pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `5`), `target`, `required-labels`,
  `required-title-prefix`, `allowed`, `blocked`.

### `assign_milestone`

Places an issue in a milestone. Specify either `milestone_number` or
`milestone_title`.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `issue_number` | positive integer or `temporary_id` | yes | Target issue. |
| `milestone_number` | positive integer | no | Milestone number. |
| `milestone_title` | string | no | Milestone title. |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`.

### `assign_to_user`

Assigns one or more GitHub accounts to an issue or pull request.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `issue_number` | positive integer | yes | Target issue or pull request number. |
| `assignees` | list of strings | no | Logins to assign. |
| `assignee` | string | no | Single login to assign. |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `allowed`, `blocked`.

### `unassign_from_user`

Removes user assignments from an issue or pull request.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `issue_number` | positive integer or `temporary_id` | no | Target issue or pull request (when `target` is `"*"`). |
| `assignees` | list of strings | no | Logins to unassign. |
| `assignee` | string | no | Single login to unassign. |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `allowed`, `blocked`.

### `set_issue_type`

Sets or clears an issue's repository issue type. An unrecognized type returns
the result to the session with the repository's valid types.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `issue_type` | string | yes | Repository issue type name, or `""` to clear. |
| `issue_number` | positive integer or `temporary_id` | no | Target issue (when `target` is `"*"`). |

- **`can` settings:** `max` (default `5`), `target`, `required-labels`,
  `required-title-prefix`, `allowed`.

### `set_issue_status`

Sets an issue's planning status. Pre-write validation rejects statuses that
close an open issue without `allow-close: true` or reopen a closed issue without
`allow-reopen: true` (newly created issues in the same result count as open). If
the issue changes state after validation, Linewright skips the output and
records why.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `status` | string | yes | Status name. |
| `issue_number` | positive integer or `temporary_id` | no | Target issue (when `target` is `"*"`). |
| `duplicate_of` | positive integer | no | Canonical issue number when marking as a duplicate. |

- **`can` settings:** `max` (default `5`), `target`, `required-labels`,
  `required-title-prefix`, `allowed`, `allow-close`, `allow-reopen`.

### `set_issue_field`

Sets a custom field on an issue. Specify `field_name` or `field_node_id`
(`field_name` is required when `allowed-fields` is set).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `value` | string | yes | Field value. |
| `issue_number` | positive integer or `temporary_id` | no | Target issue (when `target` is `"*"`). |
| `field_name` | string | no | Custom field name. |
| `field_node_id` | string | no | Custom field GraphQL node ID. |

- **`can` settings:** `max` (default `5`), `target`, `required-labels`,
  `required-title-prefix`, `allowed-fields`.

### `create_pull_request`

Pushes the run's branch (including rewritten agent commits) and opens a pull
request targeting the default branch, or adopts an existing open pull request on
that branch. Linewright refuses any push that would overwrite commits pushed by
someone else since the run's last push and returns the result to the session.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `title` | string | yes | Pull request title. |
| `body` | string | yes | Pull request description in Markdown. |
| `labels` | list of strings | no | Labels to apply. |

- **`can` settings:** `max` (default `1`), `title-prefix`, `labels`, `draft`,
  `reviewers`, `auto-close-issue`, `if-no-changes`.

### `push_to_pull_request_branch`

Pushes the run's branch to the pull request branch using the same overwrite
protection as [`create_pull_request`](#create_pull_request).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `required-author`, `if-no-changes`.

### `update_pull_request`

Updates a pull request's title or description, or merges its base branch into
the pull request branch (continuing the run from the updated branch when
`update_branch` or the `update-branch` setting is `true`).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `title` | string | no | New pull request title. |
| `body` | string | no | Markdown text to write using `operation`. |
| `operation` | `replace` \| `append` \| `prepend` \| `replace-island` | no | How `body` modifies existing description text. |
| `update_branch` | boolean | no | Whether to merge the base branch into the pull request branch. |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `required-author`, `title`, `body`, `operation`,
  `update-branch`.

### `mark_pull_request_as_ready_for_review`

Marks a draft pull request ready for review and posts `reason` as a comment.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `reason` | string | yes | Comment posted after marking ready. |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`.

### `close_pull_request`

Posts `body` as a comment on a pull request and closes it without merging.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `body` | string | yes | Closing comment in Markdown. |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `10`), `target`, `required-labels`,
  `required-title-prefix`, `allow-body`, `comment`.

### `merge_pull_request`

Merges the checked head commit of a pull request. Fails if the repository
disallows `merge_method`; treats an already-merged pull request as succeeded.
Skips the merge (and records why) if the pull request is a draft, has conflicts,
has a review requesting changes, has unresolved review threads, fails the
output's settings, or GitHub does not report that it can merge under its base
branch's rules (for example, while it is behind a base branch that requires it
up to date, lacks a required review, or GitHub has not yet worked out whether
it can merge).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |
| `merge_method` | `merge` \| `squash` \| `rebase` | no | Merge method (defaults to `merge`). |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `allowed-base-branches` (required),
  `allowed-branches`, `required-checks`, `required-approvers`.

### `add_reviewer`

Requests pull request reviews from accounts or teams.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `reviewers` | list of strings | no | User logins to request. |
| `team_reviewers` | list of strings | no | Team slugs to request. |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `3`), `target`, `required-labels`,
  `required-title-prefix`, `allowed-reviewers`, `allowed-team-reviewers`.

### `create_pull_request_review_comment`

Buffers an inline diff comment for the stage's `submit_pull_request_review` on
the same pull request (or posts buffered comments as a trailing `COMMENT` review
when the result has no `submit_pull_request_review` for that pull request).

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `path` | string | yes | Repository-relative file path. |
| `line` | positive integer | yes | Line number (or final line of a multi-line comment). |
| `body` | string | yes | Comment text in Markdown. |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |
| `start_line` | positive integer | no | First line of a multi-line comment. |
| `side` | `LEFT` \| `RIGHT` | no | Diff side. |

- **`can` settings:** `max` (default `10`), `target`, `required-labels`,
  `required-title-prefix`, `side`.

### `submit_pull_request_review`

Submits a pull request review together with any buffered
`create_pull_request_review_comment` outputs for that pull request.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `body` | string | for `REQUEST_CHANGES` | Review summary in Markdown. |
| `event` | `APPROVE` \| `REQUEST_CHANGES` \| `COMMENT` | no | Review verdict (defaults to `COMMENT`). |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `1`), `target`, `required-labels`,
  `required-title-prefix`, `allowed-events`.

### `reply_to_pull_request_review_comment`

Posts a reply to an existing pull request review comment.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `comment_id` | number or string | yes | Review comment ID provided to the session. |
| `body` | string | yes | Reply text in Markdown. |
| `pull_request_number` | positive integer | no | Target pull request (when `target` is `"*"`). |

- **`can` settings:** `max` (default `10`), `target`, `required-labels`,
  `required-title-prefix`.

### `resolve_pull_request_review_thread`

Resolves a review thread on its pull request. With `target: triggering` or a
specific item number, the thread must belong to that pull request; with
`target: "*"`, it may belong to any pull request in the repository. Unknown
thread IDs return the result to the session.

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `thread_id` | string | yes | Review thread ID provided to the session. |

- **`can` settings:** `max` (default `10`), `target`, `required-labels`,
  `required-title-prefix`.

## Output settings

Settings accepted under `stages.<stage_id>.can.<output>`. Every output accepts
`max` alongside the settings listed on its entry above. Skipping an output does
not fail the run.

| Setting | Type | Default | Description |
| --- | --- | --- | --- |
| `max` | positive integer | per output | Maximum occurrences of this output in one result (for `add_reviewer` and `assign_to_user`, maximum total user/team assignments across items). |
| `target` | `triggering` \| `"*"` \| positive integer | `triggering` | Target item: `triggering` (run's item, or run's pull request for PR outputs), `"*"` (item number specified by the agent), or a fixed item number. |
| `required-labels` | list of strings | `[]` | Labels the target item must all have; skips the output if any is missing. |
| `required-title-prefix` | string | none | Required title prefix on the target item; skips the output if mismatched. |
| `parent-required-labels`, `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix` | list of strings / string | none | Same as `required-labels` and `required-title-prefix`, checked on the parent issue and sub-issue in `link_sub_issue`. |
| `required-author` | string | none | Required opener login on the target pull request; skips the output if opened by another account. |
| `allows-comment-ids` | list of strings | `[]` | Comment IDs the agent may edit in place via `comment_id` when `target` is `"*"`. |
| `allowed`, `blocked` | list of name globs | allow all | Permitted and forbidden names (see below); `blocked` takes precedence over `allowed`. |
| `max-labels` | positive integer | `10` | Maximum labels in a single `add_labels` output. |
| `create-if-missing` | boolean | `false` | Create missing repository labels automatically before adding them. |
| `title-prefix` | string | none | Prefix prepended to the created item's title. |
| `labels` | list of strings | `[]` | Fixed labels added to the created item alongside any agent-specified labels. |
| `assignees` | list of strings | `[]` | Logins assigned to the newly created issue. |
| `allowed-labels` | list of strings | any | Labels the agent is permitted to specify on creation. |
| `title`, `body`, `status` | boolean | `false` (`update_issue`); `true` (`update_pull_request`, no `status`) | Whether the agent may modify that field. |
| `operation` | `replace` \| `append` \| `prepend` \| `replace-island` | `append` (`update_issue`); `replace` (`update_pull_request`) | Default `operation` when omitted by the agent. |
| `update-branch` | boolean | `false` | Merge the base branch into the pull request branch before applying other updates. |
| `allow-body` | boolean | `true` | Whether to post the agent's `body` as a closing comment. |
| `comment` | string | none | Fallback closing comment when the agent omits `body` or `allow-body` is `false`. |
| `state-reason` | `completed` \| `not_planned` \| `duplicate` | `completed` | Default `state_reason` when omitted by the agent. |
| `allow-close`, `allow-reopen` | boolean | `false` | Whether `set_issue_status` may close an open issue or reopen a closed issue. |
| `allowed-fields` | list of strings | any | Custom issue field names the agent may set. |
| `allowed-reasons` | list of `hide_comment` reasons | all | Minimize reasons permitted for `hide_comment`. |
| `draft` | boolean | `true` | Open new pull requests as drafts. |
| `reviewers` | list of strings | `[]` | Logins requested for review on newly created pull requests. |
| `auto-close-issue` | boolean | `true` | Append `Fixes #N` to the pull request body when the run's item is issue `#N`. |
| `if-no-changes` | `warn` \| `error` \| `ignore` | `warn` | Action when the run branch has no new commits to push: `warn` skips pushing and records a warning, `ignore` skips silently, and `error` fails the output. |
| `allowed-base-branches` | list of branch globs | none (required on `merge_pull_request`) | Base branches a pull request is permitted to merge into. |
| `allowed-branches` | list of branch globs | any | Head branches a pull request is permitted to merge from. |
| `required-checks` | list of strings | `[]` | Check names that must have passed on the head commit in addition to branch protection rules. A name has passed when the head commit has at least one check with that name and every check with that name has passed, counting only the latest run from each source (see [Waits](#waits)). |
| `required-approvers` | list of strings | `[]` | Logins of which at least one must have approved the head commit. |
| `allowed-reviewers`, `allowed-team-reviewers` | list of strings | any | User logins and team slugs the agent may request for review. |
| `side` | `LEFT` \| `RIGHT` | `RIGHT` | Default diff side when omitted by the agent. |
| `allowed-events` | list of `COMMENT` \| `APPROVE` \| `REQUEST_CHANGES` | all | Review verdicts permitted for `submit_pull_request_review`. |

- **Name globs (`allowed` and `blocked`):** Match full label names, logins,
  issue types, or statuses case-insensitively. `*` matches any sequence of
  characters (including empty and `/`); every other character (including `?` and
  `[`) matches literally. For example, `area/*` matches `Area/UI/forms`,
  `*[bot]` matches `dependabot[bot]`, and `a?c` matches only `a?c`. Linewright
  embeds these globs into the generated result schema `pattern` shown to the
  agent.
- **Branch globs (`allowed-base-branches` and `allowed-branches`):** Use the
  same syntax as [path globs](#filter-keys) matched against the branch name,
  except that leading `/`, trailing `/`, and leading `!` match literally rather
  than being rejected (so `release/*` matches `release/1.x` only, `release/**`
  matches `release/1.x/fixes`, and `!main` matches literal `!main`).

## Waits

Supported values for [`stages.<stage_id>.wait`](#stagesstage_idwait). A wait
observes the head commit of the run's pull request at the moment the wait
starts and resolves only while that commit remains the pull request's head. If
[`deadline`](#stagesstage_iddeadline) expires first (including when another push
changes the pull request's head commit), the run fails.

| `wait` | Waits for | Outcomes |
| --- | --- | --- |
| `checks` | All checks on the wait's commit to settle | `passed` (no check failed), `failed` (at least one check failed) |
| `merge-allowed` | GitHub to permit merging the pull request at the wait's commit under base-branch rules | `allowed` (ready to merge), `behind` (blocked only because the branch is behind the default branch) |

Checks include both check runs and commit statuses. Each check counts once, by
its latest run. Checks of the same name from different sources count separately:
the jobs of two workflows, the runs of one job triggered by `push` and by
`pull_request`, the check runs of two GitHub Apps, and a commit status. A
workflow triggered again on the same commit, such as by a label, gives a newer
run of the same checks. A commit's checks count as **settled** once all four
conditions are met:

1. At least one check has reported (a commit with zero checks waits until
   `deadline`).
2. No check run is still queued or in progress.
3. Every status check required by the base branch's rulesets or branch
   protection has reported (and Linewright could read those requirements).
4. No GitHub Actions workflow run on the commit is queued, in progress, or
   awaiting approval.

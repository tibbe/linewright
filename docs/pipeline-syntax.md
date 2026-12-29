# Pipeline syntax

Reference for `.linewright/pipeline.yaml` and the prompt and result schema files
it references. For concepts, see [How Linewright works](how-it-works.md). For a
complete example, see [`examples/default/`](../examples/default/).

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
      done: {}
      gave-up: {}
```

## The files

| Path | Purpose |
| --- | --- |
| `.linewright/pipeline.yaml` | Pipeline definition (YAML 1.2). Top-level keys: `workers`, `on`, `stages`. |
| `.linewright/config.yaml` | Optional repository settings ([Settings](settings.md#the-repository-file)). |
| `.linewright/<path>` | Prompt templates and JSON Schema result files referenced by `pipeline.yaml`. |

- **Unreferenced files:** Any non-hidden file under `.linewright/` not
  referenced by `pipeline.yaml` (besides `pipeline.yaml` and `config.yaml`)
  fails validation.
- **Run snapshot & invalid files:** Each run snapshots `.linewright/` at start.
  If the default branch becomes invalid, `lw serve` keeps using the last valid
  snapshot and reports the error.
- **Validation:** `lw validate [DIR]` (default `.linewright`) checks files
  offline and exits `0` on success or `1` with `FILE: PROBLEM` lines.
- **Identifiers:** Worker and stage IDs match `^[a-z0-9]+(-[a-z0-9]+)*$` (max
  32 chars; `end` is reserved).
- **Durations:** Use `s`, `m`, `h`, or `d`
  ([Settings](settings.md#durations-and-times)).

## Top-level keys

| Key | Type | Required | Description |
| --- | --- | --- | --- |
| [`workers`](#workers) | mapping | yes | Named worker definitions and session settings. |
| [`on`](#on) | list | yes | Ordered event rules that start runs. |
| [`stages`](#stages) | mapping | yes | Named pipeline stages (agent stages and groups). |

## `workers`

Maps each worker ID to its session settings. Every worker must be referenced by
at least one stage, and every stage's `worker` must exist here. Within a run,
stages sharing a worker share one session. Use `{}` to inherit all defaults.

### `workers.<worker_id>`

| Key | Type | Default | Description |
| --- | --- | --- | --- |
| `model` | `HARNESS/MODEL` | pipeline `model` | Harness and model (`claude/...`, `antigravity/...`, `codex/...`). |
| `effort` | `low` \| `medium` \| `high` \| `xhigh` \| `max` | pipeline `effort` | Reasoning effort. |
| `session-timeout` | duration | pipeline `session-timeout` | Max active working time across all stages of this worker in one run. |
| `session-env` | mapping of string to string | `{}` | Literal environment variables for this worker. |
| `session-pass-env` | list of strings | `[]` | Host variables or `PREFIX*` patterns requested for this worker. |

See [Session settings](settings.md#session-settings) for precedence and rules.

## `on`

Ordered list of event rules. Only the first matching entry starts a run.

| Key | Type | Required | Default | Description |
| --- | --- | --- | --- | --- |
| `event` | string | yes | — | Event name ([Events](#events)). |
| `filter` | mapping | no | match all | Filter conditions ([Filter keys](#filter-keys)). Disallowed on `cron_fired`. |
| `schedule` | `{ cron: string }` | for `cron_fired` | — | Five-field UTC cron expression. Allowed only on `cron_fired`. |
| `overlap` | `queue` \| `skip` | no | `queue` | Behavior when an active run is already working on the target item (or `on` entry). |
| `limit` | integer ≥ 1 | no | none | Max runs this entry may start on one item without human activity. Disallowed on `push`, `commit_status`, and `cron_fired`. |
| `then` | string | yes | — | Starting stage ID (top-level or nested inside a group). |

- **`filter`:** Every key except `skip_bots` accepts a list (shorthand for
  `{ in: [...] }`) or `{ in: [...], not_in: [...] }` (no value in both). All
  specified keys must match; empty lists/mappings match all.
  `skip_bots` is `all` (default: ignore bots and Linewright), `self` (ignore
  Linewright only), or `none`.
- **`schedule`:** Starts on the first scheduled time after the entry is loaded.
  Missed schedules while stopped coalesce into a single run on startup.
- **`overlap`:** Events never interrupt an active run. `queue` holds at most
  one waiting event per entry and item (newer events replace the queued one);
  `skip` drops the event.
- **`limit`:** Counts runs started by the entry on an item since the last human
  (non-bot, non-Linewright) event on that item. When reached, Linewright stops
  starting runs from that entry, adds `ready-for-human`, and comments once
  until a person acts on the item. Keyed by `event`, `filter`, `schedule`, and
  `then`.

## `stages`

Maps unique stage IDs (across the entire pipeline, including nested groups) to
either an **agent stage** or a **group**. Outside a `loop` group, `then`
transitions must be acyclic.

| Key | Stage kind | Type | Required | Description |
| --- | --- | --- | --- | --- |
| `worker` | agent | string | yes | Worker ID from `workers`. |
| `prompt` | agent | string | yes | Prompt template path relative to `.linewright/` ([Prompts](#prompts)). |
| `result` | agent | string | yes | JSON Schema path relative to `.linewright/` ([Result schemas](#result-schemas)). |
| `can` | agent | mapping | no | Permitted outputs and their settings ([Outputs](#outputs)). If omitted, `outputs` is forbidden in results. |
| `start` | group | string | yes | Direct child stage where the run enters the group. |
| `stages` | group | mapping | yes | Direct child stages (agent stages or nested groups). |
| `loop` | group | integer ≥ 1 | no | Max rounds per entry into the group; exceeding it fails the run. |
| `next` | all | mapping | yes | Maps every allowed outcome to `{}` (end run / exit group) or `{ then: <stage_id> }` (`then: end` is equivalent to `{}`). |

- **`can` reachability:** Validation rejects outputs unreachable from an `on`
  entry's run context (for example, `add_comment` with default `target:
  triggering` reachable from `cron_fired`).
- **Group transitions:** Inside a group, `then` may target only sibling stages
  or `end`. Outside a group, `then` must target the group itself, never its
  children. At least one child outcome must exit the group; exiting outcomes
  define the group's allowed outcomes in its own `next`.
- **Loops:** Round 1 starts on entry; each transition back to `start`
  increments the round. Re-entering the loop from outside resets the count.

```yaml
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
        done: { then: checks }
        gave-up: {}
    checks:
      worker: review
      prompt: prompts/checks.md
      result: results/checks.schema.json
      next:
        passed: {}
        failed: { then: fix-ci }
  next:
    passed: { then: ready }
    gave-up: {}
```

## Prompts

UTF-8 templates supporting three placeholders (any other `{{...}}` fails
validation):

| Placeholder | Value |
| --- | --- |
| `{{facts}}` | Repository (`OWNER/NAME`), default branch, and attachments directory instructions. |
| `{{item}}` | Current run items as JSON ([`item.schema.json`](../crates/linewright-core/store/item.schema.json)). |
| `{{event}}` | Triggering event as JSON ([`event.schema.json`](../crates/linewright-core/store/event.schema.json)). |

Linewright appends the stage's effective result schema to the prompt and
requires the agent's final message to be a standalone JSON object (no prose or
code fences). Invalid results are returned up to
[`result-retries`](settings.md#the-settings) times.

## Result schemas

Single-file JSON Schema (draft-07) defining an `object` or `oneOf` of objects:

- **`outcome`:** Required in every shape and constrained to a string `const` or
  `enum` (disjoint across `oneOf` shapes). These define the stage's outcomes.
- **`outputs`:** Must not be defined in the schema; Linewright injects it from
  `can` (or forbids it when `can` is omitted).
- **`$ref`:** Must be local (`#...`). Additional custom keys are allowed and
  stored with the stage record.

## Events

Supported `on[*].event` values. Every `{{event}}` object includes
`"event": "<name>"` plus the fields in the last column.

| Event | Occurs when | Supported filter keys | Run item | Extra `{{event}}` fields |
| --- | --- | --- | --- | --- |
| `issue_created` | Issue opened | `labels`, `assignees`, `authors`, `keywords`, `states`, `skip_bots` | issue | `actor` |
| `issue_labeled` | Label added to issue | `labels`, `assignees`, `authors`, `states`, `skip_bots` | issue | `label`, `actor` |
| `issue_assigned` | Account assigned to issue | `labels`, `assignees`, `authors`, `states`, `skip_bots` | issue | `actor` |
| `issue_commented` | Comment posted on issue | `labels`, `authors`, `keywords`, `states`, `skip_bots` | issue | `actor` |
| `issue_mentioned` | Issue or comment mentions account/team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | issue | `actor` |
| `issue_closed` | Issue closed | `labels`, `assignees`, `authors`, `states`, `skip_bots` | issue | `actor` |
| `pull_request_opened` | Pull request opened | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `keywords`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_ready` | Draft PR marked ready | same as `pull_request_opened` | PR | `actor` |
| `pull_request_reopened` | Closed PR reopened | same as `pull_request_opened` | PR | `actor` |
| `pull_request_synchronized` | Commits pushed to PR branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_labeled` | Label added to PR | same as `pull_request_synchronized` | PR | `label`, `actor` |
| `pull_request_closed` | PR closed without merging | same as `pull_request_synchronized` | PR | `actor` |
| `pull_request_merged` | PR merged | same as `pull_request_synchronized` | PR | `actor` |
| `pull_request_enqueued` | PR enters merge queue | same as `pull_request_synchronized` | PR | `actor` |
| `pull_request_dequeued` | PR leaves merge queue unmerged | same as `pull_request_synchronized` | PR | `actor` |
| `pull_request_assigned` | Account assigned to PR | `labels`, `assignees`, `authors`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_commented` | Top-level comment posted on PR | `labels`, `authors`, `keywords`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_mentioned` | PR text, comment, or review mentions account/team | `mentioned`, `labels`, `authors`, `keywords`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_review_requested` | Review requested from account/team | `reviewers`, `reviewer_teams`, `authors`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_review_submitted` | PR review submitted | `mentioned`, `labels`, `review_states`, `authors`, `keywords`, `states`, `skip_bots` | PR | `actor` |
| `pull_request_conflicted` | PR conflicts with base branch | `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | PR | none |
| `pull_request_checks_completed` | Checks on PR head commit settle | `conclusions`, `base_branches`, `pr_numbers`, `paths`, `assignees`, `authors`, `labels`, `states` | PR | `commit`, `conclusion` (`success` \| `failure`), `failed_checks` (`name`, optional `description`, `url`, `job`, `log`) |
| `push` | Commits pushed to a branch | `branches`, `paths`, `skip_bots` | none | `branch`, `commit`, `actor` |
| `check_suite_completed` | Check suite finishes | `conclusions`, `branches`, `labels`, `authors`, `skip_bots` | linked PR, if unique | `conclusion`, `commit`, `branch` (optional), `actor` |
| `workflow_run_completed` | Workflow run attempt finishes | `conclusions`, `branches`, `workflows`, `labels`, `authors`, `skip_bots` | linked PR, if unique | `workflow`, `attempt`, `conclusion`, `commit`, `url`, `branch` (optional), `actor` |
| `commit_status` | Commit receives `success`/`failure`/`error` status | `states`, `contexts`, `skip_bots` | none | `state`, `context`, `commit`, `actor` |
| `cron_fired` | `schedule` comes due | none | none | `schedule`, `time` |

- **Check suites & workflow runs:** Linked PR is the run item only when GitHub
  links a unique PR (otherwise `labels`/`authors` never match). Fork workflow
  runs omit `branch`.
- **`pull_request_conflicted`:** Fires at most once per `(head, base)` commit
  pair; queued events drop if the PR head changes.
- **`pull_request_checks_completed`:** Fires when at least one check has
  reported, none is running, all required checks on the base branch have
  reported, and no Actions workflow run on the commit is unfinished or awaiting
  approval. Counts latest check runs and commit statuses (same-named checks
  from different workflows, triggers, or apps count separately). Fires once per
  head commit (again only if conclusion changes); queued events drop if head
  changes. `failed_checks` is sorted by `name`, with a 100-line `log` excerpt
  for failed Actions jobs when readable.

## Filter keys

| Filter key | Value type | Matches |
| --- | --- | --- |
| `labels` | label names | Labels on item (`in` on `*_labeled` matches the added label; `not_in` checks all labels). |
| `assignees` | GitHub logins | Current assignees. |
| `authors` | GitHub logins | Item opener. |
| `mentioned` | logins or `ORG/TEAM` | Accounts/teams mentioned in newly posted text. |
| `reviewers` | GitHub logins | Requested reviewer. |
| `reviewer_teams` | team slugs | Requested reviewer team. |
| `keywords` | strings | Case-insensitive substring in newly posted text. |
| `review_states` | `approved` \| `changes_requested` \| `commented` | Submitted review state (thread replies count as `commented`). |
| `base_branches` | branch names | PR base branch. |
| `branches` | branch names | Pushed branch, or check suite / workflow run head branch. |
| `paths` | path globs | Any file modified by the PR or push. |
| `pr_numbers` | positive integers | PR number. |
| `workflows` | workflow names | Workflow name. |
| `conclusions` | `success` \| `failure` (`pull_request_checks_completed`); GitHub conclusions (others) | Check/suite/workflow conclusion. |
| `states` | `success` \| `failure` \| `error` (`commit_status`, case-insensitive); `open` \| `closed` (others) | Status state or item state after the event. |
| `contexts` | strings | Commit status context (case-insensitive). |
| `skip_bots` | `all` \| `self` \| `none` | Bot/self actor filter. |

- **Newly posted text (`keywords`, `mentioned`):** Inspects opened title/body,
  new comment body, or submitted review + inline comments (not edits).
- **Path globs (`paths`):** Case-sensitive full repo-relative paths; only `**`
  (as a full segment) matches `/`. Leading `/`, trailing `/`, and leading `!`
  are invalid (use `not_in` to exclude). Supports `*`, `**`, `?`, `[abc]`,
  `[a-z]`, `[!abc]`, `{a,b}`, and `\c`.

## Outputs

Writes an agent may request in a stage result's `outputs` array when permitted
by `can`. Matches
[`outputs.schema.json`](../crates/linewright-core/store/outputs.schema.json).

### Execution, dependencies, and common fields

Outputs run sequentially in earliest-ready list order. An output depends on its
`depends-on` IDs and on the `create_issue` of any `temporary_id` it references;
if a dependency fails or is skipped, dependents are skipped. Dependency cycles
are rejected before execution. `submit_pull_request_review` and
`create_pull_request_review_comment` outputs for the same PR execute atomically
at the review's position (or as a trailing `COMMENT` review if no submit output
is present).

Every output object accepts:

| Field | Type | Required | Description |
| --- | --- | --- | --- |
| `type` | string | yes | Output name. |
| `output_id` | string | no | Result-local ID referenced by `depends-on`. |
| `depends-on` | string or list of strings | no | `output_id` values that must succeed first. |

- **Positive integers:** JSON integers `>= 1` (never strings).
- **`temporary_id`:** `^lw_[A-Za-z0-9]{3,8}$` assigned by `create_issue`;
  usable anywhere an issue number/`temporary_id` is accepted, and `#lw_ID` in
  Markdown bodies rewrites to `#<number>`.
- **Target fields:** Explicit `issue_number`, `item_number`, and
  `pull_request_number` fields are honored only when `target` is `"*"`.

### Issue outputs

Fields marked `*` are required. `int` means positive integer; `id` means
positive integer or `temporary_id`.

| Output | Fields | `can` settings (default `max`) |
| --- | --- | --- |
| `create_issue` | `title`* (str), `body`* (str), `labels` (str \| list), `fields` (list of `{name, value}`), `blocked_by` (`id` \| list), `temporary_id` (str) | `max` (`1`), `title-prefix`, `labels`, `assignees`, `allowed-labels` |
| `update_issue` | `status` (`open` \| `closed`), `title` (str), `body` (str), `issue_number` (`id`), `operation` (`replace` \| `append` \| `prepend` \| `replace-island`), `labels` (list), `assignees` (list), `milestone` (`int` \| `null`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `title`, `body`, `status`, `operation` |
| `close_issue` | `body`* (str), `issue_number` (`id`), `duplicate_of` (`int`), `state_reason` (`completed` \| `not_planned` \| `duplicate`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `allow-body`, `state-reason` |
| `link_sub_issue` | `parent_issue_number`* (`id`), `sub_issue_number`* (`id`) | `max` (`1`), `target`, `parent-required-labels`, `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix` |
| `assign_milestone` | `issue_number`* (`id`), `milestone_number` (`int`), `milestone_title` (str) — specify one milestone field | `max` (`1`), `target`, `required-labels`, `required-title-prefix` |
| `set_issue_type` | `issue_type`* (str, `""` clears), `issue_number` (`id`) | `max` (`5`), `target`, `required-labels`, `required-title-prefix`, `allowed` |
| `set_issue_status` | `status`* (str), `issue_number` (`id`), `duplicate_of` (`int`) | `max` (`5`), `target`, `required-labels`, `required-title-prefix`, `allowed`, `allow-close`, `allow-reopen` |
| `set_issue_field` | `value`* (str), `issue_number` (`id`), `field_name` (str), `field_node_id` (str) — specify one field identifier (`field_name` required when `allowed-fields` is set) | `max` (`5`), `target`, `required-labels`, `required-title-prefix`, `allowed-fields` |

- `create_issue` records a warning if `blocked_by` links fail after creation.
- `set_issue_type` returns unrecognized types to the session with valid types.
- `set_issue_status` rejects closing/reopening unless
  `allow-close`/`allow-reopen` is `true` (and skips if the issue changed state
  after validation).

### Issue and pull request outputs

| Output | Fields | `can` settings (default `max`) |
| --- | --- | --- |
| `add_comment` | `body`* (str), `item_number` (`id`), `comment_id` (num \| str, edits in place when `target: "*"` and allowed) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `allows-comment-ids` |
| `hide_comment` | `comment_id`* (str), `reason` (`SPAM` \| `ABUSE` \| `OFF_TOPIC` \| `OUTDATED` \| `RESOLVED` \| `LOW_QUALITY`, default `SPAM`) | `max` (`5`), `target`, `allowed-reasons` |
| `add_labels` | `labels`* (list), `item_number` (`id`) | `max` (`5`), `target`, `required-labels`, `required-title-prefix`, `allowed`, `blocked`, `max-labels`, `create-if-missing` |
| `remove_labels` | `labels`* (list), `item_number` (`id`) | `max` (`5`), `target`, `required-labels`, `required-title-prefix`, `allowed`, `blocked` |
| `assign_to_user` | `issue_number`* (`int`), `assignees` (list), `assignee` (str) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `allowed`, `blocked` |
| `unassign_from_user` | `issue_number` (`id`), `assignees` (list), `assignee` (str) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `allowed`, `blocked` |

### Pull request and review outputs

| Output | Fields | `can` settings (default `max`) |
| --- | --- | --- |
| `create_pull_request` | `title`* (str), `body`* (str), `labels` (list) | `max` (`1`), `title-prefix`, `labels`, `draft`, `reviewers`, `auto-close-issue`, `if-no-changes` |
| `push_to_pull_request_branch` | `pull_request_number` (`int`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `required-author`, `if-no-changes` |
| `update_pull_request` | `title` (str), `body` (str), `operation` (`replace` \| `append` \| `prepend` \| `replace-island`), `update_branch` (bool), `pull_request_number` (`int`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `required-author`, `title`, `body`, `operation`, `update-branch` |
| `mark_pull_request_as_ready_for_review` | `reason`* (str, posted as comment), `pull_request_number` (`int`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix` |
| `close_pull_request` | `body`* (str), `pull_request_number` (`int`) | `max` (`10`), `target`, `required-labels`, `required-title-prefix`, `allow-body`, `comment` |
| `merge_pull_request` | `pull_request_number` (`int`), `merge_method` (`merge` \| `squash` \| `rebase`, default `merge`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `allowed-base-branches`*, `allowed-branches`, `required-checks`, `required-approvers` |
| `add_reviewer` | `reviewers` (list), `team_reviewers` (list), `pull_request_number` (`int`) | `max` (`3`), `target`, `required-labels`, `required-title-prefix`, `allowed-reviewers`, `allowed-team-reviewers` |
| `create_pull_request_review_comment` | `path`* (str), `line`* (`int`), `body`* (str), `pull_request_number` (`int`), `start_line` (`int`), `side` (`LEFT` \| `RIGHT`) | `max` (`10`), `target`, `required-labels`, `required-title-prefix`, `side` |
| `submit_pull_request_review` | `body` (str, required for `REQUEST_CHANGES`), `event` (`APPROVE` \| `REQUEST_CHANGES` \| `COMMENT`, default `COMMENT`), `pull_request_number` (`int`) | `max` (`1`), `target`, `required-labels`, `required-title-prefix`, `allowed-events` |
| `reply_to_pull_request_review_comment` | `comment_id`* (num \| str), `body`* (str), `pull_request_number` (`int`) | `max` (`10`), `target`, `required-labels`, `required-title-prefix` |
| `resolve_pull_request_review_thread` | `thread_id`* (str) | `max` (`10`), `target`, `required-labels`, `required-title-prefix` |

- **Push protection (`create_pull_request`, `push_to_pull_request_branch`):**
  Refuses any push that would overwrite commits pushed by someone else since
  the run's last push and returns the result to the session.
- **`merge_pull_request`:** Merges the checked head commit (already-merged PRs
  succeed; disallowed `merge_method` fails). Skips if the PR is a draft,
  conflicts, has requested changes, has unresolved threads, fails `can`
  settings, or GitHub disallows merging. When skipped for PR/GitHub blockers
  (not `can` settings, and not while checks are still settling), Linewright
  adds `ready-for-human` and comments with the reasons (deduplicated per head
  commit and reason set).
- **`resolve_pull_request_review_thread`:** Unknown thread IDs return the
  result to the session.

## Output settings

Settings under `stages.<stage_id>.can.<output>`. Skipping an output does not
fail the run.

| Setting | Type | Default | Description |
| --- | --- | --- | --- |
| `max` | positive integer | per output | Max occurrences per result (for `add_reviewer`/`assign_to_user`, max total assignments). |
| `target` | `triggering` \| `"*"` \| positive integer | `triggering` | Target item (`triggering` = run's item/PR; `"*"` = agent-specified; or fixed number). |
| `required-labels` | list of strings | `[]` | Labels the target must have; skips if any is missing. |
| `required-title-prefix` | string | none | Required target title prefix; skips if mismatched. |
| `parent-required-labels`, `parent-title-prefix`, `sub-required-labels`, `sub-title-prefix` | list / string | none | Same checks on parent/sub-issue in `link_sub_issue`. |
| `required-author` | string | none | Required PR opener login; skips if mismatched. |
| `allows-comment-ids` | list of strings | `[]` | Comment IDs editable via `add_comment` when `target: "*"`. |
| `allowed`, `blocked` | list of name globs | allow all | Permitted/forbidden names (`blocked` wins). |
| `max-labels` | positive integer | `10` | Max labels per `add_labels` output. |
| `create-if-missing` | boolean | `false` | Create missing repo labels before adding. |
| `title-prefix` | string | none | Prefix prepended to created item's title. |
| `labels` | list of strings | `[]` | Fixed labels added on creation alongside agent labels. |
| `assignees` | list of strings | `[]` | Logins assigned to created issues. |
| `allowed-labels` | list of strings | any | Labels the agent may specify on `create_issue`. |
| `title`, `body`, `status` | boolean | `false` (`update_issue`); `true` (`update_pull_request`, no `status`) | Whether the agent may modify that field. |
| `operation` | `replace` \| `append` \| `prepend` \| `replace-island` | `append` (`update_issue`); `replace` (`update_pull_request`) | Default body modification mode (`replace-island` updates only its own prior region). |
| `update-branch` | boolean | `false` | Merge base branch into PR branch before other updates. |
| `allow-body` | boolean | `true` | Post the agent's `body` as the closing comment. |
| `comment` | string | none | Fallback closing comment when `body` is omitted or `allow-body` is `false`. |
| `state-reason` | `completed` \| `not_planned` \| `duplicate` | `completed` | Default `close_issue` reason. |
| `allow-close`, `allow-reopen` | boolean | `false` | Permit `set_issue_status` to close an open issue or reopen a closed one. |
| `allowed-fields` | list of strings | any | Custom issue field names allowed on `set_issue_field`. |
| `allowed-reasons` | list of reasons | all | Permitted `hide_comment` reasons. |
| `draft` | boolean | `true` | Open new PRs as drafts. |
| `reviewers` | list of strings | `[]` | Logins requested for review on new PRs. |
| `auto-close-issue` | boolean | `true` | Append `Fixes #N` when the run's item is issue `#N`. |
| `if-no-changes` | `warn` \| `error` \| `ignore` | `warn` | Behavior when the run branch has no new commits to push. |
| `allowed-base-branches` | list of branch globs | none (required on `merge_pull_request`) | Allowed merge base branches. |
| `allowed-branches` | list of branch globs | any | Allowed merge head branches. |
| `required-checks` | list of strings | `[]` | Additional check names that must pass on head commit (counted as in `pull_request_checks_completed`). |
| `required-approvers` | list of strings | `[]` | Logins of which at least one must approve head commit. |
| `allowed-reviewers`, `allowed-team-reviewers` | list of strings | any | Allowed user logins and team slugs for `add_reviewer`. |
| `side` | `LEFT` \| `RIGHT` | `RIGHT` | Default diff side for `create_pull_request_review_comment`. |
| `allowed-events` | list of verdicts | all | Permitted `submit_pull_request_review` events. |

- **Name globs (`allowed`, `blocked`):** Case-insensitive full match; `*`
  matches any characters (including `/`), all other characters match literally.
- **Branch globs (`allowed-base-branches`, `allowed-branches`):** Same syntax
  as [path globs](#filter-keys), except leading `/`, trailing `/`, and leading
  `!` match literally.

# Pipeline

Different repositories move work through different sequences of steps. One
project triages every new issue, another has a separate agent review every
change, and a third lets the agent that designs a change go on to build it. A
single pipeline file in the repository defines the events that start work, the
stages a run goes through and the transitions between stages.

For example, a maintainer wants a fresh agent to review every pull request
after implementation. They add a `review` stage to the pipeline file and route
the `implement` stage to `review` once the pull request is open. The pipeline
change is a pull request to that single file, and Linewright adopts the updated
pipeline as soon as it merges.

## User Stories

1. As a maintainer, I want to define the stages my repository's work goes
   through and the transitions between them, so that Linewright matches how my
   project works.
2. As a maintainer, I want two stages to share an agent session, so that the
   second stage keeps the context the first stage gathered.
3. As a maintainer, I want each agent to report its conclusion while the
   pipeline decides which stage follows, so that I can reorder stages without
   editing agent prompts.
4. As an operator, I want Linewright to perform every store write itself from
   the outputs each stage allows, so that a pipeline can perform only the
   writes its file permits.
5. As an operator, I want Linewright to reject an invalid pipeline before any
   run uses it, so that pipeline errors never waste a run.
6. As an operator, I want every loop in a pipeline to have a round limit, so
   that no run repeats without end.
7. As an operator, I want runs to start on a schedule or when a CI workflow run
   completes, so that recurring work happens automatically.
8. As a maintainer, I want to group the stages that perform one unit of work,
   so that I can read and measure them as a single stage.
9. As a maintainer, I want a worker to keep its context across runs on the same
   item, so that a round of feedback does not start from scratch.
10. As an operator, I want to limit how many runs an `on` entry starts on one
    item without a person acting, so that no pull request goes back and forth
    between Linewright and its checks without end.

## Pipeline file

A repository defines its pipeline in `.linewright/pipeline.yaml` on its default
branch ([Linewright's files](repository.md#linewrights-files)), using the same
YAML rules as the operator's settings file
([Configuration](operation.md#configuration)).

- **Referenced files.** Every prompt and result schema referenced by the
  pipeline also lives under `.linewright/`. Each result schema is a single
  self-contained file: every `$ref` in it must point within that same file.
- **Top-level keys.** `workers` defines the workers by name
  ([Workers](#workers)), `on` lists the events that start runs
  ([Starting events](#starting-events)), and `stages` defines the stages by
  name ([Stages](#stages)). Any other top-level key is an error.
- **Validation before use.** Linewright validates the pipeline together with
  every prompt and result schema it references before using it
  ([Pipeline validation](#pipeline-validation)).

## Workers

A worker is a named agent definition that sets the session settings for its
sessions.

```yaml
workers:
  design:
    model: claude/opus
    effort: high
  implement: {}
```

- **Worker names.** Worker names follow the same rules as stage names
  ([Stages](#stages)).
- **Worker settings.** Each worker maps to a set of session settings
  ([Session settings](operation.md#session-settings)).
- **Stage references.** Every worker referenced by a stage must appear in
  `workers`, and every worker in `workers` must be referenced by at least one
  stage.
- **One session per run.** Within a single run, a worker uses one session. The
  first stage in the run that references the worker starts that session, and
  every later stage in the run that references the same worker continues in it.
- **Sessions across runs.**
  [Session continuation](runs.md#session-continuation) specifies how a worker's
  session relates to that worker's sessions in earlier runs.

## Stages

A stage is a named step in a run. Every stage has one of two kinds.

| Kind | Behavior | Keys |
| --- | --- | --- |
| Agent stage | Runs a turn in a worker's session using the stage's prompt and ends with a structured result | `worker`, `prompt`, `result`, `can`, `next` |
| Group | Runs a nested set of stages as a single stage | `start`, `stages`, `loop`, `next` |

- **Stage names.** A stage name consists of lowercase letters and digits in one
  or more groups joined by a single `-`, such as `fix-ci`, up to 32 characters.
  Stage names must be unique across the entire pipeline, and `end` cannot be
  used as a stage name.
- **`worker`.** `worker` specifies the worker that runs this stage
  ([Workers](#workers)).
- **`prompt`.** `prompt` specifies the path under `.linewright/` to the prompt
  file Linewright sends to the session for this stage
  ([Contract](runs.md#contract)).
- **`result`.** `result` specifies the path under `.linewright/` to the JSON
  Schema file that the stage's result must match ([Results](#results)).
- **`can`.** `can` specifies the outputs the stage's agent may request
  ([Permitted outputs](#permitted-outputs)). If `can` is omitted, the agent
  cannot request any outputs.
- **`next`.** `next` maps each outcome of the stage to the transition that
  follows it ([Stage transitions](#stage-transitions)).

## Results

An agent stage ends with a result: a JSON object that matches the stage's
result schema ([Contract](runs.md#contract)).

- **Result schema.** A stage's result schema is a draft-07 JSON Schema
  describing either an object or several object shapes under `oneOf`.
- **Outcomes.** Every shape must require `outcome` and constrain its value to a
  `const` string or an `enum` of strings. Those values are the stage's allowed
  outcomes, and no outcome value may appear in more than one shape.
- **`outputs`.** The `outputs` key contains the store writes requested by the
  agent as a list of objects, each with an output name in `type` along with
  that output's fields. A result that omits `outputs` requests no writes. The
  stage's own result schema file must not define `outputs`; Linewright
  generates `outputs` from the stage's `can` mapping and adds it to every
  shape. When `can` allows no outputs, Linewright sets `outputs` to the schema
  `false` on every shape so that any result containing `outputs` fails schema
  validation.
- **Generated output shapes.** Linewright generates one list-entry shape for
  each output listed in `can`, using the fields defined in
  [`store/outputs.schema.json`](store/outputs.schema.json) as constrained by
  that output's configured settings ([Outputs](store.md#outputs)). Linewright
  copies every referenced definition from `store/outputs.schema.json` into the
  effective result schema and points those shapes' `$ref` values to the copied
  definitions.
- **Runtime output checks.** Beyond JSON Schema validation, Linewright checks
  `max` limits, duplicate `output_id` or `temporary_id` values across outputs,
  `depends-on` values that reference no output's `output_id`, `temporary_id`
  references that match no `create_issue` output, and dependency cycles among
  outputs ([Contract](runs.md#contract)).
- **Additional keys.** A result may include keys other than `outcome` and
  `outputs`. Linewright records those keys with the result and does not
  interpret them.

## Stage transitions

`next` maps each outcome of a stage to the transition that follows it, using
`then` to specify the next stage.

```yaml
stages:
  design:
    worker: design
    prompt: prompts/design.md
    result: results/design.schema.json
    can:
      add_comment: {}
      add_labels: { allowed: [ready-for-human] }
    next:
      designed:
        then: implement
      nothing-to-build: {}
      # ... and an entry for each other outcome of the schema
```

- **Exhaustive outcomes.** `next` must contain an entry for every outcome
  allowed by the stage's schema, and no other entries.
- **`then`.** `then` specifies the stage that follows once Linewright has
  applied the result's outputs ([Outputs](store.md#outputs)). Setting
  `then: end` or omitting `then` ends the run, or ends the enclosing group when
  the stage is inside a group.
- **Acyclic transitions.** Outside a loop, no path of `then` transitions may
  lead from a stage back to itself.

## Permitted outputs

`can` maps each output the stage's agent may request to that output's settings.
The agent requests writes in its result, and Linewright applies them.
[Outputs](store.md#outputs) defines every output along with its fields and
settings.

```yaml
can:
  create_pull_request: { draft: true, if-no-changes: error }
  create_issue: { max: 5, labels: [ready-for-human] }
  add_comment: {}
```

- **Default settings.** An empty mapping (`{}`) uses the default value of each
  setting ([Settings](store.md#settings)).

## Starting events

`on` is an ordered list of entries that match store events to the stage where a
new run starts.

```yaml
on:
  - event: issue_labeled
    filter:
      labels: { in: [ready-for-agent], not_in: ["linewright:designed"] }
    then: design
  - event: pull_request_review_submitted
    filter:
      authors: [linewright-bot]
      skip_bots: self
    then: shepherd
  - event: pull_request_checks_completed
    filter:
      authors: [linewright-bot]
    limit: 5
    then: shepherd
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    overlap: skip
    then: missing-regression-tests
```

- **`event`.** `event` specifies the event to match ([Events](store.md#events)).
- **`filter`.** `filter` restricts which occurrences of `event` match, using
  the filter keys supported by that event ([Events](store.md#events)). If
  `filter` is omitted, every occurrence of `event` matches.
- **`schedule`.** `schedule` is required for `cron_fired` and disallowed on all
  other events. It is a mapping with the single key `cron`, set to a five-field
  UTC cron expression. The entry starts its first run at the first scheduled
  time after Linewright first reads the entry.
- **`then`.** `then` is required on every entry and specifies the stage where
  the run starts, which may be any stage in the pipeline, inside a group or
  not. A run that starts at a stage inside one or more groups runs inside each
  of those groups from that stage onward.
- **`overlap`.** `overlap` controls what happens when another run already holds
  the item the new run would work on
  ([One run at a time](runs.md#one-run-at-a-time)): `queue` (default) or
  `skip`.
- **`limit`.** `limit` sets how many runs the entry may start on one item
  without a person acting on that item ([Entry limits](#entry-limits)), as a
  whole number of 1 or more. An entry without `limit` has no such limit.
- **First matching entry.** For each event occurrence, Linewright uses only the
  first entry in `on` whose `event` and `filter` match, ignoring any later
  entries.
- **Missed scheduled times.** If one or more scheduled times pass while
  Linewright is not running, that entry starts a single run when Linewright
  runs again, regardless of how many scheduled times passed.
- **Blocked issues.** No entry starts a run on an issue while an open issue
  blocks it. Instead, the event waits until the last blocking issue closes, at
  which point Linewright handles the event as if it had just occurred.

### Entry limits

Without a limit, an item can start runs without end. For example, a run pushes
a commit, the commit's checks fail, and the failed checks start the next run.
An entry's `limit` ends such a sequence and hands the item to a person.

- **Count.** For each item, Linewright counts the runs that the entry has
  started on the item since a person last acted on the item. A started run
  counts whatever its outcome.
- **Person's action.** A person is any account other than a bot account and
  Linewright's own account. A person acts on an item by causing an issue or pull
  request event on that item ([Events](store.md#events)). Examples are a
  comment, a review, a label and a push to the pull request's branch. The event
  counts as a person's action whether or not an `on` entry matches it.
- **Reaching the limit.** Linewright checks the limit when an event is about
  to start a run through the entry, which for a waiting event
  ([One run at a time](runs.md#one-run-at-a-time)) is when its wait ends. If
  the item's count has reached `limit`, Linewright starts no run. It adds
  the `ready-for-human` label to the item and comments on the item: "Linewright
  started RUNS on this ITEM from `EVENT`, which is the pipeline's limit. It
  starts no more runs from `EVENT` until a person acts on the ITEM, such as by
  commenting." `RUNS` is the entry's `limit` followed by " runs", or "1 run"
  when the limit is 1. `ITEM` is "issue" or "pull request", and `EVENT` is the
  entry's event.
- **Later events.** While the count stays at the limit, Linewright starts no
  run for any further event through the entry on that item, without commenting
  or adding the label again.
- **Events without an item.** A limit counts runs per item, so it never refuses
  an event that has no item, such as a workflow run with no linked pull
  request. `limit` is an error on `push`, `commit_status` and `cron_fired`,
  whose runs never have an item.

## Groups

A group is a stage that contains stages of its own. A run goes through the
stages inside a group as a single stage: the group ends with one outcome, and
`next` maps that outcome to the stage that follows.

```yaml
  build:
    start: implement
    stages:
      implement:
        worker: implement
        prompt: prompts/implement.md
        result: results/implement.schema.json
        next:
          done:
            then: review-rounds
          gave-up: {}
      review-rounds:
        loop: 3
        start: review
        stages:
          review:
            worker: review
            prompt: prompts/review.md
            result: results/review.schema.json
            next:
              approved: {}
              changes-wanted:
                then: revise
          revise:
            worker: implement
            prompt: prompts/revise.md
            result: results/implement.schema.json
            next:
              done:
                then: review
              gave-up: {}
        next:
          approved: {}
          gave-up: {}
    next:
      approved:
        then: open
      gave-up: {}
```

- **`start`.** `start` is required on every group and specifies which stage in
  `stages` a run starts at when entering the group from outside. If that stage
  is itself a group, the run enters the inner group at its `start` stage as
  well.
- **`stages`.** `stages` maps each direct child stage of the group from its
  name to its definition. A stage in `stages` may be of any kind.
- **Transition boundaries.** Under `then`, a stage in a group's `stages` may
  reference only another stage in the same `stages` or `end`. A stage outside
  the group may reference the group itself, never a stage inside it.
- **Group outcomes.** A group ends with the outcome of whichever stage in its
  `stages` ended it. Its allowed outcomes are all outcomes of stages in its
  `stages` that end the group. In the example above, `review-rounds` and
  `build` both have the allowed outcomes `approved` and `gave-up`.
- **Ending the group.** At least one outcome of a stage in `stages` must end
  the group.
- **`next`.** `next` follows the same rules as an agent stage's `next`
  ([Stage transitions](#stage-transitions)), using the group's allowed
  outcomes.

### Loops

A loop is a group with a `loop` key that runs its stages across one or more
rounds.

- **`loop`.** `loop` sets the maximum number of rounds the loop may run, as a
  whole number of 1 or more.
- **Rounds.** Round 1 begins when the run enters the loop, whether at `start`
  or directly at another stage inside the loop
  ([Starting events](#starting-events)). While the run remains in the loop,
  each transition to the loop's `start` stage begins the next round.
- **Round limit.** If a loop would start a round beyond what `loop` allows, the
  run fails ([Ending](runs.md#ending)).
- **Re-entering a loop.** Each time a run enters a loop from outside, its round
  count starts again at 1.

## Pipeline validation

Linewright rejects an invalid pipeline before any run uses it, so pipeline
errors never waste a run.

- **Static checks.** Linewright checks every rule in this area that can be
  verified from the files alone, such as confirming that every referenced file
  exists, every outcome has a `next` entry, and no non-loop transition path
  leads back to the same stage.
- **Incompatible starting events.** An entry in `on` leads to a stage when a
  path of transitions reaches that stage from the entry's `then`:
  - Whenever a path reaches a group, it enters the group at the group's
    `start`.
  - From any stage, the path follows each entry in `next` that specifies a
    stage under `then`.
  - When an entry in a stage's `next` ends an enclosing group (`end` or no
    `then`), the path follows that group's `next` entry for the same outcome,
    continuing to its `then` or ending the next enclosing group in the same
    way.

  Linewright rejects any output in a reachable stage when a run started by that
  `on` entry lacks what the output requires. Outputs with `target: triggering`
  write to the run's item or pull request, and `create_pull_request` writes to
  the run's branch. For example, Linewright rejects `add_comment` (with
  `target: triggering`) in a stage reachable from `cron_fired`, and rejects
  `create_pull_request` in a stage reachable from `pull_request_merged`.
- **Runtime pull request presence.** Static validation does not check whether a
  run has opened a pull request before reaching an output that needs one. If a
  run reaches that point without a pull request, the run fails
  ([Ending](runs.md#ending)).
- **Rejected pipelines.** Linewright handles an invalid pipeline on the default
  branch as specified under
  [Linewright's files](repository.md#linewrights-files).
- **`lw validate`.** `validate [DIR]` checks the files in `DIR` using the same
  rules as `serve`, letting repository CI reject an invalid pipeline before it
  merges. `DIR` defaults to `.linewright` in the current directory.
  `lw validate` requires neither `serve` nor network access.
- **Checks in `lw validate`.** `lw validate` checks `pipeline.yaml`, every file
  it references, `config.yaml` and each worker's settings. It does not check
  rules that depend on operator settings, such as which environment variables
  Linewright may pass to a session
  ([Session settings](operation.md#session-settings)).
- **`lw validate` output.** `lw validate` prints one "FILE: PROBLEM" line per
  error and exits with status 1. When it finds no errors, it prints nothing and
  exits with status 0.
- **`lw validate --help`.** `lw validate --help` prints "Check the pipeline in
  DIR as `serve` would.", followed by "Needs neither `serve` nor the network.
  Prints each problem with its file, and fails if it found any.", and for
  `DIR`, "The directory of Linewright's files."

### Pipeline errors

Every validation error is formatted as a single line, "FILE: PROBLEM", in
`lw validate`, `lw status`, `lw explain` and [Server](operation.md#server).

- **`FILE`.** `FILE` combines the checked directory with the file's path under
  `.linewright/`. `lw validate` uses the directory path it checks (default
  `.linewright`), producing lines such as
  ".linewright/pipeline.yaml: PROBLEM". `lw status`, `lw explain` and Server
  always display `.linewright` in code font.
- **Formatted lists.** Every name in a list appears in backticks, joined by
  ", " with " and " before the final item, such as "`a`, `b` and `c`".
- **Multiple errors per file.** A file with multiple errors produces one line
  per error. Linewright reports errors in a prompt or result schema file only
  once, even when multiple stages reference that file.
- **Errors in `pipeline.yaml`.** The tables below specify the errors for
  `pipeline.yaml`. Uppercase placeholders such as `NAME` or `OUTCOME` stand for
  the value in the file that caused the error. When multiple rows in a table
  match one value, Linewright reports the first matching row.

  | Invalid name | Error message |
  | --- | --- |
  | Not lowercase letters and digits in groups joined by a single `-` | "WHAT `TEXT` is not lowercase letters and digits in groups joined by a single `-`" |
  | Longer than 32 characters | "WHAT `TEXT` is longer than 32 characters" |
  | `end` used as a stage or worker name | "`end` is not a stage's name", "`end` is not a worker's name" |

  `WHAT` is "the stage's name", "the worker's name", "the stage `STAGE`'s
  worker", "the group `GROUP`'s `start`" or "PLACE's `then`", depending on where
  the name appears.

  `PLACE` identifies where a value appears:

  | `PLACE` | Location |
  | --- | --- |
  | "the worker `NAME`" | The worker in `workers` |
  | "the stage `NAME`" | The stage in `stages` or inside a group |
  | "the stage `NAME`'s outcome `OUTCOME`" | The outcome's entry in the stage's `next` |
  | "entry N of `on`" | The `N`th entry of `on` (1-indexed) |

  An error identifies a value by its key: "`KEY`" for a top-level pipeline key,
  "PLACE's `KEY`" for a key inside a `PLACE`, and "an entry of VALUE" for an
  element of a list.

  | Pipeline condition | Error message |
  | --- | --- |
  | `pipeline.yaml` is missing | "the file is not there" |
  | `pipeline.yaml` is invalid YAML | The YAML parser's error message |
  | Unknown top-level key | "`KEY` is not a key of a pipeline: its keys are `workers`, `on` and `stages`" |
  | Value is not a mapping where one is required | "VALUE is not a mapping" |
  | Value is not a scalar where one is required | "VALUE is not one value" |
  | Value is not a list where one is required | "VALUE is not a list" |
  | `PLACE` omits a required key | "PLACE has no `KEY`" |
  | `PLACE` includes an unsupported key | "PLACE has the key `KEY`: TAKES" |
  | `on` is not a list | "`on` is not a list of entries" |

  `TAKES` lists the keys accepted by `PLACE`:

  | `PLACE` | `TAKES` |
  | --- | --- |
  | Worker | "a worker's keys are the session settings, `model`, `effort`, `session-timeout`, `session-env` and `session-pass-env`" |
  | Agent stage | "an agent stage's keys are `worker`, `prompt`, `result`, `can` and `next`" |
  | Group | "a group's keys are `start`, `stages`, `loop` and `next`" |
  | Outcome entry in `next` | "what follows an outcome is `then`" |
  | Entry of `on` | "an entry's keys are `event`, `filter`, `schedule`, `overlap`, `limit` and `then`" |

  | Stage, worker or transition condition | Error message |
  | --- | --- |
  | Duplicate stage name | "two stages are named `NAME`" |
  | Worker not referenced by any stage | "no stage uses the worker `NAME`" |
  | Stage references a worker missing from `workers` | "the stage `NAME` uses the worker `WORKER`, which is not in `workers`" |
  | Invalid worker setting | "the worker `NAME`: ERROR", where `ERROR` is the setting's validation error ([Configuration](operation.md#configuration)) |
  | Prompt path does not exist as a file | "the stage `NAME` uses the prompt `PATH`, which is not a file under `.linewright/`" |
  | Result schema path does not exist as a file | "the stage `NAME` uses the result schema `PATH`, which is not a file under `.linewright/`" |
  | `next` omits an allowed outcome | "the stage `NAME`'s `next` has no entry for the outcome `OUTCOME`, which RESULT" |
  | `next` includes an outcome not allowed by the stage | "the stage `NAME`'s `next` has an entry for `OUTCOME`, which is not an outcome that RESULT" |
  | `can` references an unknown output | "the stage `NAME` can ask for `OUTPUT`, which is not an output" |
  | Output configured with an unsupported setting | "the stage `NAME` sets an unknown setting `SETTING` on `OUTPUT`: its settings are LIST" |
  | Output setting given an invalid value | "the stage `NAME` sets `OUTPUT`'s `SETTING` to `VALUE`: VALUES" |
  | `allowed-base-branches` or `allowed-branches` contains an invalid glob | "the stage `NAME` sets `merge_pull_request`'s `SETTING` to `PATTERN`, which is not a glob: ERROR" |
  | `allowed-base-branches` or `allowed-branches` places `**` adjacent to another character in a segment | "the stage `NAME` sets `merge_pull_request`'s `SETTING` to `PATTERN`, which is not a glob: `**` is a whole segment, as in `release/**`" |
  | `loop` is not a whole number of 1 or more | "the stage `NAME`'s `loop` is `X`, not a whole number of rounds, 1 or more" |
  | `start` is not a direct stage of the group | "the group `GROUP` starts with `STAGE`, which is not a stage of the group" |
  | No outcome ends the group | "the group `GROUP` has no outcome that ends it" |
  | `then` references a nonexistent stage | "FROM leads to `TO`, which is not a stage" |
  | `then` inside a group references a stage outside that group | "FROM leads to `TO`, which is not a stage of the group `GROUP`: a stage in a group must lead to a stage of the same group, or `end`" |
  | `then` outside a group references a stage inside that group | "FROM leads to `TO`, which is a stage of the group `GROUP`: a stage outside a group must lead to the group" |
  | Transition path returns to a stage outside a loop | "a path leads from the stage `NAME` back to it, by LIST: only a loop repeats stages", where `LIST` formats the stages along the path after the starting stage |

  For an agent stage, `RESULT` is "`PATH` allows", where `PATH` is the stage's
  result schema path. For a group, `RESULT` is "ends the group". `FROM` is "the
  stage `NAME`'s outcome `OUTCOME`" or "entry N of `on`". The two group-boundary
  rows do not apply to entries of `on`; in those rows, a stage belongs to a
  group only when defined directly in that group's `stages`. In the
  unsupported-setting row, `LIST` formats the output's accepted settings.
  `VALUES` describes the valid values for an output setting:

  | Setting | `VALUES` |
  | --- | --- |
  | `max`, `max-labels` | "it is a whole number, 1 or more" |
  | `target` | "it is `triggering`, `"*"` or an item's number" |
  | `draft`, `update-branch`, `auto-close-issue`, `create-if-missing`, `allow-body`, `allow-close`, `allow-reopen`, `title`, `body`, `status` | "it is `true` or `false`" |
  | `operation` | "it is `replace`, `append`, `prepend` or `replace-island`" |
  | `if-no-changes` | "it is `warn`, `error` or `ignore`" |
  | `state-reason` | "it is `completed`, `not_planned` or `duplicate`" |
  | `side` | "it is `LEFT` or `RIGHT`" |
  | `allowed-events` | "it is a list of `COMMENT`, `APPROVE` and `REQUEST_CHANGES`" |
  | `allowed-reasons` | "it is a list of `SPAM`, `ABUSE`, `OFF_TOPIC`, `OUTDATED`, `RESOLVED` and `LOW_QUALITY`" |
  | `title-prefix`, `required-title-prefix`, `parent-title-prefix`, `sub-title-prefix`, `required-author`, `comment` | "it is a text" |
  | Any other setting | "it is a list of texts" |

  Allowing `merge_pull_request` without `allowed-base-branches` produces "the
  stage `NAME` can ask for `merge_pull_request` without
  `allowed-base-branches`".

  For a filter key, `VALUES` is:

  | Filter key | `VALUES` |
  | --- | --- |
  | `review_states` | "a review's state is `approved`, `changes_requested` or `commented`" |
  | `conclusions` on `pull_request_checks_completed` | "a pull request's checks conclude `success` or `failure`" |
  | `states` on `commit_status` | "a status is `success`, `failure` or `error`" |
  | `states` on any other event | "an item's state is `open` or `closed`" |
  | `pr_numbers` | "a pull request's number is a whole number" |
  | Any other filter key | "it is a text" |

  | Condition on an entry of `on` | Error message |
  | --- | --- |
  | Missing `event` | "entry N of `on` has no `event`" |
  | Unknown event name | "entry N of `on` specifies the event `NAME`, which is not an event" |
  | Unsupported filter key for the event | "entry N of `on` has the filter key `KEY`, which `EVENT` does not accept: its keys are LIST" |
  | `filter` set on `cron_fired` | "entry N of `on` has a `filter`, which `cron_fired` does not accept" |
  | `schedule` contains a key other than `cron` | "entry N of `on`'s `schedule` has the key `KEY`: its key is `cron`" |
  | Matcher is neither a list nor a mapping of `in` / `not_in` | "entry N of `on`'s `KEY` is not a list, or a mapping with `in`, `not_in` or both" |
  | Same value appears in both `in` and `not_in` | "entry N of `on`'s `KEY` has `VALUE` in both `in` and `not_in`" |
  | Filter key contains an invalid value | "entry N of `on`'s `KEY` contains `VALUE`: VALUES" |
  | `paths` contains an invalid glob | "entry N of `on`'s `paths` contains `PATTERN`, which is not a glob: ERROR" |
  | `paths` value starts with `/` | "entry N of `on`'s `paths` contains `PATTERN`, which is not a glob: a glob starts at the root of the repository, without a leading `/`" |
  | `paths` value starts with `!` | "entry N of `on`'s `paths` contains `PATTERN`, which is not a glob: a glob has no negation; use `not_in`" |
  | `paths` value ends with `/` | "entry N of `on`'s `paths` contains `PATTERN`, which is not a glob: a glob matches files; end it with `/**` for every file below a directory" |
  | `paths` value places `**` adjacent to another character in a segment | "entry N of `on`'s `paths` contains `PATTERN`, which is not a glob: `**` is a whole segment, as in `docs/**/*.md`" |
  | `skip_bots` is not `all`, `self` or `none` | "entry N of `on`'s `skip_bots` is `VALUE`: it is `all`, `self` or `none`" |
  | `overlap` is not `queue` or `skip` | "entry N of `on`'s `overlap` is `VALUE`: it is `queue` or `skip`" |
  | `limit` is not a whole number of 1 or more | "entry N of `on`'s `limit` is `VALUE`, not a whole number of runs, 1 or more" |
  | `limit` set on `push`, `commit_status` or `cron_fired` | "entry N of `on` has a `limit`, which `EVENT` does not accept: a run that `EVENT` starts has no item" |
  | `cron_fired` entry omits `schedule` | "entry N of `on` is for `cron_fired`, and has no `schedule`" |
  | Non-`cron_fired` entry includes `schedule` | "entry N of `on` has a `schedule`, which only `cron_fired` accepts" |
  | `cron` is not a valid five-field cron expression | "entry N of `on`'s `cron` is `TEXT`, not a cron expression of five fields: ERROR" |
  | Leads to an output whose target requirement the event cannot satisfy | "the stage `NAME` can ask for `OUTPUT`, and entry N of `on` leads there: LACK" |

  `ERROR` is the underlying parser or validator message. `LACK` states what the
  output requires that the run lacks, where `STARTER` is "`EVENT`", the entry's
  event:

  | Required by the output | Run started by `STARTER` | `LACK` |
  | --- | --- | --- |
  | Item | Has no item | "a run that STARTER starts has no item" |
  | Branch | Has no branch | "a run that STARTER starts has no branch" |
  | Pull request | Has no pull request | "a run that STARTER starts has no pull request" |
  | Issue | Has no item | "a run that STARTER starts has no item" |
  | Issue | Has a pull request as its item | "the item of a run that STARTER starts is a pull request, not an issue" |

- **Prompt errors.** Errors in a prompt file are reported on that file: "uses
  the placeholder `{{NAME}}`: a prompt's placeholders are `{{facts}}`,
  `{{item}}` and `{{event}}`".
- **Result schema errors.** Errors in a result schema are reported on that
  schema file. If the file is not valid JSON or not a valid JSON Schema,
  Linewright reports only the first of those two errors. Otherwise, Linewright
  reports each `$ref` that violates one of the `$ref` rules (once per `$ref`),
  plus the first matching error from the object and `oneOf` rows. When neither
  of those two rows matches, Linewright reports each matching shape or outcome
  error once per distinct message. Linewright reports the `outputs` key error
  only when the schema has no other errors:

  | Schema condition | Error message |
  | --- | --- |
  | Not valid JSON | "is not JSON: ERROR" |
  | Not a valid JSON Schema | "is not a JSON Schema: ERROR" |
  | Root schema is not an object schema | "is not a JSON Schema of an object" |
  | `oneOf` is not a list of object shapes | "has a `oneOf` that is not a list of shapes" |
  | A shape does not require `outcome` | "has a shape that does not require `outcome`" |
  | A shape's `outcome` is neither a `const` nor an `enum` of strings | "has a shape whose `outcome` is neither a `const` nor an `enum` of strings" |
  | Two shapes share an outcome value | "has the outcome `OUTCOME` in two shapes" |
  | `$ref` does not start with `#` | "has the `$ref` `REFERENCE`, which points outside the schema's file" |
  | `$ref` target does not exist in the schema | "has the `$ref` `REFERENCE`, which points to no part of the schema" |
  | Schema defines `outputs` | "has the key `outputs`: Linewright defines it from the stage's `can`" |

- **Unreferenced files.** Any non-hidden file under `.linewright/` other than
  `pipeline.yaml`, `config.yaml`, or a prompt or result schema referenced by
  the pipeline produces "is not used by Linewright: the pipeline does not
  reference it".
- **`config.yaml` errors.** Validation errors for `config.yaml` are specified
  under [Repository settings file](operation.md#repository-settings-file).
- **Invalid stage results.** Runtime validation errors when an agent's result
  fails its result schema are specified under [Contract](runs.md#contract).

## Out of scope

- Pipeline stages written as custom code.
- Stages that pause a run until a store condition is met or a person replies;
  each change to an item is an event that can start a run.
- A setting that makes a worker's session start fresh instead of continuing its
  earlier session on the item.
- Passing output results directly between stages without reading from the
  store.
- Importing a group's stages from a separate file.

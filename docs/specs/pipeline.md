# Pipeline

The steps that work goes through differ from one repository to the next. One
project wants a step that triages every issue. Another project wants a second
agent to review each change. A third project wants the agent that designs a
change to go on and build that change. The pipeline is where the people who
run a factory say which steps their factory has. The pipeline is one file. The
file names the stages, what follows each stage, and what starts work.

For example, a maintainer wants an agent with a fresh view to review each
change. The maintainer adds a `review` stage to the pipeline. The maintainer
also makes the implement stage lead to the `review` stage once the pull
request is open. The change to the pipeline is a pull request to one file.
Linewright uses the changed pipeline once someone merges that pull request.

## User Stories

1. As a maintainer, I want to say which stages my repository's work goes
   through and what follows each stage, so that the factory works the way my
   project does.
2. As a maintainer, I want two stages to share one agent session, so that the
   second stage does not start without what the first stage learned.
3. As a maintainer, I want an agent to say what the agent concluded and the
   pipeline to say what follows, so that I can change the order of the work
   and keep the instructions of each agent as they are.
4. As an operator, I want Linewright to make every write to the store, from a
   fixed set of outputs that each stage may ask for, so that a pipeline does
   only what the pipeline's file allows.
5. As an operator, I want Linewright to refuse a pipeline with a mistake before
   the pipeline works on an item, so that a mistake costs no run.
6. As an operator, I want every repeat in a pipeline to have a limit, so that
   no run goes on without end.
7. As an operator, I want an agent to run on a schedule or when a workflow run
   completes, so that work that recurs happens without me.
8. As a maintainer, I want to group the stages that do one piece of work, so
   that I read and measure that piece of work as one stage.

## The pipeline file

A repository has one pipeline: the file `.linewright/pipeline.yaml` on the
repository's default branch
([Linewright's files](repository.md#linewrights-files)). The file is in the
same YAML as the operator's file ([Configuration](operation.md#configuration)).

- **What the pipeline names.** Each prompt and each result schema that the
  pipeline names is a file under `.linewright/` too. A result schema is one
  file: each `$ref` in the result schema points to a part of that file.
- **The pipeline's keys.** `workers` holds the workers by name
  ([Workers](#workers)). `on` is what starts a run
  ([What starts a run](#what-starts-a-run)). `stages` holds the stages by name
  ([Stages](#stages)). Any other key is an error.
- **A check before use.** Linewright checks a pipeline, with the prompts and
  result schemas that the pipeline names, before Linewright uses the pipeline
  ([Checking a pipeline](#checking-a-pipeline)).

## Workers

A worker is an agent as the pipeline configures the agent: the session
settings that the worker's sessions run with.

```yaml
workers:
  design:
    model: opus
    effort: high
  implement: {}
```

- **The worker's name.** A worker's name follows the same rules as a stage's
  name ([Stages](#stages)).
- **The worker's settings.** A worker's mapping holds session settings
  ([Session settings](operation.md#session-settings)).
- **Named by a stage.** Each worker that a stage names is in `workers`. At
  least one stage names each worker in `workers`.
- **One session in a run.** In one run, a worker has one session. The first
  stage of the run that names the worker starts the session. Each later stage
  that names the worker goes on in that session.

## Stages

A stage is one step of a run. A stage has a name, and the stage is one of
three kinds.

| Kind | What the stage does | The stage's keys |
| --- | --- | --- |
| an agent stage | a worker's session does the work that the stage's prompt gives, and the session ends with a result | `worker`, `prompt`, `result`, `can`, `next` |
| a wait | the run pauses until something happens in the store | `wait`, `deadline`, `next` |
| a group | the run executes the stages in the group as one stage | `start`, `stages`, `loop`, `next` |

- **A name.** A stage's name is lowercase letters and digits, in one or more
  parts joined by a single `-`, such as `fix-ci`. The name has at most 32
  characters. No other stage in the pipeline has the same name. `end` is not a
  stage's name.
- **`worker`.** The name of the stage's worker ([Workers](#workers)).
- **`prompt`.** The path, under `.linewright/`, of the prompt that Linewright
  sends the session for this stage ([Contract](runs.md#contract)).
- **`result`.** The path, under `.linewright/`, of the JSON Schema that the
  stage's result matches ([Results](#results)).
- **`can`.** The outputs that the stage's agent may ask for
  ([What an agent can have written](#what-an-agent-can-have-written)). Without
  `can`, the agent may ask for no output.
- **`next`.** What follows each outcome
  ([What follows a stage](#what-follows-a-stage)).

## Results

An agent stage ends with a result. The result is a JSON object that matches
the stage's result schema ([Contract](runs.md#contract)).

- **The result schema.** The result schema is a JSON Schema (draft-07) of an
  object, or of several shapes of object under `oneOf`.
- **The outcome.** Each shape requires the key `outcome`. Each shape gives the
  value of `outcome` as a `const`, or as an `enum`, of strings. These values
  are the stage's outcomes. No value is in two shapes.
- **`outputs`.** The key `outputs` holds the writes that the agent asks for.
  The value of `outputs` is a list of objects. Each object has the name of an
  output as the object's `type`, and the fields of that output. A result
  without the key `outputs` asks for no write. Linewright defines the key
  `outputs` from the stage's `can`, and adds the key to each shape. The
  stage's result schema does not have the key. Where `can` names no output,
  each shape gives `outputs` the schema `false`, so that a result with the key
  `outputs` does not match the result schema.
- **What `can` puts in the result schema.** One shape of list entry for each
  output that `can` names. The shape has the output's fields, as
  [`store/outputs.schema.json`](store/outputs.schema.json) defines the fields,
  and the output's settings limit the fields ([Outputs](store.md#outputs)).
  The result schema then holds each part of that file that those shapes point
  to. The `$ref`s of those shapes point to those parts in the result schema.
- **What only Linewright checks.** Linewright checks `max`, and an
  `output_id` or a `temporary_id` that two outputs share. Linewright checks a
  `depends-on` that names the `output_id` of no output. Linewright checks a
  `temporary_id` that an output names and that no `create_issue` has.
  Linewright also checks for outputs that depend on each other in a cycle
  ([Contract](runs.md#contract)).
- **Any other key.** A result can hold keys other than `outcome` and
  `outputs`. Linewright keeps those keys with the result, and does nothing
  more with those keys.

## What follows a stage

`next` maps each outcome to the stage that follows the outcome, under `then`.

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

- **Every outcome.** `next` has an entry for each outcome that the stage's
  schema allows, and no other entry.
- **`then`.** The stage that follows, after Linewright has made the outputs of
  the result ([Outputs](store.md#outputs)). `end`, or no `then`, ends the run.
  For a stage of a group, `end`, or no `then`, ends the group.
- **No way back.** Outside a loop, no path of `then` leads from a stage back to
  that stage.

## What an agent can have written

`can` maps the name of each output that the stage's agent may ask for to the
settings of that output. The outputs, with the fields and the settings of each
output, are under [Outputs](store.md#outputs). An agent asks for writes in the
agent's result, and Linewright makes those writes.

```yaml
can:
  create_pull_request: { draft: true, if-no-changes: error }
  create_issue: { max: 5, labels: [ready-for-human] }
  add_comment: {}
```

- **Settings.** `{}` takes the default of each setting
  ([Settings](store.md#settings)).

## What starts a run

`on` is a list of entries. Each entry names an event. Each entry also names,
under `then`, the stage that the run starts at.

```yaml
on:
  - event: issue_labeled
    filter:
      labels: { in: [ready-for-agent], not_in: ["linewright:designed"] }
    then: design
  - event: pull_request_review_submitted
    filter:
      authors: [linewright-bot]
      review_states: [changes_requested, commented]
      skip_bots: self
    then: rework
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    overlap: skip
    then: missing-regression-tests
```

- **`event`.** The name of one event ([Events](store.md#events)).
- **`filter`.** The entry's filter, with the keys that the entry's event takes
  ([Events](store.md#events)). Without `filter`, the entry is for every event
  with the name that `event` gives.
- **`schedule`.** For `cron_fired`, and for no other event: a mapping with the
  key `cron`. The value of `cron` is a cron expression of five fields, in UTC.
  The entry starts the entry's first run at the first time of the cron
  expression after Linewright first reads the entry.
- **`then`.** Every entry has a `then` that specifies the stage where the run
  starts. That stage can be any stage in the pipeline, inside a group or not. A
  run that starts at a stage inside one or more groups is in each of those
  groups from that stage on.
- **`overlap`.** What the entry does when another run holds the item of the
  run that the entry would start
  ([One run at a time](runs.md#one-run-at-a-time)): `queue`, the default, or
  `skip`.
- **The first that fits.** For each thing that happens, Linewright takes the
  first entry of `on` whose event and filter fit that thing, and Linewright
  takes no other entry.
- **A missed time.** Times of a schedule can pass while Linewright does not
  run. Then one run starts when Linewright runs again, however many times
  passed.
- **A blocked item.** No entry starts a run on an issue while an open issue
  blocks that issue. The event waits. When the last of the issues that block
  the issue closes, Linewright handles the event as if the event had just
  happened.

## Waits

A wait pauses the run until something happens in the store, or until the
wait's deadline.

- **`wait`.** What the run waits for. The value of `wait` also gives the
  wait's outcomes ([What a run can wait for](store.md#what-a-run-can-wait-for)).
- **`deadline`.** How long the wait lasts at most, as a duration. Every wait
  has a `deadline`. When the deadline passes, the run fails
  ([Ending](runs.md#ending)).
- **`next`.** As an agent stage's `next`, with the wait's outcomes.

## Groups

A group is a stage with stages of its own. A run executes the stages in the
group as one stage: the group ends with one outcome, and `next` maps that
outcome to the stage that follows.

```yaml
  implement:
    start: write
    stages:
      write:
        worker: implement
        prompt: prompts/implement.md
        result: results/implement.schema.json
        can:
          create_pull_request: { draft: true }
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
            worker: implement
            prompt: prompts/fix-ci.md
            result: results/pull-request.schema.json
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

- **`start`.** Every group has a `start` that specifies which stage in `stages`
  a run begins with when entering the group from outside. Where that stage is
  itself a group, the run enters that inner group at its `start` as well.
- **`stages`.** `stages` maps each stage directly in the group from its name to
  its definition. Each stage in `stages` can be of any kind.
- **Scope.** Under `then`, a stage in a group's `stages` can reference only
  another stage in the same `stages` or `end`. A stage outside the group can
  reference the group itself, not any stage inside the group.
- **The group's outcome.** A group ends with the outcome of whichever stage in
  its `stages` ended the group. A group's allowed outcomes are all outcomes of
  stages in its `stages` that end the group. In the example, the allowed
  outcomes of `fix-checks` are `passed` and `gave-up`, and `implement` has the
  same two outcomes.
- **At least one exit.** At least one outcome of a stage in `stages` must end
  the group.
- **`next`.** `next` follows the same rules as an agent stage's `next`
  ([What follows a stage](#what-follows-a-stage)), using the group's allowed
  outcomes.

### Loops

A loop is a group with `loop`. A loop runs its stages one round after another.

- **`loop`.** `loop` sets the maximum number of rounds the loop runs, as a
  whole number of 1 or more.
- **A round.** Round 1 starts when the run enters the loop, whether at `start`
  or at another stage inside the loop ([What starts a run](#what-starts-a-run)).
  While the run remains in the loop, each transition to the loop's `start`
  stage starts the next round.
- **Out of rounds.** When a loop would start one round more than `loop`
  allows, the run fails ([Ending](runs.md#ending)).
- **Re-entering a loop.** Each time a run enters a loop, the loop counts its
  rounds starting from 1.

## Checking a pipeline

Linewright refuses a pipeline with a mistake before any run uses the pipeline,
so that a mistake costs no run.

- **What Linewright checks.** Every rule of this area that the files alone can
  show. Examples are that each file that a stage names exists, that each
  outcome has an entry, and that no path leads back to a stage.
- **An output that the event rules out.** An entry of `on` leads to a stage
  when a path of transitions reaches that stage from the entry's `then`:
  - Whenever a path reaches a group, the path enters the group at the group's
    `start`.
  - From any stage, the path follows each entry in `next` that specifies a
    stage under `then`.
  - When an entry in a stage's `next` ends an enclosing group (`end` or no
    `then`), the path follows that group's `next` entry for the same outcome,
    continuing to its `then` or ending the next enclosing group in the same
    way.

  Sometimes an entry
  leads to a stage, and a run that the entry starts lacks what an output in
  the stage writes to. Then Linewright refuses that output. An output with
  `target` `triggering` writes to the run's item, or to the run's pull
  request. `create_pull_request` writes to the run's branch. Examples are
  `add_comment` in a stage that `cron_fired` leads to, and
  `create_pull_request` in a stage that `pull_request_merged` leads to.
- **What only a run shows.** Whether the run has opened a pull request by the
  time that an output or a wait needs a pull request. A run that has no pull
  request at that time fails ([Ending](runs.md#ending)).
- **A pipeline that Linewright refuses.** As under
  [Linewright's files](repository.md#linewrights-files).
- **`lw validate`.** `validate [DIR]` checks the files in DIR as `serve` would
  check the files. A repository's CI can then refuse a pipeline before someone
  merges the pipeline. By default, DIR is `.linewright` in the current
  directory. `lw validate` needs neither `serve` nor the network.
- **What `lw validate` checks.** The pipeline, the files that the pipeline
  names, `config.yaml` and the settings of each worker. `lw validate` does not
  check what depends on the operator's settings, such as which variables
  Linewright may give a session
  ([Session settings](operation.md#session-settings)).
- **What `lw validate` prints.** A line for each problem, as "FILE: PROBLEM".
  Then `lw validate` exits with status 1. Where `lw validate` finds no
  problem, `lw validate` prints nothing and exits with status 0.
- **The help of `lw validate`.** `lw validate --help` says: "Check the
  pipeline in DIR as `serve` would.", then "Needs neither `serve` nor the
  network. Prints each problem with its file, and fails if it found any.", and
  for DIR "The directory of Linewright's files."

### The problems of a pipeline

A problem is a line, "FILE: PROBLEM", wherever Linewright shows a problem: in
the output of `lw validate`, in the output of `lw status` and `lw explain`, and
on [Server](operation.md#server).

- **FILE.** The path of the file: the file's path under `.linewright/`, after
  the directory that holds the files. `lw validate` writes the directory that
  `lw validate` checks, by default `.linewright`. So a problem in the pipeline
  file is ".linewright/pipeline.yaml: PROBLEM". `lw status`, `lw explain` and
  Server always write `.linewright`, in code font.
- **A list in a problem.** Each name in a list is in backticks. ", " joins the
  names, and " and " comes before the last name, such as "`a`, `b` and `c`".
- **A file with more than one problem.** A file with more than one problem has
  a line for each problem. Linewright shows the problems of a prompt or a
  result schema once, even when more than one stage names the file.
- **The pipeline file.** The problems of the pipeline file are in the tables
  below. In each text, a word in capitals, such as NAME or OUTCOME, stands for
  the value in the file that the problem is about. Where a table gives more than
  one row for a value, the problem is the first row that fits.

  | A name that | The problem |
  | --- | --- |
  | is not lowercase letters and digits in groups joined by a single `-` | "WHAT `TEXT` is not lowercase letters and digits in groups joined by a single `-`" |
  | is longer than 32 characters | "WHAT `TEXT` is longer than 32 characters" |
  | is `end`, for a stage or a worker | "`end` is not a stage's name", "`end` is not a worker's name" |

  WHAT is "the stage's name", "the worker's name", "the stage `STAGE`'s worker",
  "the group `GROUP`'s `start`" or "PLACE's `then`", by where the name is.

  PLACE says where a value is. PLACE is one of these:

  | PLACE | Where |
  | --- | --- |
  | "the worker `NAME`" | the worker in `workers` |
  | "the stage `NAME`" | the stage, in `stages` or in a group |
  | "the stage `NAME`'s outcome `OUTCOME`" | the entry of the stage's `next` for the outcome |
  | "entry N of `on`" | the Nth entry of `on`, from 1 |

  A problem names a value by the value's key: as "`KEY`" for a key of the
  pipeline, and as "PLACE's `KEY`" for a key of a place. A problem names a value
  in a list as "an entry of VALUE".

  | The pipeline | The problem |
  | --- | --- |
  | has no `pipeline.yaml` | "the file is not there" |
  | has a `pipeline.yaml` that is not YAML as Linewright reads YAML | the parser's error, as the problem |
  | has a key that is not `workers`, `on` or `stages` | "`KEY` is not a key of a pipeline: its keys are `workers`, `on` and `stages`" |
  | has a value that should be a mapping | "VALUE is not a mapping" |
  | has a value that should be one value | "VALUE is not one value" |
  | has a value that should be a list | "VALUE is not a list" |
  | has a place without a key that the place needs | "PLACE has no `KEY`" |
  | has a place with a key that the place does not take | "PLACE has the key `KEY`: TAKES" |
  | has `on` that is not a list | "`on` is not a list of entries" |

  TAKES is the keys that the place takes:

  | PLACE | TAKES |
  | --- | --- |
  | a worker | "a worker's keys are the session settings, `model`, `effort`, `session-timeout`, `session-env` and `session-pass-env`" |
  | an agent stage | "an agent stage's keys are `worker`, `prompt`, `result`, `can` and `next`" |
  | a wait | "a wait's keys are `wait`, `deadline` and `next`" |
  | a group | "a group's keys are `start`, `stages`, `loop` and `next`" |
  | the entry of an outcome | "what follows an outcome is `then`" |
  | an entry of `on` | "an entry's keys are `event`, `filter`, `schedule`, `overlap` and `then`" |

  | The stage, the worker or the entry | The problem |
  | --- | --- |
  | two stages have one name | "two stages are named `NAME`" |
  | a worker that no stage names | "the worker `NAME` is named by no stage" |
  | a stage that names a worker that `workers` lacks | "the stage `NAME` names the worker `WORKER`, which is not in `workers`" |
  | a worker whose settings do not hold | "the worker `NAME`: ERROR", where ERROR is the error of the setting ([Configuration](operation.md#configuration)) |
  | a prompt that is not a file | "the stage `NAME` names the prompt `PATH`, which is not a file under `.linewright/`" |
  | a result schema that is not a file | "the stage `NAME` names the result schema `PATH`, which is not a file under `.linewright/`" |
  | an outcome of the schema that `next` lacks | "the stage `NAME`'s `next` has no entry for the outcome `OUTCOME`, which RESULT" |
  | an entry of `next` for no outcome of the schema | "the stage `NAME`'s `next` has an entry for `OUTCOME`, which is not an outcome that RESULT" |
  | a name in `can` that is no output | "the stage `NAME` can ask for `OUTPUT`, which is not an output" |
  | a setting that the output does not take | "the stage `NAME` gives `OUTPUT` the setting `SETTING`, which it does not take: its settings are LIST" |
  | a setting with a value that the setting does not take | "the stage `NAME` gives `OUTPUT`'s `SETTING` the value `VALUE`: VALUES" |
  | an `allowed-base-branches` or `allowed-branches` value that is no glob | "the stage `NAME` gives `merge_pull_request`'s `SETTING` the value `PATTERN`, which is not a glob: ERROR" |
  | an `allowed-base-branches` or `allowed-branches` value with `**` beside another character in a segment | "the stage `NAME` gives `merge_pull_request`'s `SETTING` the value `PATTERN`, which is not a glob: `**` is a whole segment, as in `release/**`" |
  | a wait for something other than `checks` or `merge-allowed` | "the stage `NAME` waits for `X`: a run can wait for `checks` or `merge-allowed`" |
  | a `deadline` that is no duration | "the stage `NAME`'s `deadline` is `X`, not a duration such as `6h`" |
  | a `loop` that is no whole number, 1 or more | "the stage `NAME`'s `loop` is `X`, not a whole number of rounds, 1 or more" |
  | a `start` that is no stage of the group | "the group `GROUP` starts with `STAGE`, which is not a stage of the group" |
  | a group that no outcome ends | "the group `GROUP` has no outcome that ends it" |
  | a `then` that references no stage in the pipeline | "FROM leads to `TO`, which is not a stage" |
  | a `then` of a stage in a group that references a stage outside that group | "FROM leads to `TO`, which is not a stage of the group `GROUP`: a stage of a group names a stage of the same group, or `end`" |
  | a `then` of a stage outside a group that references a stage inside that group | "FROM leads to `TO`, which is a stage of the group `GROUP`: a stage outside a group names the group" |
  | a path that leads back to a stage, outside a loop | "a path leads from the stage `NAME` back to it, by LIST: only a loop repeats stages", where LIST is the stages of the path, other than the first stage, as a list |

  For an agent stage, RESULT is "`PATH` allows", where PATH is the stage's
  result schema. For a wait, RESULT is "a wait for `WAIT` has". For a group,
  RESULT is "ends the group". FROM is "the stage `NAME`'s outcome `OUTCOME`" or
  "entry N of `on`". The two rows about a stage of a group do not apply to an
  entry of `on`. In these rows, a stage of a group is directly in the group's
  `stages`. LIST is the output's settings, as a list. VALUES says what values
  the setting takes:

  | Setting | VALUES |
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
  | any other | "it is a list of texts" |

  A stage that can ask for `merge_pull_request` without `allowed-base-branches`
  has the problem "the stage `NAME` can ask for `merge_pull_request` without
  `allowed-base-branches`".

  For a filter key, VALUES is:

  | Filter key | VALUES |
  | --- | --- |
  | `review_states` | "a review's state is `approved`, `changes_requested` or `commented`" |
  | `states`, on `commit_status` | "a status is `success`, `failure` or `error`" |
  | `states`, on any other event | "an item's state is `open` or `closed`" |
  | `pr_numbers` | "a pull request's number is a whole number" |
  | any other | "it is a text" |

  | An entry of `on` | The problem |
  | --- | --- |
  | has no `event` | "entry N of `on` has no `event`" |
  | names an event that does not exist | "entry N of `on` names the event `NAME`, which is not an event" |
  | has a filter key that the entry's event does not take | "entry N of `on` has the filter key `KEY`, which `EVENT` does not take: its keys are LIST" |
  | has a `filter`, and is for `cron_fired` | "entry N of `on` has a `filter`, which `cron_fired` does not take" |
  | has a `schedule` with a key other than `cron` | "entry N of `on`'s `schedule` has the key `KEY`: its key is `cron`" |
  | has a matcher that is no list, and no mapping of `in` and `not_in` | "entry N of `on`'s `KEY` is not a list, or a mapping with `in`, `not_in` or both" |
  | has a value in both `in` and `not_in` | "entry N of `on`'s `KEY` has `VALUE` in both `in` and `not_in`" |
  | has a value that the key does not take | "entry N of `on`'s `KEY` holds `VALUE`: VALUES" |
  | has a `paths` value that is no glob | "entry N of `on`'s `paths` holds `PATTERN`, which is not a glob: ERROR" |
  | has a `paths` value that starts with `/` | "entry N of `on`'s `paths` holds `PATTERN`, which is not a glob: a glob starts at the root of the repository, without a leading `/`" |
  | has a `paths` value that starts with `!` | "entry N of `on`'s `paths` holds `PATTERN`, which is not a glob: a glob has no negation; use `not_in`" |
  | has a `paths` value that ends with `/` | "entry N of `on`'s `paths` holds `PATTERN`, which is not a glob: a glob matches files; end it with `/**` for every file below a directory" |
  | has a `paths` value with `**` beside another character in a segment | "entry N of `on`'s `paths` holds `PATTERN`, which is not a glob: `**` is a whole segment, as in `docs/**/*.md`" |
  | has a `skip_bots` other than `all`, `self` or `none` | "entry N of `on`'s `skip_bots` is `VALUE`: it is `all`, `self` or `none`" |
  | has an `overlap` other than `queue` or `skip` | "entry N of `on`'s `overlap` is `VALUE`: it is `queue` or `skip`" |
  | is for `cron_fired`, and has no `schedule` | "entry N of `on` is for `cron_fired`, and has no `schedule`" |
  | has a `schedule`, and is for another event | "entry N of `on` has a `schedule`, which only `cron_fired` takes" |
  | has a `schedule` whose `cron` is no cron expression of five fields | "entry N of `on`'s `cron` is `TEXT`, not a cron expression of five fields: ERROR" |
  | leads to a wait for a pull request that the event rules out | "the stage `NAME` waits for `WAIT`, and entry N of `on` leads there: LACK" |
  | leads to an output that the event rules out | "the stage `NAME` can ask for `OUTPUT`, and entry N of `on` leads there: LACK" |

  ERROR in a text is the error that the parser or the check gives. LACK says
  what the wait or the output needs and the run lacks. STARTER is "`EVENT`", the
  entry's event.

  | The wait or the output needs | The run that STARTER starts | LACK |
  | --- | --- | --- |
  | an item | has no item | "a run that STARTER starts has no item" |
  | a branch | has no branch | "a run that STARTER starts has no branch" |
  | a pull request | has no pull request | "a run that STARTER starts has no pull request" |
  | an issue | has no item | "a run that STARTER starts has no item" |
  | an issue | has a pull request as the run's item | "the item of a run that STARTER starts is a pull request, not an issue" |

- **A prompt.** The problem of a prompt is in the prompt's file: "uses the
  placeholder `{{NAME}}`: a prompt's placeholders are `{{facts}}`, `{{item}}`
  and `{{event}}`".
- **A result schema.** The problems of a result schema are in the schema's file.
  A schema that is not JSON, or that is not a JSON Schema, has only the problem
  of the first of those two rows. Any other schema has the problem of each
  `$ref` that fits a row about a `$ref`, once for each `$ref`. That schema also
  has the problem of the first row about an object or a `oneOf` that fits. Where
  neither of those two rows fits, the schema has the problem of each row about a
  shape or an outcome that fits, once for each text. The schema has the problem
  of the row about `outputs` only where the schema has no other problem:

  | The schema | The problem |
  | --- | --- |
  | is not JSON | "is not JSON: ERROR" |
  | is not a JSON Schema | "is not a JSON Schema: ERROR" |
  | is not a JSON Schema of an object | "is not a JSON Schema of an object" |
  | has a `oneOf` that is no list of shapes | "has a `oneOf` that is not a list of shapes" |
  | has a shape that does not require `outcome` | "has a shape that does not require `outcome`" |
  | has a shape whose `outcome` is no `const` or `enum` of strings | "has a shape whose `outcome` is neither a `const` nor an `enum` of strings" |
  | has an outcome in two shapes | "has the outcome `OUTCOME` in two shapes" |
  | has a `$ref` that does not start with `#` | "has the `$ref` `REFERENCE`, which points outside the schema's file" |
  | has a `$ref` to a part that the schema does not have | "has the `$ref` `REFERENCE`, which points to no part of the schema" |
  | has the key `outputs` | "has the key `outputs`: Linewright defines it from the stage's `can`" |
- **A file that nothing names.** A file under `.linewright/` has the problem
  "is no file that Linewright uses: the pipeline does not name it" when the
  file is not hidden, and is not `pipeline.yaml`, `config.yaml`, or a prompt
  or result schema that the pipeline names.
- **`config.yaml`.** The problems of `config.yaml` are under
  [The repository's file](operation.md#the-repositorys-file).
- **A result that does not match.** The reasons why a result fails the result
  schema are under [Contract](runs.md#contract).

## Out of scope

- Steps that the author of a pipeline writes as code.
- A wait for a person's reply.
- A stage that reads what the outputs of another stage wrote, other than from
  the store.
- A group whose stages come from another file.

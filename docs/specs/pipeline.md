# Pipeline

The steps that work goes through differ from one repository to the next: one
project wants every issue triaged, another wants a second agent to review each
change, a third wants the designer to go on and build what it designed. The
pipeline is where the people who run a factory say which steps theirs has. It
is one file that names the stages, what follows each of them, and what starts
work.

For example, a maintainer wants an agent with a fresh view to review each
change. They add a `review` stage to the pipeline, and have the implement
stage lead to it once the pull request is open. The change is a pull request
to one file, and Linewright uses it once it is merged.

## User Stories

1. As a maintainer, I want to say which stages my repository's work goes
   through and what follows each, so that the factory works the way my
   project does.
2. As a maintainer, I want two stages to share one agent session, so that the
   second does not start without what the first learned.
3. As a maintainer, I want an agent to say what it concluded and the pipeline
   to say what follows, so that I can change the order of the work without
   changing an agent's instructions.
4. As an operator, I want Linewright to make every write to the store, from
   a fixed set of outputs that each stage may ask for, so that a pipeline does
   only what its file allows.
5. As an operator, I want a pipeline with a mistake refused before it works
   an item, so that a mistake costs no run.
6. As an operator, I want every repeat in a pipeline to have a limit, so that
   no run goes on without end.
7. As an operator, I want an agent to run on a schedule or when a workflow
   run completes, so that recurring work happens without me.

## The pipeline file

A repository has one pipeline: the file `.linewright/pipeline.yaml` on its
default branch ([Linewright's files](repository.md#linewrights-files)), in the
same YAML as the operator's file ([Configuration](operation.md#configuration)).

- **What it names.** Each prompt and each result schema that the pipeline names
  is a file under `.linewright/` too. A result schema is one file: each `$ref`
  in it points to a part of that file.
- **Its keys.** `workers` holds the workers by name ([Workers](#workers)),
  `on` is what starts a run ([What starts a run](#what-starts-a-run)), and
  `stages` holds the stages by name ([Stages](#stages)). Any other key is an
  error.
- **Checked before it is used.** Linewright checks a pipeline, with the
  prompts and result schemas that it names, before it uses it
  ([Checking a pipeline](#checking-a-pipeline)).

## Workers

A worker is an agent as it is configured: the session settings its sessions
run with.

```yaml
workers:
  design:
    model: opus
    effort: high
  implement: {}
```

- **Its name.** As a stage's ([Stages](#stages)).
- **Its settings.** A worker's mapping holds session settings
  ([Session settings](operation.md#session-settings)).
- **Named by a stage.** Each worker that a stage names is in `workers`, and
  each worker in `workers` is named by a stage.
- **One session in a run.** In one run, a worker has one session. The first
  stage of the run that names the worker starts the session, and each later
  stage that names it goes on in that session.

## Stages

A stage is one step of a run. It has a name, and is one of three kinds.

| Kind | What it does | Its keys |
| --- | --- | --- |
| an agent stage | a worker's session does the work that the stage's prompt gives, and ends with a result | `worker`, `prompt`, `result`, `can`, `next` |
| a wait | the run pauses until something happens in the store | `wait`, `deadline`, `next` |
| a loop | stages of its own, done one round after another | `loop`, `start`, `stages`, `then` |

- **A name.** Lowercase letters and digits, in one or more groups joined by
  a single `-`, such as `fix-ci`: at most 32 characters. It is unique in the
  pipeline, loops' own stages included. `end` is not a stage's name.
- **`worker`.** The name of the stage's worker ([Workers](#workers)).
- **`prompt`.** The path, under `.linewright/`, of the prompt that the
  session is sent for this stage ([Contract](runs.md#contract)).
- **`result`.** The path, under `.linewright/`, of the JSON Schema that the
  stage's result matches ([Results](#results)).
- **`can`.** The outputs that the stage's agent may ask for
  ([What an agent can have written](#what-an-agent-can-have-written)). Left
  out, none.
- **`next`.** What follows each outcome
  ([What follows a stage](#what-follows-a-stage)).

## Results

An agent stage ends with a result: a JSON object that matches the stage's
result schema ([Contract](runs.md#contract)).

- **The schema.** A JSON Schema (draft-07) of an object, or of several
  shapes of object under `oneOf`.
- **The outcome.** Each shape requires the key `outcome`, and gives its value
  as a `const`, or as an `enum`, of strings. The stage's outcomes are these
  values. No value is in two shapes.
- **`outputs`.** The writes that the agent asks for are in the key `outputs`:
  a list of objects, each with the name of an output as its `type`, and
  that output's fields. A result without the key asks for no write. Linewright
  defines the key from the stage's `can`, and adds it to each shape. A
  stage's schema does not have it. Where `can` names no output, the shapes
  have no `outputs`.
- **What `can` puts in the schema.** One shape of list entry for each output
  that `can` names, with its fields as
  [`store/outputs.schema.json`](store/outputs.schema.json) defines them, and
  limited by its settings ([Outputs](store.md#outputs)). The schema then holds
  each part of that file that those shapes point to, and their `$ref`s point
  there.
- **What only Linewright checks.** `max`, an `output_id` or a
  `temporary_id` that two outputs share, a `depends-on` that names the
  `output_id` of no earlier output, and a `temporary_id` that an output
  names and no `create_issue` has ([Contract](runs.md#contract)).
- **Any other key.** A result can hold keys other than `outcome` and
  `outputs`. Linewright keeps them with the result, and does nothing more
  with them.

## What follows a stage

`next` maps each outcome to the stage that follows it, under `then`.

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
  schema allows, and no other.
- **`then`.** The stage that follows, after Linewright has made the outputs
  of the result ([Outputs](store.md#outputs)). `end`, or no `then`, ends the
  run, or ends the loop for a stage of a loop.
- **No way back.** Outside a loop, no path of `then` leads from a stage back
  to that stage.

## What an agent can have written

`can` maps the name of each output that the stage's agent may ask for to its
settings. The outputs, with their fields and settings, are under
[Outputs](store.md#outputs). An agent asks for writes in its result, and
Linewright makes them.

```yaml
can:
  create_pull_request: { draft: true, if-no-changes: error }
  create_issue: { max: 5, labels: [ready-for-human] }
  add_comment: {}
```

- **Settings.** `{}` takes the default of each setting
  ([Settings](store.md#settings)).

## What starts a run

`on` is a list of entries. Each names an event, and the stage that the run
starts at, under `then`.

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
- **`filter`.** The entry's filter, with the keys that its event takes
  ([Events](store.md#events)). Left out, the entry is for every event of
  that name.
- **`schedule`.** For `cron_fired`, and for no other event: a mapping with
  `cron`, a cron expression of five fields, in UTC. The entry starts its
  first run at the first time of its expression after Linewright first reads
  the entry.
- **`then`.** The stage that the run starts at. Every entry has one.
- **`overlap`.** What the entry does where the run that it would start
  finds its item held by a run
  ([One run at a time](runs.md#one-run-at-a-time)): `queue`, the default,
  or `skip`.
- **The first that fits.** For each thing that happens, Linewright takes the
  first entry of `on` whose event and filter fit it, and no other.
- **A missed time.** Where times of a schedule passed while Linewright was
  not running, one run starts when Linewright runs again, however many
  times passed.
- **A blocked item.** No entry starts a run on an issue while an open issue
  blocks it. The event waits. When the last of those issues closes,
  Linewright handles the event as if it had just happened.

## Waits

A wait pauses the run until something happens in the store, or until its
deadline.

- **`wait`.** What the run waits for, which also gives the wait's outcomes
  ([What a run can wait for](store.md#what-a-run-can-wait-for)).
- **`deadline`.** How long the wait lasts at most, as a duration. Every wait
  has one. When the deadline passes, the run fails
  ([Ending](runs.md#ending)).
- **`next`.** As an agent stage's, with the wait's outcomes.

## Loops

A loop does its own stages one round after another.

```yaml
  fix-checks:
    loop: 2
    start: fix-ci
    stages:
      fix-ci:
        worker: fix-ci
        prompt: prompts/fix-ci.md
        result: results/pull-request.schema.json
        can:
          push_to_pull_request_branch: {}
        next:
          done:
            then: checks-again
          # ... and an entry for each other outcome of the schema
      checks-again:
        wait: checks
        deadline: 6h
        next:
          passed:
            then: end
          failed:
            then: fix-ci
```

- **`loop`.** How many rounds the loop does at most: a whole number, 1 or
  more. Every loop has it.
- **`start`.** The stage of the loop that each round starts with.
- **A round.** A round starts each time the loop's `start` stage is reached.
- **Its end.** A `then` of `end`, in a stage of the loop, ends the loop. The
  loop's own `then` gives what follows, as an outcome's does.
- **Out of rounds.** When a loop would start one round more than `loop`
  allows, the run fails ([Ending](runs.md#ending)).
- **Inside.** A loop's stages are agent stages and waits: a loop holds no
  loop. A stage of a loop names, under `then`, only stages of the same loop,
  or `end`. A stage outside the loop names the loop, not a stage in it.

## Checking a pipeline

Linewright refuses a pipeline with a mistake before any run uses it, so that
a mistake costs no run.

- **What is checked.** Every rule of this area that the files alone can
  show, such as that each file a stage names exists, that each outcome has
  an entry, and that no path leads back to a stage.
- **An output that the event rules out.** An entry of `on` leads to a stage
  when a path of `then` goes from the entry to the stage. Linewright refuses
  an output in a stage where a run that an entry that leads to the stage
  starts lacks what the output writes to. An output with `target`
  `triggering` writes to the run's item, or its pull request.
  `create_pull_request` writes to the run's branch. Examples are
  `add_comment` in a stage that `cron_fired` leads to, and
  `create_pull_request` in a stage that `pull_request_merged` leads to.
- **What only a run shows.** Whether the run has opened a pull request by
  the time that an output or a wait needs one. A run that has none then
  fails ([Ending](runs.md#ending)).
- **A pipeline that is refused.** As under
  [Linewright's files](repository.md#linewrights-files).
- **`lw validate`.** `validate [DIR]` checks the files in DIR as `serve`
  would, so that a repository's CI can refuse a pipeline before it is merged.
  DIR is `.linewright` in the current directory by default. It needs neither
  `serve` nor the network.
- **What it checks.** The pipeline, the files that it names, `config.yaml` and
  each worker's settings. It does not check what depends on the operator's
  settings, such as which variables a session may be given
  ([Session settings](operation.md#session-settings)).
- **What it prints.** A line for each problem, as "FILE: PROBLEM", and then
  it exits with status 1. Where it finds no problem, it prints nothing and
  exits with status 0.
- **Its help.** `lw validate --help` says: "Check the pipeline in DIR as
  `serve` would.", then "Needs neither `serve` nor the network. Prints each
  problem with its file, and fails if it found any.", and for DIR "The
  directory of Linewright's files."

### The problems of a pipeline

A problem is a line, "FILE: PROBLEM", wherever Linewright shows one: in the
output of `lw validate`, in that of `lw status` and `lw explain`, and on
[Server](operation.md#server).

- **FILE.** The path of the file: its path under `.linewright/`, after the
  directory that holds the files. `lw validate` writes the directory that it
  was given, by default `.linewright`, so that a problem in the pipeline
  file is ".linewright/pipeline.yaml: PROBLEM". `lw status`, `lw explain` and
  Server always write `.linewright`, in code font.
- **A list in a problem.** Each name in a list is in backticks. The names are
  joined by ", ", with " and " before the last, such as "`a`, `b` and `c`".
- **Where a file has more than one problem,** it has a line for each. A
  prompt or a result schema that more than one stage names has its problems
  once.
- **The pipeline file.** Its problems are in the tables below. In each text, a
  word in capitals, such as NAME or OUTCOME, stands for the value in the file
  that the problem is about. Where a table gives more than one row for a value,
  the first row that fits is the problem.

  | A name that | The problem |
  | --- | --- |
  | is not lowercase letters and digits in groups joined by a single `-` | "WHAT `TEXT` is not lowercase letters and digits in groups joined by a single `-`" |
  | is longer than 32 characters | "WHAT `TEXT` is longer than 32 characters" |
  | is `end`, for a stage or a worker | "`end` is not a stage's name", "`end` is not a worker's name" |

  WHAT is "the stage's name", "the worker's name", "the stage `STAGE`'s worker",
  "the loop `LOOP`'s `start`" or "PLACE's `then`", by where the name is.

  PLACE says where a value is. It is one of these:

  | PLACE | Where |
  | --- | --- |
  | "the worker `NAME`" | the worker in `workers` |
  | "the stage `NAME`" | the stage, in `stages` or in a loop |
  | "the stage `NAME`'s outcome `OUTCOME`" | the entry of the stage's `next` for the outcome |
  | "entry N of `on`" | the Nth entry of `on`, from 1 |

  A value is named by its key as "`KEY`" for a key of the pipeline, and as
  "PLACE's `KEY`" for a key of a place. A value in a list is "an entry of
  VALUE".

  | The pipeline | The problem |
  | --- | --- |
  | has no `pipeline.yaml` | "the file is not there" |
  | has a `pipeline.yaml` that is not YAML as Linewright reads it | the parser's error, as the problem |
  | has a key that is not `workers`, `on` or `stages` | "`KEY` is not a key of a pipeline: its keys are `workers`, `on` and `stages`" |
  | has a value that should be a mapping | "VALUE is not a mapping" |
  | has a value that should be one value | "VALUE is not one value" |
  | has a value that should be a list | "VALUE is not a list" |
  | has a place without a key that it needs | "PLACE has no `KEY`" |
  | has a place with a key that it does not take | "PLACE has the key `KEY`: TAKES" |
  | has `on` that is not a list | "`on` is not a list of entries" |

  TAKES is the keys that the place takes:

  | PLACE | TAKES |
  | --- | --- |
  | a worker | "a worker's keys are the session settings, `model`, `effort`, `session-timeout`, `session-env` and `session-pass-env`" |
  | an agent stage | "an agent stage's keys are `worker`, `prompt`, `result`, `can` and `next`" |
  | a wait | "a wait's keys are `wait`, `deadline` and `next`" |
  | a loop | "a loop's keys are `loop`, `start`, `stages` and `then`" |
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
  | an outcome of the schema that `next` lacks | "the stage `NAME`'s `next` has no entry for the outcome `OUTCOME`, which RESULT allows" |
  | an entry of `next` for no outcome of the schema | "the stage `NAME`'s `next` has an entry for `OUTCOME`, which is not an outcome that RESULT allows" |
  | a name in `can` that is no output | "the stage `NAME` can ask for `OUTPUT`, which is not an output" |
  | a setting that the output does not take | "the stage `NAME` gives `OUTPUT` the setting `SETTING`, which it does not take: its settings are LIST" |
  | a setting with a value that the setting does not take | "the stage `NAME` gives `OUTPUT`'s `SETTING` the value `VALUE`: VALUES" |
  | a wait for something else than `checks` or `merge-allowed` | "the stage `NAME` waits for `X`: a run can wait for `checks` or `merge-allowed`" |
  | a `deadline` that is no duration | "the stage `NAME`'s `deadline` is `X`, not a duration such as `6h`" |
  | a `loop` that is no whole number, 1 or more | "the stage `NAME`'s `loop` is `X`, not a whole number of rounds, 1 or more" |
  | a loop in a loop | "the stage `NAME` is a loop in the loop `LOOP`: a loop holds no loop" |
  | a `start` that is no stage of the loop | "the loop `LOOP` starts with `STAGE`, which is not a stage of the loop" |
  | a `then` of a stage outside a loop to what is no stage | "FROM leads to `TO`, which is not a stage" |
  | a `then` of a stage in a loop to a stage outside it | "FROM leads to `TO`, which is not a stage of the loop `LOOP`: a stage of a loop names a stage of the same loop, or `end`" |
  | a `then` of a stage outside a loop to a stage in a loop | "FROM leads to `TO`, which is a stage of the loop `LOOP`: a stage outside a loop names the loop" |
  | a path that leads back to a stage, outside a loop | "a path leads from the stage `NAME` back to it, by LIST: only a loop repeats stages", where LIST is the stages of the path, other than the first, as a list |

  RESULT is "`PATH` allows", where PATH is the stage's result schema, for an
  agent stage, and "a wait for `WAIT` has" for a wait. FROM is "the stage
  `NAME`", "the loop `NAME`", "the stage `NAME`'s outcome `OUTCOME`" or "entry N
  of `on`". LIST is the output's settings, as a list. VALUES says what values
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
  | `title-prefix`, `required-title-prefix`, `required-author`, `comment` | "it is a text" |
  | any other | "it is a list of texts" |

  `merge_pull_request` without `allowed-base-branches` has the problem "the
  stage `NAME` can ask for `merge_pull_request` without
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
  | has a filter key that its event does not take | "entry N of `on` has the filter key `KEY`, which `EVENT` does not take: its keys are LIST" |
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
  what the run lacks. STARTER is "`EVENT`", the entry's event.

  | The run that STARTER starts | LACK |
  | --- | --- |
  | has no item | "a run that STARTER starts has no item" |
  | has no branch | "a run that STARTER starts has no branch" |
  | has no pull request | "a run that STARTER starts has no pull request" |
  | has a pull request as its item, and an output needs an issue | "the item of a run that STARTER starts is a pull request, not an issue" |

- **A prompt.** Its problem is in the prompt's file: "uses the placeholder
  `{{NAME}}`: a prompt's placeholders are `{{facts}}`, `{{item}}` and
  `{{event}}`".
- **A result schema.** Its problems are in the schema's file, in the first row
  that fits:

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
  | has a `$ref` to a part that it does not have | "has the `$ref` `REFERENCE`, which points to no part of the schema" |
  | has the key `outputs` | "has the key `outputs`: Linewright defines it from the stage's `can`" |
- **A file that nothing names.** A file under `.linewright/` that is not
  `pipeline.yaml`, `config.yaml`, a prompt or result schema that the
  pipeline names, and is not hidden, has the
  problem "is no file that Linewright uses: the pipeline does not name it".
- **`config.yaml`.** Its problems are in
  [The repository's file](operation.md#the-repositorys-file).
- **A result that does not match.** The reasons that a result fails its
  schema for are under [Contract](runs.md#contract).

## Out of scope

- Steps that a pipeline's author writes as code.
- A wait for a person's reply.
- A stage that reads what another stage's outputs wrote, other than from the
  store.

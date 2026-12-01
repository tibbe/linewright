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
   a fixed set of operations that the pipeline names, so that a pipeline does
   only what its file shows.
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

- **What it names.** Each prompt and each result schema that the pipeline
  names is a file under `.linewright/` too. A result schema can refer to
  another schema file under `.linewright/`, with `$ref`. That file is then
  one of the pipeline's files too.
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
| an agent stage | a worker's session does the work that the stage's prompt gives, and ends with a result | `worker`, `prompt`, `result`, `next` |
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
- **Keys that operations read.** Each operation that reads from the result
  reads one key ([Operations](store.md#operations)), and Linewright defines
  the value of each such key, in
  [`store/operations.schema.json`](store/operations.schema.json). A
  stage's schema does not repeat that definition. For each action of an
  outcome that reads a key, Linewright adds the key's definition to the
  shape of that outcome.
- **What the stage's schema says about such a key.** Whether the outcome
  requires it, what it means in this stage, as its description, and any
  limit of the stage's own.
- **Its own limits.** A shape can narrow a definition, such as with
  `maxItems` on a list.
- **Any other key.** A result can hold keys that no operation reads.
  Linewright keeps them with the result, and does nothing more with them.

## What follows a stage

`next` maps each outcome to what follows it: a list of actions under `do`, a
stage under `then`, or both.

```yaml
stages:
  design:
    worker: design
    prompt: prompts/design.md
    result: results/design.schema.json
    next:
      designed:
        do:
          - comment
        then: implement
      nothing-to-build:
        do:
          - comment
          - workitem.label.add: [ready-for-human]
      # ... and an entry for each other outcome of the schema
```

- **Every outcome.** `next` has an entry for each outcome that the stage's
  schema allows, and no other.
- **`do`.** The actions that Linewright does, in the order given
  ([Actions](#actions)).
- **`then`.** The stage that follows, once the actions are done. `end`, or no
  `then`, ends the run, or ends the loop for a stage of a loop.
- **No way back.** Outside a loop, no path of `then` leads from a stage back
  to that stage.

## Actions

`do` is the list of operations that Linewright does after an outcome, in the
order given. An agent says in its result what is to be written to the store,
and Linewright writes it.

- **An operation that reads nothing** is done once, such as `branch.push` or
  `workitem.label.add: [ready-for-human]`.
- **An operation that reads a key** takes it from the result of the stage
  whose outcome names the operation, and from no other stage's. It does what
  the key holds: once for an object, once for each entry of a list, in
  order, and nothing where the result leaves the key out.
- **Settings.** An action is the operation's name, or the name with its
  settings: `- comment`, or `- pr.create: { draft: true }`.
- **Attachments.** Markdown that an operation posts shows the attachments
  that it refers to ([Attachments](runs.md#attachments)).
- **The operations.** The operations, with the key that each reads, are
  under [Operations](store.md#operations).
- **What it works on.** An operation works on the run's item, on the run's
  branch or on the run's pull request, as its row says
  ([Operations](store.md#operations)). A run that lacks what an operation
  works on cannot do it ([Checking a pipeline](#checking-a-pipeline)).

For example, these actions follow the implement stage's `done`:

```yaml
do:
  - branch.push
  - pr.create: { draft: true }
  - workitem.create
```

| Action | Reads | The stage's schema | Linewright |
| --- | --- | --- | --- |
| `branch.push` | | | pushes the branch |
| `pr.create` | `pull_request` | requires it for `done` | opens one pull request |
| `workitem.create` | `issues` | allows a list, or none | files an issue for each entry, or none |

## What starts a run

`on` is a list of entries. Each names an event or a schedule, and what it
starts: a stage under `then`, actions under `do`, or both.

```yaml
on:
  - event: [workitem.labeled, workitem.assigned]
    labels: [ready-for-agent, "linewright:designed"]
    then: implement
  - event: [workitem.labeled, workitem.assigned]
    labels: [ready-for-agent]
    then: design
  - schedule: "0 6 * * 1"
    then: missing-regression-tests
```

- **The events.** The events, with the filters of each, are under
  [Events](store.md#events).
- **`do` and `then`.** As an outcome's
  ([What follows a stage](#what-follows-a-stage)). An entry has no result,
  so its actions read nothing. A run of an entry with no `then` does the
  entry's actions and ends.
- **`event`.** One event, or a list of them: the entry is for each.
- **The first that fits.** For each thing that happens, Linewright takes the
  first entry of `on` whose event and filters fit it, and no other.
- **A schedule.** A cron expression, in UTC. Its run has no item.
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
        next:
          done:
            do:
              - branch.push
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
- **An operation that the event rules out.** An entry of `on` leads to a
  stage when a path of `then` goes from the entry to the stage. Linewright
  refuses an operation in a stage where an entry that leads to the stage
  gives the operation nothing to work on. Examples are `comment` in a stage
  that a schedule leads to, and `branch.push` in a stage that `pr.merged`
  leads to.
- **What only a run shows.** Whether the run has opened a pull request by
  the time that an operation or a wait needs one. A run that has none then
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
  | an agent stage | "an agent stage's keys are `worker`, `prompt`, `result` and `next`" |
  | a wait | "a wait's keys are `wait`, `deadline` and `next`" |
  | a loop | "a loop's keys are `loop`, `start`, `stages` and `then`" |
  | the entry of an outcome | "what follows an outcome is `do`, `then` or both" |
  | an entry of `on` | "an entry's keys are `event` or `schedule`, the event's filters, `do` and `then`" |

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
  | `do` that is not a list | "PLACE's `do` is not a list of actions" |
  | an action that is not a name, or a name with its settings | "PLACE has an action that is not an operation's name, or the name with its settings" |
  | an action that is no operation | "PLACE does `OPERATION`, which is not an operation" |
  | settings for an operation that takes none | "PLACE gives `OPERATION` settings, and it takes none" |
  | a label operation without labels | "PLACE does `OPERATION` without its labels, such as `- OPERATION: [ready-for-human]`" |
  | `pr.create` with a setting other than `draft`, or `draft` other than `true` or `false` | "PLACE does `pr.create` with settings other than `draft`, which is `true` or `false`" |
  | an operation that reads a key, where there is no result | "PLACE does `OPERATION`, which reads `KEY` from a result, and WHY" |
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
  of `on`". WHY is "a wait has no result" in a wait, and "an entry of `on` has
  no result" in an entry of `on`.

  | An entry of `on` | The problem |
  | --- | --- |
  | has both `event` and `schedule` | "entry N of `on` has both `event` and `schedule`" |
  | has neither | "entry N of `on` has neither `event` nor `schedule`" |
  | names an event that does not exist | "entry N of `on` names the event `NAME`, which is not an event" |
  | names no event | "entry N of `on` names no event" |
  | has a filter that an event does not take | "entry N of `on` has the filter `FILTER`, which `EVENT` does not take" |
  | has a filter, and a schedule | "entry N of `on` has the filter `FILTER`, which a schedule does not take" |
  | has a `paths` entry that is no glob | "entry N of `on`'s `paths` holds `PATTERN`, which is not a glob: ERROR" |
  | has a `conclusions` entry that GitHub does not give | "entry N of `on`'s `conclusions` holds `CONCLUSION`, which is not a conclusion that GitHub gives a workflow run" |
  | has a `schedule` that is no cron expression | "entry N of `on`'s `schedule` is `TEXT`, not a cron expression: ERROR" |
  | has neither `do` nor `then` | "entry N of `on` starts nothing: it has neither `do` nor `then`" |
  | has an operation that the event rules out | "FROM does `OPERATION`: LACK" |
  | leads to a wait for a pull request that the event rules out | "the stage `NAME` waits for `WAIT`, and entry N of `on` leads there: LACK" |
  | leads to an operation that the event rules out | "PLACE does `OPERATION`, and entry N of `on` leads there: LACK" |

  ERROR in a text is the error that the parser or the check gives. LACK says
  what the run lacks. STARTER is "a schedule" for a schedule, and "`EVENT`" for
  an event.

  | The run that STARTER starts | LACK |
  | --- | --- |
  | has no item | "a run that STARTER starts has no item" |
  | has no branch | "a run that STARTER starts has no branch" |
  | has no pull request | "a run that STARTER starts has no pull request" |
  | has a pull request as its item, and an operation needs an issue | "the item of a run that STARTER starts is a pull request, not an issue" |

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
  | refers outside `.linewright/` | "refers to `REFERENCE`, outside `.linewright/`" |
  | refers to a file that is no file under `.linewright/` | "refers to `REFERENCE`, and `FILE` is not a file under `.linewright/`" |
  | refers to a file that is not JSON | "refers to `REFERENCE`, and `FILE` is not JSON" |
  | refers to what its file does not hold | "refers to `REFERENCE`, which `FILE` does not hold" |
  | gives a key that an operation reads, with a keyword that the definition has | "gives the key `KEY`, which an action of the outcome OUTCOMES reads, its KEYWORDS: Linewright defines them, and a stage's schema does not repeat that definition" |

  OUTCOMES and KEYWORDS are lists.
- **A file that nothing names.** A file under `.linewright/` that is not
  `pipeline.yaml`, `config.yaml`, a prompt or result schema that the
  pipeline names, or a file that a schema refers to, and is not hidden, has the
  problem "is no file that Linewright uses: the pipeline does not name it".
- **`config.yaml`.** Its problems are in
  [The repository's file](operation.md#the-repositorys-file).
- **A result that does not match.** The reasons that a result fails its
  schema for are under [Contract](runs.md#contract).

## Out of scope

- Steps that a pipeline's author writes as code.
- A wait for a person's reply.
- A stage that reads the result of another stage's actions.

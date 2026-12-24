# Benchmarks

Pipeline quality depends on its stages and on their prompts, settings and
models. Changing any of them can help some work, hurt other work and shift
costs. Benchmarks let maintainers try pipeline and setting changes against work
Linewright has already run before applying those changes to live work, showing
whether a change helps and what it costs.

For example, a maintainer sees that the design stage split #812 poorly. They
capture that stage of the run as a task, write criteria for a good design, and
try a revised design prompt. The results show whether the revision fixes #812
without hurting their other design tasks, and how much it costs.

## User Stories

1. As a maintainer, I want to capture a run or one of its stages from the run's
   screen, so that I can run that work again on the same input.
2. As a maintainer, I want a task to contain only the inputs Linewright gave the
   run before it started, so that a trial contains nothing showing how the work
   turned out.
3. As a maintainer, I want captured tasks to remain usable as Linewright
   changes, so that older tasks still measure the current pipeline.
4. As a maintainer, I want to write criteria for a good result when I capture a
   task, so that a scorer can score trial outputs against them.
5. As an agent, I want to capture a task from the command line, so that I can
   create tasks without the web UI.
6. As a maintainer, I want to run a task again with a changed setting, prompt or
   pipeline, so that I can see its effect on real work.
7. As a maintainer, I want Linewright to write nothing to GitHub during a trial,
   so that I can try changes without altering the repository.
8. As an agent, I want trial outputs stored as plain files, so that I can read
   and score them and refine prompts.
9. As a maintainer, I want Linewright to block `gh` in trial sessions from
   reading the task's repository on GitHub, so that sessions cannot learn how
   the work turned out.
10. As a maintainer, I want a scorer to decide whether a trial's output meets
    the task's criteria, so that I know whether a change helped without reading
    every output.
11. As a maintainer, I want the scorer to report when a session learned how the
    work turned out, so that I do not trust a trial with a leak.
12. As a maintainer, I want each trial to record its cost, so that I can compare
    changes by cost as well as results.
13. As a maintainer, I want to keep tasks for the same target together in a
    benchmark, so that I can run them together.
14. As a maintainer, I want to run a benchmark under several configurations in
    the web UI and compare their results side by side, so that I can tell which
    change helps across real work.
15. As a maintainer, I want to run each task more than once, so that a single
    lucky or unlucky trial does not decide the comparison.
16. As an operator, I want benchmark runs to yield to pipeline runs, so that
    benchmark runs do not delay repository work.
17. As a maintainer, I want to name tasks and benchmarks in plain words, such as
    "Design an HTTP caching solution for images", so that I can tell them apart
    at a glance.
18. As a maintainer, I want to edit a task's name and criteria after capturing
    it, so that later benchmark runs score against refined criteria.
19. As a maintainer, I want to see what each stage of a trial cost, so that I
    know where pipeline costs go.
20. As a maintainer, I want to benchmark a group of stages together, so that I
    measure a multi-stage piece of work as a whole rather than one stage at a
    time.

## Names and IDs

Every task, benchmark and configuration has a name and an ID. A person gives the
name, and Linewright assigns the ID
([Names are for people](product.md#solution)).

- **Allowed characters.** A name is a single line of letters, digits,
  punctuation, symbols and spaces in any script, matching the PRECIS
  FreeformClass (RFC 8264).
- **Normalization.** Linewright normalizes every incoming name and stores the
  normalized result. It replaces any disallowed whitespace character (such as a
  line break) with a space, strips any other disallowed character, collapses
  consecutive spaces into a single space, and trims leading and trailing spaces.
- **Empty names.** A name that is empty after normalization is invalid.
  Linewright rejects creating or renaming a task, benchmark or configuration
  with an empty name. On a screen, an empty name field displays the empty
  required-field message ([Form dialog](components.md#form-dialog)).
- **Uniqueness.** No two benchmarks share a name, no two tasks in a benchmark
  share a name, and no two configurations in a benchmark run share a name. Two
  names match when they contain the same characters in the same order, with case
  sensitivity.
- **Benchmark and task IDs.** Benchmark IDs and task IDs are sequential integers
  starting from 1 in creation order, numbered independently for benchmarks and
  for tasks. Linewright never reuses an ID, even after removing the benchmark or
  task that had it.
- **Configuration IDs.** A configuration's ID is its 1-based position in its
  benchmark run, starting at 1 for `as-is`
  ([Benchmark runs](#benchmark-runs)).
- **ID display.** IDs appear in URLs, in paths under the work directory, on the
  command line, and in "No such" messages for missing records
  ([Edit dialog](components.md#edit-dialog)). Everywhere else, screens display
  names.

## Tasks

A task captures the inputs Linewright gave a run or one of its stages at the
time it ran—its items, starting event, repository and repository
properties—together with criteria describing a good result.

| Part | Contents |
| --- | --- |
| `target` | The targeted agent stage or group (by stage name), or the whole pipeline |
| `start` | When the run started, or for a stage task (an agent stage or group), when the run reached the agent stage or entered the group |
| `entry` | For a task captured from a group, the name of the stage at which the run entered the group at `start` |
| `items` | The items used to fill `{{item}}` ([Contract](runs.md#contract)), each with only the comments, reviews and threads it had before `start`. A pull request has the checks that were on its head commit at `start` |
| `event` | The starting event of the run, used to fill `{{event}}` |
| `sessions` | At most one session record for each worker with a stage in the target. For a worker with a session in the run at `start`, the task has that session's record, truncated to `start`. For a worker whose session in the run started after `start` and continued an earlier session ([Session continuation](runs.md#session-continuation)), the task has the earlier session's record. The task has no record for any other worker |
| `repository` | The default branch head at `start` and, if the run's branch already had earlier commits, the run branch head, with the commit history of each |
| `properties` | The repository properties ([Repository properties](repository.md#repository-properties)) |
| `criteria` | Criteria for a good result, written by the person or agent capturing the task |
| `run` | The ID of the captured run |
| `name` | The task's name ([Names and IDs](#names-and-ids)) |

- **Stage target.** A trial of a stage task runs that target stage directly,
  even if the trial's pipeline routes the task's event to a different stage.
- **Group entry.** A run reaching a group from outside enters at the group's
  `start` stage ([Groups](pipeline.md#groups)). When `on` starts a run directly
  at a stage inside a group at any depth, the run enters the group at that stage
  ([Starting events](pipeline.md#starting-events)).
- **Stage workers.** A task captured from an agent stage includes that stage's
  worker. A task captured from a group includes the workers of all agent stages
  inside the group, at any depth.
- **Raw GitHub and git formats.** Linewright stores `items`, `event` and
  `properties` in the raw format returned by GitHub's API, and stores commits as
  git provides them. Changes to how Linewright parses those inputs leave
  existing tasks usable.
- **Repository format.** The task stores `repository` as a bare git repository.
- **Blank criteria.** Criteria containing only whitespace count as empty.
- **Directory storage.** Each task is stored as a directory containing every
  part except `name`, with `criteria` stored as a file in that directory.

## Recorded run inputs

Every run records its inputs in the raw format GitHub provided at the time.
Linewright records them when the run starts, when each agent stage starts, and
when the run enters each group. The record contains the items, starting event,
repository properties and branch heads of the run. Linewright retains this
record for as long as it retains the run ([Ending](runs.md#ending)).

## Capturing

Capturing a run creates a task from it regardless of the run's outcome. The
destination benchmark determines whether Linewright captures the whole run or a
single stage.

- **Storage path.** Linewright stores each task in `tasks/ID` under the work
  directory, where `ID` is the task's ID.
- **Destination benchmark.** Capturing places the task into a benchmark and uses
  that benchmark's target ([Benchmarks](#benchmarks-1)).
- **Stage capture.** A benchmark targeting a stage accepts only runs that went
  through that stage. If a run went through the stage more than once (such as in
  a loop), Linewright captures the first visit. A run counts as having gone
  through a group if it entered the group at any stage inside it.
- **Web UI.** Maintainers capture tasks from [Add task](runs.md#add-task) and
  [New task](#new-task).
- **Command line.**
  `lw capture ID --benchmark BENCHMARK --name NAME --criteria FILE`, where
  `BENCHMARK` is the benchmark's ID, prints the new task's ID and exits like the
  monitoring commands ([Output](operation.md#output)).
- **Required criteria.** Linewright rejects any capture with empty criteria.
- **Task name.** The person or agent capturing the run supplies the task's name
  ([Names and IDs](#names-and-ids)).
- **Fetching commits.** Linewright fetches the task's commits from GitHub during
  capture.
- **Atomicity.** A failed capture (for example, when GitHub no longer has a
  required commit) writes nothing and reports why it failed.
- **Before the first poll.** Linewright rejects captures until its first poll
  after `serve` starts.
- **Screen refusals.** [New task](#new-task) and [Add task](runs.md#add-task)
  display the refusal messages below, aside from empty required fields
  ([Form dialog](components.md#form-dialog)). Refusals concerning the run itself
  and refusals before Linewright's first poll appear above the dialog buttons.

  | Condition | Message |
  | --- | --- |
  | Another task in the benchmark already has the name | "A task named NAME already exists in BENCHMARK." |
  | The run did not go through the benchmark's target stage | "Run ID did not go through STAGE, and BENCHMARK contains tasks for STAGE." |
  | The run recorded no input | "Run ID recorded no input." |
  | The run's input record lacks a part | "The record of run ID lacks PART." |
  | The run does not exist | "No such run ID." |
  | Linewright has not completed its first poll | "Linewright can't capture a run before its first poll." |

## Benchmarks

A benchmark is a named set of tasks sharing one target. Maintainers create
benchmarks, capture runs into them and launch benchmark runs on them.

- **Name.** The creator gives the benchmark its name at creation time
  ([Names and IDs](#names-and-ids)).
- **Target.** The creator chooses the benchmark's target at creation time: an
  agent stage or group in the pipeline (identified by stage name), or the whole
  pipeline.
- **Task membership.** Each task belongs strictly to the benchmark it was
  captured into. Capturing the same run into two benchmarks creates two tasks,
  each with its own criteria.
- **Task order.** A benchmark orders its tasks by capture order, oldest first.
- **Edits.** A maintainer can rename a benchmark and edit a task's name and
  criteria. Linewright rejects edits that leave criteria empty
  ([Tasks](#tasks)).
- **Task removal.** Removing a task from its benchmark permanently deletes the
  task.
- **Refusals.** Linewright rejects creating or renaming a benchmark using the
  first matching message below:

  | Condition | Message |
  | --- | --- |
  | Another benchmark already has the name | "A benchmark named NAME already exists." |
  | The target is a stage and Linewright has not completed its first poll | "Linewright can't make a benchmark of a stage before its first poll." |
  | The target is neither an agent stage nor a group in the last valid pipeline `serve` loaded ([Linewright's files](repository.md#linewrights-files)) | "The pipeline has no agent stage or group named NAME." |

## Trials

A trial runs a task's target—either one stage or the whole pipeline—just as
`serve` would, reading inputs from the task instead of GitHub and writing to the
trial output instead of GitHub.

- **Agent stage trials.** When the task's target is an agent stage in the
  trial's pipeline, the trial runs that stage and ignores any `entry` on the
  task. The trial ends with the stage's result and requested outputs. If the
  task has a recorded session for the stage's worker, the stage continues in a
  copy of that session.
- **Group trials.** When the task's target is a group in the trial's pipeline,
  the trial enters the group at the task's `entry`, or at the group's `start`
  when the task has no `entry`. If `entry` lies inside nested groups within the
  target group, the trial's run is inside those nested groups as well. The trial
  follows each stage's `next` transitions like a normal run and ends with the
  target group's outcome when that group ends, or earlier if the run fails. For
  each worker with a recorded session in the task, that worker's stages
  continue in a copy of that session.
- **Whole-pipeline trials.** A trial targeting the whole pipeline starts where
  the pipeline's `on` routes the task's event
  ([Starting events](pipeline.md#starting-events)). It ends when the run ends.
  No checks run and nobody reviews during a trial, and the trial's writes start
  no further runs. For each worker with a recorded session in the task, that
  worker's stages continue in a copy of that session.
- **Recorded sessions.** A trial continues a recorded session whatever that
  session's age ([Session continuation](runs.md#session-continuation)). When
  the harness cannot continue a worker's recorded session, the trial's run fails
  with the reason "the recorded session of `WORKER` could not be continued:
  ERROR", where `WORKER` is the worker's name and `ERROR` is the harness's
  error.
- **Item updates across stages.** In a group or whole-pipeline trial, Linewright
  sends each subsequent stage the task's items updated with any writes earlier
  stages of the trial made to them. After a push to a pull request's branch, the
  pushed commit is the pull request's head commit, and that commit has no
  checks.
- **Trial files.** A trial takes its pipeline and repository settings
  ([Repository settings file](operation.md#repository-settings-file)) from the
  repository's `.linewright/` files on the default branch when the benchmark
  run launched ([Linewright's files](repository.md#linewrights-files)), except
  where the trial's configuration replaces those files or settings
  ([Configurations](#configurations)).
- **Labels.** In a trial, the repository treats every label as already existing.
- **Environment.** A trial builds its environment from the head of the task's
  default branch. Later trials from the same head reuse that environment unless
  the setup command or one of its variables has changed since the build
  ([Building](sessions.md#building)).
- **Concurrent environment builds.** A trial needing an environment that another
  trial is currently building waits for that build.
- **Stale environments.** When a trial starts, it deletes any unused trial
  environment older than `setup.max-age`.
- **Failed builds.** A failed environment build ends the trial before its run
  starts.
- **Trial clone.** The clone's `origin` remote is a copy of the task's
  repository.
- **Simulated GitHub writes.** Every store write in a trial succeeds as a write
  GitHub permits, including assignments.
- **Run storage.** Linewright stores a trial's run only inside the trial's
  output. The run records no input of its own because the task is its input.
- **`max-runs`.** `serve` does not count trial runs toward `max-runs`.
- **Unrunnable tasks.** Linewright refuses to run a task when any condition in
  the table below applies. The trial then receives no score
  ([Unscored trials](#benchmark-runs)) and records the corresponding reason:

  | Task condition | Reason |
  | --- | --- |
  | Lacks a required part | "it has no PART", where `PART` is the part name in [Tasks](#tasks) |
  | Has an unreadable part | "its PART cannot be read: ERROR", where `ERROR` is the filesystem or parser error |
  | Targets a stage that is neither an agent stage nor a group in the trial's pipeline | "the pipeline has no agent stage or group named `NAME`", where `NAME` is the target |
  | Has an `entry`, and its target is a group in the trial's pipeline that contains no stage with that name at any depth | "the pipeline's group `NAME` has no stage named `ENTRY`", where `NAME` is the target and `ENTRY` is the task's `entry` |
  | Targets the whole pipeline, and its event matches no entry in the trial pipeline's `on` | "its event, `EVENT`, fits no entry of the pipeline's `on`", where `EVENT` is the event name ([Events](store.md#events)) |
  | Has `items` lacking the item referenced by the task's event | "its items lack the task's item N", where `N` is the item number |
  | Has a repository lacking the default branch | "its repository lacks the default branch NAME" |
  | Has a recorded session of a worker whose sessions in the trial run on a different harness ([Harnesses](sessions.md#harnesses)) | "its session of `WORKER` ran on HARNESS, and the trial runs `WORKER` on OTHER", where `WORKER` is the first such worker in name order, `HARNESS` is the recorded session's harness and `OTHER` is the trial's |
  | Uses a trial pipeline Linewright cannot load ([Linewright's files](repository.md#linewrights-files)) | "Linewright cannot use the trial's pipeline: PROBLEMS", where `PROBLEMS` formats each error as "FILE: PROBLEM" ([Pipeline errors](pipeline.md#pipeline-errors)), joined by "; " |

## Configurations

A configuration specifies the `.linewright/` files and run session settings that
a trial changes. It overrides every other layer, including command-line flags.
Any file or setting omitted from the configuration keeps the value a normal run
would use.

- **Command-line layout.** On the command line, a configuration directory
  `CONFIG` uses the same layout as a repository's `.linewright/`:
  `pipeline.yaml`, any prompts and result schemas the pipeline references, and
  `config.yaml`.
- **Files.** A configuration may contain `pipeline.yaml` and any prompt or
  result schema.
- **Settings.** `config.yaml` may set only `model`, `effort` and
  `session-timeout`. Each setting in `config.yaml` overrides that setting for
  every worker.
- **Scorer isolation.** A configuration applies only to the sessions of the
  trial's run, never to a scorer session.
- **Validation errors.** A configuration has an error if Linewright rejects its
  trial pipeline ([Pipeline validation](pipeline.md#pipeline-validation)) or if
  `config.yaml` contains any other key. Launching a benchmark run with an
  invalid configuration fails and identifies the file and error
  ([Launch](#benchmark-runs)).
- **Refusal messages.** Linewright formats each configuration error as "FILE has
  an error: ERROR", where `FILE` is the relative path in the configuration (such
  as `pipeline.yaml`) and `ERROR` is the error
  ([Pipeline errors](pipeline.md#pipeline-errors)). If a path escapes the
  configuration directory (such as `../outside.md`), the message is "PATH has an
  error: not a file a configuration may hold: its path leaves the
  configuration". When multiple errors occur, the command line prefixes them
  with "the configuration NAME cannot be used:" and joins them with "; ", while
  the web UI joins them with a single space into one message.

## GitHub isolation

During a trial, `gh` in a session cannot read the task's repository on GitHub.

- **Repository-matching requests.** A request references the task's repository
  in either of two ways:
  - it contains the full owner and repository name together as `OWNER/NAME`;
  - its body contains the owner and repository name as separate whole quoted
    values.

  Matching ignores letter case and percent-encoding. Requests for longer
  repository names, such as `OWNER/NAME-docs`, do not match.
- **Filtering `gh` requests.** Linewright blocks every `gh` request from a
  session that references the task's repository. It forwards all other requests
  to GitHub unchanged and returns GitHub's responses unchanged.
- **Refusal response.** A blocked request tells the agent that the repository on
  GitHub is not available in a trial.

## Trial output

A trial writes everything it did and any score it received to its output
directory as plain files.

| Part | Contents |
| --- | --- |
| `outcome` | The run's outcome ([Ending](runs.md#ending)) |
| `sessions` | The session records Linewright keeps for a run ([Ending](runs.md#ending)), stored as files |
| `writes` | Each write Linewright would have made to GitHub, in order, such as comments, labels, issues or the pull request |
| `stages` | The stages the run went through, in order, each with its outcome |
| `commits` | A git repository containing the branch Linewright would have pushed, if the run pushed a branch |
| `build` | The output and duration of the environment build, if the trial built the environment |
| `cost` | Total trial duration from start to end (including any environment build), plus the cost of the trial's run and of each stage in the run if the trial has a run ([Cost](runs.md#cost)) |
| `Linewright` | The Linewright version that ran the trial |
| `task` | The ID of the run from which the trial's task was captured |
| `configuration` | A copy of the trial's configuration, if it had one ([Configurations](#configurations)) |
| `score` | The trial's score, if a scorer produced one ([Scoring](#scoring)) |

- **Attachments.** Any attachment referenced by a write is stored as a file in
  the trial output, and the write's Markdown links to it by relative path.
- **Item numbers.** Issues and pull requests opened by the run take sequential
  numbers starting above the highest item number in the task.

## Scoring

A scorer is an agent running in its own session that scores a trial's output
against the task's criteria and checks whether any session of the trial learned
how the work turned out.

- **Eligible trials.** Linewright runs the scorer only on trials whose run ended
  `done`.
- **Scorer settings.** The scorer's session takes its settings from the `scorer`
  mapping ([Session settings](operation.md#session-settings)).
- **Trial rules.** The rules of [Trials](#trials) apply to a scorer with its
  session in place of the trial's run, except for the rules on store writes and
  run storage.
- **Scorer `gh` access.** The scorer's session uses the same restricted `gh` as
  a trial session ([GitHub isolation](#github-isolation)).
- **Scorer clone.** If the trial's run pushed a branch, Linewright checks out
  that branch from the trial output's `commits` repository; otherwise, the clone
  checks out the head of the task's default branch.
- **Isolated output copy.** Each scorer session reads the trial from a dedicated
  copy in a directory separate from the trial output. The copy contains only the
  outcome, session records, writes and referenced attachments at their original
  relative paths. Linewright removes the copy using the same cleanup rules as a
  run's clone ([Clones and branches](runs.md#clones-and-branches)). Changes the
  scorer makes to its copy do not alter the trial output.
- **Scorer prompt.** Linewright fills the placeholders below in its built-in
  prompt [`prompts/scorer.md`](prompts/scorer.md), appends
  [`prompts/parts/result.md`](prompts/parts/result.md) with Linewright's
  [`prompts/scorer.schema.json`](prompts/scorer.schema.json) as `{{schema}}`
  ([Contract](runs.md#contract)), and sends the prompt to the scorer:

  | Placeholder | Value |
  | --- | --- |
  | `{{facts}}` | Standard prompt facts ([Contract](runs.md#contract)) |
  | `{{target}}` | The task's target: "the stage NAME" (where `NAME` is the stage's name) or "the whole pipeline" |
  | `{{criteria}}` | The task's criteria |
  | `{{trial}}` | [`prompts/parts/trial-output.md`](prompts/parts/trial-output.md), with `{{outcome}}`, `{{sessions}}` and `{{writes}}` set to the paths of the outcome, session records and writes inside the scorer's copy |

- **Scorer result.** The scorer's session ends with a result matching
  [`prompts/scorer.schema.json`](prompts/scorer.schema.json), which Linewright
  supplies to the session. Linewright validates the result and handles session
  failures just as it does for a stage session ([Contract](runs.md#contract),
  [Ending](runs.md#ending)), except that it writes nothing to any item.
- **Score contents.** Linewright stores the score in the trial output, separate
  from the trial's sessions, with these parts:

  | Part | Contents |
  | --- | --- |
  | `correctness` | `pass` if the output meets every criterion, or `fail` if it does not, with the scorer's reasoning |
  | `leak` | Whether a session of the trial learned how the work turned out, with the scorer's reasoning and the tool calls showing the leak |
  | `session` | The scorer's session record |
  | `Linewright` | The Linewright version that ran the scorer |

- **Missing scores.** In the cases below, the scorer produces no score and
  Linewright discards the scorer's work. The first matching row supplies the
  reason:

  | Condition | Reason |
  | --- | --- |
  | The scorer gives up | "The scorer gave up: REASON", where `REASON` is the reason the scorer gave |
  | The scorer's session ends without an accepted result | "The scorer's session ended without a score: REASON", where `REASON` is the session failure reason ([Ending](runs.md#ending)), followed by the tail of the session's log |
  | Linewright cannot build the scorer's environment | "The scorer's environment could not be built.", followed by the tail of the build's log |
  | Linewright cannot save the score | "The score could not be kept: ERROR", where `ERROR` is the filesystem error |
  | The scorer stops for any reason other than cancellation or a restart | "The scorer stopped unexpectedly." |

## Benchmark runs

A benchmark run runs and scores trials of every task in a benchmark under each
of its configurations. Its repetition count determines how many trials it runs
for each task under each configuration.

- **Web UI.** [New benchmark run](#new-benchmark-run) launches a benchmark run,
  and [Benchmark run](#benchmark-run) follows its progress, displays its results
  and cancels it.
- **Configurations.** The first configuration is always `as-is`, which contains
  no files or settings ([Configurations](#configurations)). A maintainer adds
  the remaining configurations, each with a name
  ([Names and IDs](#names-and-ids)), and can rename any configuration other than
  `as-is` before or after launch.
- **Repetitions.** One or more, defaulting to 1.
- **Launch.** At launch, the benchmark run records the benchmark's tasks and
  criteria, the configurations and the repetition count. Later edits to the
  benchmark or its tasks do not alter the benchmark run, except for displayed
  task names ([Task names](#benchmark-runs)). Linewright rejects launching a
  benchmark run on a benchmark with no tasks, with an invalid configuration, or
  before Linewright's first poll after `serve` started.
- **Task names.** A benchmark run displays each task under its current name, or
  under the name it had when removed if someone removed it after launch.
- **Trial names.** Outside the nested rows for a task and configuration
  ([Benchmark run](#benchmark-run)), Linewright names a trial as
  "trial N of TASK under CONFIGURATION", where `N` is the repetition number
  and `TASK` and `CONFIGURATION` are the task and configuration names.
- **Holds.** Drain, usage limits and stopping apply to trials and scorers just
  as they apply to pipeline runs ([Holds](runs.md#holds),
  [Usage limit](runs.md#usage-limit), [Stopping](operation.md#stopping)). Other
  holds do not block trials or scorers.
- **Trial order.** Trials start one repetition at a time. Within a repetition,
  trials start task by task in benchmark order ([Benchmarks](#benchmarks-1)),
  and for each task, configuration by configuration. Every configuration
  therefore has trials on the same tasks if a benchmark run stops early.
- **Concurrency.** At most `max-trials` trials and scorers across benchmark runs
  run concurrently. No trial or scorer starts while a pipeline run is waiting
  for a slot under `max-runs`.
- **Unscored trials.** A trial has no score when Linewright refuses its task
  ([Trials](#trials)), when its environment build fails, when its run ends
  `failed` or `cancelled`, or when its scorer produces no score. The benchmark
  run displays the reason and does not retry the trial.
- **Interrupted trials.** A trial whose run or scorer is interrupted by a
  restart records no reason and restarts automatically
  ([Restart recovery](#benchmark-runs)).
- **Canceled trials.** When a maintainer cancels a benchmark run, Linewright
  cancels every trial in it that has neither a score nor an unscored reason. Any
  in-flight trial run stops and counts as ended. A canceled trial records no
  reason, even when cancellation stops its run or scorer, and keeps any run cost
  accrued before stopping. Configuration figures ([Results](#results)) exclude
  trials whose run never started or was stopped by cancellation.
- **Restart recovery.** Once `serve` is running, the benchmark run restarts
  every trial and scorer interrupted by the restart. A restarted trial writes to
  a fresh output directory.
- **Output path.** Linewright stores each trial's output in
  `benchmark-runs/ID/CONFIGURATION/TASK/REPETITION/` under the work directory,
  where `ID` is the benchmark run ID, `CONFIGURATION` is the configuration ID
  and `TASK` is the task ID ([Trial output](#trial-output)).

| State | Event | Next | Effect |
| --- | --- | --- | --- |
| running | A hold blocks the next trial or scorer | waiting | The benchmark run displays what it is waiting for |
| running | The next trial or scorer waits for a slot under `max-trials`, or yields to a pipeline run waiting under `max-runs` | waiting | The benchmark run displays what it is waiting for |
| waiting | The hold lifts or a slot frees up | running | The next trial or scorer starts |
| running | The last trial or scorer ends | ended | The benchmark run's results are complete |
| running | A maintainer cancels the benchmark run | cancelled | In-flight trials and scorers stop |
| waiting | A maintainer cancels the benchmark run | cancelled | In-flight trials and scorers stop |

### Trial states

Each trial has a state name determined by the first matching row below:

| Trial condition | State |
| --- | --- |
| Canceled ([Canceled trials](#benchmark-runs)) | "cancelled" |
| Run or scorer was interrupted by a restart and has not restarted yet | "waiting" |
| Linewright refused the trial's task | "no score" |
| Environment build failed | "no score" |
| Run ended `failed` or `cancelled` | "no score" |
| Scorer produced no score | "no score" |
| Scored `pass` with no leak | "pass" |
| Scored `fail` with no leak | "fail" |
| Scored with a leak | "leak" |
| Scorer is running | "scoring" |
| Run ended `done` | "waiting" |
| Environment build or run is running | "running" |
| Not yet started | "waiting" |

When a trial has a reason for lacking a score
([Unscored trials](#benchmark-runs)), its unscored reason comes from the
matching row below:

| Cause | Reason |
| --- | --- |
| Linewright refused the trial's task | "Linewright cannot run the task: WHY", where `WHY` is the refusal reason from [Trials](#trials) |
| The trial's environment build failed | "The build of its environment failed." |
| The trial's run ended `failed` or `cancelled` | "The run's outcome: OUTCOME", where `OUTCOME` is the run's outcome ([Ending](runs.md#ending)) |
| The trial's scorer produced no score | the scorer failure reason from [Scoring](#scoring) |

### Results

Benchmark run results report the following figures for each configuration.

| Figure | Definition |
| --- | --- |
| `pass rate` | Among the configuration's scored trials without a leak, the share whose `correctness` is `pass` |
| `passes` | For each task, how many of the configuration's scored trials without a leak passed |
| `cost` | Mean and total cost across the configuration's trials that have a cost ([Cost](runs.md#cost)), plus how many trials lack a cost |
| `cost by stage` | For each target stage that the configuration's trials went through, mean stage cost across trials with a cost for that stage |
| `time` | Mean and total duration across the configuration's trials |
| `leaks` | How many of the configuration's scored trials had a leak |
| `unscored` | How many of the configuration's trials finished with no score for a reason under [Unscored trials](#benchmark-runs) |

- **Target stages.** When the target is the whole pipeline, a configuration's
  target stages are the agent stages and groups in its pipeline's `stages`. When
  the target is a group in a configuration's pipeline, its target stages are the
  agent stages and groups in that group's `stages`. When the target is an agent
  stage in a configuration's pipeline, that configuration has no target stages.
  Each group among the target stages counts as a single stage with its group
  cost ([Cost](runs.md#cost)).
- **Missing figures.** Any pass rate, per-task pass count or mean with zero
  trials to count is absent.
- **Scorer cost.** Total scorer cost, taken from the scorers' session records,
  is reported for the benchmark run as a whole rather than per configuration.

## Command-line benchmarks

Read-only commands work whether or not `serve` is running. Every command below
exits like the monitoring commands ([Output](operation.md#output)) and reports
missing benchmarks, tasks or benchmark runs the same way monitoring commands
report missing items or runs. `BENCHMARK` and `TASK` are IDs
([Names and IDs](#names-and-ids)), and a task not belonging to `BENCHMARK` is
treated as nonexistent.

| Command | Purpose |
| --- | --- |
| `lw benchmarks` | List all benchmarks with their IDs |
| `lw benchmark add NAME [--stage STAGE]` | Create a benchmark targeting `STAGE` (or the whole pipeline without `--stage`) and print its ID |
| `lw benchmark show BENCHMARK` | Display a benchmark's tasks (with IDs and criteria) and its benchmark runs |
| `lw benchmark rename BENCHMARK NAME` | Rename a benchmark |
| `lw benchmark edit-task BENCHMARK TASK [--name NAME] [--criteria FILE]` | Update a task's name, criteria or both; requires at least one of `--name` and `--criteria` |
| `lw benchmark remove-task BENCHMARK TASK` | Remove a task from a benchmark |
| `lw benchmark-run launch BENCHMARK [--configuration NAME=DIR]... [--repetitions N]` | Launch a benchmark run with `as-is` plus one configuration per `DIR` ([Configurations](#configurations)), where `NAME` is the text before the first `=` |
| `lw benchmark-run show ID` | Display a benchmark run's state, configurations (with IDs), trials and results |
| `lw benchmark-run rename-configuration ID CONFIGURATION NAME` | Rename a configuration in a benchmark run, where `CONFIGURATION` is the configuration's ID |
| `lw benchmark-run cancel ID` | Cancel a benchmark run |

- **Offline `serve`.** While `serve` is not running, `benchmark-run show`
  reports any `running` or `waiting` benchmark run as waiting for `serve`.
- **`benchmark show` output.** `benchmark show` prints one line per benchmark
  run: "benchmark run ID: STATE, launched TIME, pass rates LIST". `STATE`
  matches `benchmark-run show`, `TIME` uses the monitoring timestamp format
  ([Output](operation.md#output)), and `LIST` joins "NAME PASS-RATE" for each
  configuration with ", ". Each pass rate is a whole percentage such as
  "50%", or "none".
- **`benchmark-run show` output.** `benchmark-run show` prints these summary
  lines in order:

  | Line | Contents |
  | --- | --- |
  | "benchmark run: ID" | |
  | "benchmark: ID (NAME)" | The benchmark's ID and name |
  | "target: TARGET" | "the whole pipeline" or the stage's name |
  | "launched: TIME" | |
  | "ended: TIME" | Shown only once the benchmark run is `ended` or `cancelled` |
  | "state: STATE" | Formatted according to the state table below |
  | "repetitions: N" | |
  | "trials ended: N of M" | |
  | "cost: COST" | Total cost of all trials and scorers (such as "$0.70"), followed by ", N without a cost" if any lack a cost |
  | "scorers' cost: COST" | Total scorer cost, formatted like "cost: COST" |

  Next, for each configuration, the command prints these lines in order:

  | Line | Indent | Included |
  | --- | --- | --- |
  | "configuration ID (NAME):" | none | always |
  | "pass rate: PASS-RATE" | two spaces | always |
  | `FIGURES` | two spaces | always |
  | "cost by stage:" | two spaces | when the configuration's trials went through any target stages ([Results](#results)) |
  | "STAGE: mean COST", or "STAGE: none" for a stage with no cost | four spaces | under "cost by stage:", for each stage |
  | "task ID (NAME):" | two spaces | for each task, followed by the two rows below |
  | "passes: N of M", or "passes: none" | four spaces | under each task |
  | `FIGURES` | four spaces | under each task |

  After all configurations, the command prints one line per trial: "NAME
  (CONFIGURATION/TASK/REPETITION): STATE", where `CONFIGURATION` and `TASK` are
  the configuration and task IDs, `REPETITION` is the repetition number, and
  `NAME` is the trial's name ([Trial names](#benchmark-runs)).

  `FIGURES` consists of four lines: "cost: mean COST, total COST", "time: mean
  DURATION, total DURATION", "leaks: N" and "unscored: N". When there are no
  trials to count, the value of "cost" or "time" is "none". When `N` trials lack
  a cost, ", N without a cost" follows the counted cost figures; when `N` trials
  lack a time, ", N without a time" follows the counted time figures. Every
  `COST` is formatted in US dollars to the cent, such as "$0.05".

  | Benchmark run condition | `STATE` |
  | --- | --- |
  | `running` | "running" |
  | `ended` | "ended" |
  | `cancelled` | "cancelled" |
  | `waiting` because `serve` is not running | "waiting for serve" |
  | `waiting` for a hold | "waiting for HOLD" |
  | `waiting` because a pipeline run waits for a slot under `max-runs` | "waiting for the pipeline: a run waits for a place under max-runs" |
  | `waiting` for a slot under `max-trials` | "waiting for a place under max-trials: N of M in flight" |

  When multiple rows apply, `STATE` uses the first matching row. `HOLD` uses the
  hold text from [`lw explain`](board.md#lw-explain), such as "the drain, until
  `serve` restarts". When multiple holds are active, `HOLD` reports the
  highest-ranked hold ([Holds](runs.md#holds)).

  A trial's `STATE` starts with its state name ([Trial states](#trial-states)).
  When the state name is "no score", `STATE` is "no score. " followed by the
  trial's unscored reason ([Trial states](#trial-states)). If the trial has a
  run, `STATE` appends ", run OUTCOME, cost COST, took DURATION", using "none"
  for `COST` when the run lacks a cost. If the trial has a score, `STATE` then
  appends ", scorer's cost COST".

## Screens

| Screen | Reached from | Purpose |
| --- | --- | --- |
| Benchmarks | primary navigation ([Shell](shell.md)) | find a benchmark |
| New benchmark | "New" on Benchmarks | create a benchmark |
| Benchmark | selecting a benchmark on Benchmarks | view a benchmark's benchmark runs and tasks |
| Edit benchmark | "Edit" on Benchmark | rename the benchmark |
| New task | "New" on Benchmark's Tasks tab | capture a run into the benchmark |
| Task | selecting a task on Benchmark's Tasks tab | view, edit or remove a task |
| Edit task | "Edit" on Task | edit the task's name and criteria |
| New benchmark run | "New" on Benchmark's Runs tab | launch a benchmark run on the benchmark |
| Benchmark run | selecting a benchmark run on Benchmark, or the last benchmark run link on Benchmarks | follow a benchmark run, inspect its results or cancel it |
| Trial | "Run's transcript" or "Scorer's transcript" in an expanded trial row on Benchmark run | inspect a trial's run or scorer transcript |
| Remove task | "Remove" on Task | confirm removing the task |
| Edit configuration | "Edit" on a configuration row in Benchmark run | rename the configuration |
| Cancel benchmark run | "Cancel" on Benchmark run | confirm canceling the benchmark run |

### Benchmarks

- **Address.** `/benchmarks`.
- **Layout.** A single table of benchmarks.
- **New.** A `btn-primary` [button](components.md#button) labeled "New" in the
  screen's buttons ([Shell](shell.md)) that opens
  [New benchmark](#new-benchmark).
- **Benchmarks table.** A [table](components.md#table):
  - Name: "Benchmarks", hidden from the screen.
  - Filters: Name and Target, defined below.
  - Columns: the columns below, all left-aligned.
  - Rows: one row per benchmark, sorted by name using the Unicode Collation
    Algorithm.
  - Row screen: [Benchmark](#benchmark) for that benchmark.

  | Column | Contents |
  | --- | --- |
  | Benchmark | The benchmark's name |
  | Target | The benchmark's target, formatted as below |
  | Last benchmark run | The launch time of the benchmark's latest benchmark run, linked to that [Benchmark run](#benchmark-run), or empty if the benchmark has none |

- **Name filter.** A search `input` with leading icon `magnifying-glass` that
  fills the remaining width of the filter row. It matches benchmarks whose name
  contains the typed text, case-insensitively.
- **Target filter.** A `select` keeping benchmarks of the chosen target. It
  lists "Whole pipeline", followed by every stage targeted by at least one
  benchmark in alphabetical order by stage name.
- **Target display.** A target displays as its stage name, or as "Whole
  pipeline".

### New benchmark

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New benchmark".
  - Fields: "Name" (`input`) and "Target" (`select`, choosing from "Whole
    pipeline" followed by the agent stages and groups of the last valid pipeline
    `serve` loaded, in pipeline-file order, defaulting to "Whole pipeline").
  - Submit button: "Create", with icon `plus`.
- **Refusals.** Displays the matching refusal message from
  [Benchmarks](#benchmarks-1).

### Benchmark

- **Address.** `/benchmarks/ID`.
- **Layout.** The heading at the top, followed by tabs for the benchmark's
  benchmark runs and tasks.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: the benchmark's name.
  - Line: the benchmark's target.
- **Edit.** A [button](components.md#button) labeled "Edit" in the screen's
  buttons ([Shell](shell.md)) that opens [Edit benchmark](#edit-benchmark).
- **Tabs.** DaisyUI `tabs` in the `tabs-border` style showing "Runs", then
  "Tasks". The screen opens on Runs, or on Tasks while the benchmark has no
  benchmark runs:
  - **Addresses.** Each tab's address appends `/` and the lowercase tab name to
    the screen's address, such as `/benchmarks/ID/tasks`.
  - **Links.** Screen links carry the active tab just as table links carry
    filters ([Filters](components.md#filters)). A link without a tab opens on
    the default tab above.
- **Runs.** A [table](components.md#table) filling the Runs tab:
  - Name: "Runs", shown by the tab instead of the table header.
  - Buttons: when the benchmark has tasks, a `btn-primary`
    [button](components.md#button) labeled "New" that opens
    [New benchmark run](#new-benchmark-run).
  - Columns: the columns below, with Tasks, Configurations, Duration and Cost
    right-aligned and the remaining columns left-aligned.
  - Rows: one row per benchmark run, latest first.
  - Row screen: [Benchmark run](#benchmark-run) for that benchmark run.

  | Column | Contents |
  | --- | --- |
  | Launched | Launch time of the benchmark run |
  | State | [Status badge](components.md#status-badge) for the benchmark run's state ([Benchmark run](#benchmark-run)) |
  | Tasks | Number of tasks in the benchmark run |
  | Configurations | Number of configurations in the benchmark run |
  | Duration | The benchmark run's duration ([Benchmark run](#benchmark-run)) |
  | Cost | The benchmark run's cost ([Benchmark run](#benchmark-run)) |

- **Tasks.** A [table](components.md#table) filling the Tasks tab:
  - Name: "Tasks", shown by the tab instead of the table header.
  - Buttons: a `btn-primary` [button](components.md#button) labeled "New" that
    opens [New task](#new-task).
  - Columns: the columns below, all left-aligned.
  - Rows: one row per task, in benchmark order ([Benchmarks](#benchmarks-1)).
  - Row screen: [Task](#task) for that task.

  | Column | Contents |
  | --- | --- |
  | Task | The task's name, with the first line of its criteria underneath in `text-sm`, `font-normal` and `secondary-text` |
  | Captured from | The captured run's ID as a daisyUI `link` (`link-hover`) to its [Run](runs.md#run) screen |

### Edit benchmark

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit benchmark".
  - Fields: "Name" (`input`).
- **Refusals.** Displays the matching refusal message from
  [Benchmarks](#benchmarks-1).

### Task

- **Address.** `/tasks/ID`.
- **Layout.** The heading at the top, followed by the task's facts and its
  criteria.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: the task's name.
  - Line: the task's target.
- **Buttons.** Two [buttons](components.md#button) in the screen's buttons
  ([Shell](shell.md)): "Edit" (which opens [Edit task](#edit-task)), followed by
  "Remove" (which opens [Remove task](#remove-task)).
- **Facts.** A [stats](components.md#stats) component showing these facts:

  | Fact | Contents |
  | --- | --- |
  | Captured from | The captured run's ID as a daisyUI `link` (`link-hover`) to its [Run](runs.md#run) screen |
  | Item | The task's item as an [item name](components.md#item-name), using the title it had at `start` |
  | Started | When the run or task stage started ([Tasks](#tasks)) |

- **Criteria.** A [card with icon](components.md#card-with-icon) (`max-w-3xl`):
  - Icon: `clipboard-document-check`.
  - Title: "Criteria".
  - Body: the full text of the task's criteria in `font-sans`, preserving line
    breaks and wrapping long lines (`whitespace-pre-wrap`).
- **After removal.** Confirming "Remove" opens the parent benchmark's Tasks tab
  with the [success message](components.md#success-message)
  "Removed the task NAME.".

### Edit task

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit task".
  - Fields: "Name" (`input`), followed by "Criteria" (`textarea`, 6 rows).
- **Refusals.** Duplicate task names in the benchmark display the same refusal
  message as during capture ([Capturing](#capturing)).

### New task

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New task in NAME".
  - Fields: the fields below.
  - Submit button: "Add task".

  | Field | Control | Contents |
  | --- | --- | --- |
  | Run | `select` | Lists the ID of each run eligible for capture under the benchmark's target ([Capturing](#capturing)), latest first. When no eligible run exists, the `select` is disabled, shows a single "No runs" option, and disables "Add task". |
  | Name | `input` | The task's name ([Names and IDs](#names-and-ids)) |
  | Criteria | `textarea` (6 rows) | The task's criteria |

### New benchmark run

- **Layout.** A wide [form dialog](components.md#form-dialog) (`max-w-3xl`):
  - Title: "New benchmark run on NAME".
  - Fields: "Configurations" (a `label` above the configuration stack and "Add a
    configuration" button), followed by "Repetitions" (a `w-24` numeric `input`
    defaulting to `"1"`), followed by the trial-count summary paragraph (`mt-2`,
    `aria-live="polite"`, formatted like "2 configurations × 4 tasks × 3
    repetitions: 24 trials").
  - Submit button: "Run benchmark", with icon `play`.
- **Configurations.** A vertical stack (`flex flex-col gap-3`) of `fieldset`
  boxes (`rounded-box border border-base-300 p-3`), starting with `as-is`. Each
  editable configuration box contains, from top to bottom:
  1. A responsive grid (`grid-cols-1 sm:grid-cols-4 gap-x-3`) of small fields:
     "Name" (`input-sm`, required), "model" (`input-sm`), "effort" (`select-sm`)
     and "session-timeout" (`input-sm`).
  2. When the repository has usable pipeline files, "Files" (a `label` above a
     full-width `select-sm` starting with "–" followed by each file path) above
     a vertical stack (`flex flex-col gap-2`) of opened file boxes.
  3. A "Remove" [button](components.md#button) (`btn-ghost`) that removes the
     configuration box.

  An "Add a configuration" [button](components.md#button) below the stack
  appends an editable configuration box at the end.
- **Settings.** "effort" chooses from the valid `effort` values
  ([Configuration](operation.md#configuration)). When the dialog opens, each
  setting starts at the pipeline-wide setting. Any setting left at its initial
  value or cleared is omitted from the configuration.
- **`as-is`.** The `as-is` configuration box uses `fieldset-legend` `"as-is"`
  and contains `"No changes: the pipeline as it is."` in `text-sm` and
  `secondary-text`, with no fields or "Remove" button.
- **Files.** Choosing a file path from "Files" appends a field labeled with the
  file path above a 12-row monospace `textarea` (`textarea-sm font-mono`)
  initialized with that file's repository contents when the dialog opened.
  Choosing another file closes the previously opened box if its text is still
  unchanged. Any file whose text remains unchanged is omitted from the
  configuration.
- **Refusals.** Aside from empty required fields
  ([Form dialog](components.md#form-dialog)), Linewright displays the messages
  below. Refusals for an empty benchmark or a launch before Linewright's first
  poll appear above the dialog buttons:

  | Condition | Message |
  | --- | --- |
  | Launch before Linewright's first poll | "Linewright can't launch a benchmark run before its first poll." |
  | Benchmark has no tasks | "The benchmark NAME has no tasks." |
  | Another configuration in the benchmark run has the same name | "Another configuration is named NAME." |
  | A configuration file has an error ([Configurations](#configurations)) | "FILE has an error: ERROR" |
  | A path escapes the configuration directory | "PATH has an error: not a file a configuration may hold: its path leaves the configuration" |
  | "session-timeout" is not a valid duration | "A session timeout is a duration, such as 6h." |
  | Repetitions is not a whole number of 1 or more | "Repetitions are a whole number, 1 or more." |

### Benchmark run

- **Address.** `/benchmark-runs/ID`.
- **Layout.** The heading at the top, followed by the benchmark run's facts, and
  then its results ([Results](#results)): the chart, the configurations table,
  the cost-by-stage table and the passes-by-task grid.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: "Benchmark run ID".
  - State: [status badge](components.md#status-badge) for the benchmark run's
    state.
- **Cancel.** While the benchmark run is `running` or `waiting`, a
  [button](components.md#button) labeled "Cancel" appears in the screen's
  buttons ([Shell](shell.md)) and opens
  [Cancel benchmark run](#cancel-benchmark-run).
- **State display.** Benchmark run states map to design-system statuses
  ([Status](design_system.md#status)): `running` shows as in flight, `waiting`
  as paused, `ended` as done and `cancelled` as cancelled.
- **Facts.** A [stats](components.md#stats) component showing these facts:

  | Fact | Contents | Shown |
  | --- | --- | --- |
  | Launched | Launch time of the benchmark run | always |
  | Ended | Time when the benchmark run ended or was canceled | once the benchmark run is `ended` or `cancelled` |
  | Duration | Time from launch to completion or cancellation, or up to the present while `running` or `waiting` | always |
  | Trials | Number of ended trials out of all trials in the benchmark run. A trial counts as ended once its run ends or its environment build fails, whether or not its scorer has ended. | always |
  | Cost | Total token cost across all trials and scorers in the benchmark run ([Cost](runs.md#cost)), followed by the count of ended trials without a cost if any lack one | always |
  | Scorers | Total token cost of the benchmark run's scorers ([Results](#results)) | always |
  | Waiting for | What the benchmark run is waiting for, such as "the claude usage limit, until 14:30" | while the benchmark run is `waiting` |

- **Chart.** A [card](components.md#card) plotting one point per configuration
  labeled with its name, with pass rate on the vertical axis and either mean
  trial cost or mean trial time on the horizontal axis. The card stacks two
  parts vertically, `gap-4` apart:
  - **Header row.** A horizontal row with `px-4 pt-4` containing the card's
    `card-title` and the horizontal-axis picker side by side, vertically
    centered and `gap-2` apart, wrapping when they do not fit. The `card-title`
    shows the `chart-bar` icon followed by "Pass rate vs". The picker is a small
    daisyUI `select` offering "Mean cost" and "Mean time", starting on "Mean
    cost".
  - **Plot.** The plot spans the left, right and bottom edges of the card at
    full card width in 480:260 proportions:
    - **Axes.** Lines along the left and bottom edges in `base-content/60`.
    - **Grid lines.** Horizontal lines across the plot at 50% and 100% pass rate
      in `base-content/10`, matching a daisyUI `divider`.
    - **Horizontal scale.** The horizontal scale runs from 0 to 110% of the
      largest mean so no point sits on the edge. When the largest mean is 0, the
      scale runs to $1 for cost and 1 second for time.
    - **Ticks.** Vertical-axis labels at 0%, 50% and 100%, and horizontal-axis
      labels at 0, half scale and full scale, in `text-xs` and `secondary-text`.
    - **Points.** Each plottable point is a `size-4` dot in `bg-primary` with a
      `border-2` in `base-200` (matching the card's background color). Its
      configuration name sits beside the point in `text-xs`: to the right by
      default, or to the left when the point lies in the rightmost 40% of the
      plot. Hovering over a point shows the configuration's name, pass rate and
      horizontal-axis mean in a daisyUI `tooltip`. Configurations missing a pass
      rate or horizontal-axis mean have no point.
    - **Empty state.** When the chart has no points, the plot omits axes, grid
      lines and ticks and displays "No results" in `secondary-text` at the
      center of the plot.
- **Configurations table.** A [table](components.md#table) modified so rows
  expand in place:
  - Icon: `adjustments-horizontal`.
  - Name: "Configurations".
  - Columns: the columns below, with Configuration and Pass rate left-aligned
    and the remaining columns right-aligned.
  - Rows: one row per configuration, highest pass rate first. Ties preserve
    benchmark-run order, and configurations without a pass rate appear last in
    benchmark-run order. Expanding a configuration row reveals one row per task;
    expanding a task row reveals one row per trial of that task under that
    configuration. Tasks and trials appear in the order the benchmark run starts
    them ([Benchmark runs](#benchmark-runs)).
  - Row buttons: on each configuration row, "Edit", which opens
    [Edit configuration](#edit-configuration).
- **In-place expansion.** Each expandable row begins with a `btn-ghost` `btn-xs`
  `btn-square` daisyUI `btn` showing `chevron-right` while closed and
  `chevron-down` while open. Screen readers announce what the button reveals,
  such as "Show the tasks of opus-high". Rows with nothing to expand omit the
  button while preserving an empty first cell. These toggle buttons occupy the
  first column (`w-0 pr-0`) under an empty `th`, shifting the row-name column to
  the second column. Inside the row-name column, task rows indent by `pl-8` and
  trial rows indent by `pl-12`. Table pagination counts only configuration rows,
  excluding expanded child rows.

  | Column | Configuration row | Task row | Trial row |
  | --- | --- | --- | --- |
  | Configuration | The configuration's name | The task's name | The trial's repetition, such as "Trial 2" |
  | Pass rate | The configuration's pass rate | The task's passes, such as "2 of 3" | The trial's state ([Trial status](#benchmark-run)) |
  | Mean cost | Mean cost for the configuration | Mean cost across the configuration's trials of the task | The trial's cost |
  | Total cost | Total cost for the configuration, plus how many of its trials lack a cost | Total cost across the configuration's trials of the task, plus how many lack a cost | |
  | Mean time | Mean duration for the configuration | Mean duration across the configuration's trials of the task | The trial's duration |
  | Total time | Total duration for the configuration | Total duration across the configuration's trials of the task | |
  | Leaks | Leak count for the configuration | Leak count across the configuration's trials of the task | |
  | Unscored | Unscored trial count for the configuration | Unscored trial count across the configuration's trials of the task | |

- **Cost by stage.** Shown when the target is the whole pipeline, or is a group
  in at least one configuration's pipeline, as a [table](components.md#table):
  - Icon: `banknotes`.
  - Name: "Cost by stage".
  - Columns: Stage (left-aligned), followed by one right-aligned column per
    configuration titled with its name, ordered to match the configurations
    table.
  - Rows: one row per target stage that at least one trial in the benchmark run
    went through ([Results](#results)), ordered by first appearance across the
    configurations' pipeline files.
  - Cells: mean cost of the row's stage under the column's configuration
    ([Results](#results)), formatted like Mean cost in the configurations table.
- **Trial status.** A trial row's Pass rate cell is a
  [status badge](components.md#status-badge) showing the trial's state name
  ([Trial states](#trial-states)) in the design-system status
  ([Status](design_system.md#status)) below:

  | State | Shows as |
  | --- | --- |
  | "cancelled" | cancelled |
  | "waiting" | paused |
  | "no score" | the run outcome's status ([Ending](runs.md#ending)) when the run ended `failed` or `cancelled`, and failed otherwise |
  | "pass" | done |
  | "fail" | failed |
  | "leak" | failed |
  | "scoring" | in flight |
  | "running" | in flight |

- **Trial details.** Expanding a trial row opens a full-width detail row
  spanning every column (`max-w-3xl space-y-3 text-sm`), stacking its score or
  unscored reason above its transcript links. Screen readers announce the toggle
  button as "Show the details of" followed by the trial's name
  ([Trial names](#benchmark-runs)).
- **Trial score.** If the trial has a score ([Scoring](#scoring)), the expanded
  row displays a vertical `space-y-1` key-value list of two rows (`flex gap-3`),
  each with a `w-24 shrink-0` label in `secondary-text` followed by its value:
  - "Correctness": `"pass"` or `"fail"` in `font-semibold`, followed by `". "`
    and the scorer's reasoning when present.
  - "Leak": `"yes"` or `"no"` in `font-semibold`, followed by `". "` and the
    scorer's reasoning when present, with any leaked tool calls listed below in
    a `space-y-1` list of [inline code](components.md#inline-code) items.
- **Unscored trial reason.** If the trial has a reason for lacking a score
  ([Trial states](#trial-states)), the expanded row displays `"No score. "`
  followed by that reason as a `whitespace-pre-wrap` paragraph.
- **Trial transcripts.** Once the trial's run has started, the expanded row
  shows a section with heading "Run" in `font-semibold` and a daisyUI `link`
  reading "Run's transcript" opening [Trial](#trial). Once the trial's scorer
  has started, it shows a second section with heading "Scorer" in
  `font-semibold` and a daisyUI `link` reading "Scorer's transcript" opening
  [Trial](#trial).
- **Passes-by-task grid.** A [table](components.md#table):
  - Icon: `table-cells`.
  - Name: "Passes by task".
  - Columns: "Task", followed by one column per configuration in the order of
    the configurations table, all left-aligned.
  - Rows: one row per task. Each cell displays the task's passes under that
    configuration (such as "2 of 3", or "–" when absent), followed by `", 1
    leak"` or `", N leaks"` when the leak count is non-zero and `", N unscored"`
    when the unscored trial count is non-zero.

### Trial

- **Address.** `/benchmark-runs/ID/CONFIGURATION/TASK/REPETITION/run` for a
  trial's run transcript, or `.../scorer` for its scorer transcript.
- **Layout.** Stacked from top to bottom: the heading, the verbose switch, and
  the transcript.
- **Heading.** A [heading](components.md#heading) with no icon:
  - Title: `"Trial N of TASK under CONFIGURATION's run"` (or `"...'s scorer"`).
  - Line: `"Trial N of TASK under CONFIGURATION of benchmark run ID: its run's
    transcript, or its scorer's"` (swapping `"run's"` and `"scorer's"` on the
    scorer transcript), where `"benchmark run ID"` is a daisyUI `link` to
    [Benchmark run](#benchmark-run) and the other transcript's name is a daisyUI
    `link` to its Trial screen.
- **Verbose switch.** A `role="switch"` link (`inline-flex items-center gap-2`)
  containing a small daisyUI `toggle` (`toggle-sm`) followed by "verbose",
  reopening the screen with verbose mode toggled.
- **Transcript.** A [transcript](components.md#transcript), shown in verbose
  mode while the verbose switch is on.
- **Following.** Follows an in-flight transcript and shows the "Jump to the
  latest entry" button while scrolled up, as on [Run](runs.md#run).
- **Unstarted transcript.** Opening a trial transcript that has not started yet
  displays `"the trial CONFIGURATION/TASK/REPETITION of benchmark run ID has not
  begun"` in place of the transcript.

### Remove task

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Remove the task NAME and its directory?"
  - Dismiss button: "Cancel".
  - Confirm button: "Remove".

### Edit configuration

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit configuration".
  - Fields: "Name".
- **Refusals.** Duplicate configuration names display the same refusal message
  as on [New benchmark run](#new-benchmark-run).

### Cancel benchmark run

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Cancel benchmark run ID? This stops its running trials and
    scorers."
  - Dismiss button: "Keep running".
  - Confirm button: "Cancel".

## Out of scope

- Capturing data that a stage reads directly from GitHub on its own, such as a
  check's full log.
- Running the runs that a trial's writes would start, such as a run on the
  checks of a pull request that the trial opened.
- Giving the scorer a reference pull request for comparison.
- Testing pipeline stage transitions by substituting synthetic results for agent
  results.
- Capturing a run whose input record lacks a part by reading that part from
  GitHub after the fact.
- Blocking trial sessions from reading the task's GitHub repository through
  means other than `gh`.
- Blocking trial sessions from reading external copies of the task's repository
  on GitHub, such as forks or search results.
- Blocking `gh` requests that reference the task's repository solely by its
  GitHub repository ID.
- Overriding setup settings, the maintenance command or session environment
  variables in a configuration.
- Scoring a trial against anything other than its task's criteria.
- Combining scores from multiple scorers on a single trial.
- Checking a scorer's scores against scores given by a person.
- Removing benchmarks or benchmark runs.
- Recommending a configuration.
- Reporting whether differences between configurations exceed chance.
- Copying a configuration's files or settings into the repository or into
  operator settings.
- Adding a standalone task that belongs to no benchmark into a benchmark.
- Copying a task or benchmark to another Linewright instance.
- Displaying a task's history across benchmark runs on the Task screen.

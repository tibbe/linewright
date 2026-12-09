# Benchmarks

How well a pipeline works depends on the pipeline's stages, and on the prompts,
the settings and the models of those stages. A change to one of these things
can help some work and harm other work. The change can also change what the
work costs. Benchmarks let a maintainer try a change on work that Linewright
has already done, before the change reaches new work. The maintainer then sees
whether the change helps and what the change costs.

For example, a maintainer finds that the design of #812 cut the work badly.
The maintainer captures the design stage of that run as a task, with what a
good design would have done. Then the maintainer tries a change to the prompt
of the design stage. The maintainer sees whether the change fixes #812 without
harm to the maintainer's other design tasks, and what the change costs.

## User Stories

1. As a maintainer, I want to capture a run, or one stage of a run, from the
   run's screen, so that I can run that work again on the same input.
2. As a maintainer, I want a task to hold only what Linewright gave the task's
   run, and nothing from after the run started, so that a trial of the task has
   nothing that shows how the work turned out.
3. As a maintainer, I want a task to stay usable while Linewright changes, so
   that tasks that someone captured long ago still measure the pipeline as the
   pipeline is today.
4. As a maintainer, I want to say what a good result is when I capture a task,
   so that a scorer can score results against that good result.
5. As an agent, I want to capture a task from the command line, so that I can
   build tasks without the UI.
6. As a maintainer, I want to run a task again with a changed setting, prompt
   or pipeline, so that I see what the change does to real work.
7. As a maintainer, I want Linewright to write nothing to GitHub in a trial, so
   that I can try a change and leave the repository as it is.
8. As an agent, I want the output of a trial as plain files, so that I can read
   the output, score the output and change the prompts.
9. As a maintainer, I want Linewright to keep the `gh` of a trial's session from
   the task's repository on GitHub, so that the session cannot read how the
   work turned out.
10. As a maintainer, I want a scorer to say whether the output of a trial meets
    the criteria of the task, so that I know whether a change helped, and I do
    not have to read every output.
11. As a maintainer, I want the scorer to tell me when a session learned how
    the work turned out, so that I do not trust that trial.
12. As a maintainer, I want a trial to say what the trial cost, so that I can
    compare two changes by their cost and not only by their results.
13. As a maintainer, I want to keep the tasks of one target together in a
    benchmark, so that I can run those tasks together.
14. As a maintainer, I want to run a benchmark under several configurations in
    the UI and see the results of the configurations side by side, so that I
    can tell which change helps across real work.
15. As a maintainer, I want to run each task more than once, so that a lucky
    or unlucky trial does not decide.
16. As an operator, I want benchmark runs to let the runs of the pipeline go
    first, so that benchmark runs do not keep the factory waiting.
17. As a maintainer, I want to name tasks and benchmarks in plain words, such
    as "Design an HTTP caching solution for images", so that I can tell the
    tasks and the benchmarks apart at a glance.
18. As a maintainer, I want to change the name and the criteria of a task after
    I capture the task, so that the later benchmark runs of the task score
    against what I mean.
19. As a maintainer, I want to see what each stage of a trial cost, so that I
    know where the cost of a pipeline goes.
20. As a maintainer, I want a benchmark of a group of stages, so that I measure
    one piece of work and not each stage that does a part of that work.

## Names and IDs

Each task, benchmark and configuration has a name and an ID. A person gives the
name, and Linewright gives the ID
([Names are for people](product.md#solution)).

- **A name.** A name is one line of letters, digits, punctuation, symbols and
  spaces, of any script: the characters that the FreeformClass of PRECIS
  (RFC 8264) allows.
- **A clean name.** Linewright cleans each name that Linewright gets, and keeps
  the clean name. Linewright turns each white-space character that a name does
  not hold, such as a line break, into a space. Linewright removes each other
  character that a name does not hold. Then Linewright turns each sequence of
  spaces into one space, and removes the space at each end.
- **No name.** A name that holds nothing once Linewright has cleaned the name
  is no name. Linewright refuses a task, a benchmark or a configuration with no
  name, and Linewright refuses a change to no name. On a screen, the field of
  such a name gets the message of a required field that is empty
  ([Form dialog](components.md#form-dialog)).
- **One of each name.** No two benchmarks have the same name. No two tasks of
  a benchmark have the same name. No two configurations of a benchmark run have
  the same name. Two names are the same when they hold the same characters in
  the same order, and letter case counts.
- **The ID of a benchmark or a task.** A number. Linewright numbers the
  benchmarks from 1, in the order in which the benchmarks come to exist.
  Linewright numbers the tasks from 1 in the same way. Linewright never gives an
  ID again, even after Linewright removes the benchmark or the task of that ID.
- **The ID of a configuration.** The configuration's place in the
  configuration's benchmark run, from 1 for `as-is`
  ([Benchmark runs](#benchmark-runs)).
- **Where an ID shows.** An ID shows in addresses, in paths under the work
  directory, on the command line, and in "No such" for a thing that does not
  exist ([Edit dialog](components.md#edit-dialog)). Everywhere else, a screen
  names a thing by the thing's name.

## Tasks

A task holds what Linewright gave a run, or one stage of a run, as those things
were then: the items, what started the run, the repository and the
repository's properties. A task also holds what a good result is.

| Part       | Holds                                                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| target     | the agent stage or the group that the task targets, by the stage's name, or the whole pipeline                                        |
| start      | when the run started or, for a task of a stage, when the run came to the agent stage or entered the group                             |
| entry      | for a task captured from a group, the stage at which the run entered the group at the start, by the stage's name                      |
| items      | the items from which Linewright fills `{{item}}` ([Contract](runs.md#contract)), each item with the comments, reviews and threads that the item had before the start |
| event      | what started the run, from which Linewright fills `{{event}}`                                                                         |
| sessions   | for a task of a stage, the record of each session of the stage's workers that the run had at the start, up to the start               |
| repository | the default branch's head at the start and, where the run's branch held earlier work, the branch's head, with the history of each head |
| properties | the repository's properties ([The repository's properties](repository.md#the-repositorys-properties))                                |
| criteria   | what a good result is, in the capturer's words                                                                                        |
| run        | the ID of the run that the task is a capture of                                                                                       |
| name       | the task's name ([Names and IDs](#names-and-ids))                                                                                     |

- **The target.** A trial of a task of a stage runs that stage, even where the
  pipeline of the trial starts another stage on the task's event.

- **The entry.** A run that comes to a group from outside enters at the group's
  `start` ([Groups](pipeline.md#groups)). When `on` starts a run at a stage
  inside a group, at any depth, the run enters the group at that stage
  ([What starts a run](pipeline.md#what-starts-a-run)).
- **The stage's workers.** A task captured from an agent stage uses that
  stage's worker. A task captured from a group uses the workers of all agent
  stages inside the group, at any depth.
- **As GitHub and git give the parts.** Linewright keeps the items, the event
  and the properties as GitHub's API gives those parts. Linewright keeps the
  commits as git gives the commits. So a change to how Linewright reads those
  parts leaves the task usable.
- **The repository.** A bare git repository in the task.
- **The criteria.** Criteria that hold only white space are no criteria.
- **A directory.** A task is a directory. The directory holds each part of the
  task other than the task's name. The task's criteria are a file in the
  directory.

## Recording a run's input

Each run records the run's input, as GitHub gave the input then. The run records
the input at the run's start, and again as each agent stage of the run starts
and as the run enters each group. The record holds the items, the event, the
properties and the heads of the run's branches. Linewright keeps the record for
as long as Linewright keeps the run ([Runs](runs.md#ending)).

## Capturing

A capture of a run writes a task of the run, whatever the run's outcome. The
benchmark that the task goes into decides what Linewright captures: the whole
run, or one stage of the run.

- **Where.** The task is in `tasks/` under the work directory, in a directory
  with the task's ID as the directory's name.
- **Into a benchmark.** A capture puts the task into a benchmark, with that
  benchmark's target ([Benchmarks](#benchmarks-1)).
- **A stage.** A benchmark of a stage takes a run that went through that stage.
  Where the run went through the stage more than once, as in a loop, the task
  captures the first visit. A run went through a group when the run entered the
  group at any stage inside the group.
- **From the UI.** [Run](runs.md#run) and [New task](#new-task).
- **From the command line.**
  `lw capture ID --benchmark BENCHMARK --name NAME --criteria FILE`, where
  BENCHMARK is the benchmark's ID. `lw capture` writes the task's ID, and exits
  as the monitoring commands do ([Output](operation.md#output)).
- **Without criteria.** Linewright refuses a capture that has no criteria.
- **The name.** The capturer gives the name ([Names and IDs](#names-and-ids)).
- **The commits.** Linewright fetches the commits from GitHub.
- **All or nothing.** A capture that fails, such as for a commit that GitHub no
  longer has, writes nothing and says why.
- **Before the first poll.** Linewright refuses a capture until Linewright's
  first poll since `serve` started.
- **Refusals on a screen.** [New task](#new-task) and [Run](runs.md#run) give
  these messages for the refusals of a capture, other than for a required field
  that is empty ([Form dialog](components.md#form-dialog)). A refusal of a run,
  and a refusal of a capture before Linewright's first poll, show the refusal's
  reason above the buttons.

  | Refusal                                              | Message                                                       |
  | ---------------------------------------------------- | ------------------------------------------------------------- |
  | a name that another task of the benchmark has        | "A task named NAME already exists in BENCHMARK."              |
  | a run that did not go through the benchmark's stage  | "Run ID did not go through STAGE, and BENCHMARK holds tasks of STAGE." |
  | a run that recorded no input                         | "Run ID recorded no input."                                   |
  | a run whose record lacks a part                      | "The record of run ID lacks PART."                            |
  | a run that does not exist                            | "No such run ID."                                             |
  | a capture before Linewright's first poll             | "Linewright can't capture a run before its first poll."       |

## Benchmarks

A benchmark is a named set of tasks of one target. A maintainer makes a
benchmark in the UI, captures runs into the benchmark and launches benchmark
runs on the benchmark.

- **The name.** Whoever makes the benchmark gives the benchmark's name at that
  time ([Names and IDs](#names-and-ids)).
- **The target.** A benchmark's target is an agent stage or a group in the
  pipeline, identified by the stage's name, or the whole pipeline. Whoever
  creates the benchmark chooses the target at that time.
- **One benchmark for each task.** A task belongs to the benchmark that the
  capture put the task into. A run that someone captures into two benchmarks
  gives two tasks, each task with the task's own criteria.
- **The order of a benchmark's tasks.** The order in which the captures put the
  tasks into the benchmark, oldest first.
- **Changes.** A maintainer can change a benchmark's name, and a task's name
  and criteria. Linewright refuses a change to no criteria ([Tasks](#tasks)).
- **The removal of a task.** When a maintainer removes a task from the task's
  benchmark, the task is gone.

## Trials

A trial runs the target of a task on that task as `serve` would: one stage, or
the whole pipeline. Linewright reads from the task in place of GitHub, and
writes to the output of the trial in place of GitHub.

- **A trial of an agent stage.** When the task's target is an agent stage in
  the trial's pipeline, the trial runs that stage and ignores any `entry` on
  the task. The trial ends with the stage's result and the outputs of that
  result. If the task has a recorded session for the stage's worker, the stage
  continues in a copy of that session.
- **A trial of a group.** When the task's target is a group in the trial's
  pipeline, the trial enters the group at the task's `entry`, or at the group's
  `start` when the task has no `entry`. Where `entry` lies inside inner groups
  of the target group, the trial's run is in those inner groups as well. The
  trial follows each stage's `next` as a run does, and ends with the target
  group's outcome when that group ends, or earlier when the trial's run fails
  or comes to a wait. For each worker with a recorded session in the task, that
  worker's stages continue in a copy of that session.
- **A trial of the whole pipeline** starts where the pipeline's `on` sends the
  task's event ([What starts a run](pipeline.md#what-starts-a-run)). The trial
  ends when the trial's run ends or comes to a wait. No check runs in a trial,
  and nobody reviews.
- **What a later stage gets.** In a trial of a group or of the whole pipeline,
  Linewright sends each later stage the task's items, updated with the writes
  that earlier stages of the trial made to those items.
- **The pipeline of a trial.** The repository's files as a run would use the
  files ([Linewright's files](repository.md#linewrights-files)), from the
  default branch as the branch is at the launch of the benchmark run. The files
  of the trial's configuration replace those files
  ([Configurations](#configurations)). So every trial of a benchmark run that
  has the same configuration has the same pipeline.
- **Labels.** In a trial, the repository has every label.
- **The environment.** A trial builds the trial's environment from the head of
  the task's default branch. A later trial from the same head uses that
  environment, unless the setup command, or a variable that the setup command
  runs with, has changed since the build ([Building](sessions.md#building)).
- **A build in progress.** A trial that needs an environment that another trial
  builds waits for that build.
- **Old environments.** When a trial starts, the trial removes each trial
  environment that is older than `setup.max-age` and that no trial uses.
- **A failed build.** A build that fails ends the trial before the trial's run.
- **The clone of a trial.** The `origin` of the clone is a copy of the task's
  repository.
- **What GitHub decides.** In a trial, each write succeeds as a write that
  GitHub allows, such as an assignment.
- **Where Linewright keeps the run.** Linewright keeps the run of a trial only
  in the trial's output. The run records no input: the task is the run's input.
- **`max-runs`.** `serve` does not count the run of a trial toward `max-runs`.
- **A task that Linewright cannot run.** Linewright refuses a task that lacks a
  required part, or that has a part that Linewright cannot read. Linewright
  refuses a task whose target stage is neither an agent stage nor a group in the
  trial's pipeline. Where the target is a group in the trial's pipeline and the
  task has an `entry`, Linewright refuses the task if that group contains no
  stage named `entry` at any depth. Linewright also refuses a task of the whole
  pipeline whose event fits no entry of the `on` of that pipeline. The trial
  then has no score ([A trial without a score](#benchmark-runs)), and the
  trial's reason is one of these:

  | The task | Why |
  | --- | --- |
  | lacks a required part | "it has no PART", where PART is the part's name in [Tasks](#tasks) |
  | has a part that Linewright cannot read | "its PART cannot be read: ERROR", where ERROR is what the file system or the parser gives |
  | targets a stage that is neither an agent stage nor a group in the pipeline | "the pipeline has no agent stage or group named `NAME`", where NAME is the target |
  | has an `entry`, and its target is a group in the pipeline that contains no stage with that name at any depth | "the pipeline's group `NAME` has no stage named `ENTRY`", where NAME is the target and ENTRY is the task's entry |
  | is of the whole pipeline, and the task's event fits no entry of `on` | "its event, `EVENT`, fits no entry of the pipeline's `on`", where EVENT is the event's name ([Events](store.md#events)) |
  | has items that lack the item that the task's event is about | "its items lack the task's item N", where N is the item's number |
  | has a repository without the default branch | "its repository lacks the default branch NAME" |
  | is of a trial whose pipeline Linewright cannot use ([Linewright's files](repository.md#linewrights-files)) | "Linewright cannot use the trial's pipeline: PROBLEMS", where PROBLEMS is each problem as "FILE: PROBLEM" ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)), joined by "; " |

## Configurations

A configuration is what a trial changes: files of the repository's
`.linewright/`, and settings of the sessions of the trial's run. A
configuration overrides every other layer, and the flags too. Each file or
setting that the configuration does not hold is as the file or the setting is
for a run.

- **From the command line.** CONFIG, the directory of a configuration, has the
  same layout as a repository's `.linewright/`: the pipeline in
  `pipeline.yaml`, the prompts and result schemas that the pipeline names, and
  the settings in `config.yaml`.
- **Files.** A configuration can hold the pipeline file, and any prompt or
  result schema.
- **Settings.** `config.yaml` holds only `model`, `effort` and
  `session-timeout`. A setting in `config.yaml` overrides that setting of every
  worker.
- **The scorer.** A configuration applies to the sessions of the run, not to
  the session of a scorer.
- **An error.** A configuration has an error when Linewright refuses the
  pipeline of the configuration's trial
  ([Checking a pipeline](pipeline.md#checking-a-pipeline)), or when
  `config.yaml` holds another key. The refusal of a launch
  ([At the launch](#benchmark-runs)) names the file and the error.
- **The refusal.** The refusal is "FILE has an error: ERROR" for each problem,
  where FILE is the file's path in the configuration, such as `pipeline.yaml`,
  and ERROR is the problem
  ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)). For a
  path that leaves the configuration, such as `../outside.md`, the refusal is
  "PATH has an error: not a file a configuration may hold: its path leaves the
  configuration". Where there is more than one such text, the command line
  writes the texts one after another after "the configuration NAME cannot be
  used:", joined by "; ". The UI joins the texts by a space, in one message.

## The repository on GitHub

In a trial, the `gh` of a session cannot read the task's repository on GitHub.

- **A request that names the repository.** A request names the task's
  repository in one of two ways:
  - the request holds the whole owner and the whole name together, as
    `OWNER/NAME`;
  - the body of the request holds the owner and the name, each as a whole
    quoted value.

  Letter case and percent-encoding make no difference. A request for a
  repository with a longer name, such as `OWNER/NAME-docs`, does not name the
  task's repository.
- **Requests of `gh`.** Linewright refuses each request of a session's `gh`
  that names the task's repository. Linewright passes every other request to
  GitHub unchanged, and passes the answer back unchanged.
- **The refusal.** The refusal tells the agent that the repository on GitHub is
  not available in a trial.

## The output of a trial

The output of a trial holds what the trial did and how a scorer scored the
trial, as plain files.

| Part       | Holds                                                                                                                    |
| ---------- | ------------------------------------------------------------------------------------------------------------------------ |
| outcome    | the outcome of the run ([Ending](runs.md#ending))                                                                        |
| sessions   | the record of each session that Linewright keeps of a run ([Ending](runs.md#ending)), as files                           |
| writes     | each write that Linewright would have made to GitHub, in order, such as a comment, a label, an issue or the pull request |
| stages     | the stages that the run went through, in order, each stage with the stage's outcome                                       |
| commits    | the branch that Linewright would have pushed, if the run pushes a branch, in a git repository                            |
| build      | the output and the time of the build of the environment, if the trial built the environment                             |
| cost       | the time of the trial from the trial's start to the trial's end, with the build, and the cost of the trial's run and of each stage of the run, if the trial has a run ([Cost](runs.md#cost)) |
| Linewright | the version of Linewright that ran the trial                                                                            |
| task       | the ID of the run that the trial's task is a capture of |
| configuration | a copy of the configuration of the trial, if the trial had a configuration ([Configurations](#configurations)) |
| score  | the score of the trial, if a scorer made a score ([Scoring](#scoring)) |

- **Attachments.** An attachment that a write refers to is a file in the
  output. The Markdown of the write refers to the file by a relative path.
- **Numbers.** An issue or a pull request that the run opens takes the next
  number above the numbers of the task's items.

## Scoring

A scorer scores the output of a trial against the criteria of the trial's
task. The scorer also says whether a session of the trial learned how the work
turned out. The scorer is an agent in a session of the scorer's own.

- **Which trials.** Linewright runs the scorer on a trial whose run ended done
  or came to a wait, and on no other trial.
- **The scorer's settings.** The session of the scorer takes the session's
  settings from the `scorer` mapping
  ([Session settings](operation.md#session-settings)).
- **As a trial.** The rules of [Trials](#trials) hold for a scorer as for a
  trial, with the session of the scorer in place of the run. The exceptions are
  the rules on writes and on where Linewright keeps the run.
- **The `gh` of the scorer.** The session of the scorer has the `gh` of a
  session of a trial ([The repository on GitHub](#the-repository-on-github)).
- **The clone of the scorer.** Linewright checks out, from the commits of the
  output, the branch that Linewright would have pushed, if the run pushes a
  branch. If the run pushes no branch, the clone is at the head of the task's
  default branch.
- **What the scorer reads.** Each session of the scorer reads the trial from a
  copy that Linewright makes for that session, in a directory apart from the
  output. The copy holds the outcome, the records of the sessions, the writes
  and the attachments that the writes refer to, each at the path of that part
  in the output. The copy holds nothing else of the output. Linewright removes
  the copy as Linewright removes the clone of a run
  ([Where a run works](runs.md#where-a-run-works)). A change that the scorer
  makes to the copy does not change the output.
- **The prompt.** The prompt of the scorer is Linewright's own,
  [`prompts/scorer.md`](prompts/scorer.md). Linewright fills these placeholders
  in the prompt, and sends the prompt:

  | placeholder    | value                                                                                                 |
  | -------------- | ----------------------------------------------------------------------------------------------------- |
  | `{{facts}}`    | as in every prompt ([Contract](runs.md#contract))                                                     |
  | `{{target}}`   | the target of the task: "the stage NAME", where NAME is the stage's name, or "the whole pipeline"     |
  | `{{criteria}}` | the criteria of the task                                                                              |
  | `{{trial}}`    | [`prompts/parts/trial-output.md`](prompts/parts/trial-output.md), where `{{outcome}}`, `{{sessions}}` and `{{writes}}` are the paths of the outcome, the sessions' records and the writes in the scorer's copy |
  | `{{schema}}`   | Linewright's own [`prompts/scorer.schema.json`](prompts/scorer.schema.json), as one JSON Schema |

- **The result.** The session of the scorer ends with a result that matches
  Linewright's own [`prompts/scorer.schema.json`](prompts/scorer.schema.json).
  Linewright gives the session that schema. Linewright handles the result, and
  a failure of the session, as Linewright handles them for a session of a
  stage ([Contract](runs.md#contract), [Ending](runs.md#ending)). Linewright
  writes nothing to an item.
- **The score.** Linewright keeps the score in the output of the trial, apart
  from the sessions of the trial. The score holds these parts:

  | Part        | Holds                                                                                                                      |
  | ----------- | -------------------------------------------------------------------------------------------------------------------------- |
  | correctness | `pass` if the output meets every criterion, and `fail` if the output does not, with the reasoning of the scorer           |
  | leak        | whether a session of the trial learned how the work turned out, with the reasoning of the scorer and the tool calls that show the leak |
  | session     | the record of the session of the scorer                                                                                     |
  | Linewright  | the version of Linewright that ran the scorer                                                                               |

- **A scorer that makes no score.** The scorer makes no score in these cases.
  Linewright then keeps nothing of that scorer. The first row that fits gives
  the reason:

  | The scorer makes no score if | Why |
  | --- | --- |
  | the scorer gives up | "The scorer gave up: REASON", where REASON is the reason that the scorer gives |
  | the scorer's session ends without a result that Linewright accepts | "The scorer's session ended without a score: REASON", where REASON is the reason for the end ([Ending](runs.md#ending)), then the tail of the session's log |
  | Linewright cannot build the scorer's environment | "The scorer's environment could not be built.", then the tail of the build's log |
  | Linewright cannot keep the scorer's score | "The score could not be kept: ERROR", where ERROR is what the file system gives |
  | the scorer stops for any other reason than a cancel or a restart | "The scorer stopped unexpectedly." |

## Benchmark runs

A benchmark run makes a trial of each task of a benchmark under each
configuration of the benchmark run, and scores each trial. The repetitions of a
benchmark run are how many times the benchmark run makes a trial of each task
under each configuration.

- **From the UI.** [New benchmark run](#new-benchmark-run) launches a benchmark
  run. [Benchmark run](#benchmark-run) follows a benchmark run, shows the
  benchmark run's results and cancels the benchmark run.
- **The configurations.** The first configuration is `as-is`, which holds
  nothing ([Configurations](#configurations)). The maintainer adds the other
  configurations, each with a name ([Names and IDs](#names-and-ids)). The
  maintainer can change the name of each configuration other than `as-is`, even
  after the launch.
- **Repetitions.** One or more. The default is 1.
- **At the launch.** At the launch, the benchmark run keeps the tasks of the
  benchmark with the tasks' criteria, the configurations and the repetitions. A
  later change to the benchmark or to a task does not change the benchmark run,
  except for the names that the benchmark run shows ([Names](#benchmark-runs)).
  Linewright refuses a launch on a benchmark with no tasks. Linewright also
  refuses a launch with a configuration that has an error, and a launch before
  Linewright's first poll since `serve` started.
- **Names.** A benchmark run shows each task by the task's name as the name is
  now. The benchmark run shows a task that someone removed after the launch by
  the name that the task had at the removal.
- **A trial's name.** Outside the rows of the trial's task and the trial's
  configuration ([Benchmark run](#benchmark-run)), Linewright names a trial of
  a benchmark run as "trial N of TASK under CONFIGURATION". N is the trial's
  repetition. TASK and CONFIGURATION are the names of the trial's task and
  configuration.
- **Holds.** A drain, the usage limit and stopping apply to each trial and
  scorer as they apply to a run of the pipeline ([Holds](runs.md#holds),
  [Usage limit](runs.md#usage-limit), [Stopping](operation.md#stopping)). The
  other holds do not hold trials and scorers.
- **Order.** The trials start one repetition at a time. In a repetition, the
  trials start task by task, in the order of the benchmark's tasks
  ([Benchmarks](#benchmarks-1)). For each task, the trials start configuration
  by configuration. So all the configurations have trials of the same tasks
  when a benchmark run stops early.
- **Trials at once.** At most `max-trials` trials and scorers of benchmark runs
  run at the same time. No trial or scorer starts while a run of the pipeline
  waits for a place under `max-runs`.
- **A trial without a score.** A trial has no score when Linewright refuses the
  trial's task ([Trials](#trials)), when the trial's build fails, when the
  trial's run ended failed or cancelled, or when the trial's scorer makes no
  score. The benchmark run shows the reason, and Linewright does not run the
  trial again.
- **Interrupted trials.** A trial whose run or scorer a restart interrupts has
  no reason. The trial starts again ([After a restart](#benchmark-runs)).
- **Cancelled trials.** When the maintainer cancels a benchmark run, Linewright
  cancels each trial of the benchmark run that has no score and no reason. The
  run of each trial in flight stops and has ended. A cancelled trial has no
  reason, even when the cancel stops the trial's run or the trial's scorer. The
  trial keeps what the trial's run cost until the run stopped. The figures of a
  configuration ([Results](#results)) do not count a trial whose run stopped
  then or did not start.
- **After a restart.** Once `serve` runs, the benchmark run starts again each
  trial and each scorer that the restart interrupted. A trial that starts again
  writes into a new output.
- **The output.** The output of each trial of benchmark run ID is in
  `benchmark-runs/ID/CONFIGURATION/TASK/REPETITION/` under the work directory,
  where CONFIGURATION is the configuration's ID and TASK is the task's ID
  ([The output of a trial](#the-output-of-a-trial)).

| State     | Event                                      | Next      | Effect                                  |
| --------- | ------------------------------------------ | --------- | --------------------------------------- |
| running   | a hold holds the benchmark run's next trial or scorer | waiting   | the benchmark run shows what the benchmark run waits for |
| running   | the benchmark run's next trial or scorer waits for a place under `max-trials`, or waits for a run of the pipeline to get a place under `max-runs` | waiting | the benchmark run shows what the benchmark run waits for |
| waiting   | the hold ends, or a place frees up         | running   | the next trial or scorer starts         |
| running   | the benchmark run's last trial or scorer ends | ended     | the results of the benchmark run are complete |
| running   | the maintainer cancels the benchmark run   | cancelled | the benchmark run's trials and scorers in flight stop |
| waiting   | the maintainer cancels the benchmark run   | cancelled | the benchmark run's trials and scorers in flight stop |

### Results

The results of a benchmark run give these figures for each configuration.

| Figure    | For a configuration                                                                                       |
| --------- | --------------------------------------------------------------------------------------------------------- |
| pass rate | of the configuration's trials with a score and no leak, the share whose correctness is `pass`            |
| passes    | for each task, how many of the configuration's trials of that task pass, of those trials with a score and no leak |
| cost      | the mean and the total of the cost of the configuration's trials that have a cost ([Cost](runs.md#cost)), and how many of the trials have no cost |
| cost by stage | for each stage of the target that the configuration's trials went through, the mean of that stage's cost over the trials that have a cost for that stage |
| time      | the mean and the total of the time of the configuration's trials                                         |
| leaks     | how many of the configuration's trials have a score with a leak                                          |
| unscored  | how many of the configuration's trials have no score, for a reason that [A trial without a score](#benchmark-runs) gives |

- **The stages of the target.** When the target is the whole pipeline, a
  configuration's target stages are the agent stages and groups in its
  pipeline's `stages`. When the target is a group in a configuration's
  pipeline, that configuration's target stages are the agent stages and groups
  in that group's `stages`. When the target is an agent stage in a
  configuration's pipeline, that configuration has no target stages. Each group
  among the target stages counts as a single stage with its group cost
  ([Cost](runs.md#cost)).
- **No trials to count.** A pass rate, the passes of a task, or a mean, with no
  trials to count, is absent.
- **The scorers.** The cost of the scorers, from the records of the scorers'
  sessions, is a figure of the benchmark run, apart from the configurations.

## Benchmarks and benchmark runs on the command line

The commands that show something work whether or not `serve` runs. The
commands exit as the monitoring commands do ([Output](operation.md#output)).
The commands treat a benchmark, a task or a benchmark run that does not exist
as the commands treat an item or a run that does not exist. In these commands,
BENCHMARK and TASK are IDs ([Names and IDs](#names-and-ids)), and a task that
is not in BENCHMARK does not exist.

| Command                                                                     | What the command does                                           |
| --------------------------------------------------------------------------- | --------------------------------------------------------------- |
| `lw benchmarks`                                                                 | list the benchmarks, each with the benchmark's ID                   |
| `lw benchmark add NAME [--stage STAGE]`                                         | make a benchmark of STAGE, or of the whole pipeline without `--stage`, and write the benchmark's ID |
| `lw benchmark show BENCHMARK`                                                   | show a benchmark: the benchmark's tasks with the tasks' IDs and criteria, and the benchmark's benchmark runs |
| `lw benchmark rename BENCHMARK NAME`                                            | change a benchmark's name                                           |
| `lw benchmark edit-task BENCHMARK TASK [--name NAME] [--criteria FILE]`         | change a task's name, the task's criteria, or both; the command needs at least one of `--name` and `--criteria` |
| `lw benchmark remove-task BENCHMARK TASK`                                       | remove a task from a benchmark                                      |
| `lw benchmark-run launch BENCHMARK [--configuration NAME=DIR]... [--repetitions N]` | launch a benchmark run, with `as-is` and a configuration for each DIR ([Configurations](#configurations)); NAME is the text before the first `=` |
| `lw benchmark-run show ID`                                                     | show a benchmark run: the benchmark run's state, configurations with the configurations' IDs, trials and results |
| `lw benchmark-run rename-configuration ID CONFIGURATION NAME`                  | change the name of a configuration of a benchmark run, where CONFIGURATION is the configuration's ID |
| `lw benchmark-run cancel ID`                                                   | cancel a benchmark run                                            |

- **Without `serve`.** While `serve` does not run, `benchmark-run show` shows a
  running or waiting benchmark run as waiting, with `serve` as what the
  benchmark run waits for.
- **`benchmark show`.** The line of `benchmark show` for each benchmark run is
  "benchmark run ID: STATE, launched TIME, pass rates LIST". STATE is as
  `benchmark-run show` writes STATE. TIME is a time as
  [Output](operation.md#output) writes a time. LIST is "NAME PASS-RATE" for
  each configuration, joined by ", ". A pass rate is a whole percentage, such
  as "50%", or "none".
- **`benchmark-run show`.** `benchmark-run show` writes these lines, in this
  order:

  | Line | Holds |
  | --- | --- |
  | "benchmark run: ID" | |
  | "benchmark: ID (NAME)" | the benchmark |
  | "target: TARGET" | "the whole pipeline", or the stage's name |
  | "launched: TIME" | |
  | "ended: TIME" | only once the benchmark run has ended or is cancelled |
  | "state: STATE" | as the table below says |
  | "repetitions: N" | |
  | "trials ended: N of M" | |
  | "cost: COST" | the cost of all the benchmark run's trials and scorers, such as "$0.70", then ", N without a cost" if any have no cost |
  | "scorers' cost: COST" | as the line above |

  Then, for each configuration, the command writes these lines, in this order:

  | Line | Indent | When |
  | --- | --- | --- |
  | "configuration ID (NAME):" | none | always |
  | "pass rate: PASS-RATE" | two spaces | always |
  | FIGURES | two spaces | always |
  | "cost by stage:" | two spaces | when the configuration's trials went through any stages of the target ([Results](#results)) |
  | "STAGE: mean COST", or "STAGE: none" for a stage with no cost | four spaces | under "cost by stage:", for each stage |
  | "task ID (NAME):" | two spaces | for each task, with the two rows below |
  | "passes: N of M", or "passes: none" | four spaces | under each task |
  | FIGURES | four spaces | under each task |

  After all the configurations comes a line for each trial, "NAME
  (CONFIGURATION/TASK/REPETITION): STATE". CONFIGURATION and TASK are the IDs of
  the trial's configuration and task. REPETITION is the trial's repetition. NAME
  is the trial's name ([A trial's name](#benchmark-runs)).

  FIGURES are four lines: "cost: mean COST, total COST", "time: mean DURATION,
  total DURATION", "leaks: N" and "unscored: N". Where there is nothing to
  count, the value of "cost" or of "time" is "none". Where N trials have no
  cost, ", N without a cost" follows what counts. Where N trials have no time,
  ", N without a time" follows what counts. A COST is in US dollars to the cent,
  such as "$0.05".

  | The benchmark run is | STATE |
  | --- | --- |
  | running | "running" |
  | ended | "ended" |
  | cancelled | "cancelled" |
  | waiting, because `serve` is not running | "waiting for serve" |
  | waiting, for a hold | "waiting for HOLD" |
  | waiting, because a run waits for a place under `max-runs` | "waiting for the pipeline: a run waits for a place under max-runs" |
  | waiting, for a place under `max-trials` | "waiting for a place under max-trials: N of M in flight" |

  Where more than one row fits, STATE is the first row that fits. HOLD is the
  line of [`lw explain`](board.md#lw-explain) for the hold, such as "the drain,
  until `serve` restarts". Where more than one hold is in force, HOLD is for the
  first of those holds ([Rank](runs.md#holds)).

  A trial's STATE is the name of the trial's state
  ([A trial's status](#benchmark-run)). For "no score", STATE is "no score. "
  and the reason as [A trial's reason](#benchmark-run) gives the reason, without
  the reason's "No score.". For a trial that has a run, the state goes on with
  ", run OUTCOME, cost COST, took DURATION", where COST is "none" for a run
  without a cost. For a trial that has a score, the state then goes on with ",
  scorer's cost COST".

## Screens

| Screen            | Reached from                                                    | Purpose                                                                                    |
| ----------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| Benchmarks            | the navigation ([Shell](shell.md))                              | find a benchmark                                                                               |
| New benchmark         | "New" on Benchmarks                                                 | make a benchmark                                                                               |
| Benchmark             | a benchmark on Benchmarks                                               | see a benchmark's benchmark runs and tasks                                                        |
| Edit benchmark        | "Edit" on Benchmark                                                 | change the benchmark's name                                                                    |
| New task          | "New" on Benchmark's tasks                                          | capture a run into the benchmark                                                               |
| Task              | a task on Benchmark's tasks                                         | see a task, change the task and remove the task                                                |
| Edit task         | "Edit" on Task                                                      | change the task's name and criteria                                                            |
| New benchmark run    | "New" on Benchmark's benchmark runs                                    | launch a benchmark run on the benchmark                                                          |
| Benchmark run        | a benchmark run on Benchmark, and a benchmark's last benchmark run on Benchmarks | follow a benchmark run, see the benchmark run's results, and cancel the benchmark run |
| Remove task       | "Remove" on Task                                                    | confirm the removal of the task                                                            |
| Edit configuration   | "Edit" on a configuration, on Benchmark run                        | change the configuration's name                                                               |
| Cancel benchmark run | "Cancel", on Benchmark run                                         | confirm the cancel of the benchmark run                                                       |

### Benchmarks

- **Address.** `/benchmarks`.
- **Layout.** The table of benchmarks.
- **New.** "New", a [button](components.md#button), `btn-primary`, with the
  screen's buttons ([Shell](shell.md)). "New" opens
  [New benchmark](#new-benchmark).
- **The table.** A [table](components.md#table):
  - Name: "Benchmarks", which the screen does not show.
  - Filters: Name and Target, as below.
  - Columns: the columns of the table below, each aligned left.
  - Rows: a row for each benchmark, in the order of the benchmarks' names by
    the Unicode Collation Algorithm.
  - A row's screen: the benchmark's [Benchmark](#benchmark).

  | Column          | Holds                                                |
  | --------------- | ---------------------------------------------------- |
  | Benchmark       | the benchmark's name                                 |
  | Target          | the benchmark's target, as below                    |
  | Last benchmark run | the time of the launch of the benchmark's last benchmark run, with a link to that benchmark run, and nothing for a benchmark with no benchmark run |

- **Name.** A filter that searches: a search `input`, with the icon
  `magnifying-glass` at the start of the input, that takes the spare width of
  the row. The filter keeps each benchmark whose name holds the text that the
  user types, whatever the letter case.
- **Target.** A `select` that keeps the benchmarks of the chosen target. The
  `select` lists "Whole pipeline", then the stages that a benchmark has as the
  benchmark's target, in the order of the stages' names.
- **A target** shows as the stage's name, or as "Whole pipeline".

### New benchmark

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New benchmark".
  - Fields: "Name" and "Target" ([Benchmarks](#benchmarks-1)). "Target" is a
    choice of "Whole pipeline", then the agent stages and the groups of the
    pipeline that `serve` last could use, in the order of the pipeline file.
    "Target" starts on "Whole pipeline".
  - The dialog's button: "Create", with the icon `plus`.
- **Refusals.** This table holds the messages, and the message is the first row
  that fits:

  | Refusal | Message |
  | --- | --- |
  | a name that another benchmark has | "A benchmark named NAME already exists." |
  | before Linewright's first poll, a target that is a stage | "Linewright can't make a benchmark of a stage before its first poll." |
  | a target that is no agent stage or group of the pipeline that `serve` last could use ([Linewright's files](repository.md#linewrights-files)) | "The pipeline has no agent stage or group named NAME." |

  The command line and the tools refuse the same things, with the same messages.

### Benchmark

- **Address.** `/benchmarks/ID`.
- **Layout.** The heading at the top, then the benchmark's benchmark runs and
  the benchmark's tasks, each in a tab of its own.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: the benchmark's name.
  - Line: the benchmark's target.
- **Edit.** "Edit", a [button](components.md#button), with the screen's
  buttons ([Shell](shell.md)). "Edit" opens [Edit benchmark](#edit-benchmark).
- **Tabs.** "Runs", then "Tasks", daisyUI `tabs` in the `tabs-border` style.
  The screen opens on Runs, or on Tasks while the benchmark has no benchmark
  runs.
  - **Addresses.** The address of a tab is the address of the screen, then `/`
    and the tab's name in lowercase, such as `/benchmarks/ID/tasks`.
  - **Links.** The link of the screen carries the tab that the screen shows, as
    the link carries the filters of a table
    ([Filters](components.md#filters)). A link with no tab opens on the tab that
    the screen opens on.
- **Runs.** A [table](components.md#table) that fills the tab:
  - Name: "Runs", which the tab shows in place of the table.
  - Buttons: on a benchmark with tasks, "New", `btn-primary`, which opens
    [New benchmark run](#new-benchmark-run).
  - Columns: the columns of the table below. Tasks, Configurations, Duration
    and Cost align right, and the other columns align left.
  - Rows: a row for each benchmark run, latest first.
  - A row's screen: the benchmark run's [Benchmark run](#benchmark-run).

  | Column         | Holds                                           |
  | -------------- | ----------------------------------------------- |
  | Launched       | the time of the benchmark run's launch          |
  | State          | the [status badge](components.md#status-badge) of the benchmark run's state ([Benchmark run](#benchmark-run)) |
  | Tasks          | how many tasks the benchmark run makes trials of |
  | Configurations | how many configurations the benchmark run has   |
  | Duration       | the benchmark run's duration ([Benchmark run](#benchmark-run)) |
  | Cost           | the benchmark run's cost ([Benchmark run](#benchmark-run)) |

- **Tasks.** A [table](components.md#table) that fills the tab:
  - Name: "Tasks", which the tab shows in place of the table.
  - Buttons: "New", `btn-primary`, which opens [New task](#new-task).
  - Columns: the columns of the table below, each aligned left.
  - Rows: a row for each task, in the benchmark's order
    ([Benchmarks](#benchmarks-1)).
  - A row's screen: the task's [Task](#task).

  | Column        | Holds                                                         |
  | ------------- | ------------------------------------------------------------- |
  | Task          | the task's name, with the first line of the task's criteria under the name, in `secondary-text` |
  | Captured from | the run that the task is a capture of, with a link to the run's Run |

### Edit benchmark

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit benchmark".
  - Fields: "Name".
- **Refusals.** As on [New benchmark](#new-benchmark).

### Task

- **Address.** `/tasks/ID`.
- **Layout.** The heading at the top, then the task's facts, then the task's
  criteria.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: the task's name.
  - Line: the task's target.
- **Buttons.** With the screen's buttons ([Shell](shell.md)), each a
  [button](components.md#button): "Edit", which opens [Edit task](#edit-task),
  then "Remove", which opens [Remove task](#remove-task).
- **Facts.** The task's facts, as [stats](components.md#stats).

  | Fact          | Holds                                                                 |
  | ------------- | --------------------------------------------------------------------- |
  | Captured from | the run that the task is a capture of, with a link to the run's Run   |
  | Item          | the task's item, as an [item name](components.md#item-name), with the item's title as the title was at the start |
  | Started       | when the run, or the task's stage, started ([Tasks](#tasks))          |

- **Criteria.** A [card with icon](components.md#card-with-icon):
  - Icon: `clipboard-document-check`.
  - Title: "Criteria".
  - Body: the whole of the task's criteria.
- **After "Remove".** The benchmark's Tasks opens, with the
  [success message](components.md#success-message) "Removed the task NAME."

### Edit task

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit task".
  - Fields: "Name", then "Criteria".
- **Refusals.** The message for a name that another task of the benchmark has
  is as for a capture ([Capturing](#capturing)).

### New task

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New task in NAME".
  - Fields: the fields of the table below.
  - The dialog's button: "Add task".

  | Field    | Holds                                                                                                      |
  | -------- | ---------------------------------------------------------------------------------------------------------- |
  | Run      | a choice of the runs that Linewright can capture for the benchmark's target ([Capturing](#capturing)), latest first. When there is no such run, the choice shows "No runs", and "Add task" is disabled |
  | Name     | the task's name ([Names and IDs](#names-and-ids))                                                          |
  | Criteria | the criteria                                                                                               |

### New benchmark run

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New benchmark run on NAME".
  - Fields: "Configurations", then "Repetitions"
    ([Benchmark runs](#benchmark-runs)), then how many trials the
    configurations and the repetitions make, such as "2 configurations × 4
    tasks × 3 repetitions: 24 trials".
  - The dialog's button: "Run benchmark", with the icon `play`.
- **Configurations.** Each configuration other than `as-is` has "Name". Each
  such configuration can set "model", "effort" and "session-timeout", and can
  give the text of the pipeline file and of any prompt or result schema. Each
  such configuration has "Remove", a [button](components.md#button). "Add a
  configuration", a [button](components.md#button) with the icon `plus`, adds a
  configuration at the end.
- **Settings.** "effort" is a choice of the levels of `effort`
  ([Configuration](operation.md#configuration)). When the dialog opens, each
  setting starts as the setting of the whole pipeline. A setting that the
  maintainer leaves as the setting started, or empties, is not part of the
  configuration.
- **As-is.** The configuration `as-is` shows no fields. The configuration
  `as-is` shows "It holds nothing: the pipeline as it is."
- **Files.** A configuration has "Files", a choice of the pipeline file and of
  the prompts and result schemas that the pipeline file names
  ([Configurations](#configurations)). When the maintainer chooses a file, a box
  for the file's text opens. The text in the box starts as the file's text in
  the repository when the dialog opens. A file whose text the maintainer does
  not change is not part of the configuration.
- **Refusals.** The messages are as below, other than for a required field that
  is empty ([Form dialog](components.md#form-dialog)). The refusal of a
  benchmark with no tasks, and the refusal of a launch before Linewright's first
  poll, show the refusal's reason above the buttons.

  | Refusal                                                               | Message                                        |
  | --------------------------------------------------------------------- | ---------------------------------------------- |
  | a launch before Linewright's first poll                               | "Linewright can't launch a benchmark run before its first poll." |
  | a benchmark with no tasks                                             | "The benchmark NAME has no tasks."             |
  | a name that another configuration has                                 | "Another configuration is named NAME."         |
  | a file with an error ([Configurations](#configurations))              | "FILE has an error: ERROR"                     |
  | a path that leaves the configuration                                   | "PATH has an error: not a file a configuration may hold: its path leaves the configuration" |
  | a "session-timeout" that is not a duration                            | "A session timeout is a duration, such as 6h." |
  | repetitions that are not a whole number, 1 or more                    | "Repetitions are a whole number, 1 or more."   |

### Benchmark run

- **Address.** `/benchmark-runs/ID`.
- **Layout.** The heading at the top, then the benchmark run's facts, then the
  benchmark run's results ([Results](#results)): the chart, the table, the cost
  by stage and the grid.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: "Benchmark run ID".
  - State: the [status badge](components.md#status-badge) of the benchmark
    run's state.
- **Cancel.** While the benchmark run runs or waits, "Cancel", a
  [button](components.md#button), is with the screen's buttons
  ([Shell](shell.md)). "Cancel" opens
  [Cancel benchmark run](#cancel-benchmark-run).
- **State.** The state shows as a status ([Status](design_system.md#status)):
  running as in flight, waiting as paused, ended as done and cancelled as
  cancelled.
- **Facts.** The benchmark run's facts, as [stats](components.md#stats).

  | Fact        | Holds                                                                                   | Shown                          |
  | ----------- | --------------------------------------------------------------------------------------- | ------------------------------ |
  | Launched    | the time of the benchmark run's launch                                                  | always                         |
  | Ended       | the time when the benchmark run ended or was cancelled                                  | once the benchmark run has ended or is cancelled |
  | Duration    | the time from the benchmark run's launch to the benchmark run's end or cancel; while the benchmark run runs or waits, the time up to now | always |
  | Trials     | how many of the benchmark run's trials have ended, of all the benchmark run's trials. A trial has ended once the trial's run has ended or the trial's build has failed, whether or not the trial's scorer has ended. | always |
  | Cost        | the sum of the cost of the tokens of all the benchmark run's trials and of the benchmark run's scorers ([Cost](runs.md#cost)). After the sum, how many of the benchmark run's trials that have ended have no cost, if any trials have no cost. | always |
  | Scorers      | the cost of the tokens of the benchmark run's scorers ([Results](#results)) | always |
  | Waiting for | what the benchmark run waits for, such as "the usage limit, until 14:30"                | while the benchmark run waits  |

- **The chart.** A point for each configuration, with the configuration's name
  as the point's label. The vertical axis is the pass rate. The horizontal axis
  is the mean cost of a trial or the mean time of a trial. The chart is a
  [card](components.md#card) that holds two parts, one under the other,
  `gap-4` apart:
  - **Top.** A row, with `px-4 pt-4`, that holds the card's `card-title`, then
    the choice of the horizontal axis. The `card-title` and the choice are side
    by side, centred on one another, `gap-2` apart. The row wraps where the two
    do not fit. The `card-title` holds the icon `chart-bar`, then "Pass rate
    vs". The choice is "Mean cost" or "Mean time", in a small daisyUI `select`.
    The choice starts as "Mean cost".
  - **The plot,** which runs to the left, right and bottom edges of the card.
- **The plot** is as wide as the plot's card, in the proportions 480:260.
  - **The axes** are lines along the left and the bottom of the plot, in
    `base-content/60`.
  - **Grid lines** cross the plot at a pass rate of 50% and of 100%, in
    `base-content/10`, as a daisyUI `divider` is.
  - **The scale** of the horizontal axis runs from 0 to 110% of the largest
    mean, so that no point is on the edge of the scale. Where the largest mean
    is 0, the scale runs to $1 for cost and to 1 second for time.
  - **Ticks.** The vertical axis has labels at 0%, 50% and 100%. The
    horizontal axis has labels at 0, at half of the axis's scale and at the end
    of the axis's scale. The labels are in `text-xs`, in `secondary-text`.
  - **A point** is a `size-4` dot in `bg-primary`, with a `border-2` in
    `base-200`, the colour of the point's card. The point's name is beside the
    point in `text-xs`: to the right of the point, or to the left of the point
    when the point is in the right 40% of the plot.
  - **"No results"** is in `secondary-text`, at the centre of the plot. The
    plot then has no axes, grid lines or ticks.
- **A point.** On hover, a point shows the name, the pass rate and the mean of
  the point's configuration, in a daisyUI `tooltip`. A configuration with no
  pass rate, or with no mean on the horizontal axis, has no point. A chart with
  no points shows "No results".
- **The table.** A [table](components.md#table), but with rows that open in
  place:
  - Icon: `adjustments-horizontal`.
  - Name: "Configurations".
  - Columns: the columns of the table below. Configuration and Pass rate align
    left, and the other columns align right.
  - Rows: a row for each configuration, highest pass rate first.
    Configurations with the same pass rate are in the order of the benchmark
    run. Configurations with no pass rate are last, in the order of the
    benchmark run. A configuration's row opens to a row for each task. A task's
    row opens to a row for each trial of the task under the configuration.
    Tasks and trials are in the order in which the benchmark run starts the
    tasks and trials ([Benchmark runs](#benchmark-runs)).
  - A row's buttons: on a configuration's row, "Edit", which opens
    [Edit configuration](#edit-configuration).
- **Opening in place.** A row that opens in place starts with a button, a
  daisyUI `btn`, `btn-ghost` `btn-xs` `btn-square`, that shows a chevron. The
  chevron points right (`chevron-right`) while the row is closed, and down
  (`chevron-down`) while the row is open. A screen reader reads the button as
  what the button opens, such as "Show the tasks of opus-high". A row with
  nothing to open to has no button there. The first cell of that row keeps the
  cell's place. The column of these buttons is the first column, and the
  column's head is empty: an empty `th`. The column that names each row is the
  second column. On the table's pages, only the rows of the configurations
  count, not the rows that the configurations' rows open to.

  | Column     | For a configuration                         | For a task                                  | For a trial                                                                              |
  | ---------- | ------------------------------------------- | ------------------------------------------- | ----------------------------------------------------------------------------------------- |
  | Configuration | the configuration's name                 | the task's name                             | the trial's repetition, such as "Trial 2"                                                |
  | Pass rate  | the configuration's pass rate               | the task's passes, such as "2 of 3"         | the name of the trial's state ([A trial's status](#benchmark-run))                       |
  | Mean cost  | the mean of the configuration's cost        | the same, of the configuration's trials of the task | the trial's cost                                                                  |
  | Total cost | the total of the configuration's cost, and how many of the configuration's trials have no cost | the same, of the configuration's trials of the task |               |
  | Mean time  | the mean of the configuration's time        | the same, of the configuration's trials of the task | the trial's time                                                                  |
  | Total time | the total of the configuration's time       | the same, of the configuration's trials of the task |                                                                                   |
  | Leaks      | the configuration's leaks                   | the configuration's trials of the task with a leak |                                                                                    |
  | Unscored   | the configuration's unscored trials         | the configuration's unscored trials of the task |                                                                                       |

- **The cost by stage.** Shown when the target is the whole pipeline, or is a
  group in at least one configuration's pipeline: a
  [table](components.md#table):
  - Icon: `banknotes`.
  - Name: "Cost by stage".
  - Columns: Stage, aligned left, then a column for each configuration, with
    the configuration's name as the column's head, aligned right, in the order
    of the rows of the table of configurations.
  - Rows: a row for each stage of the target that a trial of the benchmark run
    went through ([Results](#results)), in the order in which the
    configurations' pipeline files first list each stage.
  - A cell: the mean cost of the row's stage under the column's configuration
    ([Results](#results)), as Mean cost shows a cost in the table of
    configurations.
- **A trial's status.** A trial's Pass rate is a
  [status badge](components.md#status-badge). The first row that fits the trial
  gives the name of the trial's state and the trial's status
  ([Status](design_system.md#status)):

  | The trial | Name | Shows as |
  | --- | --- | --- |
  | is cancelled ([Cancelled trials](#benchmark-runs)) | "cancelled" | cancelled |
  | has a run or a scorer that a restart interrupted, and that has not started again | "waiting" | paused |
  | has a build that failed | "no score" | failed |
  | has a run that ended failed or cancelled | "no score" | as the run's outcome shows ([Ending](runs.md#ending)) |
  | has a scorer that made no score | "no score" | failed |
  | has a score that passes, with no leak | "pass" | done |
  | has a score that fails, with no leak | "fail" | failed |
  | has a score with a leak | "leak" | failed |
  | has a scorer that is running | "scoring" | in flight |
  | has a run that ended done or came to a wait | "waiting" | paused |
  | has a build or a run that is running | "running" | in flight |
  | has not started | "waiting" | paused |

- **A trial's row** opens to the trial's details. A screen reader reads the
  button of the row as "Show the details of" and the trial's name
  ([A trial's name](#benchmark-runs)).
- **A trial's score.** If the trial has a score ([Scoring](#scoring)), the
  trial's row opens to a line for each of these parts. Each line holds the
  part's label in `secondary-text`, then the part's value:

  | Label | Value |
  | --- | --- |
  | "Correctness" | "pass" or "fail", then the reasoning of the scorer |
  | "Leak" | "yes" or "no", then the reasoning of the scorer and the tool calls that show the leak |

- **A trial's reason.** If the trial has a reason for no score
  ([A trial without a score](#benchmark-runs)), the trial's row opens to the
  reason:

  | The trial has no score, as | The reason |
  | --- | --- |
  | Linewright refused the trial's task | "No score. Linewright cannot run the task: WHY", where WHY is the reason that [Trials](#trials) gives |
  | the trial's build failed | "No score. The build of its environment failed." |
  | the trial's run ended failed or cancelled | "No score. The run's outcome: OUTCOME", where OUTCOME is the run's outcome ([Ending](runs.md#ending)) |
  | the trial's scorer made no score | "No score.", then the reason why the scorer made no score ([Scoring](#scoring)) |

- **A trial's transcripts.** A trial's row also opens to the transcripts of the
  trial's run and of the trial's scorer, once each has started. Each transcript
  is a [transcript](components.md#transcript), under the transcript's heading,
  "Run" or "Scorer".
- **The grid.** A [table](components.md#table):
  - Icon: `table-cells`.
  - Name: "Passes by task".
  - Columns: "Task", then a column for each configuration, in the order of the
    table of configurations, each aligned left.
  - Rows: a row for each task. A cell shows the passes of the task under the
    configuration, such as "2 of 3". The cell also shows the leaks, and the
    trials without a score, of the task under the configuration, if there are
    any.

### Remove task

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Remove the task NAME and its directory?"
  - The button that turns the action down: "Cancel".
  - The button that goes ahead: "Remove".

### Edit configuration

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit configuration".
  - Fields: "Name".
- **Refusals.** The message for a name that another configuration has is as
  on [New benchmark run](#new-benchmark-run).

### Cancel benchmark run

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Cancel benchmark run ID? This stops its running trials and
    scorers."
  - The button that turns the action down: "Keep running".
  - The button that goes ahead: "Cancel".

## Out of scope

- A trial with what the trial's stage reads from GitHub on the stage's own,
  such as the logs of checks that fail.
- A trial that goes on after a wait, such as with checks that are made up.
- A reference pull request for the scorer to compare with.
- A test of where the pipeline sends a run, with results that replace the
  agents' own results.
- A capture of a run whose record lacks a part, that reads the part from GitHub
  as the part is now.
- A block on a session of a trial that reads the task's repository on GitHub
  by a means other than `gh`.
- A block on a session of a trial that reads a copy, elsewhere, of the task's
  repository on GitHub, such as a fork or a search result.
- A refusal of a request that holds only the ID that GitHub gives the task's
  repository.
- A configuration that changes the setup, the maintenance command or the
  variables of a session.
- A score of a trial against anything other than the criteria of the task.
- A combination of the scores of several scorers on one trial.
- A check of a score against the score of a person.
- The removal of a benchmark or of a benchmark run.
- A recommendation of a configuration.
- A statement of whether a difference between configurations is more than
  chance.
- A copy of the files or the settings of a configuration into the repository
  or into the operator's settings.
- The addition to a benchmark of a task that no benchmark holds.
- A copy of a task or of a benchmark to another Linewright.
- A view on Task of how the task did in each benchmark run.

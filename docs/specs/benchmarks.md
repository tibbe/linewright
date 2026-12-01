# Benchmarks

How well a pipeline works depends on its stages, their prompts, their
settings and their models. A change to one of them can help some work and
harm other work, and it can change what the work costs. Benchmarks let a
maintainer try a change on work that Linewright has already done, before the
change reaches new work, and see whether it helps and what it costs.

For example, a maintainer finds that the design of #812 cut the work badly.
They capture the design stage of that run as a task, with what a good design
would have done. They then try a change to the prompt of the design stage,
and see whether it fixes #812 without harm to their other design tasks, and
what it costs.

## User Stories

1. As a maintainer, I want to capture a run, or one stage of it, from its
   screen, so that I can run it on the same input again.
2. As a maintainer, I want a task to hold only what its run was given and
   nothing from after it started, so that a trial of it has nothing that
   shows how the work turned out.
3. As a maintainer, I want a task to stay usable as Linewright changes, so that
   tasks captured long ago still measure the pipeline as it is today.
4. As a maintainer, I want to say what a good result is as I capture a task, so
   that results can be scored against it.
5. As an agent, I want to capture a task from the command line, so that I can
   build tasks without the UI.
6. As a maintainer, I want to run a task again with a setting, a prompt or
   the pipeline changed, so that I see what the change does to real work.
7. As a maintainer, I want Linewright to write nothing to GitHub in a trial,
   so that I can try a change without touching the repository.
8. As an agent, I want a trial's output as plain files, so that I can read
   it, score it and change the prompts.
9. As a maintainer, I want the `gh` of a trial's session kept from the task's
    repository on GitHub, so that the session cannot read how the work turned
    out.
10. As a maintainer, I want a scorer to say whether the output of a trial
    meets the criteria of the task, so that I know whether a change helped
    and do not read every output.
11. As a maintainer, I want the scorer to tell me when a session learned how
    the work turned out, so that I do not trust that trial.
12. As a maintainer, I want a trial to say what it cost, so that I can compare
    two changes by their cost and not only by their results.
13. As a maintainer, I want to keep tasks of one target together in a
    benchmark, so that I can run them together.
14. As a maintainer, I want to run a benchmark under several configurations in
    the UI and see their results side by side, so that I can tell which
    change helps across real work.
15. As a maintainer, I want to run each task more than once, so that a lucky
    or unlucky trial does not decide.
16. As an operator, I want benchmark runs to let the runs of the pipeline go
    first, so that benchmarking does not keep the factory waiting.
17. As a maintainer, I want to name tasks and benchmarks in plain words, such
    as "Design an HTTP caching solution for images", so that I can tell them
    apart at a glance.
18. As a maintainer, I want to change a task's name and criteria after I
    capture it, so that its later benchmark runs score against what I mean.
19. As a maintainer, I want to see what each stage of a trial cost, so that I
    know where a pipeline's cost goes.

## Names and IDs

Each task, benchmark and configuration has a name, which a person gives it,
and an ID, which Linewright gives it
([Names are for people](product.md#solution)).

- **A name.** One line of letters, digits, punctuation, symbols and spaces,
  of any script: the characters that the FreeformClass of PRECIS (RFC 8264)
  allows.
- **Cleaning a name.** Linewright cleans each name that it is given, and
  keeps the clean name. It turns each white-space character that a name does
  not hold, such as a line break, into a space, and removes each other
  character that a name does not hold. Then it turns each run of spaces into
  one space, and removes the space at each end.
- **No name.** A name that holds nothing once it is clean is no name.
  Linewright refuses a task, a benchmark or a configuration with no name, and
  a change to no name. On a screen, the field of such a name gets the message
  of a required field that is empty ([Form dialog](components.md#form-dialog)).
- **One of each name.** No two benchmarks have the same name. No two tasks of
  a benchmark have the same name. No two configurations of a benchmark run have
  the same name. Two names are the same when they hold the same characters in
  the same order, letter case included.
- **A benchmark's or a task's ID.** A number that Linewright gives in the order
  in which they are made, from 1. Linewright never gives an ID again, also when
  its benchmark or task is removed.
- **A configuration's ID.** Its place in its benchmark run, from 1 for
  `as-is` ([Benchmark runs](#benchmark-runs)).
- **Where an ID shows.** In addresses, in paths under the work directory, on
  the command line, and in "No such" for a thing that does not exist
  ([Edit dialog](components.md#edit-dialog)). Everywhere else, a screen
  names a thing by its name.

## Tasks

A task holds what a run, or one stage of a run, was given: the items, what
started the run, the repository and the repository's properties, as they were
then. It also holds what a good result is.

| Part       | Holds                                                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| target     | the stage that the task is of, by its name, or the whole pipeline                                                                     |
| start      | when the run started or, for a task of a stage, when the stage started                                                                |
| items      | the items from which Linewright fills `{{item}}` ([Contract](runs.md#contract)), each with the comments, reviews and threads that it had before the start |
| event      | what started the run, from which Linewright fills `{{event}}`                                                                         |
| session    | for a task of a stage that went on in a session of its worker, the record of that session up to the stage                             |
| repository | the default branch's head at the start and, where the run's branch held earlier work, the branch's head, with their history           |
| properties | the repository's properties ([The repository's properties](repository.md#the-repositorys-properties))                                |
| criteria   | what a good result is, in the capturer's words                                                                                        |
| run        | the ID of the run it was captured from                                                                                                |
| name       | the task's name ([Names and IDs](#names-and-ids))                                                                                     |

- **The target.** A trial of a task of a stage runs that stage, also where
  the pipeline of the trial starts another stage on the task's event.
- **As GitHub and git give it.** Linewright keeps the items, the event and
  the properties as GitHub's API gives them, and the commits as git gives
  them. A change to how Linewright reads them then leaves the task usable.
- **The repository.** A bare git repository in the task.
- **The criteria.** Criteria that hold only white space are no criteria.
- **A directory.** A task is a directory. It holds each part of the task other
  than its name, and its criteria are a file in it.

## Recording a run's input

Each run records what it is given, as GitHub gave it then: at its start, and
again as each of its agent stages starts. The record holds the items, the
event, the properties and the heads of the run's branches. Linewright keeps
the record for as long as it keeps the run ([Runs](runs.md#ending)).

## Capturing

Capturing a run writes a task of it, whatever its outcome. The benchmark that
the task goes into says what is captured: the whole run, or one of its
stages.

- **Where.** In `tasks/` under the work directory, in a directory named for the
  task's ID.
- **Into a benchmark.** A capture puts the task into a benchmark, with that
  benchmark's target ([Benchmarks](#benchmarks-1)).
- **A stage.** A benchmark of a stage takes a run that went through that
  stage. Where the run went through it more than once, as in a loop, the task
  is of the first time.
- **From the UI.** [Run](runs.md#run) and [New task](#new-task).
- **From the command line.**
  `lw capture ID --benchmark BENCHMARK --name NAME --criteria FILE`, where
  BENCHMARK is the benchmark's ID. It writes the task's ID, and exits as the
  monitoring commands do ([Output](operation.md#output)).
- **Without criteria.** Linewright refuses a capture that has no criteria.
- **The name.** Given by the capturer ([Names and IDs](#names-and-ids)).
- **The commits.** Fetched from GitHub.
- **All or nothing.** A capture that fails, such as for a commit GitHub no
  longer has, writes nothing and says why.
- **Before the first poll.** Linewright refuses a capture until its first
  poll since `serve` started.
- **Refusals on a screen.** [New task](#new-task) and [Run](runs.md#run) give
  these messages for a capture's refusals, other than for a required field that
  is empty ([Form dialog](components.md#form-dialog)). The refusals of a run,
  and of a capture before Linewright's first poll, show their reason above the
  buttons.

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
benchmark in the UI, captures runs into it and runs benchmark runs on it.

- **The name.** Given as the benchmark is made
  ([Names and IDs](#names-and-ids)).
- **The target.** An agent stage of the pipeline, by its name, or the whole
  pipeline, given as the benchmark is made.
- **One benchmark for each task.** A task belongs to the benchmark it was
  captured into. A run captured into two benchmarks gives two tasks, each with
  its own criteria.
- **The order of its tasks.** The order in which they were captured into it,
  oldest first.
- **Changing.** A maintainer can change a benchmark's name, and a task's name
  and criteria. Linewright refuses a change to no criteria ([Tasks](#tasks)).
- **Removing a task.** Removing a task from its benchmark removes the task.

## Trials

A trial runs the task's target on the task as `serve` would: one stage, or
the whole pipeline. Linewright reads from the task and writes to the trial's
output, in place of GitHub.

- **A trial of a stage** runs that stage, and ends with the stage's result
  and the actions of its outcome. Where the task holds a session, the stage
  goes on in a copy of it.
- **A trial of the whole pipeline** starts where the pipeline's `on` sends
  the task's event ([What starts a run](pipeline.md#what-starts-a-run)). It
  ends when its run ends or comes to a wait. No check runs in a trial, and
  nobody reviews.
- **What a later stage is given.** In a trial of the whole pipeline, a later
  stage is given the task's items with what the trial has written to them.
- **The pipeline of a trial.** The repository's files as a run would use them
  ([Linewright's files](repository.md#linewrights-files)), from the default
  branch as it is when the benchmark run starts, with the files of the trial's
  configuration in place of theirs ([Configurations](#configurations)). So
  every trial of a benchmark run that has the same configuration has the same
  pipeline.
- **Labels.** In a trial, the repository has every label.
- **The environment.** A trial builds its environment from the head of the
  task's default branch. A later trial from the same head uses that
  environment, unless the setup command, or a variable that it runs with, has
  changed since the build ([Building](sessions.md#building)).
- **A build in progress.** A trial that needs an environment that another
  trial is building waits for that build.
- **Old environments.** As a trial starts, it removes each environment of a
  trial that is older than `setup.max-age` and that no trial is using.
- **A failed build.** A build that fails ends the trial before its run.
- **The clone of a trial.** Its `origin` is a copy of the task's repository.
- **What GitHub decides.** In a trial, each write succeeds as a write that
  GitHub allows, such as an assignment.
- **Where Linewright keeps the run.** Linewright keeps the run of a trial in
  the trial's output only. The run records no input: its input is the task.
- **`max-runs`.** `serve` does not count the run of a trial toward
  `max-runs`.
- **A task that Linewright cannot run.** Linewright refuses a task that lacks a
  part, or that holds a part that it cannot read. It refuses a task of a stage
  that the trial's pipeline does not have, and a task of the whole pipeline
  whose event fits no entry of that pipeline's `on`. The trial then has no score
  ([A trial without a score](#benchmark-runs)), and its reason is one of these:

  | The task | Why |
  | --- | --- |
  | lacks a part | "it has no PART", where PART is the part's name in [Tasks](#tasks) |
  | holds a part that Linewright cannot read | "its PART cannot be read: ERROR", where ERROR is what the file system or the parser gives |
  | is of a stage that the pipeline does not have | "the pipeline has no agent stage named `NAME`", where NAME is the target |
  | is of the whole pipeline, and its event fits no entry of `on` | "its event, `EVENT`, fits no entry of the pipeline's `on`", where EVENT is the event's name ([Events](store.md#events)) |
  | has items that lack the item that its event is about | "its items lack the task's item N", where N is the item's number |
  | has a repository without the default branch | "its repository lacks the default branch NAME" |
  | is of a trial whose pipeline Linewright cannot use ([Linewright's files](repository.md#linewrights-files)) | "Linewright cannot use the trial's pipeline: PROBLEMS", where PROBLEMS is each problem as "FILE: PROBLEM" ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)), joined by "; " |

## Configurations

A configuration is what a trial changes: files of the repository's
`.linewright/`, and settings of the sessions of its run. A configuration
overrides every other layer, flags included. Each file or setting that it
does not hold is as it is for a run.

- **From the command line.** The directory of a configuration, CONFIG, has
  the same layout as a repository's `.linewright/`: the pipeline in
  `pipeline.yaml`, the prompts and result schemas that it names, and the
  settings in `config.yaml`.
- **Files.** A configuration can hold the pipeline file, and any prompt or
  result schema.
- **Settings.** `config.yaml` holds only `model`, `effort` and
  `session-timeout`. A setting in it overrides that setting of every worker.
- **The scorer.** A configuration applies to the sessions of the run, not to
  the session of a scorer.
- **An error.** A configuration has an error when Linewright refuses the
  pipeline of its trial
  ([Checking a pipeline](pipeline.md#checking-a-pipeline)), or when
  `config.yaml` holds another key. Linewright refuses a configuration with an
  error before the trial starts. The refusal names the file and the error.
- **The refusal.** It is "FILE has an error: ERROR" for each problem, where FILE
  is the file's path in the configuration, such as `pipeline.yaml`, and ERROR is
  the problem
  ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)). A path
  that leaves the configuration, such as `../outside.md`, is "PATH has an error:
  not a file a configuration may hold: its path leaves the configuration". Where
  there is more than one, on the command line they follow one another after "the
  configuration NAME cannot be used:", joined by "; ", and in the UI they are
  joined by a space, in one message.

## The repository on GitHub

In a trial, the `gh` of a session cannot read the task's repository on
GitHub.

- **A request that names the repository.** A request names the task's
  repository in one of two ways:
  - it holds the whole owner and the whole name together, as `OWNER/NAME`;
  - its body holds the owner and the name, each as a whole quoted value.

  Letter case and percent-encoding make no difference. A request for a
  repository with a longer name, such as `OWNER/NAME-docs`, does not name it.
- **Requests of `gh`.** Linewright refuses each request of a session's `gh`
  that names the task's repository. Linewright passes every other request to
  GitHub unchanged, and passes the answer back unchanged.
- **The refusal.** The refusal tells the agent that the repository on GitHub
  is not available in a trial.

## The output of a trial

The output of a trial holds what the trial did and how a scorer scored it,
as plain files.

| Part       | Holds                                                                                                                    |
| ---------- | ------------------------------------------------------------------------------------------------------------------------ |
| outcome    | the outcome of the run ([Ending](runs.md#ending))                                                                        |
| sessions   | the record of each session that Linewright keeps of a run ([Ending](runs.md#ending)), as files                           |
| writes     | each write that Linewright would have made to GitHub, in order, such as a comment, a label, an issue or the pull request |
| stages     | the stages that the run went through, in order, each with its outcome                                                    |
| commits    | the branch that Linewright would have pushed, if the run pushes one, in a git repository                                 |
| build      | the output and the time of the build of the environment, if the trial built it                                          |
| cost       | the time of the trial from its start to its end, with the build, and the cost of its run and of each of its stages, if it has a run ([Cost](runs.md#cost)) |
| Linewright | the version of Linewright that ran the trial                                                                            |
| task       | the ID of the run from which the task of the trial was captured |
| configuration | a copy of the configuration of the trial, if it had one ([Configurations](#configurations)) |
| score  | the score of the trial, if a scorer made one ([Scoring](#scoring)) |

- **Attachments.** An attachment that a write refers to is a file in the
  output. The Markdown of the write refers to the file by a relative path.
- **Numbers.** An issue or pull request that the run opens takes the next
  number above the numbers of the task's items.

## Scoring

A scorer scores the output of a trial against the criteria of its task. It
also says whether a session of the trial learned how the work turned out.
The scorer is an agent in a session of its own.

- **Which trials.** Linewright runs the scorer on a trial whose run ended
  done or came to a wait, and on no other trial.
- **Its settings.** The session of the scorer takes its settings from the
  `scorer` mapping ([Session settings](operation.md#session-settings)).
- **As a trial.** The rules of [Trials](#trials) hold for a scorer as for a
  trial, with the session of the scorer in place of the run. The exceptions
  are the rules on writes and on where Linewright keeps the run.
- **The `gh` of the scorer.** The session of the scorer has the `gh` of a
  session of a trial
  ([The repository on GitHub](#the-repository-on-github)).
- **The clone of the scorer.** Linewright checks out, from the commits of the
  output, the branch that it would have pushed, if the run pushes one. If the
  run pushes none, the clone is at the head of the task's default branch.
- **What the scorer reads.** Each session of the scorer reads the trial from a
  copy that Linewright makes for that session, in a directory apart from the
  output. The copy holds the outcome, the sessions' records, the writes and the
  attachments that the writes refer to, each at its path in the output. It holds
  nothing else of the output. Linewright removes the copy as it removes the
  clone of a run ([Where a run works](runs.md#where-a-run-works)). A change that
  the scorer makes to the copy does not change the output.
- **The prompt.** The scorer's prompt is Linewright's own,
  [`prompts/scorer.md`](prompts/scorer.md). Linewright sends it with these
  placeholders filled:

  | placeholder    | value                                                                                                 |
  | -------------- | ----------------------------------------------------------------------------------------------------- |
  | `{{facts}}`    | as in every prompt ([Contract](runs.md#contract))                                                     |
  | `{{target}}`   | the target of the task: "the stage NAME", where NAME is the stage's name, or "the whole pipeline"     |
  | `{{criteria}}` | the criteria of the task                                                                              |
  | `{{trial}}`    | [`prompts/parts/trial-output.md`](prompts/parts/trial-output.md), with `{{outcome}}`, `{{sessions}}` and `{{writes}}` the paths of the outcome, the sessions' records and the writes in the scorer's copy |

- **The result.** The session of the scorer ends with a result that matches
  Linewright's own [`prompts/scorer.schema.json`](prompts/scorer.schema.json).
  Linewright gives the session that schema, and handles the result, and a
  failure of the session, as it does for a session of a stage
  ([Contract](runs.md#contract), [Ending](runs.md#ending)). It writes nothing to
  an item.
- **The score.** Linewright keeps the score in the output of the trial, apart
  from the sessions of the trial. The score holds these parts:

  | Part        | Holds                                                                                                                      |
  | ----------- | -------------------------------------------------------------------------------------------------------------------------- |
  | correctness | `pass` if the output meets every criterion, and `fail` if it does not, with the reasoning of the scorer                    |
  | leak        | whether a session of the trial learned how the work turned out, with the reasoning of the scorer and the tool calls that show it |
  | session     | the record of the session of the scorer                                                                                     |
  | Linewright  | the version of Linewright that ran the scorer                                                                               |

- **A scorer that makes no score.** The scorer makes no score in these cases.
  Linewright then keeps nothing of that scorer. The first row that fits gives
  why:

  | The scorer makes no score if | Why |
  | --- | --- |
  | it gives up | "The scorer gave up: REASON", where REASON is the reason the scorer gives |
  | its session ends without a result that Linewright accepts | "The scorer's session ended without a score: REASON", where REASON is the reason for the end ([Ending](runs.md#ending)), then the tail of its log |
  | Linewright cannot build its environment | "The scorer's environment could not be built.", then the tail of the build's log |
  | Linewright cannot keep the scorer's score | "The score could not be kept: ERROR", where ERROR is what the file system gives |
  | it stops for any other reason, but for a cancel or a restart | "The scorer stopped unexpectedly." |

## Benchmark runs

A benchmark run makes a trial of each task of a benchmark under each of its
configurations, and scores each trial. Its repetitions are how many times it
makes a trial of each task under each configuration.

- **From the UI.** [New benchmark run](#new-benchmark-run) launches a benchmark
  run, and [Benchmark run](#benchmark-run) follows it, shows its results and
  cancels it.
- **The configurations.** The first configuration is `as-is`, which holds
  nothing ([Configurations](#configurations)). The maintainer adds the others,
  each with a name ([Names and IDs](#names-and-ids)). The maintainer can change
  the name of each configuration but `as-is`, also after the launch.
- **Repetitions.** One or more. The default is 1.
- **At its launch.** The benchmark run keeps the tasks of the benchmark with
  their criteria, the configurations and the repetitions. A later change to the
  benchmark or to a task does not change the benchmark run, but for the names
  that it shows ([Names](#benchmark-runs)). Linewright refuses a
  launch on a benchmark with no tasks, or with a configuration with an error.
- **Names.** A benchmark run shows each task by its name as it is now. It
  shows a task that was removed after its launch by the name that the task had
  when it was removed.
- **A trial's name.** Outside the rows of its task and its configuration
  ([Benchmark run](#benchmark-run)), Linewright names a trial of a benchmark
  run as "trial N of TASK under CONFIGURATION". N is the trial's repetition.
  TASK and CONFIGURATION are the names of the trial's task and configuration.
- **Holds.** A drain, the usage limit and stopping apply to each trial and
  scorer as to a run of the pipeline ([Holds](runs.md#holds),
  [Usage limit](runs.md#usage-limit), [Stopping](operation.md#stopping)). The
  other holds do not hold them.
- **Order.** The trials start one repetition at a time. In a repetition, they
  start task by task, in the order of the benchmark's tasks
  ([Benchmarks](#benchmarks-1)), and for each task, configuration by
  configuration. Thus all the configurations have trials of the same tasks when
  a benchmark run stops early.
- **Trials at once.** At most `max-trials` trials and scorers of benchmark runs
  run at once. None starts while a run of the pipeline waits for a place
  under `max-runs`.
- **A trial without a score.** A trial has no score when Linewright refuses
  its task ([Trials](#trials)), when its build fails, when its run failed or
  was cancelled, or when its scorer makes no score. The
  benchmark run shows the reason, and Linewright does not run the trial again.
- **Interrupted trials.** A trial whose run or scorer a restart interrupts has
  no reason. It starts again ([After a restart](#benchmark-runs)).
- **Cancelled trials.** When the maintainer cancels a benchmark run, each of its
  trials with no score and no reason is cancelled, and the run of each of its
  trials in flight stops and has ended. A cancelled trial has no reason, also
  when the cancel stops its run or its scorer. The trial keeps what its run cost
  until it stopped. The figures of a configuration ([Results](#results)) do not
  count a trial whose run stopped then or did not start.
- **After a restart.** Once `serve` runs, the benchmark run starts again each
  trial and each scorer that the restart interrupted, a trial into a new
  output.
- **The output.** The output of each trial of benchmark run ID is in
  `benchmark-runs/ID/CONFIGURATION/TASK/REPETITION/` under the work directory,
  where CONFIGURATION is the configuration's ID and TASK is the task's ID
  ([The output of a trial](#the-output-of-a-trial)).

| State     | Event                                      | Next      | Effect                                  |
| --------- | ------------------------------------------ | --------- | --------------------------------------- |
| running   | a hold holds its next trial or scorer      | waiting   | the benchmark run shows what it waits for  |
| running   | its next trial or scorer waits for a place under `max-trials`, or for a run of the pipeline to get one under `max-runs` | waiting | the benchmark run shows what it waits for |
| waiting   | the hold ends, or a place frees up         | running   | the next trial or scorer starts         |
| running   | its last trial or scorer ends              | ended     | its results are complete                |
| running   | the maintainer cancels it                  | cancelled | its trials and scorers in flight stop   |
| waiting   | the maintainer cancels it                  | cancelled | its trials and scorers in flight stop   |

### Results

The results of a benchmark run give these figures for each configuration.

| Figure    | For a configuration                                                                                       |
| --------- | --------------------------------------------------------------------------------------------------------- |
| pass rate | of its trials with a score and no leak, the share whose correctness is `pass`                         |
| passes    | for each task, how many of its trials of that task pass, of those with a score and no leak            |
| cost      | the mean and the total of the cost of its trials that have a cost ([Cost](runs.md#cost)), and how many have none |
| cost by stage | for each stage that its trials went through, the mean of that stage's cost over the trials that have it      |
| time      | the mean and the total of the time of its trials                                                         |
| leaks     | how many of its trials have a score with a leak                                                      |
| unscored  | how many of its trials have no score for a reason that [A trial without a score](#benchmark-runs) gives |

- **No trials to count.** A pass rate, the passes of a task, or a mean,
  with no trials to count is absent.
- **The scorers.** The cost of the scorers, from the records of their sessions,
  is a figure of the benchmark run, apart from the configurations.

## Benchmarks and benchmark runs on the command line

The commands that show something work whether or not `serve` is running. The
commands exit as the monitoring commands do ([Output](operation.md#output)). A
benchmark, a task or a benchmark run that does not exist is as an item or run
that does not exist.
In these commands, BENCHMARK and TASK are IDs
([Names and IDs](#names-and-ids)), and a task that
is not in BENCHMARK does not exist.

| Command                                                                     | What it does                                                    |
| --------------------------------------------------------------------------- | --------------------------------------------------------------- |
| `lw benchmarks`                                                                 | list the benchmarks, each with its ID                               |
| `lw benchmark add NAME [--stage STAGE]`                                         | make a benchmark of STAGE, or of the whole pipeline without `--stage`, and write its ID |
| `lw benchmark show BENCHMARK`                                                   | show a benchmark: its tasks with their IDs and criteria, and its benchmark runs |
| `lw benchmark rename BENCHMARK NAME`                                            | change a benchmark's name                                           |
| `lw benchmark edit-task BENCHMARK TASK [--name NAME] [--criteria FILE]`         | change a task's name, its criteria, or both; it needs one of them at least |
| `lw benchmark remove-task BENCHMARK TASK`                                       | remove a task from a benchmark                                      |
| `lw benchmark-run launch BENCHMARK [--configuration NAME=DIR]... [--repetitions N]` | launch a benchmark run, with `as-is` and a configuration for each DIR ([Configurations](#configurations)); NAME is the text before the first `=` |
| `lw benchmark-run show ID`                                                     | show a benchmark run: its state, its configurations with their IDs, its trials and its results |
| `lw benchmark-run rename-configuration ID CONFIGURATION NAME`                  | change the name of a configuration of a benchmark run, where CONFIGURATION is the configuration's ID |
| `lw benchmark-run cancel ID`                                                   | cancel a benchmark run                                            |

- **Without `serve`.** While `serve` is not running, `benchmark-run show`
  shows a running or waiting benchmark run as waiting, with `serve` as what it
  waits for.
- **`benchmark show`.** Its line for each benchmark run is "benchmark run ID:
  STATE, launched TIME, pass rates LIST", where STATE is as `benchmark-run
  show` writes it, TIME is a time as [Output](operation.md#output) writes
  it, and LIST is "NAME PASS-RATE" for each configuration, joined by ", ". A
  pass rate is a whole percentage, such as "50%", or "none".
- **`benchmark-run show`.** It writes these lines, in this order:

  | Line | Holds |
  | --- | --- |
  | "benchmark run: ID" | |
  | "benchmark: ID (NAME)" | the benchmark |
  | "target: TARGET" | "the whole pipeline", or the stage's name |
  | "launched: TIME" | |
  | "ended: TIME" | only once it has ended or was cancelled |
  | "state: STATE" | as the table below says |
  | "repetitions: N" | |
  | "trials ended: N of M" | |
  | "cost: COST" | the cost of all its trials and scorers, such as "$0.70", then ", N without a cost" if any |
  | "scorers' cost: COST" | as the line above |

  Then, for each configuration, "configuration ID (NAME):", then these lines,
  each indented by two spaces: "pass rate: PASS-RATE", then FIGURES, then for a
  benchmark of the whole pipeline with stages that its trials went through,
  "cost by stage:" and under it, indented by four spaces, "STAGE: mean COST" for
  each stage, or "STAGE: none" for a stage with no cost. Then, for each task,
  "task ID (NAME):", indented by two spaces, and under it, indented by four,
  "passes: N of M", or "passes: none", then FIGURES. Last, a line for each
  trial, "NAME (CONFIGURATION/TASK/REPETITION): STATE", where the three are the
  IDs of its configuration and task and its repetition, and NAME is as
  [A trial's name](#benchmark-runs) gives it.

  FIGURES are four lines: "cost: mean COST, total COST", "time: mean DURATION,
  total DURATION", "leaks: N" and "unscored: N". Where there is nothing to
  count, "cost" or "time" is "none". ", N without a cost" or ", N without a
  time" follows what counts, where N trials have none. A COST is in US dollars
  to the cent, such as "$0.05".

  | The benchmark run is | STATE |
  | --- | --- |
  | running | "running" |
  | ended | "ended" |
  | cancelled | "cancelled" |
  | waiting, because `serve` is not running | "waiting for serve" |
  | waiting, because a run waits for a place under `max-runs` | "waiting for the pipeline: a run waits for a place under max-runs" |
  | waiting, for a place under `max-trials` | "waiting for a place under max-trials: N of M in flight" |
  | waiting, for the usage limit, with a reset time | "waiting for the usage limit, until TIME" |
  | waiting, for the usage limit, with no reset time | "waiting for the usage limit, until no session waits for it" |

  A trial's STATE is its state's name ([A trial's status](#benchmark-run)). For
  "no score" it is "no score. " and the reason as
  [A trial's reason](#benchmark-run) gives it, without its "No score.". For a
  trial that has a run, the state goes on with ", run OUTCOME, cost COST, took
  DURATION", where COST is "none" for a run without one, and for a trial that
  has a score, with ", scorer's cost COST".

## Screens

| Screen            | Reached from                                                    | Purpose                                                                                    |
| ----------------- | --------------------------------------------------------------- | ------------------------------------------------------------------------------------------ |
| Benchmarks            | the navigation ([Shell](shell.md))                              | find a benchmark                                                                               |
| New benchmark         | "New" on Benchmarks                                                 | make a benchmark                                                                               |
| Benchmark             | a benchmark on Benchmarks                                               | see a benchmark's benchmark runs and tasks                                                        |
| Edit benchmark        | "Edit" on Benchmark                                                 | change the benchmark's name                                                                    |
| New task          | "New" on Benchmark's tasks                                          | capture a run into the benchmark                                                               |
| Task              | a task on Benchmark's tasks                                         | see a task, change it and remove it                                                            |
| Edit task         | "Edit" on Task                                                      | change the task's name and criteria                                                            |
| New benchmark run    | "New" on Benchmark's benchmark runs                                    | launch a benchmark run on the benchmark                                                          |
| Benchmark run        | a benchmark run on Benchmark, and a benchmark's last benchmark run on Benchmarks | follow a benchmark run, see its results, and cancel it                                       |
| Remove task       | "Remove" on Task                                                    | confirm removing the task                                                                  |
| Edit configuration   | "Edit" on a configuration, on Benchmark run                        | change the configuration's name                                                               |
| Cancel benchmark run | "Cancel", on Benchmark run                                         | confirm cancelling the benchmark run                                                          |

### Benchmarks

- **Address.** `/benchmarks`.
- **Layout.** The table of benchmarks.
- **New.** "New", a [button](components.md#button), `btn-primary`, with the
  screen's buttons ([Shell](shell.md)), which opens
  [New benchmark](#new-benchmark).
- **The table.** A [table](components.md#table):
  - Name: "Benchmarks", which the screen does not show.
  - Filters: Name and Target, as below.
  - Columns: those of the table below, each aligned left.
  - Rows: a row per benchmark, in the order of their names by the Unicode
    Collation Algorithm.
  - A row's screen: the benchmark's [Benchmark](#benchmark).

  | Column          | Holds                                                |
  | --------------- | ---------------------------------------------------- |
  | Benchmark       | the benchmark's name                                 |
  | Target          | the benchmark's target, as below                    |
  | Last benchmark run | when its last benchmark run was launched, linking to it, and nothing for a benchmark with none |

- **Name.** A filter that searches: a search `input`, with the icon
  `magnifying-glass` at its start, that takes the spare width of the row. It
  keeps each benchmark whose name holds the text typed, whatever its letter
  case.
- **Target.** A `select`, which keeps the benchmarks of the target. It lists
  "Whole pipeline", then the stages that a benchmark has as its target, in
  the order of their names.
- **A target** shows as the stage's name, or as "Whole pipeline".

### New benchmark

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New benchmark".
  - Fields: "Name" and "Target" ([Benchmarks](#benchmarks-1)). "Target" is a
    choice of "Whole pipeline", then the agent stages of the pipeline that
    `serve` last could use, in the order of the pipeline file. It starts on
    "Whole pipeline".
  - The dialog's button: "Create", with the icon `plus`.
- **Refusals.** The messages are in this table, and the first row that fits is
  the message:

  | Refusal | Message |
  | --- | --- |
  | a name that another benchmark has | "A benchmark named NAME already exists." |
  | before Linewright's first poll, a target that is a stage | "Linewright can't make a benchmark of a stage before its first poll." |
  | a target that is no agent stage of the pipeline that `serve` last could use ([Linewright's files](repository.md#linewrights-files)) | "The pipeline has no agent stage named NAME." |

  The command line and the tools refuse the same, with the same messages.

### Benchmark

- **Address.** `/benchmarks/ID`.
- **Layout.** The heading at the top, then the benchmark's benchmark runs and
  its tasks, each in a tab of its own.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: the benchmark's name.
  - Line: its target.
- **Edit.** "Edit", a [button](components.md#button), with the screen's
  buttons ([Shell](shell.md)), which opens [Edit benchmark](#edit-benchmark).
- **Tabs.** "Runs", then "Tasks", daisyUI `tabs` in the `tabs-border` style.
  The screen opens on Runs, or on Tasks while the benchmark has no benchmark
  runs.
  - **Addresses.** A tab is at the address of the screen, then `/` and the
    tab's name in lowercase, such as `/benchmarks/ID/tasks`.
  - **Links.** The screen's link carries the tab that it shows, as it carries
    a table's filters ([Filters](components.md#filters)). A link with no tab
    opens on the tab that the screen opens on.
- **Runs.** A [table](components.md#table) that fills the tab:
  - Name: "Runs", which the tab shows in place of the table.
  - Buttons: on a benchmark with tasks, "New", `btn-primary`, which opens
    [New benchmark run](#new-benchmark-run).
  - Columns: those of the table below. Tasks, Configurations, Duration and
    Cost align right, and the others left.
  - Rows: a row per benchmark run, latest first.
  - A row's screen: the benchmark run's [Benchmark run](#benchmark-run).

  | Column         | Holds                                           |
  | -------------- | ----------------------------------------------- |
  | Launched       | when it was launched                               |
  | State          | the [status badge](components.md#status-badge) of its state ([Benchmark run](#benchmark-run)) |
  | Tasks          | how many tasks it makes trials of  |
  | Configurations | how many configurations it has                  |
  | Duration       | its duration ([Benchmark run](#benchmark-run))        |
  | Cost           | its cost ([Benchmark run](#benchmark-run))            |

- **Tasks.** A [table](components.md#table) that fills the tab:
  - Name: "Tasks", which the tab shows in place of the table.
  - Buttons: "New", `btn-primary`, which opens [New task](#new-task).
  - Columns: those of the table below, each aligned left.
  - Rows: a row per task, in the benchmark's order
    ([Benchmarks](#benchmarks-1)).
  - A row's screen: the task's [Task](#task).

  | Column        | Holds                                                         |
  | ------------- | ------------------------------------------------------------- |
  | Task          | the task's name, with the first line of its criteria under it, in `secondary-text` |
  | Captured from | the run it was captured from, linking to its Run              |

### Edit benchmark

- **Layout.** An [edit dialog](components.md#edit-dialog):
  - Title: "Edit benchmark".
  - Fields: "Name".
- **Refusals.** As on [New benchmark](#new-benchmark).

### Task

- **Address.** `/tasks/ID`.
- **Layout.** The heading at the top, then the task's facts, then its criteria.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: the task's name.
  - Line: its target.
- **Buttons.** With the screen's buttons ([Shell](shell.md)), each a
  [button](components.md#button): "Edit", which opens [Edit task](#edit-task),
  then "Remove", which opens [Remove task](#remove-task).
- **Facts.** The task's facts, as [stats](components.md#stats).

  | Fact          | Holds                                                                 |
  | ------------- | --------------------------------------------------------------------- |
  | Captured from | the run it was captured from, linking to its Run                      |
  | Item          | its item, as an [item name](components.md#item-name), with the item's title as it was at the start |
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
  - Fields: those of the table below.
  - The dialog's button: "Add task".

  | Field    | Holds                                                                                                      |
  | -------- | ---------------------------------------------------------------------------------------------------------- |
  | Run      | a choice of the runs that Linewright can capture for the benchmark's target ([Capturing](#capturing)), latest first, or "No runs" when there is none, and then "Add task" is disabled |
  | Name     | the task's name ([Names and IDs](#names-and-ids))                                                          |
  | Criteria | the criteria                                                                                               |

### New benchmark run

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "New benchmark run on NAME".
  - Fields: "Configurations", then "Repetitions"
    ([Benchmark runs](#benchmark-runs)), then how many trials they make, such
    as "2 configurations × 4 tasks × 3 repetitions: 24 trials".
  - The dialog's button: "Run benchmark", with the icon `play`.
- **Configurations.** Each configuration but `as-is` has "Name", and can set
  "model", "effort" and "session-timeout", and give the text of the pipeline
  file and of any prompt or result schema. Each such configuration has "Remove",
  a [button](components.md#button). "Add a configuration", a
  [button](components.md#button) with the icon `plus`, adds one at the end.
- **Settings.** "effort" is a choice of its levels
  ([Configuration](operation.md#configuration)). Each setting starts as the
  whole pipeline's when the dialog opens. A setting that the
  maintainer leaves as it started, or empties, is not part of the
  configuration.
- **As-is.** The configuration `as-is` shows no fields. It shows "It holds
  nothing: the pipeline as it is."
- **Files.** A configuration has "Files", a choice of the pipeline file and
  of the prompts and result schemas that it names
  ([Configurations](#configurations)). When the maintainer chooses one, a box
  for its text opens. Its text starts as the file's text in the repository
  when the dialog opens. A file whose text the maintainer does not change is
  not part of the configuration.
- **Refusals.** The messages are as below, other than for a required field that
  is empty ([Form dialog](components.md#form-dialog)). A benchmark with no tasks
  shows its reason above the buttons.

  | Refusal                                                               | Message                                        |
  | --------------------------------------------------------------------- | ---------------------------------------------- |
  | a benchmark with no tasks                                             | "The benchmark NAME has no tasks."             |
  | a name that another configuration has                                 | "Another configuration is named NAME."         |
  | a file with an error ([Configurations](#configurations))              | "FILE has an error: ERROR"                     |
  | a path that leaves the configuration                                   | "PATH has an error: not a file a configuration may hold: its path leaves the configuration" |
  | a "session-timeout" that is not a duration                            | "A session timeout is a duration, such as 6h." |
  | repetitions that are not a whole number, 1 or more                    | "Repetitions are a whole number, 1 or more."   |

### Benchmark run

- **Address.** `/benchmark-runs/ID`.
- **Layout.** The heading at the top, then the benchmark run's facts, then its
  results ([Results](#results)): the chart, the table, the cost by stage and
  the grid.
- **Heading.** A [heading](components.md#heading):
  - Icon: `beaker`.
  - Title: "Benchmark run ID".
  - State: the [status badge](components.md#status-badge) of its state.
- **Cancel.** While the benchmark run is running or waiting, "Cancel", a
  [button](components.md#button), is with the screen's buttons
  ([Shell](shell.md)). It opens [Cancel benchmark run](#cancel-benchmark-run).
- **State.** The state shows as a status
  ([Status](design_system.md#status)): running as in flight, waiting as
  paused, ended as done and cancelled as cancelled.
- **Facts.** The benchmark run's facts, as [stats](components.md#stats).

  | Fact        | Holds                                                                                   | Shown                          |
  | ----------- | --------------------------------------------------------------------------------------- | ------------------------------ |
  | Launched    | when the benchmark run was launched                                                        | always                         |
  | Ended       | when it ended or was cancelled                                                          | once it has ended or cancelled |
  | Duration    | the time from its launch to its end or its cancelling; while it runs or waits, the time up to now         | always                         |
  | Trials     | how many of its trials have ended, of all its trials. A trial has ended once its run has ended or its build has failed, whether or not its scorer has. | always |
  | Cost        | the sum of the cost of the tokens of all its trials and of its scorers ([Cost](runs.md#cost)). After the sum, how many of its trials that have ended have no cost, if any. | always |
  | Scorers      | the cost of the tokens of its scorers ([Results](#results)) | always |
  | Waiting for | what it waits for, such as "the usage limit, until 14:30"                               | while it waits                 |

- **The chart.** A point for each configuration, labelled with its name. The
  vertical axis is the pass rate. The horizontal axis is the mean cost of a
  trial or its mean time. The chart is a [card](components.md#card) that
  holds two parts, one under the other, `gap-4` apart:
  - **Top.** A row, with `px-4 pt-4`, that holds the card's `card-title`,
    then the choice of the horizontal axis, side by side, centred on one
    another, `gap-2` apart, and wraps where they do not fit. The `card-title`
    holds the icon `chart-bar`, then "Pass rate vs". The choice is "Mean cost"
    or "Mean time", in a small daisyUI `select`. It starts as "Mean cost".
  - **The plot,** which runs to the left, right and bottom edges of the card.
- **The plot** is as wide as its card, in the proportions 480:260.
  - **The axes** are lines along its left and its bottom, in
    `base-content/60`.
  - **Grid lines** cross it at a pass rate of 50% and of 100%, in
    `base-content/10`, as a daisyUI `divider` is.
  - **The scale** of the horizontal axis runs from 0 to 110% of the largest
    mean, so that no point is on its edge. Where the largest mean is 0, the
    scale runs to $1 for cost and to 1 second for time.
  - **Ticks.** The vertical axis has labels at 0%, 50% and 100%. The horizontal
    axis has labels at 0, at half its scale and at its scale. The labels are in
    `text-xs`, in `secondary-text`.
  - **A point** is a `size-4` dot in `bg-primary`, with a `border-2` in
    `base-200`, the colour of its card. Its name is beside it in `text-xs`: to
    its right, or to its left when the point is in the right 40% of the plot.
  - **"No results"** is in `secondary-text`, at the centre of the plot, which
    then has no axes, grid lines or ticks.
- **A point.** On hover, a point shows its configuration's name, pass rate and
  mean, in a daisyUI `tooltip`. A configuration with no pass rate, or no mean on
  the horizontal axis, has no point. A chart with no points shows "No results".
- **The table.** A [table](components.md#table), but with rows that open in
  place:
  - Icon: `adjustments-horizontal`.
  - Name: "Configurations".
  - Columns: those of the table below. Configuration and Pass rate align
    left, and the others right.
  - Rows: a row for each configuration, highest pass rate first.
    Configurations with the same pass rate are in the order of the benchmark
    run. Those with no pass rate are last, in the order of the benchmark run. A
    configuration's row opens to a row for each task. A task's row opens to a
    row for each of its trials. Tasks and trials are in the order in which the
    benchmark run starts them ([Benchmark runs](#benchmark-runs)).
  - A row's buttons: on a configuration's row, "Edit", which opens
    [Edit configuration](#edit-configuration).
- **Opening in place.** A row that opens in place starts with a button, a
  daisyUI `btn`, `btn-ghost` `btn-xs` `btn-square`, that shows a chevron. The
  chevron points right (`chevron-right`) while the row is closed and down
  (`chevron-down`) while it is open. A screen reader reads the button as what it
  opens, such as "Show the tasks of opus-high". A row with nothing to open to
  has no button there. Its first cell keeps its place. The column of these
  buttons is the first, and has an empty head, an empty `th`. The column that
  names each row is the second. Of the table's pages, only the configurations'
  rows count, not the rows that they open to.

  | Column     | For a configuration                         | For a task                                  | For a trial                                                                              |
  | ---------- | ------------------------------------------- | ------------------------------------------- | ----------------------------------------------------------------------------------------- |
  | Configuration | its name                                 | the task's name                             | its repetition, such as "Trial 2"                                                        |
  | Pass rate  | its pass rate                               | its passes, such as "2 of 3"                | its state's name ([A trial's status](#benchmark-run))                                          |
  | Mean cost  | the mean of its cost                        | the same, of its trials of the task        | its cost                                                                                  |
  | Total cost | the total of its cost, and how many of its trials have no cost | the same, of its trials of the task      |                                                                                           |
  | Mean time  | the mean of its time                        | the same, of its trials of the task        | its time                                                                                  |
  | Total time | the total of its time                       | the same, of its trials of the task        |                                                                                           |
  | Leaks      | its leaks                                   | its trials of the task with a leak         |                                                                                           |
  | Unscored   | its unscored trials                        | its unscored trials of the task            |                                                                                           |

- **The cost by stage.** For a benchmark of the whole pipeline, a
  [table](components.md#table):
  - Icon: `banknotes`.
  - Name: "Cost by stage".
  - Columns: Stage, aligned left, then a column for each configuration, with
    the configuration's name as its head, aligned right, in the order of the
    rows of the table of configurations.
  - Rows: a row for each stage that a trial of the benchmark run went
    through, in the order of the pipeline file.
  - A cell: for its configuration, the mean of that stage's cost
    ([Results](#results)), as Mean cost shows in the table of
    configurations.
- **A trial's status.** A trial's Pass rate is a
  [status badge](components.md#status-badge). The first row that fits the trial
  gives the name of its state and its status
  ([Status](design_system.md#status)):

  | The trial | Name | Shows as |
  | --- | --- | --- |
  | it is cancelled ([Cancelled trials](#benchmark-runs)) | "cancelled" | cancelled |
  | a restart interrupted its run or its scorer, which has not started again | "waiting" | paused |
  | its build failed | "no score" | failed |
  | its run failed or was cancelled | "no score" | as its run's outcome does ([Ending](runs.md#ending)) |
  | its scorer made no score | "no score" | failed |
  | its score passes, with no leak | "pass" | done |
  | its score fails, with no leak | "fail" | failed |
  | its score has a leak | "leak" | failed |
  | its scorer is running | "scoring" | in flight |
  | its run ended done or came to a wait | "waiting" | paused |
  | its build or its run is running | "running" | in flight |
  | it has not started | "waiting" | paused |

- **A trial's row** opens to the trial's details. A screen reader reads its
  button as "Show the details of" and the trial's name
  ([A trial's name](#benchmark-runs)).
- **A trial's score.** If the trial has a score ([Scoring](#scoring)), its row
  opens to a line for each of these parts, its label in `secondary-text`, then
  its value:

  | Label | Value |
  | --- | --- |
  | "Correctness" | "pass" or "fail", then the reasoning of the scorer |
  | "Leak" | "yes" or "no", then the reasoning of the scorer and the tool calls that show it |

- **A trial's reason.** If the trial has a reason for no score
  ([A trial without a score](#benchmark-runs)), its row opens to it:

  | It has no score, as | The reason |
  | --- | --- |
  | Linewright refused its task | "No score. Linewright cannot run the task: WHY", where WHY is why ([Trials](#trials)) |
  | its build failed | "No score. The build of its environment failed." |
  | its run failed or was cancelled | "No score. The run's outcome: OUTCOME", where OUTCOME is the run's outcome ([Ending](runs.md#ending)) |
  | its scorer made none | "No score.", then why its scorer made none ([Scoring](#scoring)) |

- **A trial's transcripts.** A trial's row also opens to the transcripts of its
  run and of its scorer, once each has started, each a
  [transcript](components.md#transcript). Each is under its heading, "Run" or
  "Scorer".
- **The grid.** A [table](components.md#table):
  - Icon: `table-cells`.
  - Name: "Passes by task".
  - Columns: "Task", then a column for each configuration, in the order of the
    table, each aligned left.
  - Rows: a row for each task. A cell shows the passes of the task under the
    configuration, such as "2 of 3". A cell also shows its leaks and its trials
    without a score, if it has any.

### Remove task

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Remove the task NAME and its directory?"
  - The button that turns it down: "Cancel".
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
  - The button that turns it down: "Keep running".
  - The button that goes ahead: "Cancel".

## Out of scope

- Giving a trial what its stage reads from GitHub itself, such as the logs
  of failing checks.
- A trial that goes on after a wait, such as with checks that are made up.
- A reference pull request for the scorer to compare with.
- Testing where the pipeline sends a run, with results that are given in
  place of the agents' own.
- Capturing a run whose record lacks a part, by reading that part from GitHub
  as it is now.
- Stopping a session of a trial from reading the task's repository on GitHub
  by a means other than `gh`.
- Stopping a session of a trial from reading a copy, elsewhere, of the task's
  repository on GitHub, such as a fork or a search result.
- Refusing a request that holds only the ID that GitHub gives the task's
  repository.
- A configuration that changes the setup, the maintenance command or the
  variables of a session.
- Scoring a trial against anything other than the criteria of the task.
- Combining the scores of several scorers on one trial.
- Checking a score against the score of a person.
- Removing a benchmark or a benchmark run.
- Recommending a configuration.
- Saying whether a difference between configurations is more than chance.
- Copying the files or settings of a configuration into the repository or
  into the operator's settings.
- Adding to a benchmark a task that no benchmark holds.
- Copying a task or a benchmark to another Linewright.
- Showing on Task how the task did in each benchmark run.

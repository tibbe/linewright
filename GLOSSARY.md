# Linewright

The vocabulary of a software factory that turns a repository's spec and
issues into software. The specs in `docs/` and the code use these terms as
defined here.

## Language

### Roles

**Operator**:
The person who runs Linewright.
_Avoid_: admin, user

**Maintainer**:
A person who steers the repository: writes its spec, labels its issues, and
reviews and merges its pull requests.
_Avoid_: owner, reviewer, human

**Reporter**:
A GitHub user who files an issue.
_Avoid_: customer, author

**Agent**:
What works on code on its own in a session: the model, acting through the
harness.
_Avoid_: bot, assistant, model, LLM, the AI, Claude

**Worker**:
An agent as a pipeline sets it up, under a name. Stages that name the same
worker share one session in a run.

**Harness**:
The program that runs the agent in a session: the loop, tools, context and
permission gating around the model, such as Claude Code. The agent harness,
not an evaluation harness.
_Avoid_: agent runtime, runtime, scaffold, engine, CLI, binary, coding agent,
coding tool, framework, platform, assistant

**Session**:
An agent's work in one context, for a worker in a run or as a scorer.
_Avoid_: conversation, task

**Transcript**:
The record of everything a session said and did.
_Avoid_: trace, session log, trajectory

**Turn**:
A prompt sent to a session and the agent's work on it until it stops.
_Avoid_: interaction, run

**Prompt**:
A template holding a stage's work, which Linewright fills in and sends the
session.
_Avoid_: instructions, brief

**Attachment**:
A file a session makes for Linewright to post with the Markdown of its result.
_Avoid_: artifact, asset, media

**Environment**:
The repository made ready for agents' work, such as with its dependencies
installed, that sessions' clones start from.
_Avoid_: snapshot, prebuild, prebuilt workspace, cached container, cache,
template

**Setup command**:
The command that makes the environment ready, such as by installing
dependencies.
_Avoid_: setup script, install command, initialize command, init task,
on-create command, update-content command

**Maintenance command**:
The command that makes a session's clone ready for its agent, such as by
starting services.
_Avoid_: maintenance script, setup script, setup steps, start command,
session-start hook, post-create command, post-start command, pre-start hook

**Session setting**:
A setting that shapes the sessions of a worker or of the scorer, such as the
model or the timeout.

### Work

**Item**:
An issue or pull request.
_Avoid_: issuable

**Run**:
One pass of work through the pipeline, from what starts it to its end, on
one item or on none.
_Avoid_: job, task, build, execution

**Pipeline**:
The stages that a repository's work goes through, with what starts work and
what follows each stage.
_Avoid_: workflow, factory

**Stage**:
A part of the pipeline that a run does, such as triage.
_Avoid_: phase

**Wait**:
A stage at which a run pauses until something happens in the store, such as
the checks of a pull request settling. A run at a wait holds no item.

**Settled**:
Of the checks on a commit: all of them have reported, and nothing more is to
come.
_Avoid_: green, done, finished

**Group**:
A stage that has stages of its own.
_Avoid_: scope, subgraph, sub-process, task group

**Loop**:
A group whose stages a run can go through more than once, up to a limit.

**Round**:
One pass through the stages of a loop.
_Avoid_: cycle, attempt

**Result**:
What a session ends a stage with: what the agent concluded, and the outputs
that it asks for.

**Output**:
A write to the store that an agent asks for in its result, from a fixed set,
such as opening a pull request. Linewright makes it.
_Avoid_: action, operation, safe output

**Event**:
Something that happens in the store and can start a run, such as an issue
getting a label.
_Avoid_: trigger

**Store**:
Where the work lives: the issues, pull requests, branches and checks of the
repository. GitHub is the store.
_Avoid_: forge, tracker

**Task**:
A run, or one stage of a run, captured so that it can be run again on what
it was given.
_Avoid_: case, test case, sample, example, problem

**Trial**:
The running of a task again, with the task in place of GitHub.
_Avoid_: replay, attempt, epoch, rollout

**Configuration**:
What a trial changes: files of the pipeline and settings of the sessions of
its run, as a layer above every other.
_Avoid_: variant, arm, candidate, setup

**Scorer**:
The agent that scores the output of a trial against the criteria of its task.
_Avoid_: judge, grader, evaluator, reviewer

**Score**:
What a scorer decides about one trial: whether its output meets the criteria,
and whether a session learned how the work turned out.
_Avoid_: judgement, grade, classification, evaluation

**Leak**:
The event in which a session of a trial learns how the work that the trial
repeats turned out.
_Avoid_: contamination, cheating, reward hacking

**Benchmark**:
A named set of tasks of one target.
_Avoid_: suite, dataset, task set, collection

**Target**:
What a benchmark measures: one agent stage, one group, or the whole pipeline.

**Benchmark run**:
A comparison of configurations on the tasks of a benchmark.
_Avoid_: experiment, job, eval, study

**Outcome**:
How a stage or a run ended, by name, such as `designed` for a stage or
failed for a run. A run that has not ended has an outcome too.
_Avoid_: status, state, exit

**Feedback**:
A review on a pull request, or a comment on it outside a review.
_Avoid_: review comments, change requests

**Merge method**:
How a repository's pull requests land on its default branch.
_Avoid_: merge strategy, merge style

**Status**:
Of an item: where it stands, such as Working or In review.
_Avoid_: stage, phase, column

**In review**:
An item's status while its work waits: on an open pull request, or in a run at
a wait.
_Avoid_: pending, in progress

**Done**:
An item's status once its work has ended.
_Avoid_: closed, resolved, completed

**Lane**:
The board's row for one piece of work: an issue with its sub-issues, or an
item on its own.

**Card status**:
How pressing what a board card's line reports is.
_Avoid_: state, flag, priority

**Party**:
A person with a role in an item: who opened it, who is assigned to it, or who
reviews it.

**Usage limit**:
The cap a subscription puts on how much its agents may run in a window, such
as five hours or a week, beyond which the harness refuses sessions until
the limit lifts.
_Avoid_: rate limit, session limit, quota

**Hold**:
A condition under which Linewright starts no run for a while.
_Avoid_: quiet mode, freeze, gate

### Operation

**Layer**:
One of the ranked places a setting can be set, such as a flag or the
repository's file, each the repository's, the operator's or Linewright's
own, or, in a trial, its configuration.
_Avoid_: scope, level, tier, source, overlay, override, drop-in

**Drain**:
The ending of `serve` that begins no new work and lets the runs in flight
end.
_Avoid_: graceful shutdown, graceful stop, soft stop, warm shutdown

**Stop**:
The ending of `serve` that cuts the runs in flight short, keeping their
unfinished work.
_Avoid_: forceful stop, fast shutdown, cold shutdown, hard stop

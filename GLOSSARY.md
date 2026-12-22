# Linewright

Domain vocabulary for a software factory that turns a repository's spec and
issues into software. Both the specs in `docs/` and the code use these terms as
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
The model acting autonomously through the harness to work on code in a session.
_Avoid_: bot, assistant, model, LLM, the AI, Claude

**Worker**:
A named agent defined by a pipeline. Stages that reference the same worker
share one session within a run.

**Harness**:
The program that runs an agent in a session, providing the loop, tools, context
and permission gating around the model (such as Claude Code or Antigravity).
Refers to the agent harness, not an evaluation harness.
_Avoid_: agent runtime, runtime, scaffold, engine, CLI, binary, coding agent,
coding tool, framework, platform, assistant

**Session**:
One continuous context of agent work, either for a worker in a run or for a
scorer.
_Avoid_: conversation, task

**Transcript**:
The record of everything a session said and did.
_Avoid_: trace, session log, trajectory

**Turn**:
A single prompt sent to a session and the agent's resulting work until the
agent stops.
_Avoid_: interaction, run

**Prompt**:
A template describing a stage's work, which Linewright fills in and sends to a
session.
_Avoid_: instructions, brief

**Attachment**:
A file created by a session for Linewright to post alongside the Markdown in
that session's result.
_Avoid_: artifact, asset, media

**Environment**:
A prepared copy of the repository from which session clones start, for example
with dependencies already installed.
_Avoid_: snapshot, prebuild, prebuilt workspace, cached container, cache,
template

**Setup command**:
The command that prepares the environment, for example by installing
dependencies.
_Avoid_: setup script, install command, initialize command, init task,
on-create command, update-content command

**Maintenance command**:
The command that prepares a session's clone for its agent, for example by
starting services.
_Avoid_: maintenance script, setup script, setup steps, start command,
session-start hook, post-create command, post-start command, pre-start hook

**Session setting**:
A setting that controls the sessions of a worker or the scorer, such as the
model or timeout.

### Work

**Item**:
An issue or pull request.
_Avoid_: issuable

**Run**:
One pass of work through the pipeline from start to finish, either on a single
item or without an item.
_Avoid_: job, task, build, execution

**Pipeline**:
The definition of the events that start runs, the stages a run goes through and
the transitions between stages.
_Avoid_: workflow, factory

**Stage**:
One step in a pipeline, such as triage.
_Avoid_: phase

**Wait**:
A stage where a run pauses until a store condition is met, such as pull request
checks settling. A run at a wait holds no item.

**Settled**:
The condition of a commit's checks once every check has reported and no further
checks remain.
_Avoid_: green, done, finished

**Group**:
A stage that contains stages of its own.
_Avoid_: scope, subgraph, sub-process, task group

**Loop**:
A group whose stages a run can repeat up to a configured limit.

**Round**:
One pass through the stages of a loop.
_Avoid_: cycle, attempt

**Result**:
The structured response a session returns at the end of a stage, stating the
agent's conclusions and the outputs it requests.

**Output**:
A store write from a fixed set, such as opening a pull request, requested by an
agent in its result and performed by Linewright.
_Avoid_: action, operation, safe output

**Event**:
An occurrence in the store that can start a run, such as an issue receiving a
label.
_Avoid_: trigger

**Store**:
The system that houses a repository's issues, pull requests, branches and
checks. GitHub is the store.
_Avoid_: forge, tracker

**Task**:
A run or a single stage captured with its inputs so that it can be run again.
_Avoid_: case, test case, sample, example, problem

**Trial**:
Running a captured task against its recorded inputs in place of GitHub.
_Avoid_: replay, attempt, epoch, rollout

**Configuration**:
The modified pipeline files and session settings applied to a trial's run as a
layer above all other layers.
_Avoid_: variant, arm, candidate, setup

**Scorer**:
The agent that scores a trial's output against its task's criteria.
_Avoid_: judge, grader, evaluator, reviewer

**Score**:
A scorer's conclusion for a single trial: whether the trial's output meets the
task's criteria, and whether any session learned how the original work turned
out.
_Avoid_: judgement, grade, classification, evaluation

**Leak**:
A situation in which a trial's session discovers how the original work turned
out.
_Avoid_: contamination, cheating, reward hacking

**Benchmark**:
A named set of tasks that share a single target.
_Avoid_: suite, dataset, task set, collection

**Target**:
The unit a benchmark measures: a single agent stage, a single group, or the
whole pipeline.

**Benchmark run**:
A comparison of configurations across the tasks of a benchmark.
_Avoid_: experiment, job, eval, study

**Outcome**:
The name recording how a stage or run ended, such as `designed` for a stage or
failed for a run. A run that has not yet ended has an outcome as well.
_Avoid_: status, state, exit

**Feedback**:
A pull request review, or a comment posted on a pull request outside a review.
_Avoid_: review comments, change requests

**Merge method**:
The method used to land pull requests on a repository's default branch.
_Avoid_: merge strategy, merge style

**Status**:
Where an item currently stands, such as Working or In review.
_Avoid_: stage, phase, column

**In review**:
An item's status while its work waits on an open pull request or in a run at a
wait.
_Avoid_: pending, in progress

**Done**:
An item's status once its work has ended.
_Avoid_: closed, resolved, completed

**Lane**:
The board's row for one piece of work: an issue with its sub-issues, or an item
on its own.

**Card status**:
The urgency of the condition reported on a board card's line.
_Avoid_: state, flag, priority

**Party**:
A person involved in an item because they opened it, are assigned to it, or
review it.

**Usage limit**:
The cap a subscription places on how much its agents may run within a window
(such as five hours or a week), beyond which the harness refuses sessions until
the limit lifts.
_Avoid_: rate limit, session limit, quota

**Hold**:
A temporary condition under which Linewright starts no affected runs.
_Avoid_: quiet mode, freeze, gate

### Operation

**Layer**:
One of the ranked places where a setting can be defined, such as a command-line
flag or the repository settings file. Each layer belongs to the repository, the
operator, Linewright's defaults, or a trial's configuration.
_Avoid_: scope, level, tier, source, overlay, override, drop-in

**Drain**:
Shutting down `serve` by starting no new work and letting runs in flight end.
_Avoid_: graceful shutdown, graceful stop, soft stop, warm shutdown

**Stop**:
Shutting down `serve` by cutting runs in flight short while preserving their
unfinished work.
_Avoid_: forceful stop, fast shutdown, cold shutdown, hard stop

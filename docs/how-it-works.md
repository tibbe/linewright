# How Linewright works

Linewright works in a repository beside its people, as a GitHub user of its
own. People work with it the way they work with a teammate: through issues,
labels, comments and pull requests. The repository's pipeline decides what
starts its work and what it does.

## The pipeline

Each repository has its own steps: one wants every issue triaged, another wants
a second agent to review each change. A repository lists its steps in its
pipeline, `.linewright/pipeline.yaml` on the default branch. The pipeline says:

- **What starts a run,** under `on`: something that happens on GitHub, such as
  an issue getting a label, or a schedule.
- **The stages** that a run goes through, under `stages`. An agent stage is an
  agent working on a prompt. It ends with a result, such as `done` or
  `gave-up`. A group holds stages of its own and ends
  with one outcome, as a stage does, so that one piece of work reads as one
  stage. A loop is a group that repeats its stages, up to a number of rounds.
- **What an agent may ask Linewright to write,** under an agent stage's `can`:
  outputs such as a comment or a pull request, each with limits, such as how
  many or which labels.
- **What follows each outcome,** under each stage's `next`.

Agents judge, the pipeline decides, and Linewright writes. An agent ends its
stage with a result that says what it concluded and which writes it wants. The
pipeline limits which writes each stage may ask for, and picks the next stage.
Linewright makes every write to GitHub itself. So a pipeline does only what its
file allows, and the order of the work can change without changing an agent's
instructions.

A change to the pipeline is a pull request like any other, and Linewright uses
it once it is merged. A run keeps the files that it started with to its end.
Linewright refuses a pipeline with a mistake before any run uses it. Every
repeat has a limit, so no run goes on without end. See
[Pipeline syntax](pipeline-syntax.md).

## The starter pipeline

The pipeline in [`examples/default/`](../examples/default/) takes a merged
spec change or an issue to a pull request, and then answers each event on that
pull request until it merges. A spec change is designed into issues. An issue
is triaged, designed, and built by `implement`, which opens the pull request
and ends its run.

From then on, no run stays on the pull request. Each event on it, such as its
checks finishing, a review, a comment or a conflict with its base, starts a
short run of the single `shepherd` stage. `shepherd` runs on the `implement`
worker, so its session continues the session that wrote the change, and it knows
why the change is as it is. Its agent fixes failed checks, answers feedback and
resolves conflicts, and pushes, which brings the next event once the new
commit's checks finish. Once the checks pass and nothing blocks the merge, it
merges the pull request. Where it can't go on, it hands the pull request to a
person with the `ready-for-human` label.

A push that fails its checks starts the next run, which can push again. So the
entry for finished checks has a `limit` of 5: after 5 runs from it without a
person acting on the pull request, Linewright hands the pull request to a
person instead of starting another.

## Runs and items

A run is one pass through the pipeline, from the stage that its `on` entry names
until it ends. Most runs are about an item: an issue or a pull request.

- **One run at a time.** An item has at most one run working on it. A run
  holds its item and the pull request that it opens from its start to its end.
  When an event comes for an item that a run holds, the entry's `overlap`
  decides: the event waits for the run to end, or starts nothing. No event
  stops a working run. A run on a pull request is short: each event on the
  pull request, such as its checks finishing or a review, starts a run of its
  own once the run before has ended.
- **One waiting event per entry.** For each `on` entry and item, at most one
  event waits to start a run, whatever it waits for. A newer event for the
  same entry and item replaces it: two comments on an item that a run holds
  start one run once that run ends, for the newer comment. A waiting
  `pull_request_conflicted` or `pull_request_checks_completed` is dropped
  once its pull request's head commit changes.
- **Assignment.** Linewright assigns itself to an item for as long as a run is
  on it, beside anyone else assigned. An item assigned to Linewright has a run
  working on it.
- **Runs without an item.** A schedule, a push, a commit status, or a check
  suite or workflow run that GitHub links to no one pull request, starts a run
  that has no item, such as one that files issues for a weekly sweep.
- **A limit on work.** At most `max-runs` runs work at once.
- **A limit on cost.** With `max-daily-cost` set, no run starts once the turns
  of runs' sessions that ended during the UTC day cost that much, until the
  next day begins at 00:00 UTC. The runs that work, and the failed runs that a
  person resumes, go on. Trials and scorers of benchmark runs do not count.

## What starts a run

A run starts when something happens on GitHub that an entry of `on` names. Only
the first entry whose event and filter fit starts it.

- **Only what happens.** What already exists when Linewright first sees the
  repository starts nothing. An issue that already has a label starts a run only
  if it gets the label again. A change undone before Linewright reads it, such
  as a label added and removed, starts nothing.
- **A new entry's event.** When an entry of `on` starts using an event that no
  entry used before, only what happens from then on starts a run. While no
  entry uses `push`, `pull_request_synchronized`, `check_suite_completed`,
  `commit_status`, `workflow_run_completed` or
  `pull_request_checks_completed`, Linewright skips the GitHub
  reads that only that event needs, so a commit pushed or a workflow run
  finished before the entry starts nothing. A restart doesn't count as a new
  entry: what happens while Linewright is stopped still starts runs.
- **Linewright's own changes,** such as a label that a run adds, are events like
  any other. By default they start no run, and neither does another bot's
  change. An entry's `skip_bots` can change that.
- **CI found by polling.** While an entry uses `check_suite_completed` or
  `commit_status`, a poll reads the check suites and commit statuses of two
  sets of commits:
  - the head of every open pull request;
  - every commit pushed in the last 24 hours, if Linewright had already
    polled the repository and an entry used one of those events when it was
    pushed.

  A poll doesn't read every commit in those sets on every poll. It reads a
  commit while its CI is still running, in its first 10 minutes in those
  sets, and after a workflow run attempt on it completes, such as a re-run's.
  A check suite with no check runs, such as one that an installed app never
  fills, doesn't count as still running. It reads every other commit in those
  sets once an hour. So without webhooks, a check suite or status from a CI
  other than GitHub Actions, on a commit whose CI had finished, can take up to
  an hour to start a run.
- **Pull request checks found by polling.** While an entry uses
  `pull_request_checks_completed`, a poll reads the checks on the head of
  every open pull request, as often as the CI above, along with the checks
  its base branch requires and the workflow runs on the head. When they have
  settled with a conclusion that Linewright hasn't reported for that commit,
  the event fires. For a failure, Linewright reads the logs of the failed
  jobs once, to give each failed check its log excerpt. Checks that had
  already settled when the entry started using the event start nothing.
- **CI found by webhook.** With webhooks, a check suite, commit status or
  workflow run delivery starts its run from what the delivery says, on any
  commit, without reading that check suite, status or run from GitHub. Like
  every CI delivery, a check run delivery has Linewright read at once whether
  the checks on its commit have settled, but its payload starts no run itself.
  These CI deliveries start nothing from their payload either:
  - a change that Linewright has already seen, by a poll or by another
    delivery;
  - a check suite's completion, when a later completion of the same check
    suite has already arrived;
  - a commit status, when a later status of the same name on the same commit
    has already arrived;
  - a delivery that arrives more than 24 hours after its change;
  - a delivery that arrives before Linewright's first poll.
- **Pull request checks found by webhook.** While an entry uses
  `pull_request_checks_completed`, a CI delivery of any kind, check runs
  included, for the head commit of an open pull request has Linewright read
  that commit's checks at once, as a poll would, so the event fires within
  seconds of the checks settling. A delivery for a commit that is no open
  pull request's head, as Linewright last read the heads, reads nothing
  more.
- **Pushes found by webhook.** With webhooks, a push delivery starts its
  `push` run with the paths that one comparison of the branch's heads before
  and after the push gives, so a force push has the paths that GitHub's
  comparison shows rather than those of the commits it lists. A push seen by
  both a poll and a delivery starts one run, whichever came first. As with CI,
  a push delivered more than 24 hours late or before Linewright's first poll
  starts nothing. A push to the default branch also has Linewright read every
  open pull request, which can come to conflict. A delivery of a push to a tag,
  or of a branch's deletion, starts nothing.
- **A blocked issue.** No run starts on an issue while an open issue blocks it.
  The event waits, and starts the run once the last blocking issue is closed.
- **The required label.** If `require-label` is set, an event starts a run on an
  item only while the item has that label.

## Agents and their sessions

A worker is an agent as the pipeline configures it, under `workers`. An agent
stage runs in a session of its worker, on the harness its `model` names:
Claude Code for `claude/`, or Google Antigravity's `agy` for `antigravity/`. A
worker has one session per run, so a later stage of the same worker goes on in
it, with what the earlier stage learned.

A worker also keeps its context across the runs on an item. A new run's
session of a worker continues from a copy of the worker's latest session among
the earlier runs that held the item, even one that failed in the middle of a
turn. For example, when a review of a pull request starts a run, the
`implement` session of that run knows why the session that opened the pull
request wrote the change as it did. The earlier session's record stays as it
ended, and the new session is a session of its own: it gets the full
`session-timeout`, and its cost and transcript cover only its own turns. Each
harness copies a session with its program's own fork of a conversation, so
the copy carries the prompts, the agent's messages and the tool calls with
their results. On Antigravity, Linewright forks the conversation through
`agy acp`.

A session starts fresh instead, with none of that context, when the worker has
no earlier session on the item, when the earlier session ran on another
harness, when it last worked more than 14 days ago, or when the harness cannot
continue it. Linewright records which run's session each session continues, or
why it started fresh, and the session's transcript begins with it: "Continued
from run ID" or "Started fresh: REASON", in `lw logs` and on the **Run** page.

A session works in its own clone of the repository, with the run's branch
checked out. On Claude Code, it ignores the Claude Code setup of the user that
Linewright runs as: its settings, skills, plugins, MCP servers, `CLAUDE.md` and
claude.ai connectors, and any `CLAUDE.md` above the clone. It reads what Claude
Code reads from the repository itself, such as `AGENTS.md`, `CLAUDE.md` and
`.claude/`. So the repository decides what a session knows. Auto-memory is
always off. On Antigravity, a session runs `agy` headless with every tool call
approved and never waits for a person to review a plan; it signs in as
[Run sessions on Google Antigravity](running.md#run-sessions-on-google-antigravity)
describes.

A session gets only the environment variables that it needs: a shell's basic
ones, its harness's own, and those that the
[session settings](settings.md#session-settings) let through.

A session's cost is its time, its tokens for each model and what those tokens
cost in US dollars. On Claude Code, the dollar cost is Claude Code's own
estimate. Where the harness counts a model's tokens but gives no dollar cost,
as Antigravity never does, Linewright estimates it from a pricing catalog built
into Linewright, at each vendor's standard API rates. A model missing from the
catalog has no dollar cost. Either estimate can differ from what you pay, such
as under a subscription.

## The environment

Linewright can install the project's dependencies once, in the environment,
instead of in every session. Each run's clone starts as a copy of it. The setup
command builds the environment from the default branch. The maintenance command
runs in each new clone and brings it up to date with the run's branch, such as
by installing dependencies that the branch changed.

Linewright builds the environment again when its setup changes or it grows old.
A failed build never replaces a good one, so sessions keep starting from the
last good environment.

## When a run fails

A run fails when it cannot go on: a session times out or ends without a usable
result, its harness's program is not on `serve`'s `PATH`, a loop runs out of
rounds, or an output fails. A failed output does not stop the outputs that do
not depend on it: the run fails after Linewright has tried every output that it
could make. Linewright then comments on the item and labels it
`ready-for-human`.

A failed run is not lost. Linewright keeps its clone, with the work that was not
pushed, its agents' sessions and the stages that it went through. Once someone
has fixed the cause, resuming the run restarts it at the failed stage, without
the stages before it.

## Benchmarks

A change to a prompt or a model can make the work better on one item and worse
on another. A benchmark tries the change on past work before it reaches new
work.

- **A task** is a past run, saved to try changes on. It holds the items, the
  event that started the run, the repository as it was, and criteria for a good
  result. A benchmark holds tasks of one agent stage, of one group, or of the
  whole pipeline. A trial of a group enters it where the run did, and ends
  when the group ends.
- **A task's sessions** give each worker the context its session had. For a
  worker of the task's stage or group, a task holds the worker's session as it
  stood when the run came to that stage or group. For a worker whose session
  started later in the run, or anywhere in a run captured whole, and continued
  a session of an earlier run, the task holds that earlier session. A trial
  goes on in a copy of each, however old it is.
- **A trial** runs a task again, apart from GitHub: no check runs, and nobody
  reviews. A pull request shows the checks that were on its head when the task
  was saved, until a stage of the trial pushes to its branch. A trial runs on
  Linewright's files as they were on the default branch when the benchmark run
  launched, except where its configuration replaces them, and not on those the
  task saved. Its environment is built from the head of the task's default
  branch, with the `setup` of those files and not the task's.
- **A scorer** is an agent in its own session. It scores what a trial made
  against the task's criteria. It also looks for a leak: a session that learned
  how the work turned out, such as from the merged pull request. Its settings
  are the operator's `scorer` mapping over the repository's settings from the
  files the benchmark run launched with.
- **A configuration** is the change to try. It replaces the repository's
  pipeline file, prompts, result schemas, `model`, `effort` or
  `session-timeout`.
- **A benchmark run** runs every task of a benchmark under several
  configurations, one of them `as-is`, which changes nothing. It compares how
  many of each configuration's trials pass, and their cost and time.

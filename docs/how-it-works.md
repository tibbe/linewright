# How Linewright works

Linewright works alongside your team under its own GitHub account through
issues, labels, comments, and pull requests. The repository's pipeline defines
what triggers Linewright and which steps it takes.

## The pipeline

A repository defines its workflow in `.linewright/pipeline.yaml` on the default
branch:

- **Triggers (`on`).** GitHub events or cron schedules that start a run.
- **Stages (`stages`).** Agent stages (prompt + result schema), groups of child
  stages, and bounded loops.
- **Allowed writes (`can`).** The GitHub writes each agent stage may request,
  with limits on quantity, targets, and labels.
- **Transitions (`next`).** Which stage runs next for each outcome.

**Agents judge, the pipeline decides, Linewright writes.** An agent ends its
stage with a structured result stating its outcome and requested writes. The
pipeline validates which writes are allowed and picks the next stage, and
Linewright performs every GitHub write itself. This keeps policy outside the
agent and lets you reorder stages without rewriting prompts.

Pipeline updates land through normal pull requests and take effect for new runs
immediately; active runs finish with the files they started with. Invalid
pipelines are rejected before any run uses them. See
[Pipeline syntax](pipeline-syntax.md).

## The starter pipeline

The starter pipeline in [`examples/default/`](../examples/default/) turns a
merged spec change into issues, and turns an issue into a pull request through
triage, design, and `implement`, then ends the run.

After the pull request opens, no run stays open on it. Each pull request
event—finished checks, a review, a comment, or a conflict—starts a short
`shepherd` run that reuses the `implement` worker's session so it remembers why
the code was written that way. `shepherd` fixes checks, responds to feedback,
resolves conflicts, and merges once checks pass and nothing blocks merge. To
prevent endless CI-fix loops, `pull_request_checks_completed` sets `limit: 5`,
handing off to a person (`ready-for-human`) after five check-triggered runs
without human activity.

## Runs and items

A run is one pass through the pipeline from a matching `on` entry to completion.
Most runs target an issue or pull request; schedules, pushes, commit statuses,
and unlinked CI events start itemless runs.

- **One run per item.** A run owns its item (and any pull request it opens)
  until it ends. Events never interrupt an active run; the matching `on`
  entry's `overlap` setting queues or drops them.
- **One waiting event per entry.** At most one event waits per `on` entry and
  item; a newer event replaces the waiting one. Stale conflict or check events
  are dropped if the pull request's head commit changes.
- **Assignment.** Linewright assigns itself to an item while a run is active.
- **Budgets.** At most `max-runs` runs execute concurrently. When
  `max-daily-cost` is set, new runs pause once completed turns for the UTC day
  reach the limit and resume at 00:00 UTC (active and manually resumed runs
  continue; benchmarks do not count).

## What starts a run

When a GitHub event matches `on`, only the first matching entry starts a run.

- **New events only.** Pre-existing repository state starts nothing, and adding
  a new event type to `on` only fires for events that occur afterward. Restarts
  still pick up events that happened while Linewright was stopped.
- **Bots and self.** Events from bots and Linewright itself are ignored by
  default unless `skip_bots` overrides this.
- **Polling and webhooks.** Linewright polls GitHub on `poll-interval` (and
  skips CI/push reads when no `on` entry uses them). Enabling webhooks delivers
  events—including pushes, reviews, and settled PR checks—within seconds while
  keeping polling as a fallback.
- **Blocked items and `require-label`.** Events on blocked issues wait until
  every open blocking issue closes. If `require-label` is set, events only
  start runs on items carrying that label.

## Agents and their sessions

Each agent stage runs in a session of its `worker` using the harness named by
`model` (`claude/`, `antigravity/`, or `codex/`). A worker shares one session
across stages within a run, and new runs on the same item fork a copy of that
worker's most recent session on the item—keeping prior reasoning while giving
each run its own timeout, cost, and transcript. A session starts fresh if there
is no prior session on the item, the harness changed, the prior session is older
than 14 days, or the harness cannot fork it.

Each session runs in its own repository clone with only the environment
variables it needs ([session settings](settings.md#session-settings)). Claude
Code sessions ignore the host user's personal settings and read only repository
configuration; Antigravity and Codex run headless with tool approvals handled
automatically ([Antigravity](running.md#run-sessions-on-google-antigravity),
[Codex](running.md#run-sessions-on-openai-codex)).

Sessions record duration, token counts, and estimated USD cost (from Claude
Code directly, or from Linewright's built-in pricing catalog for harnesses that
report tokens only).

## The environment

With `setup.command` configured, Linewright installs dependencies once on the
default branch and copies that environment for each run's clone, then runs
`maintenance` to update the clone for its branch. Linewright rebuilds the
environment when its configuration changes or exceeds `setup.max-age`; failed
builds never replace the last working environment.

## When a run fails

A run fails when a session times out, produces no usable result, cannot find
its harness, exhausts a loop, or fails an output (independent outputs are still
attempted first). Linewright comments on the item and adds `ready-for-human`.

Failed runs keep their clone, unpushed commits, sessions, and completed stages.
After fixing the cause, resuming restarts from the failed stage without
repeating earlier work.

## Benchmarks

Benchmarks test prompt, model, or pipeline changes against captured past runs
before rollout:

- **Task:** A saved snapshot of a past run (items, event, repo state, and pass
  criteria) targeting a stage, a group, or the whole pipeline.
- **Task sessions:** Saved worker sessions at the entry point so trials start
  with the original context regardless of age.
- **Trial:** An offline replay isolated from GitHub using the default branch's
  current `.linewright/` files plus any configuration overrides.
- **Scorer:** A separate agent session that grades a trial against the task's
  criteria and checks for leaks (signs the trial saw the real outcome).
- **Configuration:** A set of file or session-setting overrides tested against
  `as-is`.
- **Benchmark run:** Runs every task across configurations and compares pass
  rates, cost, and duration.

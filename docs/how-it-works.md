# How Linewright works

Linewright works alongside your team under its own GitHub account. You interact
with it the same way you work with a teammate: through issues, labels,
comments, and pull requests. The repository's pipeline defines what triggers
Linewright and what steps it takes.

## The pipeline

Each repository can define its own workflow—one might triage every issue, while
another runs a second agent to review each change. A repository defines its
workflow in `.linewright/pipeline.yaml` on the default branch. The pipeline
specifies:

- **Triggers (`on`).** GitHub events or cron schedules that start a run, such
  as labeling an issue.
- **Stages (`stages`).** The steps a run executes. An agent stage runs an agent
  on a prompt and ends with a result, such as `done` or `gave-up`. A group
  contains child stages and ends with a single outcome, so multi-step work
  reads as one stage. A loop is a group that repeats its stages up to a fixed
  number of rounds.
- **Allowed writes (`can`).** The GitHub outputs an agent stage may request,
  such as posting a comment or opening a pull request, along with limits on
  quantity or allowed labels.
- **Transitions (`next`).** Which stage runs next for each outcome.

Agents judge, the pipeline decides, and Linewright writes. An agent ends its
stage with a structured result stating its outcome and any requested writes.
The pipeline enforces which writes each stage may request and chooses the next
stage. Linewright performs every GitHub write itself. This separation ensures
that a pipeline only performs actions allowed by its configuration, and lets
you reorder stages without rewriting agent prompts.

You update the pipeline through a normal pull request, and Linewright adopts
the change as soon as it merges. Each run keeps the pipeline files it started
with until it finishes. Linewright rejects invalid pipelines before any run
uses them. Every loop has a round limit, so no run can repeat forever. See
[Pipeline syntax](pipeline-syntax.md).

## The starter pipeline

The starter pipeline in [`examples/default/`](../examples/default/) turns a
merged spec change or an issue into a pull request, then handles every event on
that pull request until it merges. A spec change is designed into issues. An
issue is triaged, designed, and built by `implement`, which opens the pull
request and ends its run.

After that, no run stays open on the pull request. Each event on the pull
request—such as finished checks, a review, a comment, or a merge conflict—starts
a short run of the `shepherd` stage. Because `shepherd` uses the `implement`
worker, its session continues from the session that wrote the code and retains
its context. The agent fixes failed checks, responds to feedback, resolves
conflicts, and pushes commits, which triggers the next event once the new
commit's checks finish. When checks pass and nothing blocks the merge,
`shepherd` merges the pull request. If the agent cannot proceed, it adds the
`ready-for-human` label to hand the pull request to a person.

A push that fails checks starts another run, which could push again. To prevent
an endless cycle, the `pull_request_checks_completed` rule sets `limit: 5`.
After 5 check-triggered runs without human activity on the pull request,
Linewright hands the pull request to a person instead of starting another run.

## Runs and items

A run is one pass through the pipeline, from the stage specified by its `on`
entry until completion. Most runs target an item: an issue or a pull request.

- **One run at a time.** At most one run works on an item at a time. A run owns
  its triggering item—and any pull request it opens—until the run ends. When
  another event arrives for an item with an active run, the matching `on`
  entry's `overlap` setting decides whether to queue the event or drop it. No
  event interrupts an active run. Pull request runs are short: each event on a
  pull request starts its own run once the previous run ends.
- **One waiting event per entry.** For each `on` entry and item, at most one
  event can wait to start a run, regardless of the hold reason. A newer event
  for the same entry and item replaces the waiting one: two comments posted
  during an active run start a single run for the newer comment once the active
  run finishes. Linewright drops a waiting `pull_request_conflicted` or
  `pull_request_checks_completed` event if the pull request's head commit
  changes.
- **Assignment.** Linewright assigns itself to an item while a run is active on
  it, alongside any existing assignees. An item assigned to Linewright has an
  active run.
- **Runs without an item.** A schedule, push, commit status, or a check suite
  or workflow run not linked to a single pull request starts an itemless run,
  such as a weekly sweep that files new issues.
- **Concurrency limit.** At most `max-runs` runs execute at once.
- **Daily cost limit.** When `max-daily-cost` is set, Linewright stops starting
  new runs once completed session turns for the current UTC day reach that
  limit. New runs resume at 00:00 UTC. Active runs and manually resumed failed
  runs continue normally, and benchmark trials and scorers do not count toward
  the limit.

## What starts a run

A run starts when a GitHub event matches an entry under `on`. Only the first
entry whose event and filter match starts a run.

- **Only new events.** State that already exists when Linewright first reads
  the repository starts nothing. An issue that already has a label triggers a
  run only if the label is added again. A change undone before Linewright reads
  it, such as adding and immediately removing a label, starts nothing.
- **Newly added event types.** When an `on` entry starts using an event type
  that no entry used before, only events occurring afterward start runs. While
  no entry uses `push`, `pull_request_synchronized`, `check_suite_completed`,
  `commit_status`, `workflow_run_completed`, or
  `pull_request_checks_completed`, Linewright skips the GitHub reads needed
  only for those events. As a result, commits pushed or workflow runs finished
  before the entry was added start nothing. A restart does not count as a new
  entry: events that happen while Linewright is stopped still start runs.
- **Bot and self events.** Linewright's own changes (such as adding a label)
  are events like any other. By default, events from Linewright or other bots
  do not start runs; an entry's `skip_bots` filter can override this behavior.
- **CI found by polling.** While an entry uses `check_suite_completed` or
  `commit_status`, each poll reads check suites and commit statuses for two
  sets of commits:
  - the head commit of every open pull request;
  - every commit pushed in the last 24 hours, provided Linewright had already
    polled the repository and an entry used one of those events when the commit
    was pushed.

  Linewright does not re-read every commit in those sets on every poll. It
  reads a commit while its CI is still running, during its first 10 minutes in
  those sets, and after a workflow run attempt on it finishes (such as a
  re-run). A check suite with no check runs—such as one from an installed app
  that never reports checks—does not count as running. Linewright reads all
  other commits in those sets once an hour. Without webhooks, a check suite or
  status from a non-Actions CI system on a commit whose CI already finished can
  take up to an hour to start a run.
- **Pull request checks found by polling.** While an entry uses
  `pull_request_checks_completed`, polling reads the checks on each open pull
  request's head commit at the same cadence as above, along with the base
  branch's required checks and workflow runs on that head. When checks settle
  with a conclusion Linewright has not yet reported for that commit, the event
  fires. On failure, Linewright fetches each failed job's log once to attach a
  log excerpt. Checks that had already settled before the entry started using
  this event start nothing.
- **CI found by webhook.** With webhooks enabled, a check suite, commit status,
  or workflow run delivery starts its run directly from the webhook payload on
  any commit without extra GitHub reads. A check run delivery does not start a
  run on its own, but—like every CI delivery—it prompts Linewright to check
  immediately whether the commit's checks have settled. Linewright also ignores
  CI deliveries in these cases:
  - Linewright already saw the change via polling or another delivery;
  - a later completion of the same check suite has already arrived;
  - a later status with the same context name on the same commit has already
    arrived;
  - the delivery arrived more than 24 hours after the change;
  - the delivery arrived before Linewright's first poll.
- **Pull request checks found by webhook.** While an entry uses
  `pull_request_checks_completed`, any CI delivery (including check runs) for
  the head commit of an open pull request prompts Linewright to read that
  commit's checks immediately, so the event fires within seconds of checks
  settling. A delivery for a commit that is not an open pull request's head
  (as last read by Linewright) triggers no extra reads.
- **Pushes found by webhook.** With webhooks enabled, a push delivery starts
  its `push` run using the changed file paths from GitHub's before-and-after
  branch comparison, so force pushes reflect the net diff rather than
  individual listed commits. A push seen by both polling and a webhook starts
  only one run, whichever arrives first. As with CI, a push delivered more than
  24 hours late or before Linewright's first poll starts nothing. A push to the
  default branch also prompts Linewright to re-read every open pull request in
  case any now conflict. Tag pushes and branch deletions start nothing.
- **Blocked issues.** No run starts on an issue while an open issue blocks it.
  The event waits and starts the run once the last blocking issue closes.
- **Required label.** If `require-label` is set, an event starts a run on an
  item only while the item has that label.

## Agents and their sessions

A worker is an agent configuration defined under `workers`. Each agent stage
runs in a session of its worker using the harness specified by its `model`:
Claude Code for `claude/`, Google Antigravity's `agy` for `antigravity/`, or
OpenAI Codex for `codex/`. A
worker has one session per run, so later stages using the same worker continue
in that session with everything the earlier stages learned.

A worker also retains context across runs on the same item. A new run's session
continues from a copy of that worker's most recent session on the item—even if
that earlier session failed mid-turn. For example, when a pull request review
starts a run, the `implement` session remembers why the earlier session wrote
the code the way it did. The earlier session record remains unchanged, and the
new session is independent: it gets a full `session-timeout`, and its cost and
transcript cover only its own turns. Each harness copies a session using its
native conversation-forking feature, preserving prompts, agent messages, and
tool calls with their results. On Antigravity, Linewright forks the
conversation through `agy acp`. Linewright cannot yet copy a Codex session, so
a Codex session continues no earlier run's session and starts fresh.

A session starts fresh instead—with no prior context—when the worker has no
earlier session on the item, when the earlier session used a different harness,
when it last worked more than 14 days ago, or when the harness cannot fork it.
Linewright records which earlier run a session continued from (or why it
started fresh) and prints `"Continued from run ID"` or
`"Started fresh: REASON"` at the top of the transcript in `lw logs` and on the
**Run** page.

Each session works in its own clone of the repository with the run's branch
checked out. On Claude Code, a session ignores the host user's personal Claude
Code configuration—settings, skills, plugins, MCP servers, user `CLAUDE.md`,
claude.ai connectors, and any `CLAUDE.md` above the clone—and reads only what
lives in the repository itself (such as `AGENTS.md`, `CLAUDE.md`, and
`.claude/`). Auto-memory is always off. On Antigravity, a session runs `agy`
headless with all tool calls approved and never pauses for plan review; see
[Run sessions on Google Antigravity](running.md#run-sessions-on-google-antigravity)
for authentication details. On Codex, each turn runs `codex app-server` with
every approval accepted, no sandbox, and its questions for a person declined;
see [Run sessions on OpenAI Codex](running.md#run-sessions-on-openai-codex).

A session receives only the environment variables it needs: basic shell
variables, its own harness variables, and any variables allowed by
[session settings](settings.md#session-settings).

A session's cost tracks duration, per-model token counts, and estimated US
dollar cost. On Claude Code, the dollar amount comes from Claude Code's own
estimate. When a harness reports token counts without dollar costs (as
Antigravity does), Linewright estimates the cost from its built-in pricing
catalog using standard API rates. Models absent from the catalog record no
dollar cost. Linewright does not yet record a Codex session's tokens or cost.
These estimates may differ from your actual billing, such as under a
subscription plan.

## The environment

Linewright can install project dependencies once in a shared environment
instead of repeating the install in every session. Each run's clone starts as a
copy of that environment. The setup command builds the environment from the
default branch, and the maintenance command updates each new clone for its
checked-out branch (for example, installing branch-specific dependencies).

Linewright rebuilds the environment when its setup configuration changes or
exceeds `setup.max-age`. A failed build never replaces a working environment,
so sessions continue starting from the last good build.

## When a run fails

A run fails when it cannot continue: a session times out or ends without a
usable result, its harness executable is missing from `lw serve`'s `PATH`, a
loop runs out of rounds, or an output fails. A failed output does not block
independent outputs: the run fails after Linewright attempts every output that
does not depend on the failed one. Linewright then comments on the item and
adds the `ready-for-human` label.

A failed run is not lost. Linewright preserves its clone (including unpushed
commits), its agent sessions, and its completed stages. Once you fix the
underlying cause, resuming the run restarts it from the failed stage without
re-running earlier stages.

## Benchmarks

A prompt or model change can improve results on one item while regressing on
another. Benchmarks let you test changes against past work before rolling them
out.

- **Task.** A saved snapshot of a past run, containing the items, the
  triggering event, the repository state, and pass criteria. A benchmark groups
  tasks targeting one agent stage, one stage group, or the whole pipeline. A
  trial of a group enters where the original run entered and ends when the
  group exits.
- **Task sessions.** Saved session state giving each worker its original
  context. For a worker in the task's target stage or group, the task stores
  the worker's session as it stood when the run reached that stage or group.
  For a worker whose session started later in the run (or anywhere in a
  whole-pipeline task) and continued an earlier run's session, the task stores
  that earlier session. A trial forks each saved session regardless of its age.
- **Trial.** A replay of a task isolated from GitHub: no CI checks run and no
  one reviews pull requests. A pull request keeps the checks recorded when the
  task was saved until a stage in the trial pushes to its branch. A trial uses
  the `.linewright/` files from the default branch at benchmark launch time
  (with any configuration overrides applied), rather than the files saved with
  the task. Its environment is built from the task's default branch head using
  the launch-time `setup` command.
- **Scorer.** An agent in its own session that grades a trial's output against
  the task's criteria. It also checks for leaks—signs that the trial learned
  the real outcome, such as from a merged pull request. A scorer uses the
  operator's `scorer` settings layered over the repository settings from
  benchmark launch time.
- **Configuration.** A candidate change to test, overriding the repository's
  pipeline file, prompts, result schemas, `model`, `effort`, or
  `session-timeout`.
- **Benchmark run.** Executes every task in a benchmark across multiple
  configurations, including `as-is` (no overrides), and compares pass rates,
  cost, and duration.

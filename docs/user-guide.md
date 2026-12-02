# Working with Linewright

Linewright works in the repository beside you, as a GitHub user of its own.
You work with it the way you work with a teammate: through issues, labels,
comments and pull requests. What starts its work and what it does is the
repository's pipeline, and you start and stop that work on GitHub.

This guide is for everyone who files, decides or reviews work: engineering,
sales, customer success. The [specs](specs/product.md) say exactly what
Linewright does; this guide says what you do.

## The pipeline

The pipeline is `.linewright/pipeline.yaml` on the repository's default
branch, with the prompts and result schemas that it names. It says three
things:

- **What starts a run**, under `on`: an event on GitHub, such as an issue
  getting a label, or a schedule.
- **The stages** that a run goes through, under `stages`. An agent stage is
  an agent's work on a prompt, which ends with a result, such as `done` or
  `gave-up`. A wait pauses the run until the checks of its pull request
  finish, or until GitHub allows its merge. A loop repeats its own stages, up
  to a number of rounds.
- **What an agent can have written**, under an agent stage's `can`: the
  outputs that its agent may ask for in its result, such as a comment or a
  pull request, each with its settings, such as how many or which labels.
  Linewright makes the writes that the result asks for.
- **What follows each outcome**, under each stage's `next`: the stage that
  comes next.

Which labels start what, what each agent is asked and whether a pull request is
merged are the pipeline's, and differ from one repository to the next. A change
to the pipeline is a pull request like any other, and Linewright uses it once it
is merged. A run keeps the files that it started with to its end.

[`examples/default/`](../examples/default/) is a pipeline to start from, with
the skills its prompts call:

- An issue labeled `needs-triage` is triaged. Triage asks the people it
  mentions for what is missing (`needs-info`), hands the issue to a person
  (`ready-for-human`), or readies it and goes on to design it.
- A reply to a `needs-info` issue triages it again.
- An issue labeled `ready-for-agent`, or one with that label that you assign
  to Linewright, is designed: built as one piece, or cut into issues that are
  each worked the same way. An issue that also has `linewright:designed` is
  built without designing it again.
- A merged pull request that changes `docs/specs/` or `GLOSSARY.md` is
  designed. The design files an issue titled "Spec change: TITLE", built as
  one piece or cut into issues that bring the code in step with it.
- The work becomes a draft pull request. When its checks fail, an agent fixes
  them, at most two times before the run fails. Once they pass, an agent
  marks the pull request ready for review, and merges it once GitHub allows
  the merge, after it rebases the branch where it is behind the default
  branch.
- A review or a comment on the pull request, or a conflict with its base
  branch, has an agent address it, and the checks are waited for again. A
  review or a comment cancels the run that holds the pull request.
- The entries name Linewright's account `linewright-bot`, as the author of
  its pull requests and as an assignee: put its login in its place.
- Where an agent gives up or is blocked, it says why in a comment, and the
  item is labeled `ready-for-human`. So is a pull request whose checks still
  fail after the fixes, or after its branch was brought up to date.

`lw validate` checks the pipeline in `.linewright/` as `serve` would, without
`serve` or the network. Run it before you merge a change to it, or in the
repository's CI: it prints each problem with its file and fails if it finds
any.

## What starts a run

A run starts when something happens on GitHub that an entry of the pipeline's
`on` names, such as `issue_labeled` with a `filter` of the label
`ready-for-agent`. The first entry whose event and filter fit starts the run,
and no other.

```yaml
on:
  - event: issue_labeled
    filter:
      labels: { in: [ready-for-agent], not_in: ["linewright:designed"] }
    then: design
```

- **Only what happens.** What is already there when Linewright first sees the
  repository starts nothing: an issue that already has a label starts a run only
  when it gets the label again. A label added and removed before Linewright
  reads the issue starts nothing.
- **A filter.** Each key of an entry's `filter` is a list, which fits where one
  of its values does, or a mapping of `in` and `not_in`, where `not_in` fits
  where none does. On `issue_labeled`, `in` is the label added and `not_in` the
  issue's labels. `states: [open]` leaves out closed items, which start runs
  like open ones otherwise.
- **Bots and Linewright's own changes.** A change that Linewright makes, such
  as a label that a run adds, is an event like any other. `skip_bots` says
  whose events an entry takes: `all`, the default, none of a bot's or
  Linewright's, `self` none of Linewright's, and `none` every one. An issue
  that a run files, with its labels, starts runs only where `skip_bots` is
  `none`.
- **The required label.** Where whoever runs Linewright set `require-label`, an
  event starts a run on an item only while the item has that label. A run that
  started goes on without it, and a run without an item starts either way.
- **A blocked issue.** No run starts on an issue while an open issue blocks
  it. The event waits, and starts the run once the last blocking issue is
  closed.
- **One run at a time.** An issue or a pull request has at most one run in
  flight. A run holds its item and the pull request it opens. An event on an
  item that a run holds does what its entry's `overlap` says: with `queue`, the
  default, it waits until that run ends; with `skip` it starts nothing; with
  `cancel` it cancels that run, as you would by stopping it, and starts its own
  once that run has ended. A review whose entry cancels, on a pull request whose
  checks are being waited for, starts the stage for feedback at once.
- **Runs without an item.** `cron_fired`, or a workflow run completing that
  GitHub links to no one pull request, starts a run that has no item, such as
  one that files issues for a weekly sweep. Its entry's `overlap` says what a
  time or a workflow run does while the entry's last run is in flight.

## Assignment

Linewright assigns itself to an item for as long as a run holds it, beside
anyone else assigned. An item assigned to Linewright is one it is working on,
or whose run waits, such as for checks.

Assigning anyone to an issue is an event, `issue_assigned`, which starts a run
where the pipeline has an entry for it.

## Stopping a run

Stop a run on GitHub, in one of these ways:

- close the run's item;
- merge or close the run's pull request;
- unassign Linewright from the run's item or from its pull request.

Linewright cancels the run. Where it was making the outputs of a result, such
as pushing and opening a pull request, it makes the rest of them first, and
writes nothing more after them.

## When a run fails

A run fails when it cannot go on: an agent's session times out or ends without a
result Linewright can use, a wait passes its deadline, a loop runs out of
rounds, or an output fails. A failed output stops no other: the run fails once
the result's outputs are made, naming each output that failed. Linewright then
comments on the item, "The run failed:" and why, with the end of the session's
log where there is one, and labels the item `ready-for-human`.

A failed run is not lost: Linewright keeps its clone, with the work that was
not pushed, its agents' sessions and the stages that it went through. Once
you have fixed what failed, such as a permission of Linewright's token or a
check that hangs, do one of these:

- **Resume it**, with "Resume" on its Run screen, or `lw resume ID`. It is
  the same run: it starts again at the stage where it failed, without
  repeating the stages before it. An agent goes on in its session with its
  full timeout again, a wait gets its full deadline, and where the run failed
  at its outputs, Linewright makes again those that failed and those that
  depended on them, and no other.
- **Discard it**, with "Discard" on its Run screen, or `lw discard ID`.
  Linewright removes its clone and its unpushed work, and it can no longer
  be resumed. Closing its item discards it too.
- **Start over.** An event can still start a new run on the item, such as
  labeling it again. While the new run holds the item, the failed one cannot
  be resumed.

Linewright removes `ready-for-human` from an item when a run starts on it,
or is resumed on it.

## Following the work

### Board

Board, the web UI's first screen, shows each item that a run has held, that a
run filed, or on which an event waits to start a run. Each has a card in the
column of its status, the first of these that fits it, in this order: Done,
Working, Needs a person, In review, Ready. The columns are:

- **Needs a person**: the item has the `ready-for-human` label, or its last
  run failed. The screen's title counts these cards.
- **Ready**: an event waits to start a run on it, such as while an open
  issue blocks it, a hold is in force, or the working runs are at
  `max-runs`.
- **Working**: a run is working on it. The card says the stage that the run
  is at and for how long, such as "implement · 12m".
- **In review**: it is an open pull request, an open pull request closes it,
  or its run waits.
- **Done**: it is closed or merged.

An issue whose sub-issues have cards heads a lane of them, with how many of
its sub-issues are closed. Filter the board by a person to see the work they
opened, are assigned to or review.

Item, reached from a card's title, shows where one item stands, what
Linewright waits for before it acts on it next, the items it relates to and
its runs. `lw explain N` says the same on the command line, with the failed
run that `lw resume` can resume.

### Runs

Runs lists every run, newest first, and keeps those that held an item, went
through a stage or started since a time. Run shows one: why it failed, if it
did, and its stages, a row each time the run came to an agent stage or a wait,
so a stage that a loop repeated has a row for each round, with each stage's
outcome and the issues and pull requests that its outputs made. Under them are
the agents' transcripts, which follow a run in flight. From Run, a person who
may act resumes or discards a failed run, or captures a run as a task of a
benchmark.

## Reviewing Linewright's pull requests

Review its pull requests as you would anyone's, by commenting or reviewing.
What follows your feedback is the pipeline's: in the pipeline to start from,
your feedback starts a rework, whose agent makes the change, replies in your
threads and asks you to review again. You can push commits to its branch; a
push from Linewright never removes them.

Merge the pull request with whichever method you like, or close it to stop
its run. Where the pipeline merges pull requests itself, Linewright's account
must not be able to bypass the default branch's rules, so that the reviews
that they require still hold.

## Following Linewright in a browser

`serve` serves a web UI at the URL whoever runs Linewright set for it, its
public URL: an `https://` URL, served by a reverse proxy in front of
Linewright, such as Caddy, nginx or Nginx Proxy Manager. Open the address
they give you.

A UI reached only over a [Tailscale](https://tailscale.com) network has the
host's `*.ts.net` name, with a trusted certificate through
[Tailscale Serve](https://tailscale.com/kb/1312/serve): open it from a machine
on the tailnet. Claude Code on such a machine can reach its MCP server too, but
claude.ai cannot.

## Recurring work

For engineering. An entry of `on` can name `cron_fired`, with a `schedule`
whose `cron` is a cron expression in UTC, or `workflow_run_completed`,
filtered by `workflows`, `branches` and `conclusions`. A run of a schedule has
no item: it can file issues, which are worked like any others. For example,
this entry has an agent look every Monday for bugs fixed without a regression
test:

```yaml
on:
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: missing-regression-tests
```

A time of a schedule that passed while Linewright was not running starts one
run when it runs again. See [Pipeline](specs/pipeline.md) and
[Store](specs/store.md) for every event, filter key, output and wait a
pipeline can use.

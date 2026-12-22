# Linewright product spec

Linewright is a spec-driven software factory: a server that watches a GitHub
repository and runs agents to turn spec changes and issues into pull requests.

## Vision

People write the specification and file bugs, and a software factory produces
the finished software. Agents plan, implement, review and verify each other's
work, with enough automation that their changes need little or no human review.
Most pull requests merge on their own, and people review only critical changes.

## Problem Statement

I keep my software's specification as Markdown in its repository, and agents
build from it. Reviewing their changes is the slow part: every change arrives
as a pull request for me to read, understand and correct, which takes most of
my time. Review would be fast if changes arrived already reviewed, tested and
fixed, yet reaching that quality takes more agent sessions than one person can
drive by hand.

Driving sessions by hand takes time too. Every step between a spec change and a
pull request is a session I have to start, wait for and relay, so work stalls
whenever I am away from the keyboard. Reported issues stall the same way until
someone reads, classifies, reproduces and scopes each one for an agent. And no
single sequence of steps fits every project, or even my own project as I learn
what works.

## Solution

Linewright polls a GitHub repository, optionally receives its webhooks, and
runs the pipeline of agent sessions defined in that repository.

- **Specs and issues in, pull requests out.** An event in the repository starts
  a pipeline run. Examples include a merged spec change, a label on an issue
  and a scheduled time. From there, Linewright runs the pipeline on its own and
  comments on the item if the run fails.
- **Repository-defined pipeline.** One file in the repository defines the
  events that start work, the stages a run goes through and the transitions
  between stages ([Pipeline](pipeline.md)). Linewright ships with a starter
  pipeline that takes a merged spec change or an issue to a pull request, and
  then answers each event on that pull request until it merges.
- **Agents judge, the pipeline decides, Linewright writes.** Each agent returns
  a structured result stating its conclusions and requested outputs, and the
  pipeline picks the next stage from that result. Linewright performs every
  store write itself from a fixed set of outputs ([Store](store.md)).
- **Coordination in GitHub.** People start work through normal GitHub activity,
  and stop it by closing the item or unassigning Linewright. Linewright assigns
  itself to every item it works on.
- **Run history and recovery.** Linewright records each run's current stage,
  history and failure reason, and a person can resume a failed run
  ([Runs](runs.md)).
- **Unattended sessions.** Agents run without permission prompts, either
  directly on a host or inside a container, as the operator chooses.
- **Tuning against real work.** Linewright can capture a run or a single stage
  with its inputs as a task, then run trials of that task with modified
  pipeline files, prompts or session settings ([Benchmarks](benchmarks.md)).
- **Names are for people.** People give free-form names to benchmarks and other
  records they create in Linewright. Linewright identifies each record by a
  generated ID so its name can change freely.
- **Maintainers in the UI, operators on the command line.** Maintainers work
  with Linewright in GitHub and the web UI, while the operator runs it from the
  command line. Over MCP, an agent acts as a signed-in person with the same
  capabilities as the UI ([Access](access.md)).

For example, a maintainer merges a pull request that adds invoices to the spec.
Linewright implements the change, runs agent reviews and opens pull requests
ready for review. The maintainer reviews them with comments just like a
teammate's pull requests, then merges them or lets the pipeline merge them.

Similarly, when a reporter files an issue about a broken report export, a
triage agent either reproduces the failure and readies the issue for an agent
to fix, asks the reporter for missing details, or hands the issue to a
maintainer with a recommendation. Linewright then builds a readied issue
through the same stages as a spec change.

The starter pipeline runs end to end as follows:

```mermaid
flowchart LR
    merged[A spec change is merged] --> spec[design-spec-change]
    spec -- cut --> issues
    triaged[An issue is labeled needs-triage] --> triage
    triage --> design
    ready[An issue is labeled ready-for-agent] --> design
    design -- built as one piece --> implement
    design -- cut --> issues[Issues filed] --> implement
    implement --> pr[Pull request opened]
    pr -- its checks finish, feedback arrives or a conflict appears --> shepherd
    shepherd -- pushed a fix --> pr
    shepherd -- merged --> done[Pull request merged]
    shepherd -- needs a person --> person[Handed to a person]
```

After `implement` opens the pull request, every event on that pull request
starts a run of the single `shepherd` stage on the `implement` worker. The
stage's agent fixes failed checks, answers feedback, resolves conflicts and
merges the pull request once nothing blocks the merge.

## Areas

| Area | What it covers |
| --- | --- |
| [Repository](repository.md) | Linewright works in a GitHub repository through a dedicated account, `.linewright/` files, labels, assignments and comments. |
| [Pipeline](pipeline.md) | A pipeline file defines the events that start a run, the stages it goes through and the transitions between stages. |
| [Store](store.md) | Linewright reads repository items and events from GitHub and writes agent results back through a fixed set of outputs. |
| [Webhooks](webhooks.md) | GitHub webhooks notify Linewright of repository changes as they happen. |
| [Board](board.md) | The board and `lw explain` show where each item stands and what it is waiting for. |
| [Dashboard](dashboard.md) | The dashboard shows agent costs by stage over time across all sessions. |
| [Runs](runs.md) | Linewright tracks each run from start to finish, enforces concurrency limits and holds, and records transcripts, costs and outcomes. |
| [Sessions](sessions.md) | Linewright prepares an isolated clone and environment for each agent session and restricts its credentials and tools. |
| [Operation](operation.md) | Operators configure, start, monitor and drain Linewright from the command line. |
| [Access](access.md) | GitHub sign-in and permissions control who can view or act in the web UI and MCP server. |
| [Benchmarks](benchmarks.md) | Tasks, trials and scorers measure pipeline or setting changes against captured work. |

## Out of scope

- Stores other than GitHub.
- Interactive agent sessions to drive work; all work enters as specs and
  issues.
- Backwards-compatible support for file or setting names from earlier releases.

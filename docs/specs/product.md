# Linewright product spec

Linewright is a spec-driven software factory: a server that watches a GitHub
repository and runs coding agents that turn spec changes and issues into
finished software, delivered as pull requests.

## Vision

A software factory: people write the specification and file the bugs, and the
factory produces the finished software. Agents plan, implement, review and
verify each other's work, with enough of them and enough automation that the
result needs little or no human review: most changes merge on their own, and
people review only the critical ones.

This spec describes the first version: from a merged spec change or an issue
to a pull request that agents have reviewed and that passes CI. It is merged,
by Linewright or by a person, or sent back with comments the factory
addresses.

## Problem Statement

I keep the specification of my software as Markdown in its repository, and
coding agents build from it. Reviewing what they build is the slow part: every
change comes back as a PR for me to read, understand and correct, and that is
where most of my time goes. The quality that would make review quick, work
that has been reviewed, tested and fixed before I see it, takes more agent
sessions than one person drives by hand. Driving them costs too: each step
between a spec change and a PR is a session I start, wait for and relay, so
work waits for me to be at a keyboard. Customer issues wait the same way:
someone has to read, classify, verify and brief before an agent can start.
And the steps that suit my project are not the steps that suit another, and
they change as I learn what works.

## Solution

A server that polls GitHub, and optionally receives its webhooks, and runs the
pipeline of agent sessions that the repository defines.

- **Specs and issues in, pull requests out.** Something that happens in the
  repository, such as a merged spec change, a label on an issue or a time of
  a schedule, starts a run of the pipeline. From there the factory runs on
  its own, and when a run fails, Linewright says why on the item.
- **The repository defines its pipeline.** The stages that work goes
  through, what follows each of them and what starts work are one file in
  the repository ([Pipeline](pipeline.md)). Linewright comes with a pipeline
  to start from, which takes work from a merged spec change or an issue to a
  pull request that is reviewed, green and ready for a person.
- **Agents judge, the pipeline decides, Linewright writes.** An agent says
  what it concluded, in a result of a known shape, and the pipeline says
  what follows. Linewright makes the writes that a result asks for, from a
  fixed set of operations ([Store](store.md)).
- **People work with it in GitHub.** Work starts from what people already do
  there, and stops when they close an item or unassign Linewright. An item
  that Linewright works on is assigned to it.
- **Linewright keeps the record.** Where each run is, what it did and why it
  failed is in Linewright's own record. A run that failed can be resumed
  ([Runs](runs.md)).
- **Unattended.** Agents run without permission prompts, directly on a host
  or in a container, as the operator chooses.
- **Tuned against real work.** A run, or one stage of it, can be captured as
  a task holding what it was given, and run again with the pipeline, a
  prompt or a setting changed ([Benchmarks](benchmarks.md)).
- **Names are for people.** A person names what they make in Linewright, such
  as a benchmark, in words of their own. Linewright knows each such thing by
  an ID that it gives it, so that a name can be any words and can change.
- **The maintainer in the UI, the operator on the command line.** A
  maintainer works with Linewright in GitHub and the UI. The operator runs
  Linewright from the command line. An agent does what a person does in the
  UI over MCP, as that person ([Access](access.md)).

A maintainer merges a pull request that adds invoices to the spec. Linewright
implements the change, has agents review the work and delivers it as pull
requests ready for review. The maintainer reviews them as they would a
person's, by commenting, and merges them, or has the pipeline merge them.

A reporter files an issue saying that exporting a report fails. An agent
triages it: it reproduces the failure and readies the issue for an agent to
fix, asks the reporter for what is missing, or hands it to the maintainer
with a recommendation. Linewright fixes a readied issue the way it builds a
spec change.

That pipeline, end to end:

```mermaid
flowchart LR
    merged[A spec change is merged] --> spec[design-spec-change]
    spec -- cut --> issues
    triaged[An issue is labeled needs-triage] --> triage
    triage --> design
    ready[An issue is labeled ready-for-agent] --> design
    design -- built as one piece --> implement
    design -- cut --> issues[Issues filed] --> implement
    implement --> checks{checks}
    checks -- failed --> fix-ci --> checks
    checks -- passed --> pr[Pull request ready for review]
    pr -- feedback --> rework --> checks
```

## Areas

| Area | What it covers |
|---|---|
| [Repository](repository.md) | What Linewright needs from the repository, and how people start and stop its work there. |
| [Pipeline](pipeline.md) | The stages that a repository's work goes through, and what follows each. |
| [Store](store.md) | What a pipeline can see and do where the work lives. |
| [Webhooks](webhooks.md) | GitHub telling Linewright about changes as they happen. |
| [Board](board.md) | Seeing where each piece of work stands, and why. |
| [Runs](runs.md) | What holds for every run, and what each run did. |
| [Sessions](sessions.md) | What an agent session is given, and what it is kept from. |
| [Operation](operation.md) | Running Linewright, and seeing what it is doing. |
| [Access](access.md) | Who can use the UI and the MCP server, how they sign in, and what each can do. |
| [Benchmarks](benchmarks.md) | Measuring Linewright against work it has already done. |

## Out of scope

Direction, not the first version:

- Stores other than GitHub.
- A conversation with an agent that drives the work. Work comes in as specs
  and issues.
- Accepting a file or setting under a name an earlier release used.

# Linewright product spec

Linewright is a spec-driven software factory. Linewright is a server that
watches a GitHub repository and runs coding agents. The agents turn spec
changes and issues into finished software, which is delivered as pull requests.

## Vision

A software factory: people write the specification and file the bugs, and the
factory produces the finished software. Agents plan, implement, review and
verify each other's work. There are enough agents and enough automation that
the result needs little or no human review. Most changes merge on their own,
and people review only the critical changes.

This spec describes the first version: from a merged spec change or an issue
to a pull request. Agents have reviewed that pull request, and the pull request
passes CI. Linewright or a person merges the pull request, or the pull request
is sent back with comments that the factory addresses.

## Problem Statement

I keep the specification of my software as Markdown in the software's
repository, and coding agents build from the specification. The review of what
the agents build is the slow part. Every change comes back as a PR for me to
read, understand and correct, and most of my time goes to that work. The
quality that would make review quick is work that has been reviewed, tested
and fixed before I see the work. That quality takes more agent sessions than
one person drives by hand. To drive the sessions costs too. Each step between
a spec change and a PR is a session that I start, wait for and relay. So work
waits for me to be at a keyboard. Customer issues wait the same way: someone
has to read, classify, verify and brief before an agent can start. And the
steps that suit my project are not the steps that suit another project. The
steps that suit my project change as I learn what works.

## Solution

A server that polls GitHub, and optionally receives GitHub's webhooks, and runs
the pipeline of agent sessions that the repository defines.

- **Specs and issues in, pull requests out.** Something that happens in the
  repository starts a run of the pipeline. Examples are a merged spec change,
  a label on an issue and a time of a schedule. From there the factory runs
  on its own. When a run fails, Linewright says on the item why the run
  failed.
- **The repository defines its pipeline.** The stages that work goes
  through, what follows each stage and what starts work are one file in the
  repository ([Pipeline](pipeline.md)). Linewright comes with a pipeline to
  start from. That pipeline takes work from a merged spec change or an issue
  to a pull request. That pull request is reviewed, green and ready for a
  person.
- **Agents judge, the pipeline decides, Linewright writes.** An agent says
  what it concluded, in a result of a known shape, and the pipeline says
  what follows. Linewright makes the writes that a result asks for, from a
  fixed set of outputs ([Store](store.md)).
- **People work with it in GitHub.** Work starts from what people already do
  in GitHub, and stops when people close an item or unassign Linewright. An
  item that Linewright works on is assigned to Linewright.
- **Linewright keeps the record.** Linewright's own record holds where each
  run is, what the run did and why the run failed. A run that failed can be
  resumed ([Runs](runs.md)).
- **Unattended.** Agents run without permission prompts, directly on a host
  or in a container, as the operator chooses.
- **Tuned against real work.** A run, or one stage of a run, can be captured
  as a task that holds what the run or the stage was given. The run or the
  stage can be run again with the pipeline, a prompt or a setting changed
  ([Benchmarks](benchmarks.md)).
- **Names are for people.** A person names what they make in Linewright, such
  as a benchmark, in words of their own. Linewright knows each such thing by
  an ID that Linewright gives the thing, so that a name can be any words and
  can change.
- **The maintainer in the UI, the operator on the command line.** A
  maintainer works with Linewright in GitHub and the UI. The operator runs
  Linewright from the command line. Over MCP, an agent does what a person
  does in the UI, as that person ([Access](access.md)).

A maintainer merges a pull request that adds invoices to the spec. Linewright
implements the change, has agents review the work and delivers the work as
pull requests ready for review. The maintainer reviews the pull requests with
comments, as the maintainer would review a person's pull requests. The
maintainer merges the pull requests, or has the pipeline merge them.

A reporter files an issue that says that the export of a report fails. An
agent triages the issue, and does one of three things. The agent reproduces
the failure and readies the issue for an agent to fix. Or the agent asks the
reporter for what is missing. Or the agent hands the issue to the maintainer
with a recommendation. Linewright fixes a readied issue the way Linewright
builds a spec change.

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
| [Repository](repository.md) | What Linewright needs from the repository, and how people start and stop Linewright's work in the repository. |
| [Pipeline](pipeline.md) | The stages that a repository's work goes through, and what follows each stage. |
| [Store](store.md) | What a pipeline can see and do where the work lives. |
| [Webhooks](webhooks.md) | How GitHub tells Linewright about changes as the changes happen. |
| [Board](board.md) | Seeing where each piece of work stands, and why. |
| [Runs](runs.md) | What holds for every run, and what each run did. |
| [Sessions](sessions.md) | What an agent session is given, and what the session is kept from. |
| [Operation](operation.md) | Running Linewright, and seeing what Linewright is doing. |
| [Access](access.md) | Who can use the UI and the MCP server, how they sign in, and what each can do. |
| [Benchmarks](benchmarks.md) | Measuring Linewright against work that Linewright has already done. |

## Out of scope

Direction, not the first version:

- Stores other than GitHub.
- A conversation with an agent that drives the work. Work comes in as specs
  and issues.
- Acceptance of a file or setting under a name that an earlier release used.

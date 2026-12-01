# Tuning a pipeline

How well a pipeline works depends on its stages, their prompts and result
schemas, and its workers' settings, all in the repository's `.linewright/`.
A change to one of them can help some work and harm other work, and change
what it costs. Benchmarks let you try a change on work that Linewright has
already done, before it reaches new work.

## What you can change

- **The pipeline file**, `.linewright/pipeline.yaml`: the stages, what follows
  each outcome, what starts a run, and the workers. A worker's mapping sets the
  session settings of its sessions, such as `model`, `effort` and
  `session-timeout` ([Session settings](running.md#session-settings)).
- **A prompt**: what a stage's agent is asked. It can use `{{facts}}`, the
  repository, its default branch, its merge method and how to attach files,
  `{{item}}`, the run's issue and pull request as JSON, and `{{event}}`, what
  started the run, as JSON. The agent reads anything else it needs from GitHub
  itself, such as a pull request's failing checks.
- **A result schema**: the shapes of the result that ends a stage, a JSON
  Schema (draft-07) with an `outcome` in each shape. A key that an action
  reads, such as `comment` or `pull_request`, is defined by Linewright: the
  schema says whether an outcome requires it, what it means in this stage, and
  any limit of its own, such as `maxItems`.

`lw validate` checks a change before you try it. The store's events,
operations and waits, and what each key holds, are under
[Store](specs/store.md); the rules of a pipeline, and each problem
`lw validate` reports, are under [Pipeline](specs/pipeline.md).

What Linewright says to a session in its own words, such as why it sends a
result back, and the scorer's prompt and schema, are Linewright's own, in
[`prompts/`](../crates/linewright-core/prompts/). A repository does not
change them: a change to them is a change to Linewright.

## Capturing a task

A run that went badly is worth keeping as a task, to try a change against
(`docs/specs/benchmarks.md`). A task holds what the run was given: the items,
the event that started it, the repository and its properties, as they were.
A benchmark's target says what its tasks are of: one agent stage, or the
whole pipeline.

Find the run's ID with `lw runs N`, such as `1234`. Make a benchmark, of a
stage with `--stage` or of the whole pipeline without it, and capture the run
into it, under a name in your own words, with what a good result would have
been:

```sh
lw benchmark add "Design" --stage design
lw capture 1234 --benchmark 1 --name "Add invoices to the ledger" --criteria good-result.md
```

A name is for people: one line, which you can change later. Linewright gives
each benchmark and each task an ID, a number, and the commands take that.
`lw benchmark add` writes the benchmark's ID, here 1, and `lw capture` writes
the task's. A benchmark of a stage takes a run that went through that stage,
and its task is of the first time the run came to it. A stage that went on in
its worker's session from an earlier stage keeps that session up to the
stage, and its trial goes on in a copy of it.

It asks `serve`, which must be running and have polled once: `serve` fetches
the commits from GitHub. The task is written to a directory named for its ID,
such as `tasks/7/`, under the work directory:

```text
task.json        the target, the item, the start and the run
items.json       the items the run was given, as GitHub's API gave them
event.json       what started the run, as GitHub's API gave it
properties.json  the repository's properties, as GitHub's API gave them
repository.git/  a bare repository of the branch heads it was given
session/         for a stage that went on in a session, that session's record
criteria.md      the criteria, which a task needs
```

Only a run that recorded its input can be captured. A name that another task
of the benchmark has is refused, and so is a run that did not go through the
benchmark's stage. A capture that fails, such as for a commit GitHub no longer
has, writes nothing.

`lw benchmarks` lists the benchmarks with their IDs, and
`lw benchmark show BENCHMARK` shows a benchmark's tasks with their IDs and
criteria, and its benchmark runs. `lw benchmark rename BENCHMARK NAME` changes a
benchmark's name, `lw benchmark edit-task BENCHMARK TASK` changes a task's name
with `--name NAME`, its criteria with `--criteria FILE`, or both, and
`lw benchmark remove-task BENCHMARK TASK` removes a task, its directory with it.
The web UI does the same from its benchmarks page, at `/benchmarks`: it lists
the benchmarks and makes one, and each benchmark's page renames it, shows its
tasks and captures a run into it. Run's "Add task" captures the run it shows.
Each task's page shows its criteria, changes its name and criteria, and
removes it.

## Trying a change

A benchmark run runs each task of a benchmark under several configurations,
and scores each trial against the task's criteria
([Benchmark runs](running.md#benchmark-runs)). A configuration is a directory
laid out as `.linewright/`, holding only what it changes: the pipeline file, a
prompt or a result schema, and a `config.yaml` with `model`, `effort` or
`session-timeout`. Everything else is the repository's, from its default
branch as the benchmark run starts.

```sh
mkdir -p tries/short/prompts
cp .linewright/prompts/design.md tries/short/prompts/
$EDITOR tries/short/prompts/design.md
lw benchmark-run launch 1 --configuration "Shorter design=tries/short" --repetitions 3
```

- **A benchmark of a stage** runs that stage on each task, with the actions
  of its outcome, also where the trial's pipeline would start another stage on
  the task's event. It suits a change to one prompt or one worker.
- **A benchmark of the whole pipeline** starts where `on` sends each task's
  event, and runs until the run ends or comes to a wait. It suits a change to
  where the pipeline sends a run, such as a new review stage, and shows what
  each stage cost.

`lw benchmark-run show ID` shows each configuration's pass rate, cost and time,
and, for the whole pipeline, the mean cost of each stage. Each trial's output,
under `benchmark-runs/ID/` in the work directory, holds the stages its run went
through, each with its outcome, what Linewright would have written to GitHub,
and its sessions' transcripts: read them to see why a trial failed, change the
configuration and run it again.

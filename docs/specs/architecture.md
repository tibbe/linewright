# Architecture

Events drive Linewright. Each poll of GitHub turns what changed into events.
An event starts a run or ends a wait. The state of each run is in Linewright's
own database. Agents do the acting. An agent takes its work in a prompt, and
hands its result back to Linewright to apply.

## Language and structure

Linewright is one Rust program. The program's decisions are a pure function of
what the program observes.

- **Rust, with GitHub's REST and GraphQL APIs in-process.**
- **Functional core, imperative shell.** The step that decides what to do is
  a pure function. The function's inputs are a snapshot of the store,
  Linewright's record of its runs, the pipeline and the clock. The function's
  output is a list of actions. The store, the harness and the clock sit
  behind interfaces with a real and a fake implementation.

## Crates

Linewright is a Cargo workspace.

- **Root.** The root manifest is a virtual manifest.
- **Directories.** Each crate is in the directory under `crates/` that has
  the crate's name.
- **Crates.** The table lists every crate of the workspace.
- **Dependencies.** Of the other crates, a crate depends only on the crates
  in its "Depends on" cell. The crate's tests do too.
- **Doubt.** A row holds only what its cell names. A part that could be in a
  row or not is in `linewright-core`.

| Crate | What it holds | Depends on |
| --- | --- | --- |
| `linewright-core` | what the other crates do not hold | none |
| `linewright-web` | what `serve` serves at the public URL | `linewright-core` |
| `linewright-github` | the implementation of the store interface for GitHub | `linewright-core` |
| `linewright-claude` | the implementation of the harness interface for Claude Code | `linewright-core` |
| `linewright` | the code that joins the other crates into `lw`, and the programs that its tests run | every other crate |

## State

What people read and change, such as issues, labels, assignees, pull requests
and comments, lives in the store. What Linewright knows of its own work lives
in Linewright's record.

- **The store is an interface; GitHub is the production store.**
- **Events.** Each poll compares the store with what Linewright last saw of
  the store. Each difference is an event
  ([How Linewright sees the store](store.md#how-linewright-sees-the-store)).
  A webhook delivery has Linewright read, at once, the items that the
  delivery names and the items that Linewright wrote to.
- **A run's state is in Linewright's record:** the stage that the run is at,
  what the run waits for and what the run wrote ([Ending](runs.md#ending)).
  Linewright derives an item's status from that record and from the store
  ([Statuses](board.md#statuses)).
- **Identity is a user account**: a token for a GitHub user that is dedicated
  to Linewright
  ([Requirements](repository.md#requirements)).

## Storage

Linewright keeps its own records in one SQLite database in the work
directory, through SQLx. A stream, or what a session or a person uses by its
path, is a file.

| Data                                                                                             | Kept as                                                                       |
| ------------------------------------------------------------------------------------------------ | ----------------------------------------------------------------------------- |
| each run outside a trial, with the input that it recorded ([Recording a run's input](benchmarks.md#recording-a-runs-input)) | rows in the database                                                   |
| bookkeeping that no person sets, such as what Linewright last saw of each item, the events that wait and each schedule's last time | rows in the database |
| the environment's commit, and the time of its build                                          | rows in the database                                                          |
| benchmarks, benchmark runs, and the names of tasks ([Benchmarks](benchmarks.md))                       | rows in the database                                                          |
| people, clients, authorizations and tokens ([Access](access.md))                                 | rows in the database                                                          |
| a session's prompts, follow-ups and transcript, and the output of the session's maintenance command | files of the session, with the transcript as one JSON Lines file that only grows |
| a session's attachments                                                                          | the session's attachments directory, each file by its own name ([Attachments](runs.md#attachments)) |
| the output of the environment's builds                                                           | files                                                                         |
| the clones and the environment                                                                   | directories                                                                   |
| tasks and the outputs of trials                                                                 | directories of plain files ([Benchmarks](benchmarks.md))                      |

- **IDs.** The database gives each benchmark and each task its ID
  ([Names and IDs](benchmarks.md#names-and-ids)).
- **Many processes.** Each Linewright process on the host opens the database
  in WAL mode, so that the process reads while another process writes.

### Upgrades

The first time that `serve` of a release opens a database, `serve` brings what
an earlier release stored to the release's own form, before `serve` does any
other work. That covers the database and the files of the work directory. The
release keeps each record that the release can make whole in that form, and
removes each record that the release cannot.

- **Only `serve`.** Any other command that opens a database of an earlier
  release changes nothing. The command exits with the error "The database is
  from Linewright VERSION. Start `lw serve` once to upgrade it." VERSION is
  the release that last changed the database.
- **One transaction.** The release changes the database to the release's
  schema in one transaction.
- **Whole.** A record is whole when the record holds everything that the
  release's form of the record needs. Where a record lacks something that the
  release can make wholly from what was stored, what the store shows and the
  operator's settings, the release makes that thing.
- **The operator's settings.** `serve` changes the database only after
  `serve` has checked the operator's settings
  ([Configuration](operation.md#configuration)). A record can need the value
  that a setting had at an earlier time, such as at the start of a run. Where
  the record lacks that value, the release uses the setting's value at the
  upgrade.
- **No field for an earlier release.** The release's schema makes no field
  nullable, and the release's form makes no part of a record optional, only
  so that a record of an earlier release can lack the field or the part.
- **What belongs to a record.** The release removes what belongs to a removed
  record, such as the sessions of a run and their files.
- **What it logs.** As the release starts, it logs each kind of record that
  the release removed, with how many. The release also logs the item of each
  run that the release removed while the run waited or had failed.
- **While another process has it open.** A release changes the schema only
  while no other Linewright process has the database open. Otherwise the
  release exits with an error that says so.
- **A newer schema.** A release refuses a database whose schema a newer
  release made. The error names that release, and says to restore a backup
  from before that release.

#### From 0.27

A run of 0.27 did one stage, or one automation, and no pipeline started the
run.
The release removes what this table lists, and keeps the rest.

| What 0.27 stored | Why the release cannot make it whole |
| --- | --- |
| the runs, with their sessions' transcripts and attachments | a run has no event, no files of a pipeline, no outcome of its stage and no worker for its sessions |
| the benchmarks, tasks, benchmark runs and trials, with their outputs | a task has no event, so no trial of one can run |
| the bookkeeping that no person sets | the bookkeeping records the work of those stages and automations, such as the branches that they pushed |

- **The items it logs.** For the items that the release logs, a run of 0.27
  that had handed its item back to a person counts as a run that waited.

## Agent sessions

The harness is Claude Code. An agent works in headless sessions. What the
agent does depends only on the agent's prompt, the repository and what the
agent reads during the session.

- **The sessions of a run work in the run's clone**
  ([Where a run works](runs.md#where-a-run-works)), behind one harness
  interface.
- **Sessions are processes beside Linewright**
  ([Isolation](sessions.md#isolation)).
- **A later stage of a worker.** Linewright resumes the worker's session in
  the harness.
- **The result is the session's last message.** Linewright reads the result
  from the last message of the session's turn, and Linewright itself checks
  the result against the schema ([Contract](runs.md#contract)).
- **In a trial, `gh` sends its requests to Linewright.** The configuration
  that Linewright gives a session's `gh` sets `http_unix_socket` to a Unix
  socket of Linewright
  ([The repository on GitHub](benchmarks.md#the-repository-on-github)).

## The protocol between Linewright and an agent

The prompt and the result are the protocol between Linewright and an agent,
and only Linewright writes to the store.

1. Linewright puts the run's item, and what started the run, into the prompt.
2. The session works in the run's clone under the work directory and commits
   there. The session puts its attachments in its attachments directory
   ([Attachments](runs.md#attachments)).
3. The session ends the stage with a result ([Contract](runs.md#contract)).
4. Linewright checks the result, and makes, through the store, the outputs
   that the result asks for ([Outputs](store.md#outputs)).

## Enforcement

Code enforces a rule only where the rule limits what a session is given, or
where Linewright would malfunction without the rule.

## The local API

`serve` answers questions about itself through a local API, its view of the
repository, its runs and their transcripts, and takes the operator's requests
of it, such as a drain.

- **Clients.** While `serve` runs, the other commands ask it through the API
  ([Commands](operation.md#commands)).

| aspect | decision |
|---|---|
| Transport | HTTP on a Unix socket |
| Paths | the API under `/api/` |
| Bodies | JSON; a monitoring command's `--json` prints the response as it is |
| A transcript that a reader follows | server-sent events, which a reader resumes by event id |

## Actions

Each action that a person can do is defined once, with the access level that
the action needs ([Actions](access.md#actions)). The UI and the MCP server are
thin layers over the actions, with one access check for both.

## The web UI

The server renders Linewright's web UI.

- **Serving.** `serve` serves the web UI itself, on a port of its own.
- **Rendering.** Pages are askama templates, with htmx.
- **Live updates.** A live update is a server-sent event that carries an HTML
  fragment, one event stream per page.
- **The reader's choice of navigation.** The server reads the reader's
  choice, the sidebar or the rail ([Shell](shell.md)), from a cookie. The
  server renders each page with that choice.
- **The stylesheet** is generated by Tailwind's standalone CLI
  ([Design system](design_system.md)), and committed.
- **Assets.** The assets are in the binary (`rust-embed`).

## Configuration

Configuration is layered ([Configuration](operation.md#configuration)).
Linewright parses the operator's layers once into one typed value.

- **The pipeline.** Linewright parses a repository's pipeline file, with the
  prompts and result schemas that the file names, into one typed value.
- **The store's schemas.** The store's schemas are part of the binary.

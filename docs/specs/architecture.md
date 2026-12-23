# Architecture

Events drive Linewright. Each poll of GitHub turns repository changes into
events that start runs. Linewright keeps the state of each run in
its own database, while agents perform the work: each agent receives its work
in a prompt and returns a result for Linewright to apply.

## Language and structure

Linewright is a single Rust program whose decisions are a pure function of its
observations.

- **In-process GitHub client.** Linewright is written in Rust and calls
  GitHub's REST and GraphQL APIs directly in-process.
- **Functional core, imperative shell.** A pure function decides each step from
  the observed store state, Linewright's run records, the pipeline and the
  clock, returning a list of effects to perform. The store, the harness and the
  clock each sit behind an interface with both a real and a fake
  implementation.

## Crates

Linewright is a Cargo workspace.

| Crate | Purpose | Depends on |
| --- | --- | --- |
| `linewright-core` | Functional core and shared interfaces | none |
| `linewright-db` | Reading and writing the SQLite database | `linewright-core` |
| `linewright-shell` | Imperative I/O and coordination not owned by another crate | `linewright-core`, `linewright-db` |
| `linewright-web` | Everything `serve` serves at the public URL | `linewright-core`, `linewright-db`, `linewright-shell` |
| `linewright-github` | GitHub implementation of the store interface | `linewright-core` |
| `linewright-claude` | Claude Code implementation of the harness interface | `linewright-core` |
| `linewright-antigravity` | Antigravity implementation of the harness interface | `linewright-core` |
| `linewright-codex` | Codex implementation of the harness interface | `linewright-core` |
| `linewright` | Command-line interface of `lw`, joining the workspace crates, and helper programs run by its tests | every other crate |

- **Root manifest.** The root `Cargo.toml` is a virtual manifest.
- **Directories.** Each crate lives in `crates/<name>/`.
- **Workspace crates.** The table above lists every crate in the workspace.
- **Internal dependencies.** Within the workspace, a crate and its tests depend
  only on the crates listed in its "Depends on" cell.
- **Crate boundaries.** Each crate other than `linewright-core` contains only
  the work in its row, and work spanning multiple rows splits across those
  crates. The functional core and anything shared by crates that do not depend
  on each other belong in `linewright-core`.
- **Tests.** Each test lives in the lowest crate whose dependencies can run it.

## State

Repository data that people read and edit—issues, labels, assignees, pull
requests and comments—lives in the store. Linewright tracks its own work in its
local records.

- **Store interface.** The store sits behind an interface, with GitHub as the
  production implementation.
- **Events.** Each poll compares the store against what Linewright last saw and
  turns each difference into an event ([Polling](store.md#polling)). On a
  webhook delivery, Linewright handles the change immediately instead of
  waiting for the next poll ([Deliveries](webhooks.md#deliveries)).
- **Run state.** Linewright records each run's current stage and store writes
  ([Ending](runs.md#ending)), and derives each
  item's status from those records together with the store
  ([Statuses](board.md#statuses)).
- **Identity.** Linewright authenticates with a token for a dedicated GitHub
  user account ([Requirements](repository.md#requirements)).

## Storage

Linewright keeps its structured records in a single SQLite database in the work
directory, accessed through SQLx. Append-only streams and data accessed by
filesystem path by a session or a person live as plain files and directories.

| Data | Storage |
| --- | --- |
| Each run outside a trial, including its recorded input ([Recorded run inputs](benchmarks.md#recorded-run-inputs)) | Database rows |
| Internal bookkeeping that no person sets, such as the last-seen view of each item, waiting events and each schedule's last firing time | Database rows |
| The environment's commit and build time | Database rows |
| Benchmarks, benchmark runs and task names ([Benchmarks](benchmarks.md)) | Database rows |
| People, clients, authorizations and tokens ([Access](access.md)) | Database rows |
| Session prompts, follow-ups, transcripts and maintenance-command output | Session files, with the transcript stored as a single append-only JSON Lines file |
| Session attachments | Files in the session's attachments directory, each under its original filename ([Attachments](runs.md#attachments)) |
| Environment build output | Files |
| Run clones and the environment | Directories |
| Tasks and trial outputs | Directories of plain files ([Benchmarks](benchmarks.md)) |

- **IDs.** The database generates IDs for benchmarks and tasks
  ([Names and IDs](benchmarks.md#names-and-ids)).
- **Concurrent processes.** Every Linewright process on the host opens the
  database in WAL mode so readers can run alongside a writer.

### Upgrades

The first time `serve` in a release opens a work directory from an earlier
release, it migrates both the database and the work directory's files to the
release's format before doing any other work. It preserves every record it can
make complete in that format and deletes every record it cannot.

- **`serve` only.** Any other command that opens a database from an earlier
  release leaves it unchanged and exits with the error "The database is from
  Linewright VERSION. Start `lw serve` once to upgrade it.", where VERSION is
  the release that last changed the database.
- **Single transaction.** `serve` migrates the database to the release's schema
  in one transaction.
- **Completeness.** A record is complete when it contains everything required
  by the release's format. If a missing piece can be reconstructed entirely
  from stored data, the store and the operator's settings, the upgrade fills it
  in.
- **Operator settings.** `serve` validates the operator's settings
  ([Configuration](operation.md#configuration)) before modifying the database.
  When a record needs a historical setting value (such as a value from the
  start of a run) that was not stored, the upgrade uses the setting's value at
  upgrade time.
- **Strict schema.** Neither the database schema nor the record format makes
  any field nullable or optional solely to accommodate records from earlier
  releases.
- **Dependent data.** Removing a record also removes everything belonging to
  it, such as a run's sessions and their files.
- **Upgrade log.** During startup, `serve` logs the count of removed records by
  kind, along with the item of every removed run that was in flight or had
  failed.
- **Exclusive access.** `serve` changes the schema only while no other
  Linewright process has the database open; otherwise it exits with an error
  reporting the conflict.
- **Newer schemas.** Linewright refuses a database created by a newer release's
  schema, exiting with an error that identifies that release and advises
  restoring a backup from before it.

#### From 0.27

In 0.27, each run performed a single stage or automation without a pipeline to
start it. Upgrading from 0.27 removes the data in the table below and keeps
everything else.

| Data stored by 0.27 | Why it cannot be made complete |
| --- | --- |
| Runs, including their session transcripts and attachments | Runs lack a starting event, pipeline files, a stage outcome and a worker for their sessions |
| Benchmarks, tasks, benchmark runs, trials and trial outputs | Tasks lack a starting event, so no trial can run them |
| Internal bookkeeping that no person sets | Bookkeeping tracks the work of 0.27 stages and automations, such as the branches they pushed |

- **Logged items.** When logging removed runs, a 0.27 run that had handed its
  item back to a person counts as a run in flight.

#### From releases with waits

Releases up to 0.30 let a run pause at a wait, a stage that ended once a pull
request's checks settled or the store permitted its merge. A run keeps the
pipeline it started with
([Linewright's files](repository.md#linewrights-files)), so a run from such a
release can have a pipeline with a wait. Upgrading from a release with waits
keeps every run and changes the runs below.

| Run stored by a release with waits | Upgrade |
| --- | --- |
| A run in flight whose pipeline has a wait | The run ends as `cancelled` |
| A failed run whose pipeline has a wait | Linewright discards the run ([Failed runs](runs.md#failed-runs)) |
| A run that went through a wait | The run's record no longer lists the wait among its stages |

- **No store writes.** Unlike a run stopped by a person
  ([Ending](runs.md#ending)), a run canceled by the upgrade abandons any
  unfinished outputs and leaves assignments in the store unchanged
  ([Assignment](repository.md#assignment)).
- **Logged items.** During startup, `serve` logs the item of every run that the
  upgrade cancels or discards.

## Agent sessions

Linewright runs each agent in a headless session through its configured harness
([Harnesses](sessions.md#harnesses)), behind a single harness interface. An
agent's behavior depends solely on its prompt, the repository, what it reads
during the session, and the earlier session that its session continues
([Session continuation](runs.md#session-continuation)).

- **Shared run clone.** All sessions of a run work in the run's clone
  ([Clones and branches](runs.md#clones-and-branches)) behind a single harness
  interface.
- **Child processes.** Sessions run as processes alongside Linewright
  ([Isolation](sessions.md#isolation)).
- **Codex sessions.** Linewright runs Codex sessions through `codex app-server`
  over standard input and output.
- **Worker session reuse.** When a later stage in a run uses the same worker,
  Linewright resumes that worker's session in the harness. When a session
  continues a session from an earlier run, the harness starts the new session
  from a copy of the earlier session's record, without changing that record.
- **Session copies.** Each harness copies a session with its program's own
  operation for forking a conversation. Claude Code forks a session when it
  resumes one. Antigravity forks through the `session/fork` method of
  `agy acp`, and Codex forks through the `thread/fork` method of
  `codex app-server`. Both methods also fork at an earlier turn for a record
  truncated to `start` ([Tasks](benchmarks.md#tasks)).
- **Result extraction.** Linewright reads the stage result from the last
  message of the session's turn and validates it against the schema itself
  ([Contract](runs.md#contract)).
- **Trial `gh` routing.** During a trial, Linewright sets `http_unix_socket` in
  the session's `gh` settings to a Linewright Unix socket so `gh` sends its
  requests to Linewright ([GitHub isolation](benchmarks.md#github-isolation)).

## Agent protocol

Linewright and an agent communicate exclusively through the prompt and the
result, and only Linewright writes to the store.

1. Linewright populates the prompt with the run's item and starting event.
2. The session works and commits in the run's clone under the work directory,
   and writes any attachments to its attachments directory
   ([Attachments](runs.md#attachments)).
3. The session ends the stage by returning a result
   ([Contract](runs.md#contract)).
4. Linewright validates the result and applies its requested outputs to the
   store ([Outputs](store.md#outputs)).

## Enforcement

Linewright enforces a rule in code only when the rule restricts what a session
receives, or when violating it would cause Linewright to malfunction.

## Local API

`serve` exposes a local API reporting its own state, its view of the
repository, its runs and their transcripts, and accepting operator control
requests such as a drain.

- **Clients.** While `serve` is running, other commands query and control it
  through this API ([Commands](operation.md#commands)).

| Aspect | Decision |
| --- | --- |
| Transport | HTTP over a Unix socket |
| Paths | All endpoints under `/api/` |
| Bodies | JSON; `--json` on a monitoring command prints the response verbatim |
| Live transcript streaming | Server-sent events, resumable by event ID |

## Actions

Every action a person can perform is defined once alongside its required access
level ([Actions](access.md#actions)). Both the web UI and the MCP server are
thin layers over these actions and share a single access check.

## Web UI

`serve` renders and hosts Linewright's web UI directly.

- **Serving.** `serve` serves the web UI itself on a dedicated port.
- **Rendering.** Pages render on the server using Askama templates and htmx.
- **Live updates.** Each page receives live updates as HTML fragments over a
  single server-sent event stream.
- **Navigation preference.** The server reads the reader's navigation
  choice—the sidebar or the rail ([Shell](shell.md))—from a cookie and renders
  each page accordingly.
- **Stylesheet.** Tailwind's standalone tool generates the stylesheet
  ([Design system](design_system.md)), which is committed to the repository.
- **Assets.** Static assets are embedded in the program (`rust-embed`).

## Configuration

Settings combine across ranked layers
([Configuration](operation.md#configuration)), and Linewright parses the
operator's layers once into a single typed value.

- **Pipeline.** Linewright parses a repository's pipeline file, together with
  the prompts and result schemas it references, into a single typed value.
- **Store schemas.** The store's schemas are compiled into the program.

# Operation

Linewright is a single self-contained server program that an operator runs
either directly on a machine or inside a container for isolation. Operators set
its options through command-line flags, environment variables and YAML files,
and monitor or control the running server from the command line or the web UI.

For example, an operator runs Linewright on a server inside a container built
from Linewright's base image with the project's toolchain added, then runs
`lw status` to inspect active runs and holds.

## User Stories

1. As an operator, I want a single program configured through flags, environment
   variables or a config file, so that deployments are reproducible.
2. As an operator, I want to run Linewright either directly on a machine or
   inside a container, so that I can choose the isolation boundary.
3. As an operator, I want to run Linewright on Linux or macOS, so that I can use
   the machine I already have.
4. As an operator, I want commands for what Linewright does, so that both I and
   my agents can drive and debug it.
5. As an operator, I want the server log to record what Linewright does and why,
   so that I can debug it without checking GitHub.
6. As an operator, I want to replace the program without losing work in flight,
   so that an upgrade wastes no agent sessions.
7. As an operator, I want Linewright to redact secrets from everything it and
   its sessions produce, so that secrets never leak.
8. As an operator, I want to see at a glance what Linewright is working on and
   what is holding it back, such as a usage limit, so that I know when it needs
   attention.
9. As an agent, I want monitoring commands to print compact text by default and
   JSON on request, so that I spend little context and can script against
   structured fields.
10. As an operator away from Linewright's host, I want the same server facts in
    the UI, so that I can follow the pipeline from anywhere.

## Commands

The command-line program is `lw`.

| Command | Purpose |
| --- | --- |
| `serve` | Poll and run the pipeline until a drain or stop ends `serve` ([Stopping](#stopping)) |
| `drain` | Instruct `serve` to drain ([Stopping](#stopping)) |
| `environment` | Show the environment and its builds ([`lw environment`](sessions.md#lw-environment)) |
| `environment rebuild` | Ask `serve` to rebuild the environment immediately ([Environment](sessions.md#environment)) |
| `status` | Show what Linewright is doing ([`lw status`](#lw-status)) |
| `explain N` | Show where item #N stands and why ([`lw explain`](board.md#lw-explain)) |
| `runs [N]` | List runs ([`lw runs`](runs.md#lw-runs)) |
| `logs N` | Show a run's transcript ([`lw logs`](runs.md#lw-logs)) |
| `export ID DIR` | Write run ID into DIR as plain files ([`lw export`](runs.md#lw-export)) |
| `resume ID` | Resume failed run ID ([Failed runs](runs.md#failed-runs)) |
| `discard ID` | Discard failed run ID ([Failed runs](runs.md#failed-runs)) |
| `validate [DIR]` | Validate a pipeline without running anything ([Pipeline validation](pipeline.md#pipeline-validation)) |
| `capture ID` | Capture run ID as a task in a benchmark ([Benchmarks](benchmarks.md)) |
| `benchmarks`, `benchmark`, `benchmark-run` | Manage benchmarks and benchmark runs ([Command-line benchmarks](benchmarks.md#command-line-benchmarks)) |

- **Server work.** `serve` performs all pipeline work. Every other command
  either asks `serve` to act or reads state that Linewright tracks or stores.
- **Target `serve`.** Commands communicate with the `serve` instance for the
  configured `repo` on the same host.
- **Requiring `serve`.** Any command that asks `serve` to act fails when `serve`
  is not running.
- **Version flag.** `--version` prints the program's version and source commit.
- **Unix conventions.** Every command follows standard Unix command-line
  conventions, writing its answer to standard output and diagnostics to standard
  error.
- **Unlogged errors.** A command that writes no server log, or that fails before
  its log starts, prints a single error line: `lw: <why>`.

## Monitoring commands

Monitoring commands let operators, maintainers and agents inspect what a running
Linewright instance is doing and why, from `serve`'s own view of the work.

| Command | Output | Details |
| --- | --- | --- |
| `status` | What Linewright is doing and what is holding it back | [`lw status`](#lw-status) |
| `explain N` | Where issue or pull request #N stands and why | [`lw explain`](board.md#lw-explain) |
| `runs [N]` | All runs, or the runs for #N | [`lw runs`](runs.md#lw-runs) |
| `logs N` | The transcript of #N's run | [`lw logs`](runs.md#lw-logs) |
| `environment` | The environment and its build outputs | [`lw environment`](sessions.md#lw-environment) |
| `export ID DIR` | Run ID written into DIR as plain files | [`lw export`](runs.md#lw-export) |

- **Offline operation.** `status` and `explain` require a running `serve`
  process, whereas `runs`, `logs`, `environment` and `export` work whether or
  not `serve` is running.
- **Socket permissions.** File permissions on the local socket allow only the OS
  user running `serve` to open it.
- **Socket path.** Linewright derives the socket path from the repository inside
  a short per-user directory such as `$XDG_RUNTIME_DIR`.
- **Accepted `Host` headers.** `serve` answers only requests whose `Host` header
  is local (`localhost` or a loopback address), ignoring case, port and any
  trailing dot.

## Server facts

Linewright tracks these server-level facts, each shown while its condition
holds:

| Server fact | Shown |
| --- | --- |
| how long `serve` has been running | always |
| the last poll and next scheduled poll | always |
| consecutive failed polls since the last successful poll, with the latest error | while there are any |
| each active harness usage limit and its reset time ([Holds](runs.md#holds)) | while any usage limit is in force |
| the day's cost out of `max-daily-cost` ([Limits](runs.md#limits)) | while `max-daily-cost` is set |
| any invalid repository file and its error ([Linewright's files](repository.md#linewrights-files)) | while there is such a file |
| an active drain, its start time, and its deadline if set | while a drain is under way |
| the environment: its source commit and build time, any build in progress with its start time, and a failed latest build with its failure time ([Environment](sessions.md#environment)) | with a setup command |
| working runs out of `max-runs` | always |
| in-flight trials and scorers out of `max-trials` | while there are any |
| the last accepted webhook delivery time | with webhooks on |
| refused webhook deliveries since `serve` started | with webhooks on |

## `lw status`

`status` reports what Linewright is doing and what is holding it back, in three
sections:

1. Applicable [server facts](#server-facts), formatted as in the table below.
2. In-flight runs: each run's ID, item, stage and elapsed duration.
3. Items that need a person, one line per item with the reason
   ([Board](board.md)).

Each fact renders as a single line in `status`. TIME follows [Output](#output),
and DURATION is a duration. SPENT and LIMIT are dollar amounts with two decimal
places, such as "12.40". On a terminal, problem lines render in red and hold
lines render in yellow.

| Fact | In `status` |
| --- | --- |
| how long `serve` has run | "serving since: TIME" |
| last and next poll | "last poll: TIME", or "last poll: none yet", then "next poll: TIME", or "next poll: due now" |
| failed polls | "polls failed: 1 at TIME: ERROR" for one, "polls failed: N since TIME, the last at TIME: ERROR" for more |
| usage limit | "HARNESS usage limit: in force until TIME", or "HARNESS usage limit: in force" when no reset time is known; one line per held harness |
| day's cost | "cost today: $SPENT of $LIMIT", followed by "; no run starts until TIME" while the daily cost limit holds runs, where TIME is when the next day begins |
| invalid repository file | "repository file Linewright cannot use: FILE: PROBLEM" |
| drain | "drain: under way since TIME", followed by "; deadline TIME" when a deadline is set |
| environment | "environment: built from COMMIT TIME", or "environment: none yet", followed by "environment build: in progress since TIME" and "environment build: the latest failed TIME" while applicable |
| working runs | "working runs: N of M" |
| trials and scorers in flight | "trials and scorers of benchmark runs in flight: N of M" |
| last accepted webhook delivery | "last webhook delivery accepted: TIME", or "last webhook delivery accepted: none yet" |
| refused webhook deliveries | "webhook deliveries refused: N" |

COMMIT is the first 12 characters of the commit ID, rendered in code font.

Following the server facts, `status` prints one line per in-flight run formatted
as in [`lw runs`](runs.md#lw-runs), then one line per item that needs a person.
An item whose last run failed prints as "#N: needs a person, its last run failed
— TITLE"; any other item needing a person prints as "#N: needs a person, it has
the label `ready-for-human` — TITLE". An empty line separates the three
sections.

## Output

Commands print plain text regardless of whether standard output is a terminal,
writing one `label: value` fact per line, items as `#N`, runs by run ID, and
color only on a terminal.

- **Times and durations.** Timestamps print as "2026-10-14 12:00:00 UTC".
  Durations follow [Times](design_system.md#times).
- **Truncated lists.** Any list truncated to a limit ends with a summary line
  stating how many entries were omitted and how to display them.
- **`--json`.** `--json` prints the same output as JSON. `logs --json` prints
  one JSON object per transcript entry and line, and with `--follow` prints two
  objects for each entry that runs. Tool-call objects carry the call ID assigned
  by the agent, and sub-agent objects carry the ID of the call that started the
  sub-agent.
- **Exit status.** Commands return these exit codes:

  | Code | Meaning |
  | --- | --- |
  | 0 | Success |
  | 1 | Any other error |
  | 2 | Invalid command-line usage |
  | 3 | `serve` is not running for the repository |
  | 4 | No such item or run |

## Stopping

`serve` ends in three progressively more abrupt ways: a drain, which wastes no
work; a stop, which preserves unfinished work; and an immediate exit.

| State | Event | Next | Effect |
| --- | --- | --- | --- |
| serving | SIGTERM, SIGINT (Ctrl-C) or `drain` | draining | `serve` holds new and resumed runs ([Holds](runs.md#holds)) and exits once no run is working |
| serving | SIGQUIT | stopping | `serve` ends each working run's session once its current action finishes; those runs remain in flight to continue on the next start ([Ending](runs.md#ending)), and `serve` exits once all sessions have ended |
| draining | `drain` | draining | No additional effect |
| draining | SIGTERM, SIGINT, SIGQUIT or the deadline | stopping | Same effect as entering stopping from serving |
| stopping | `drain` | stopping | No additional effect |
| stopping | SIGTERM, SIGINT or SIGQUIT | exited | `serve` exits immediately |

- **Signal logging.** On receiving a signal, `serve` logs whether it is entering
  a drain, a stop or an immediate exit, and notes that another signal escalates
  to the next step.
- **Final cleanup.** Once no run is working, Linewright waits as long as needed
  for remaining cleanup work—such as removing a clone
  ([Clones and branches](runs.md#clones-and-branches))—before exiting.
- **Wait logging.** Linewright logs each cleanup task it waits on when that wait
  begins, and logs how long the wait took once it finishes.
- **Draining behavior.** All other `serve` activity, including polling and
  webhook deliveries, continues normally until `serve` exits. A drain waits
  indefinitely for every working run, including runs waiting out a usage limit.
- **Exit status.** `serve` exits with 0 after a drain or stop, and with 128 plus
  the signal number after an immediate exit.
- **`drain` command.** `drain` asks `serve` to begin draining. It prints the
  working runs the drain is waiting on and reports each run as it ends, then
  prints each final cleanup task `serve` waits on and reports each one as it
  finishes, returning once `serve` has exited. With `--no-wait`, `drain` returns
  as soon as `serve` accepts the request. Interrupting the `drain` command
  itself leaves the drain active on `serve`. Sending `drain` when `serve` is
  already draining or stopping reports that state and waits the same way. Output
  formatting and exit codes follow [Output](#output).
- **`--timeout`.** `drain --timeout 2h` sets a drain deadline. When the deadline
  passes, the drain escalates to a stop, and `drain` reports the escalation and
  still exits with 0. Without `--timeout`, a drain waits indefinitely. The
  latest `drain` invocation sets the deadline.

## Configuration

Every setting is a key in the operator's YAML 1.2 config file (`--config`,
defaulting to `linewright.yaml` in the working directory), and some settings can
also appear in the repository settings file
([Repository settings file](#repository-settings-file)). Each place where a
setting can be specified is a layer. From highest to lowest precedence, the
layers are: command-line flag, environment variable, repository settings file,
operator config file and built-in default. During a trial, the trial's
configuration sits as a layer above every other
([Configurations](benchmarks.md#configurations)). For `session-env` and
`session-pass-env`, the repository settings file is not a layer; instead, the
repository's value is evaluated separately from the operator's value
([Session settings](#session-settings)).

| Setting | Default |
| --- | --- |
| `repo` (`owner/name`) | required |
| `poll-interval` | 60s |
| `webhook-address` | `0.0.0.0:8080` when the webhook secret is set; none otherwise |
| `ui-address` | `127.0.0.1:8081` |
| `public-url` (external URL where people reach the UI) | none: no UI |
| `google-client-id` | none: no sign-in with Google |
| `google-signup-domains` (domains) | none: no identity meets the rule |
| `github-client-id` | none: no sign-in with GitHub |
| `github-signup-orgs` (organizations, or `org/team` for a team) | none: no identity meets the rule |
| `manager` (`google:EMAIL`, `github:LOGIN`) | none |
| `done-window` | 7d |
| `max-runs` | 4 |
| `max-daily-cost` (US dollars: a number above 0, such as `50` or `12.50`; [Limits](runs.md#limits)) | none: no limit |
| `max-trials` | 1 |
| `work-dir` | `linewright/` under the user's data directory |
| `model` (`HARNESS/MODEL`, [Harnesses](sessions.md#harnesses)) | required for `serve` |
| `effort` (`low`, `medium`, `high`, `xhigh`, `max`) | medium |
| `session-env` (variables set in every session) | none |
| `session-pass-env` (variable names Linewright may forward to a session) | none |
| `secrets` (variable names) | none |
| `session-timeout` | 6h |
| `setup.command` ([Environment](sessions.md#environment)) | none |
| `setup.max-age` | 24h |
| `setup.timeout` | 60m |
| `maintenance` (command, [Maintenance](runs.md#maintenance)) | none |
| `result-retries` | 2 |
| `scorer` (scorer session settings, [Session settings](#session-settings)) | none: inherits pipeline settings |
| `require-label` | none: every issue and pull request |
| `log-format` (`text`, `json`) | `text` on a terminal, `json` otherwise |

- **Combining layers.** How layers combine depends on the setting's type: a
  scalar setting uses the value from the highest layer that sets it, a list
  setting concatenates entries from every layer, and a mapping setting merges
  keys across every layer while resolving each key's value from the highest
  layer that defines it.
- **Scalar and list flags.** Every scalar or list setting is also available as a
  command-line flag and an environment variable (`LINEWRIGHT_<FLAG>`).
- **Mapping flags.** A setting whose value is a key-value mapping can be passed
  as a repeatable command-line flag split at the first `=`, such as
  `--session-env NAME=value`, and has no corresponding environment variable. An
  entry without `=` or a duplicate key within a single layer is a startup error.
- **Dotted setting names.** A dotted setting name addresses a nested key inside
  a YAML mapping; for example, `setup.command` is `command` under `setup`. Its
  command-line flag and environment variable replace the dot with `-` or `_`:
  `--setup-command` and `LINEWRIGHT_SETUP_COMMAND`.
- **Empty keys and files.** A key with an empty value (such as `setup:` with
  nothing beneath it) sets nothing, as does a config file containing only
  comments.
- **Missing required settings.** When a required setting is missing, `--config`
  was not passed, and the working directory has no `linewright.yaml`, the
  startup error ends with "No config file was read: there is no
  `linewright.yaml` in DIR.", where DIR is the working directory.
- **Invalid values.** A value outside what a setting accepts—such as an invalid
  `effort`—causes a startup error when set in an operator layer
  ([Startup](repository.md#startup)), or a file validation error when set in the
  repository settings file
  ([Linewright's files](repository.md#linewrights-files)).
- **Settings for disabled features.** Setting a feature-specific option away
  from its default while that feature is disabled causes a startup error
  ([Startup](repository.md#startup)):
  - `webhook-address` without the webhook secret;
  - `ui-address` without `public-url`;
  - any identity-provider setting, or `manager`, without `public-url`;
  - an identity provider's sign-up rule or client secret without its client ID;
  - a `manager` value specifying a provider without a client ID.
- **Missing settings for enabled features.** Enabling a feature without its
  required companion settings is also a startup error:
  - `public-url` with an empty `ui-address`;
  - `public-url` without any identity provider's client ID;
  - an identity provider's client ID without its client secret.
- **Model and effort precedence.** Operator layers set the default `model` for
  the pipeline. A session's resolved `model` and `effort` take precedence over
  its environment variables and the harness's own settings, while leaving
  sub-agents' model and effort unset.
- **Credentials.** Credentials come exclusively from environment variables,
  reusing standard variables where available so Linewright picks up existing
  host variables: `GITHUB_TOKEN` or `GH_TOKEN` (matching `gh`) and each
  supported harness's credential variables ([Harnesses](sessions.md#harnesses)).
  Linewright-specific credentials use `LINEWRIGHT_WEBHOOK_SECRET`,
  `LINEWRIGHT_SESSION_GITHUB_TOKEN` for the dedicated session GitHub token
  ([Session capabilities](sessions.md#session-capabilities)), and
  `LINEWRIGHT_GOOGLE_CLIENT_SECRET` and `LINEWRIGHT_GITHUB_CLIENT_SECRET` for
  identity providers ([Signing in](access.md#signing-in)).
- **Linewright's GitHub token.** `serve` requires Linewright's GitHub token and
  exits with an error at startup if it is unset.
- **Time and duration syntax.** Timestamps and durations take the same input
  forms across settings and command-line arguments. A timestamp is either RFC
  3339 (`2026-10-14T12:00:00Z`) or a bare date (`2026-10-14`), interpreted as
  midnight UTC. Durations use the unit suffixes shown in setting defaults, such
  as `90s`, `30m`, `6h` or `7d`.

## Session settings

The session settings are `model`, `effort`, `session-timeout`, `session-env` and
`session-pass-env`. Each session resolves them from its worker
([Workers](pipeline.md#workers)).

- **Pipeline fallback.** Any session setting omitted by a worker falls back to
  the pipeline-wide value resolved across the configuration layers
  ([Configuration](#configuration)).
- **Worker and trial precedence.** A worker's setting replaces the pipeline-wide
  value, and in a trial, the trial configuration's setting replaces both
  ([Configurations](benchmarks.md#configurations)).
- **Repository and operator variables.** For `session-env` and
  `session-pass-env`, the repository value (from the trial configuration, worker
  or `config.yaml`) remains separate from the operator value (from the
  operator's layers):
  - **Passed variables.** The operator's `session-pass-env` defines which
    variables from Linewright's environment may be forwarded to a session, and
    the repository's `session-pass-env` selects which of those variables the
    session receives. When the repository's `session-pass-env` is empty,
    Linewright forwards none of them.
  - **Explicit variables.** The operator's `session-env` sets variables in every
    session, while the repository's `session-env` sets values for additional
    variable names.
  - **Disallowed names.** Any entry in the repository's `session-pass-env` not
    covered by the operator's `session-pass-env`, or any key in the repository's
    `session-env` already set by the operator's `session-env`, is an invalid
    value ([Configuration](#configuration)). An exact name covers itself, and a
    wildcard pattern covers every name or pattern sharing its prefix
    ([Environment variables](sessions.md#environment-variables)).
- **Scorer sessions.** A scorer session belongs to no worker. It reads its
  session settings from the `scorer` mapping in the operator's config file (the
  only layer that can set `scorer`), falling back to the pipeline-wide settings
  for any omitted key ([Scoring](benchmarks.md#scoring)).
- **Scorer variables.** Because `scorer` belongs to the operator, its
  `session-pass-env` and `session-env` take the place of the repository's
  values. Linewright forwards every variable listed in `scorer`'s
  `session-pass-env`, applies the operator's top-level `session-env`, and lets
  `scorer`'s `session-env` replace matching keys.
- **Invalid `scorer` values.** A `scorer` value that is not a mapping fails
  validation ([Configuration](#configuration)) with "`scorer` is VALUE, not a
  mapping of session settings". An unknown key inside `scorer` fails with
  "`scorer` has an unknown setting `KEY`: it accepts LIST", where LIST joins the
  backtick-quoted session setting names with ", ".

## Repository settings file

A repository configures pipeline-wide agent settings in
`.linewright/config.yaml` on its default branch, using the same YAML 1.2 format
as the operator's config file.

- **Allowed keys.** `config.yaml` accepts only the session settings
  ([Session settings](#session-settings)), the `setup` settings and
  `maintenance`, each for the pipeline as a whole. Any other key is an error
  because all remaining settings belong to the operator.
- **Validation errors.** An invalid `config.yaml` is reported as a pipeline file
  error ([Pipeline errors](pipeline.md#pipeline-errors)) using the matching
  message below:

  | Condition | Error message |
  | --- | --- |
  | Contains an operator-only setting | "the setting `KEY` is the operator's: the repository's file accepts LIST", where LIST lists the allowed keys (session settings first, followed by `maintenance` and `setup`) |
  | Contains any other unknown key | "the repository's file has an unknown setting `KEY`: the repository's file accepts LIST" |
  | `setup` is not a mapping | "the setting `setup` is VALUE, not a mapping: `setup` is a mapping accepting LIST; the command each session starts with is `maintenance`", where LIST lists the keys of `setup` |
  | `setup` contains an unknown key | "`setup` has an unknown setting `KEY`: it accepts LIST" |
  | Setting value has the wrong type | "the setting `KEY` is VALUE, not WHAT", where WHAT is "a string, number or boolean", "a mapping of variables' values such as `RUST_LOG: info`", or, for a list, what its entries must be |
  | List contains an invalid entry | "the setting `KEY` contains ENTRY, not WHAT" |
  | `session-env` maps a key to a non-string | "the setting `session-env` sets `NAME` to VALUE, not a string" |
  | `session-env` is a list | Same message as a wrong non-mapping type, followed by "; `session-pass-env` lists variables to pass" |
  | `session-pass-env` lists a variable not covered by the operator's `session-pass-env` | "the setting `session-pass-env` lists `NAME`, which the operator's `session-pass-env` does not cover" |
  | `session-env` sets a variable already set by the operator's `session-env` | "the setting `session-env` sets `NAME`, which the operator's `session-env` sets" |
  | Duration setting cannot be parsed | "the setting `KEY` is \"TEXT\": ERROR", where ERROR is the parser's error |
  | `effort` is not a valid effort value | "the setting `effort` is \"TEXT\": it is `low`, `medium`, `high`, `xhigh` or `max`" |
  | `model` is empty | "the setting `model` is empty: specify `HARNESS/MODEL`" |
  | `model` omits `/` or leaves the harness or model name empty | "the setting `model` is \"TEXT\": specify `HARNESS/MODEL`, such as `claude/opus`" |
  | `model` specifies an unknown harness | "the setting `model` specifies the harness `HARNESS`, which is not a harness: the harnesses are LIST" |
- **Loading and error handling.** `config.yaml` follows the same loading and
  fallback rules as every other file under `.linewright/`
  ([Linewright's files](repository.md#linewrights-files)).

## Secrets

Linewright prevents secrets from appearing in output produced by itself or its
sessions.

- **Redaction and push checks.** Before storing, logging or posting any output
  from Linewright or a session, Linewright replaces every secret with
  `[redacted]`. Linewright never modifies a session's commits or attachments;
  instead, it refuses to push any commit or upload any attachment containing a
  secret ([Runs](runs.md)). Redaction is best effort. Linewright neither redacts
  nor blocks secrets of 1 to 5 characters, logging a startup warning that lists
  each such variable, and ignores empty secrets.
- **Secret sources.** A secret is any credential Linewright reads
  ([Configuration](#configuration)), any credential carried by any supported
  harness's built-in pass-through variables
  ([Environment variables](sessions.md#environment-variables)), or the value of
  any variable matched by `secrets`.
- **`secrets` setting.** `secrets` lists environment variable names whose values
  are secrets. A name ending in `*` matches every variable with that prefix. An
  exact variable name (without `*`) that is unset or empty causes a startup
  error.

## Running

Linewright runs either directly on a machine or inside a container on any host
where `git`, `bash`, each harness the configuration and pipeline use
([Harnesses](sessions.md#harnesses)) and the project's toolchain are on `PATH`.
For container deployments, the operator builds an image containing those tools.

- **Base image.** A published base image serves as the starting point for an
  operator's container image and includes `lw` and standard tools agents expect,
  such as `git`, `gh`, `jq`, `python3` and `ripgrep`.
- **TLS.** Linewright listens over plain HTTP; operators who want TLS place a
  reverse proxy in front of it.
- **Certificate authorities.** Linewright trusts only the host's configured
  certificate authorities.
- **Reverse-proxy streaming.** Event streams instruct reverse proxies to forward
  each event unchanged as soon as Linewright sends it and to buffer or cache
  nothing. Each stream also sends data at least every 15 seconds so proxies do
  not close idle connections.
- **Operating systems.** Linewright runs on Linux and macOS.
- **Work directory.** `work-dir` belongs on a local filesystem
  ([Storage](architecture.md#storage)), and Linewright logs a startup warning
  when `work-dir` resides on a network filesystem.
- **`git` program.** At startup, Linewright resolves the underlying program
  invoked by `git` on its `PATH` once and runs that program directly from then
  on.

## Serving the UI

While `public-url` is set, `serve` serves the web UI ([Shell](shell.md)) on
`ui-address` (`host:port`), and people reach it at `public-url`.

- **Public URL path.** `public-url` must have no path component.
- **Access.** Only signed-in people can access the UI, each limited to what
  their role permits ([Access](access.md)).
- **Accepted `Host` headers.** `serve` answers only requests whose `Host` header
  matches the host of `public-url` (ignoring case, port and any trailing dot),
  returning `421 Misdirected Request` for all other requests.

## Screens

| Screen | Reached from | Purpose |
| --- | --- | --- |
| Server | Primary navigation ([Shell](shell.md)), or any hold or problem notice linking to Server | Inspect facts about the running Linewright server |

### Server

- **Address.** `/server`.
- **Layout.** A [card](components.md#card) (`w-fit max-w-full p-4`) containing
  [facts](components.md#facts) for every applicable
  [server fact](#server-facts), in table order. `COMMIT` is the first 12
  characters of the commit ID in [inline code](components.md#inline-code).

| Label | Value | Status ([Status text](components.md#status-text)) |
| --- | --- | --- |
| "Started" | when `serve` started | |
| "Polls" | "last TIME, next TIME", using "none yet" before the first poll and "due now" instead of "next TIME" while the first poll has not ended | |
| "Failed polls" | "1, TIME: ERROR" for one failed poll, or "N, the first TIME, the last TIME: ERROR" for more | failed |
| "Usage limit" | "HARNESS: in force until TIME", or "HARNESS: in force" when no reset time is known; one row per held harness | paused |
| "Cost today" | "$SPENT of $LIMIT", followed by ", no run starts until TIME" while the daily cost limit holds runs | paused while the daily cost limit holds runs |
| "Repository file" | "FILE: PROBLEM", with FILE in [inline code](components.md#inline-code) ([Pipeline errors](pipeline.md#pipeline-errors)); one row per unusable file | failed |
| "Drain" | "started TIME", followed by ", deadline TIME" when a deadline is set | paused |
| "Environment" | summary lines and kept builds, as detailed below | active state line only |
| "Working runs" | "N of M" | |
| "Trials and scorers of benchmark runs in flight" | "N of M" | |
| "Last webhook delivery accepted" | when the last webhook delivery was accepted, or "none yet" | |
| "Webhook deliveries refused" | count of refused webhook deliveries since `serve` started | |

- **Environment summary.** The "Environment" value stacks these lines:
  1. "built from COMMIT TIME", or "none yet" before the first successful build.
  2. "building since TIME", while a build is in progress.
  3. "the latest build failed TIME", when the latest ended build failed.

  The single line matching the first row below renders as a
  [status text](components.md#status-text) in that
  [status](design_system.md#status):

  | Condition | Line | Shows as |
  | --- | --- | --- |
  | A build is running | "building since TIME" | in flight |
  | The latest build failed | "the latest build failed TIME" | failed |
  | No environment exists yet | "none yet" | paused |
  | Otherwise | "built from COMMIT TIME" | done |

- **Environment builds.** Below the environment summary lines, Server lists the
  latest ended build, the latest failed build (when the latest ended build
  succeeded), and any build in progress, in that order. Each build renders in
  `font-mono` and `text-sm`:
  - **Build heading.** A line in `secondary-text` reading "build N: started
    TIME", followed by ", from COMMIT" when the build has a commit.
  - **Command line.** A [command entry](components.md#command-entry) with label
    `"setup"`. While a build is in progress, its output so far streams live in a
    `ml-6` expanded output block below the command line.

## Server log

`serve` logs every decision and action it takes; no other command writes a
server log.

- **Format.** `log-format` selects either readable text for a person tailing the
  log or structured JSON lines (`json`) for machines.
- **Logged events.** The server log includes:
  - while serving the UI, the UI listen address and every refused request with
    its reason;
  - when the UI is disabled, why `serve` is not serving it;
  - every authentication, authorization and action event specified in
    [Access](access.md), including who performed each action;
  - when webhooks are enabled, the webhook listen address, every accepted
    delivery with what it references, and every refused delivery with its
    reason.
- **First line.** The opening log line records the program's version and commit,
  matching `--version`.
- **Last line.** On a completed drain or stop, the closing log line records the
  exit and exit status; an immediate exit writes no closing line.

## Out of scope

- UI actions controlling `serve` or pipeline work, beyond resuming or discarding
  a failed run, capturing a run, and managing benchmarks and benchmark runs.
- Restrictions on values set in `.linewright/config.yaml`, such as an allowlist
  of models.
- Removing entries inherited from a lower configuration layer, such as
  unsetting a forwarded environment variable.
- Interpolating or composing setting values from other variables, such as
  prepending a directory to `PATH`.
- Setting global server options such as `max-runs` in `.linewright/config.yaml`
  (beyond `setup`).
- Release engineering (`docs/releasing.md`).
- Canceling an active drain; restarting `serve` after the drain finishes resumes
  work.
- A configuration setting that imposes a default timeout on every drain; each
  `drain` command specifies its own `--timeout`.
- A built-in command to back up `work-dir`.
- Running monitoring commands remotely without an SSH session or tunnel to
  Linewright's host.
- A dedicated liveness probe for container healthchecks or process supervisors.
- A structured per-item decision log separate from the server log.
- Commands that run isolated internal steps of Linewright so an agent modifying
  Linewright can verify its changes.

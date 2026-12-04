# Operation

Linewright is one self-contained server the operator runs where they choose,
directly on a machine or in a container for isolation.

For example, the operator runs Linewright on a server, in a container built
from Linewright's base image with the project's toolchain added.

## User Stories

1. As an operator, I want one binary configured by flags, environment variables
   or a config file, so that a deployment is reproducible.
2. As an operator, I want to run it directly on a machine or inside a container,
   so that I choose the isolation.
3. As an operator, I want to run it on Linux or macOS, so that I can run it on
   the machine I have.
4. As an operator, I want what Linewright does available as commands, so that I
   and coding agents can drive and debug it.
5. As an operator, I want the server's log to say what it is doing and why, so
   that I can debug it without GitHub.
6. As an operator, I want to replace the binary without wasting the work in
   flight, so that an upgrade costs no agent sessions.
7. As an operator, I want secrets kept out of what Linewright and its sessions
   produce, so that Linewright does not leak them.
8. As an operator, I want to see at a glance what Linewright is working on and
   what holds it back, such as the usage limit, so that I know whether it
   needs me.
9. As an agent, I want the monitoring commands' answers as compact text, and
   as JSON where I extract fields, so that I spend little context and can
   script against them.
10. As an operator away from Linewright's host, I want the same facts in the
    UI, so that I follow the pipeline from wherever I am.

## Commands

The command is `lw`.

| command               | what it does                                                             |
| --------------------- | ------------------------------------------------------------------------ |
| `serve`               | poll until drained or stopped (see [Stopping](#stopping))                |
| `drain`               | tell `serve` to drain (see [Stopping](#stopping))                        |
| `environment`         | show the environment and its builds (see [`lw environment`](sessions.md#lw-environment)) |
| `environment rebuild` | ask `serve` to build the environment now (see [Environment](sessions.md#environment)) |
| `status`              | show what Linewright is doing (see [`lw status`](#lw-status))            |
| `explain N`           | show where an item stands and why (see [`lw explain`](board.md#lw-explain)) |
| `runs [N]`            | list the runs (see [`lw runs`](runs.md#lw-runs))                         |
| `logs N`              | show a run's transcript (see [`lw logs`](runs.md#lw-logs))               |
| `export ID DIR`       | write run ID as plain files (see [`lw export`](runs.md#lw-export))       |
| `resume ID`           | resume the failed run ID (see [A failed run](runs.md#a-failed-run))      |
| `discard ID`          | discard the failed run ID (see [A failed run](runs.md#a-failed-run))     |
| `validate [DIR]`      | check a pipeline without running it (see [Checking a pipeline](pipeline.md#checking-a-pipeline)) |
| `capture ID`          | capture run ID as a task in a benchmark (see [Benchmarks](benchmarks.md))    |
| `benchmarks`, `benchmark`, `benchmark-run` | work with benchmarks and benchmark runs (see [Benchmarks](benchmarks.md#benchmarks-and-benchmark-runs-on-the-command-line)) |

- **`serve` does the work.** Every other command does none of Linewright's
  work itself. It asks `serve` to act, or it shows what Linewright knows or
  keeps.
- **Which `serve`.** A command asks the `serve` of the configured `repo` on
  the same host.
- **Without `serve`.** A command that asks `serve` to act fails when `serve`
  is not running.
- **The version.** `--version` names the version and the commit it was
  built from.
- **Conventions.** Every command follows the conventions of Unix command-line
  tools, such as its answer going to standard output and all else to
  standard error.
- **Errors outside a log.** A command that keeps no log, or fails before its
  log begins, says why in one line, `lw: <why>`.

## Monitoring commands

The monitoring commands let the operator, the maintainer or an agent see what
a running Linewright is doing and why, as `serve` itself sees it.

| command         | what it shows                                   | where                                          |
| --------------- | ----------------------------------------------- | ---------------------------------------------- |
| `status`        | what Linewright is doing and what holds it back | [`lw status`](#lw-status)                      |
| `explain N`     | where issue or pull request #N stands and why   | [`lw explain`](board.md#lw-explain)            |
| `runs [N]`      | the runs, all or #N's                           | [`lw runs`](runs.md#lw-runs)                   |
| `logs N`        | the transcript of #N's run                      | [`lw logs`](runs.md#lw-logs)                   |
| `environment`   | the environment and its builds' output          | [`lw environment`](sessions.md#lw-environment) |
| `export ID DIR` | run ID, written into DIR as plain files         | [`lw export`](runs.md#lw-export)               |

- **Without `serve`.** `status` and `explain` need it running; `runs`,
  `logs`, `environment` and `export` work either way.
- **Access.** File permissions: only `serve`'s user can open the socket.
- **The socket's path.** Derived from the repository, in a short per-user
  directory such as `$XDG_RUNTIME_DIR`.
- **Requests answered.** Only those whose `Host` is local: `localhost` or a
  loopback address, ignoring case, port and a trailing dot.

## `lw status`

`status` shows what Linewright is doing and what holds it back, in this
order:

1. Linewright itself: the facts in the table below.
2. Each run in flight: its run ID, item and stage, whether it is working or
   waiting, and how long it has run.
3. Each item that needs a person, and why, in one line ([Board](board.md)).

| Fact about Linewright                          | Shown                  |
| ---------------------------------------------- | ---------------------- |
| since when `serve` has run                     | always                 |
| the last poll and the next                     | always                 |
| the polls failed since the last that succeeded, with the last error | while there are any |
| the usage limit and when it resets             | while one is in force  |
| a file of the repository's Linewright cannot use, and its error ([Linewright's files](repository.md#linewrights-files)) | while there is one |
| the drain, since when, and its deadline if set | while one is under way |
| the environment: the commit it was built from and when, a build in progress and since when, and the latest build if it failed, with when ([Environment](sessions.md#environment)) | with a setup command |
| the working runs out of `max-runs`             | always                 |
| the trials and scorers of benchmark runs in flight out of `max-trials` | while there are any |
| the time of the last webhook delivery accepted | with webhooks on       |
| the webhook deliveries refused since `serve` started | with webhooks on |

Each fact has its text in `status`, one line, and its label and value on
[Server](#server). TIME is a time as [Output](#output) writes it, and
DURATION a duration. A line of `status` that shows a problem is red on a
terminal, and one that shows a hold is yellow.

| Fact | In `status` | On Server: label, then value |
| --- | --- | --- |
| since when `serve` has run | "serving since: TIME" | "Started", TIME |
| the last poll and the next | "last poll: TIME", or "last poll: none yet", then "next poll: TIME", or "next poll: due now" | "Polls", "last TIME, next TIME", with "none yet" for "last TIME" and "due now" for "next TIME" where there is none |
| the polls failed | "polls failed: 1 at TIME: ERROR" for one, "polls failed: N since TIME, the last at TIME: ERROR" for more | "Failed polls", "1, TIME: ERROR" for one, "N, the first TIME, the last TIME: ERROR" for more |
| the usage limit | "usage limit: in force until TIME", or "usage limit: in force" with no reset time known | "Usage limit", "in force until TIME", or "in force" |
| a file that Linewright cannot use | "repository file Linewright cannot use: FILE: PROBLEM" | "Repository file", "FILE: PROBLEM", FILE in code font ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)) |
| the drain | "drain: under way since TIME", then "; deadline TIME" if set | "Drain", "started TIME", then ", deadline TIME" if set |
| the environment | "environment: built from COMMIT TIME", or "environment: none yet", then "environment build: in progress since TIME" and "environment build: the latest failed TIME" while they hold | "Environment", a line "built from COMMIT TIME" or "none yet", then "building since TIME" and "the latest build failed TIME" while they hold, then the builds as [`lw environment`](sessions.md#lw-environment) shows them |
| the working runs | "working runs: N of M" | "Working runs", "N of M" |
| the trials and scorers in flight | "trials and scorers of benchmark runs in flight: N of M" | "Trials and scorers of benchmark runs in flight", "N of M" |
| the last webhook delivery accepted | "last webhook delivery accepted: TIME", or "last webhook delivery accepted: none yet" | "Last webhook delivery accepted", TIME, or "none yet" |
| the webhook deliveries refused | "webhook deliveries refused: N" | "Webhook deliveries refused", N |

COMMIT is the first 12 characters of the commit's ID, in code font.

The lines after the facts are one for each run in flight, as
[`lw runs`](runs.md#lw-runs) writes a run, and one for each item that needs a
person: "#N: needs a person, its last run failed — TITLE" for an item whose
last run failed, and "#N: needs a person, it has the label `ready-for-human` —
TITLE" for any other. The three parts are apart by an empty line.

## Output

The commands print text whether or not their output is a terminal: one fact
per line as `label: value`, items as `#N`, runs by run ID, and colour only on
a terminal.

- **Times and durations.** A time is written as "2026-10-14 12:00:00 UTC".
  A duration is written as under [Times](design_system.md#times).
- **Cut lists.** A list cut to a limit ends with a line saying how many
  entries it left out and how to show them.
- **`--json`.** It prints the same answer as JSON; `logs --json` prints one
  JSON object per transcript entry and line, two for an entry that runs when
  followed. Each of a tool call's objects carries the ID the agent gives the
  call, and a sub-agent's objects carry the ID of the call that started it.
- **Exit status.** It is:

  | status | meaning                                      |
  | ------ | -------------------------------------------- |
  | 0      | success                                      |
  | 1      | any other error                              |
  | 2      | the command line is wrong                    |
  | 3      | `serve` is not running for the repository    |
  | 4      | no such item or run                          |

## Stopping

`serve` ends in one of three ways, each more abrupt than the last: a drain,
which wastes no work; a stop, which keeps unfinished work; and an exit at
once.

| State    | Event                                    | Next     | Effect                                                                              |
| -------- | ---------------------------------------- | -------- | ----------------------------------------------------------------------------------- |
| serving  | SIGTERM, SIGINT (Ctrl-C) or `drain`      | draining | holds runs as under [Holds](runs.md#holds); exits once no run is working |
| serving  | SIGQUIT                                  | stopping | ends the session of each working run, once the action in progress is done; the runs stay in flight and go on at the next start ([Ending](runs.md#ending)); exits once the sessions have ended |
| draining | `drain`                                  | draining | nothing more                                                                        |
| draining | SIGTERM, SIGINT, SIGQUIT or the deadline | stopping | as from serving                                                                     |
| stopping | `drain`                                  | stopping | nothing more                                                                        |
| stopping | SIGTERM, SIGINT or SIGQUIT               | exited   | at once                                                                             |

- **Logging a signal.** `serve` logs the way a signal takes and that the
  next signal takes the next one.
- **Exiting.** Once no run is working, Linewright waits however long for
  what is left before it exits, such as the removal of a clone
  ([Where a run works](runs.md#where-a-run-works)).
- **Logging the waits.** Linewright logs each thing it waits for before it
  exits as the wait begins, and how long it took as it ends.
- **Draining.** All else `serve` does goes on until it exits, polls and
  deliveries included, and it waits for every working run however long,
  one waiting out the usage limit included.
- **Exit status.** 0 after a drain or a stop; 128 plus the signal's number
  after an exit at once.
- **`drain`.** `drain` asks `serve` to drain, prints the runs it waits for and
  each as it ends, then each thing `serve` waits for before it exits and each
  as it ends, and returns once `serve` has exited; `--no-wait` returns once
  `serve` has taken the request. Ending `drain` itself leaves the drain in
  place, and a `drain` sent to a `serve` already draining or stopping says so
  and waits the same way. Its output and exit statuses are the monitoring
  commands' ([Output](#output)).
- **`--timeout`.** `drain --timeout 2h` sets a deadline, after which the
  drain becomes a stop; `drain` still returns 0, saying so. Without one, a
  drain waits however long. The latest `drain` sets the deadline.

## Configuration

Every setting is a key in the operator's config file, in YAML 1.2 (`--config`,
default `linewright.yaml` in the working directory); some are also keys in the
repository's file ([The repository's file](#the-repositorys-file)). Each place a
setting is set is a layer, highest first: flag, environment variable, the
repository's file, the operator's file, default. In a trial, a configuration
overrides them all ([Configurations](benchmarks.md#configurations)). For
`session-env` and `session-pass-env`, the repository's file is no layer: the
repository's value is a setting apart from the operator's
([Session settings](#session-settings)).

| setting                                      | default                                     |
| -------------------------------------------- | ------------------------------------------- |
| `repo` (`owner/name`)                        | required                                    |
| `poll-interval`                              | 60s                                         |
| `webhook-address`                            | `0.0.0.0:8080` with the webhook secret set; none without it |
| `ui-address`                                 | `127.0.0.1:8081`                            |
| `public-url` (the URL people reach the UI at) | none: no UI                                |
| `google-client-id`                           | none: no sign-in with Google                |
| `google-signup-domains` (domains)            | none: no identity meets the rule            |
| `github-client-id`                           | none: no sign-in with GitHub                |
| `github-signup-orgs` (organizations, `org/team` for a team) | none: no identity meets the rule |
| `manager` (`google:EMAIL`, `github:LOGIN`)   | none                                        |
| `done-window`                                | 7d                                          |
| `max-runs`                                   | 4                                           |
| `max-trials`                                | 1                                           |
| `work-dir`                                   | `linewright/` under the user's data directory |
| `model`                                      | required, for `serve`                       |
| `effort` (`low`, `medium`, `high`, `xhigh`, `max`) | medium                                |
| `session-env` (variables' values, set in every session) | none                             |
| `session-pass-env` (the names of the variables that a session may be given) | none         |
| `secrets` (variable names)                   | none                                        |
| `session-timeout`                            | 6h                                          |
| `setup.command` ([Environment](sessions.md#environment)) | none                            |
| `setup.max-age`                              | 24h                                         |
| `setup.timeout`                              | 60m                                         |
| `maintenance` (a command, [Maintenance](runs.md#maintenance)) | none                       |
| `result-retries`                             | 1                                           |
| `scorer` (the session settings of a scorer, [Session settings](#session-settings)) | none: the whole pipeline's |
| `require-label`                              | none: every issue and pull request          |
| `log-format` (`text`, `json`)                | `text` on a terminal, `json` otherwise      |

- **Combining layers.** A setting's value combines what every layer sets, by
  what the setting holds: a value is the highest layer's, a list holds the
  entries of every layer, and a mapping holds the names of every layer, each
  name's value combined as a value is.
- **A value or a list.** A setting that holds one is also a flag and an
  environment variable (`LINEWRIGHT_<FLAG>`).
- **A mapping of values.** A setting that holds one is also a flag, given once
  per entry and split at the first `=`, such as `--session-env NAME=value`,
  and has no environment variable. An entry without `=`, or a name given
  twice in one layer, is an error at startup.
- **A mapping of settings.** A setting whose name holds a dot is a key in the
  mapping under the part before the dot, such as `setup.command`, which is
  `command` under `setup`. Its flag and environment variable name it with the
  dot as a `-`: `--setup-command` and `LINEWRIGHT_SETUP_COMMAND`.
- **No value.** A key with no value, such as `setup:` with nothing under it,
  sets nothing, and so does a config file that holds nothing but comments.
- **A required setting that is missing.** Where `--config` is not given and
  the working directory has no `linewright.yaml`, the error for the setting
  ends with "No config file was read: there is no `linewright.yaml` in DIR.",
  where DIR is the working directory.
- **A wrong value.** A setting whose value is not one it takes, such as an
  `effort` outside its levels, is an
  error: at startup in the operator's layers
  ([Startup](repository.md#startup)), and a file with an error in the
  repository's ([Linewright's files](repository.md#linewrights-files)).
- **A feature's settings.** A setting that only one feature uses is an error
  at startup when it is not at its default while that feature is off
  ([Startup](repository.md#startup)):
  - `webhook-address` without the webhook secret;
  - `ui-address` without `public-url`;
  - an identity provider's settings, or `manager`, without `public-url`;
  - a provider's sign-up rule or client secret without its client ID;
  - `manager` naming a provider without a client ID.
- **Settings a feature needs.** A feature that is on without a setting it
  needs is an error at startup:
  - `public-url` with `ui-address` empty;
  - `public-url` without an identity provider's client ID;
  - a provider's client ID without its client secret.
- **Model and effort.** The operator's layers set `model` for the whole
  pipeline. A session's model and effort win over what the session's
  environment variables and the harness's own settings say.
  Linewright sets no model or effort for a session's sub-agents.
- **Credentials come from environment variables only.** They are the environment
  variables their tools already use, so an existing setup is picked up:
  `GITHUB_TOKEN` or `GH_TOKEN` as `gh` reads them, and `ANTHROPIC_API_KEY`. The
  webhook secret has no such variable and is `LINEWRIGHT_WEBHOOK_SECRET`, and
  the GitHub token agent sessions are given in place of Linewright's
  ([What a session has](sessions.md#what-a-session-has)) is
  `LINEWRIGHT_SESSION_GITHUB_TOKEN`. The identity providers' client secrets
  ([Signing in](access.md#signing-in)) are `LINEWRIGHT_GOOGLE_CLIENT_SECRET`
  and `LINEWRIGHT_GITHUB_CLIENT_SECRET`.
- **Linewright's GitHub token.** `serve` needs Linewright's GitHub token.
  Without that token, it exits with an error at startup.
- **Times and durations.** Every time and duration given to Linewright, as a
  setting or as a command's argument, takes the same forms: a time in RFC
  3339 (`2026-10-14T12:00:00Z`) or a date, taken as midnight UTC
  (`2026-10-14`), and a duration as the settings' defaults write one, such as
  `90s`, `30m`, `6h` or `7d`.

## Session settings

The session settings are `model`, `effort`, `session-timeout`, `session-env`
and `session-pass-env`. A session takes them from its worker
([Workers](pipeline.md#workers)).

- **A setting that the worker leaves out** is the whole pipeline's: the value
  that the layers give ([Configuration](#configuration)).
- **A worker's own value** takes the place of what the layers give. In a
  trial, the configuration's value takes the place of both
  ([Configurations](benchmarks.md#configurations)).
- **The repository's variables.** For `session-env` and `session-pass-env`,
  the repository's value is the one that the worker, the configuration or
  `config.yaml` gives, as above. The operator's value, from its layers, is a
  setting apart:
  - **Passed.** The operator's `session-pass-env` names the variables of
    Linewright's environment that a session may be given. The repository's
    names those that the session is given. Where the repository's names
    none, the session is given none of them.
  - **Set.** The operator's `session-env` sets its values in every session.
    The repository's sets values for other names.
  - **A name that the operator's does not allow.** A name in the
    repository's `session-pass-env` that the operator's does not cover, or a
    name in the repository's `session-env` that the operator's sets, is a
    wrong value ([Configuration](#configuration)). A name covers itself, and
    a pattern covers each name and each pattern that starts with its prefix
    ([Environment variables](sessions.md#environment-variables)).
- **The scorer.** The session of a scorer is of no worker. It takes the
  session settings from the mapping at `scorer` in the operator's config
  file, which has the session settings as its keys, and what that mapping
  leaves out from the whole pipeline ([Scoring](benchmarks.md#scoring)). The
  mapping is the operator's: its `session-pass-env` names variables of
  Linewright's environment as the operator's own does. `scorer` is set only
  in the operator's config file. A `scorer` that is not a mapping is a wrong
  value ([Configuration](#configuration)): "`scorer` is VALUE, not a mapping
  of session settings". A key of it that is not a session setting is one too:
  "`scorer` has an unknown setting `KEY`: it holds LIST", where LIST is the
  session settings, each in backticks, joined by ", ".

## The repository's file

The repository configures the work its agents do in `.linewright/config.yaml`
on its default branch, the same YAML as the operator's file.

- **Its keys.** The session settings ([Session settings](#session-settings)),
  the `setup` settings and `maintenance`, each for the whole pipeline. Any
  other key is an error: the rest of the settings are the operator's.
- **Its problems.** A problem in `config.yaml` is a problem of a pipeline's
  files ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)).
  Its text is one of these:

  | The file | The problem |
  | --- | --- |
  | has a key that is a setting of the operator's | "the setting `KEY` is the operator's: the repository's file holds LIST", where LIST is each key that it takes, as a list, with the session settings first, then `maintenance` and `setup` |
  | has any other key | "the repository's file has an unknown setting `KEY`: the repository's file holds LIST" |
  | has `setup` that is not a mapping | "the setting `setup` is VALUE, not a mapping: `setup` is a mapping holding LIST; the command each session starts with is `maintenance`", where LIST is the keys of `setup` |
  | has a key in `setup` that it does not take | "`setup` has an unknown setting `KEY`: it holds LIST" |
  | has a setting whose value is not one it takes | "the setting `KEY` is VALUE, not WHAT", where WHAT is "a string, number or boolean", "a mapping of variables' values such as `RUST_LOG: info`", or for a list, what its entries are |
  | has an entry in a list that is not one it takes | "the setting `KEY` holds ENTRY, not WHAT" |
  | has a `session-env` entry that is not a string | "the setting `session-env` sets `NAME` to VALUE, not a string" |
  | has `session-env` that is a list | as for a value that is not a mapping, then "; `session-pass-env` names variables to pass" |
  | has a `session-pass-env` name that the operator's does not cover | "the setting `session-pass-env` names `NAME`, which the operator's `session-pass-env` does not cover" |
  | has a `session-env` name that the operator's sets | "the setting `session-env` sets `NAME`, which the operator's `session-env` sets" |
  | has a duration that is not one | "the setting `KEY` is \"TEXT\": ERROR", where ERROR is the parser's |
  | has an `effort` that is not a level | "the setting `effort` is \"TEXT\": it is `low`, `medium`, `high`, `xhigh` or `max`" |
  | has an empty `model` | "the setting `model` is empty: it names a model" |
- **When it is read, and a file with an error.** As for every file of
  Linewright's in the repository
  ([Linewright's files](repository.md#linewrights-files)).

## Secrets

Linewright keeps secrets out of what it and its sessions produce.

- **Secrets are redacted.** Linewright replaces each secret with `[redacted]`
  in what it and its sessions produce, before it keeps, logs or posts this
  output. It never changes a session's commits or attachments: it refuses to
  push or upload one that holds a secret ([Runs](runs.md)). Redaction is best
  effort. A secret of 1 to 5 characters is neither redacted nor refused,
  which Linewright warns of at startup, naming its variable; an empty one is
  ignored.
- **A secret** is a credential Linewright reads
  ([Configuration](#configuration)) or passes to a session
  ([Environment variables](sessions.md#environment-variables)), or the value of
  a variable `secrets` names.
- **The `secrets` setting.** `secrets` names the variables whose values are
  secrets; a name ending in `*` names every variable with that prefix. A name
  without `*` whose variable is unset or empty is an error at startup.

## Running

Linewright runs wherever `git`, `bash`, the harness and the project's
toolchain are on the path: directly on a machine, or in a container whose
image the operator builds with those in it.

- **The base image.** A published base image (`lw`, the harness, and the
  tools coding agents expect, such as `git`, `gh`, `jq`, `python3` and
  `ripgrep`) is the starting point for the operator's image.
- **TLS.** Linewright listens over plain HTTP; TLS, where wanted, is a
  reverse proxy's in front.
- **Certificate authorities.** Linewright trusts the host's certificate
  authorities, and only those.
- **Behind a proxy.** Event streams ask a reverse proxy in front to pass each
  event on as it is sent, unchanged, and to keep no copy, and send something
  at least every 15 seconds, so that the proxy never closes one as idle.
- **Systems.** Unix-like systems: Linux and macOS.
- **The work directory.** It is on a local filesystem
  ([Storage](architecture.md#storage)). As it starts, Linewright warns when the
  work directory is on a network filesystem.
- **git.** Linewright finds, once, the git binary that the `git` on its path
  runs, and runs that binary directly from then on.

## Serving the UI

`serve` serves the UI ([Shell](shell.md)) on `ui-address`, a host and port,
while `public-url` is set. People reach the UI at `public-url`.

- **The public URL.** It has no path.
- **Access.** The people that Linewright signs in, each with what their role
  allows ([Access](access.md)).
- **Requests answered.** Only those whose `Host` is the public URL's host,
  compared ignoring case, port and a trailing dot. The others get 421
  Misdirected Request.

## Screens

| Screen | Reached from                                                                                      | Purpose                               |
| ------ | ------------------------------------------------------------------------------------------------- | ------------------------------------- |
| Server | the navigation ([Shell](shell.md)), and the notice of a hold or problem it tells more of | see the facts about Linewright itself |

### Server

- **Address.** `/server`.
- **Layout.** The facts about Linewright itself, as
  [facts](components.md#facts) in a [card](components.md#card).
- **The facts.** Server shows each fact about Linewright that `status` shows,
  when `status` shows it ([`lw status`](#lw-status)). It shows the environment
  with its builds, as `environment` shows them
  ([`lw environment`](sessions.md#lw-environment)).
- **Builds.** A build of the environment shows as the maintenance command's
  entry of a [transcript](components.md#transcript) does, and opens the same
  way; a build in progress is followed.
- **The environment's status.** The environment's value is a status, that of
  the first row below that holds ([Status](design_system.md#status)), as a
  [status text](components.md#status-text).

  | The environment                 | Shows as  |
  | ------------------------------- | --------- |
  | a build runs                    | in flight |
  | its latest build failed         | failed    |
  | there is no environment yet     | paused    |
  | otherwise                       | done      |

## The log

`serve` logs each decision and action. Every other command logs nothing.

- **Format.** The log is readable for a person tailing it and structured
  (JSON lines) for machines, by the `log-format` setting.
- **What `serve` logs.** It includes:
  - while `serve` serves the UI, its address and each request it refuses and
    why;
  - why `serve` serves no UI, while it serves none;
  - what [Access](access.md) says it logs, such as who did each action;
  - with webhooks on, the address it listens on for them, each delivery and
    what it names, and each delivery refused and why.
- **The first line.** It names the version and the commit, as `--version`
  does.
- **The last line.** It is the exit, with the exit status. An exit at once
  logs no such line.

## Out of scope

- Acting from the UI on `serve` or on the work, but for resuming or
  discarding a failed run, capturing a run, and for benchmarks and benchmark
  runs.
- Caps on what the repository's file may set, such as the models it may
  choose.
- A layer taking away what a lower one sets, such as a variable it passes.
- A value built from other variables, such as a `PATH` with a directory
  added.
- The settings that hold for every run, such as `max-runs`, in the
  repository's file, other than the `setup` settings.
- How Linewright is released (`docs/releasing.md`).
- Calling off a drain; the restart it ends in takes the work up again.
- A setting that bounds every drain; the bound is each request's.
- A command that backs up the work directory.
- The monitoring commands from another host, but through a shell on, or a
  tunnel to, Linewright's host.
- A liveness check for a container healthcheck or a supervisor.
- A record of each decision Linewright makes on an item; the log holds them.
- Direction, not the first version: commands that run single pieces of
  Linewright, so that a coding agent changing Linewright can verify its change.

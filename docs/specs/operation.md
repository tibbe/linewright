# Operation

Linewright is one self-contained server that the operator runs where the
operator chooses: directly on a machine, or in a container for isolation.

For example, the operator runs Linewright on a server, in a container built
from Linewright's base image with the project's toolchain added.

## User Stories

1. As an operator, I want one binary that I configure by flags, environment
   variables or a config file, so that a deployment is reproducible.
2. As an operator, I want to run Linewright directly on a machine or inside a
   container, so that I choose the isolation.
3. As an operator, I want to run Linewright on Linux or macOS, so that I can
   run Linewright on the machine that I have.
4. As an operator, I want what Linewright does to be available as commands, so
   that I and coding agents can drive and debug Linewright.
5. As an operator, I want the server's log to say what the server does and
   why, so that I can debug the server without GitHub.
6. As an operator, I want to replace the binary and waste none of the work in
   flight, so that an upgrade costs no agent sessions.
7. As an operator, I want Linewright to keep secrets out of what Linewright
   and Linewright's sessions produce, so that Linewright does not leak the
   secrets.
8. As an operator, I want to see at a glance what Linewright works on and what
   holds Linewright back, such as the usage limit, so that I know whether
   Linewright needs me.
9. As an agent, I want the answers of the monitoring commands as compact text,
   and as JSON where I extract fields, so that I spend little context and can
   script against the answers.
10. As an operator away from Linewright's host, I want the same facts in the
    UI, so that I follow the pipeline from wherever I am.

## Commands

The command is `lw`.

| command               | what it does                                                             |
| --------------------- | ------------------------------------------------------------------------ |
| `serve`               | poll until a drain or a stop ends `serve` (see [Stopping](#stopping))           |
| `drain`               | tell `serve` to drain (see [Stopping](#stopping))                        |
| `environment`         | show the environment and the environment's builds (see [`lw environment`](sessions.md#lw-environment)) |
| `environment rebuild` | ask `serve` to build the environment now (see [Environment](sessions.md#environment)) |
| `status`              | show what Linewright does (see [`lw status`](#lw-status))                |
| `explain N`           | show where an item stands and why (see [`lw explain`](board.md#lw-explain)) |
| `runs [N]`            | list the runs (see [`lw runs`](runs.md#lw-runs))                         |
| `logs N`              | show a run's transcript (see [`lw logs`](runs.md#lw-logs))               |
| `export ID DIR`       | write run ID as plain files (see [`lw export`](runs.md#lw-export))       |
| `resume ID`           | resume the failed run ID (see [A failed run](runs.md#a-failed-run))      |
| `discard ID`          | discard the failed run ID (see [A failed run](runs.md#a-failed-run))     |
| `validate [DIR]`      | check a pipeline and run nothing (see [Checking a pipeline](pipeline.md#checking-a-pipeline)) |
| `capture ID`          | capture run ID as a task in a benchmark (see [Benchmarks](benchmarks.md))    |
| `benchmarks`, `benchmark`, `benchmark-run` | work with benchmarks and benchmark runs (see [Benchmarks](benchmarks.md#benchmarks-and-benchmark-runs-on-the-command-line)) |

- **`serve` does the work.** Every other command does none of Linewright's
  work itself. Such a command asks `serve` to act, or shows what Linewright
  knows or keeps.
- **Which `serve`.** A command asks the `serve` of the configured `repo` on
  the same host.
- **Without `serve`.** A command that asks `serve` to act fails when `serve`
  does not run.
- **The version.** `--version` names the version and the commit that the
  binary comes from.
- **Conventions.** Every command follows the conventions of Unix command-line
  tools. For example, a command writes the command's answer to standard
  output, and writes everything else to standard error.
- **Errors outside a log.** A command that keeps no log, or that fails before
  the command's log begins, says why in one line: `lw: <why>`.

## Monitoring commands

The monitoring commands let the operator, the maintainer or an agent see what
a running Linewright does and why, as `serve` itself sees the work.

| command         | what the command shows                          | where                                          |
| --------------- | ----------------------------------------------- | ---------------------------------------------- |
| `status`        | what Linewright does and what holds Linewright back | [`lw status`](#lw-status)                  |
| `explain N`     | where issue or pull request #N stands and why   | [`lw explain`](board.md#lw-explain)            |
| `runs [N]`      | all the runs, or the runs of #N                 | [`lw runs`](runs.md#lw-runs)                   |
| `logs N`        | the transcript of the run of #N                 | [`lw logs`](runs.md#lw-logs)                   |
| `environment`   | the environment and the output of the environment's builds | [`lw environment`](sessions.md#lw-environment) |
| `export ID DIR` | run ID, written into DIR as plain files         | [`lw export`](runs.md#lw-export)               |

- **Without `serve`.** `status` and `explain` need a running `serve`. `runs`,
  `logs`, `environment` and `export` work whether or not `serve` runs.
- **Access.** The file permissions of the socket let only the user of `serve`
  open the socket.
- **The socket's path.** Linewright derives the socket's path from the
  repository. The socket is in a short per-user directory, such as
  `$XDG_RUNTIME_DIR`.
- **Requests answered.** `serve` answers only the requests whose `Host` is
  local: `localhost` or a loopback address. The comparison ignores case, port
  and a trailing dot.

## `lw status`

`status` shows what Linewright does and what holds Linewright back, in this
order:

1. Linewright itself: the facts in the table below.
2. Each run in flight: the run's ID, item and stage, whether the run is
   working or waiting, and how long the run has run.
3. Each item that needs a person, and why, in one line ([Board](board.md)).

| Fact about Linewright                          | Shown                  |
| ---------------------------------------------- | ---------------------- |
| since when `serve` has run                     | always                 |
| the last poll and the next poll                | always                 |
| the polls that failed since the last poll that succeeded, with the last error | while there are any |
| the usage limit and when the usage limit resets | while a usage limit is in force |
| a file of the repository that Linewright cannot use, and the file's error ([Linewright's files](repository.md#linewrights-files)) | while there is such a file |
| the drain, since when the drain is under way, and the drain's deadline if the drain has one | while a drain is under way |
| the environment: the commit that Linewright built the environment from and when, a build in progress and since when, and the latest build if that build failed, with when ([Environment](sessions.md#environment)) | with a setup command |
| the working runs out of `max-runs`             | always                 |
| the trials and scorers of benchmark runs in flight out of `max-trials` | while there are any |
| the time of the last webhook delivery that Linewright accepted | with webhooks on |
| the webhook deliveries that Linewright refused since `serve` started | with webhooks on |

Each fact has a text in `status`, on one line, and a label and a value on
[Server](#server). TIME is a time as [Output](#output) writes a time, and
DURATION is a duration. On a terminal, a line of `status` that shows a problem
is red, and a line that shows a hold is yellow.

| Fact | In `status` | On Server: label, then value |
| --- | --- | --- |
| since when `serve` has run | "serving since: TIME" | "Started", TIME |
| the last poll and the next poll | "last poll: TIME", or "last poll: none yet", then "next poll: TIME", or "next poll: due now" | "Polls", "last TIME, next TIME", with "none yet" for "last TIME" and "due now" for "next TIME" where there is no such poll |
| the polls that failed | "polls failed: 1 at TIME: ERROR" for one, "polls failed: N since TIME, the last at TIME: ERROR" for more | "Failed polls", "1, TIME: ERROR" for one, "N, the first TIME, the last TIME: ERROR" for more |
| the usage limit | "usage limit: in force until TIME", or "usage limit: in force" when no reset time is known | "Usage limit", "in force until TIME", or "in force" |
| a file that Linewright cannot use | "repository file Linewright cannot use: FILE: PROBLEM" | "Repository file", "FILE: PROBLEM", FILE in code font ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)) |
| the drain | "drain: under way since TIME", then "; deadline TIME" if the drain has a deadline | "Drain", "started TIME", then ", deadline TIME" if the drain has a deadline |
| the environment | "environment: built from COMMIT TIME", or "environment: none yet", then "environment build: in progress since TIME" and "environment build: the latest failed TIME" while those facts hold | "Environment", a line "built from COMMIT TIME" or "none yet", then "building since TIME" and "the latest build failed TIME" while those facts hold, then the builds as [`lw environment`](sessions.md#lw-environment) shows the builds |
| the working runs | "working runs: N of M" | "Working runs", "N of M" |
| the trials and scorers in flight | "trials and scorers of benchmark runs in flight: N of M" | "Trials and scorers of benchmark runs in flight", "N of M" |
| the last webhook delivery that Linewright accepted | "last webhook delivery accepted: TIME", or "last webhook delivery accepted: none yet" | "Last webhook delivery accepted", TIME, or "none yet" |
| the webhook deliveries that Linewright refused | "webhook deliveries refused: N" | "Webhook deliveries refused", N |

COMMIT is the first 12 characters of the commit's ID, in code font.

After the facts come a line for each run in flight, as
[`lw runs`](runs.md#lw-runs) writes a run, and a line for each item that needs
a person. The line of an item whose last run failed is "#N: needs a person,
its last run failed — TITLE". The line of any other item that needs a person
is "#N: needs a person, it has the label `ready-for-human` — TITLE". An empty
line separates the three parts.

## Output

The commands print text, whether or not the output of the commands is a
terminal. The text has one fact on each line as `label: value`, items as `#N`,
runs by run ID, and colour only on a terminal.

- **Times and durations.** Linewright writes a time as "2026-10-14 12:00:00
  UTC". Linewright writes a duration as under [Times](design_system.md#times).
- **Cut lists.** A list that Linewright cuts to a limit ends with a line. The
  line says how many entries the list left out, and how to show those entries.
- **`--json`.** `--json` prints the same answer as JSON. `logs --json` prints
  one JSON object for each transcript entry and line. With `--follow`,
  `logs --json` prints two objects for an entry that runs. Each object of a
  tool call carries the ID that the agent gives the call. The objects of a
  sub-agent carry the ID of the call that started the sub-agent.
- **Exit status.** The exit status is:

  | status | meaning                                      |
  | ------ | -------------------------------------------- |
  | 0      | success                                      |
  | 1      | any other error                              |
  | 2      | the command line is wrong                    |
  | 3      | `serve` is not running for the repository    |
  | 4      | no such item or run                          |

## Stopping

`serve` ends in one of three ways, and each way is more abrupt than the way
before it: a drain, which wastes no work; a stop, which keeps unfinished work;
and an exit at once.

| State    | Event                                    | Next     | Effect                                                                              |
| -------- | ---------------------------------------- | -------- | ----------------------------------------------------------------------------------- |
| serving  | SIGTERM, SIGINT (Ctrl-C) or `drain`      | draining | `serve` holds runs as under [Holds](runs.md#holds), and exits once no run is working |
| serving  | SIGQUIT                                  | stopping | `serve` ends the session of each working run, once the action in progress is done; the runs stay in flight, and go on at the next start ([Ending](runs.md#ending)); `serve` exits once the sessions have ended |
| draining | `drain`                                  | draining | nothing more                                                                        |
| draining | SIGTERM, SIGINT, SIGQUIT or the deadline | stopping | as from serving                                                                     |
| stopping | `drain`                                  | stopping | nothing more                                                                        |
| stopping | SIGTERM, SIGINT or SIGQUIT               | exited   | `serve` exits at once                                                               |

- **Logging a signal.** When a signal comes, `serve` logs the way to end that
  the signal takes, and that the next signal takes the next way.
- **Exiting.** Once no run is working, Linewright waits however long for what
  is left before Linewright exits, such as the removal of a clone
  ([Where a run works](runs.md#where-a-run-works)).
- **Logging the waits.** Linewright logs each thing that Linewright waits for
  before Linewright exits. Linewright logs the thing when the wait begins, and
  logs how long the wait took when the wait ends.
- **Draining.** Everything else that `serve` does goes on until `serve` exits,
  including polls and deliveries. `serve` waits for every working run however
  long, including a run that waits out the usage limit.
- **Exit status.** `serve` exits with 0 after a drain or a stop, and with 128
  plus the signal's number after an exit at once.
- **`drain`.** `drain` asks `serve` to drain. `drain` prints the runs that the
  drain waits for, and prints each run as the run ends. Then `drain` prints each
  thing that `serve` waits for before `serve` exits, and prints each thing as
  the thing ends. `drain` returns once `serve` has exited. With `--no-wait`,
  `drain` returns once `serve` has taken the request. When someone ends the
  `drain` command itself, the drain stays in place. A `drain` sent to a `serve`
  that already drains or stops says so, and waits the same way. The output and
  the exit statuses of `drain` are those of the monitoring commands
  ([Output](#output)).
- **`--timeout`.** `drain --timeout 2h` sets a deadline. After the deadline,
  the drain becomes a stop, and `drain` still returns 0 and says so. Without a
  deadline, a drain waits however long. The latest `drain` sets the deadline.

## Configuration

Every setting is a key in the operator's config file, in YAML 1.2 (`--config`,
by default `linewright.yaml` in the working directory). Some settings are also
keys in the repository's file
([The repository's file](#the-repositorys-file)). Each place where a setting
can be set is a layer. From the highest layer to the lowest, the layers are:
flag, environment variable, the repository's file, the operator's file,
default. In a trial, a configuration overrides all the layers
([Configurations](benchmarks.md#configurations)). For `session-env` and
`session-pass-env`, the repository's file is not a layer: the repository's
value is a setting apart from the operator's value
([Session settings](#session-settings)).

| setting                                      | default                                     |
| -------------------------------------------- | ------------------------------------------- |
| `repo` (`owner/name`)                        | required                                    |
| `poll-interval`                              | 60s                                         |
| `webhook-address`                            | `0.0.0.0:8080` with the webhook secret set; none without the webhook secret |
| `ui-address`                                 | `127.0.0.1:8081`                            |
| `public-url` (the URL at which people reach the UI) | none: no UI                          |
| `google-client-id`                           | none: no sign-in with Google                |
| `google-signup-domains` (domains)            | none: no identity meets the rule            |
| `github-client-id`                           | none: no sign-in with GitHub                |
| `github-signup-orgs` (organizations, `org/team` for a team) | none: no identity meets the rule |
| `manager` (`google:EMAIL`, `github:LOGIN`)   | none                                        |
| `done-window`                                | 7d                                          |
| `max-runs`                                   | 4                                           |
| `max-trials`                                 | 1                                           |
| `work-dir`                                   | `linewright/` under the user's data directory |
| `model`                                      | required, for `serve`                       |
| `effort` (`low`, `medium`, `high`, `xhigh`, `max`) | medium                                |
| `session-env` (the values of variables, set in every session) | none                       |
| `session-pass-env` (the names of the variables that Linewright may give a session) | none  |
| `secrets` (variable names)                   | none                                        |
| `session-timeout`                            | 6h                                          |
| `setup.command` ([Environment](sessions.md#environment)) | none                            |
| `setup.max-age`                              | 24h                                         |
| `setup.timeout`                              | 60m                                         |
| `maintenance` (a command, [Maintenance](runs.md#maintenance)) | none                       |
| `result-retries`                             | 2                                           |
| `scorer` (the session settings of a scorer, [Session settings](#session-settings)) | none: the whole pipeline's |
| `require-label`                              | none: every issue and pull request          |
| `log-format` (`text`, `json`)                | `text` on a terminal, `json` otherwise      |

- **Combining layers.** A setting's value combines what every layer sets. How
  the value combines depends on what the setting holds. A value is the value of
  the highest layer. A list holds the entries of every layer. A mapping holds
  the names of every layer, and the value of each name combines as a value
  does.
- **A value or a list.** A setting that holds a value or a list is also a flag
  and an environment variable (`LINEWRIGHT_<FLAG>`).
- **A mapping of values.** A setting that holds a mapping of values is also a
  flag. The operator gives the flag once for each entry, and Linewright splits
  the entry at the first `=`, such as `--session-env NAME=value`. Such a
  setting has no environment variable. An entry without `=`, or a name that
  one layer gives twice, is an error at startup.
- **A mapping of settings.** A setting whose name holds a dot is a key in the
  mapping under the part before the dot. For example, `setup.command` is
  `command` under `setup`. The setting's flag and environment variable name
  the setting with a `-` in place of the dot: `--setup-command` and
  `LINEWRIGHT_SETUP_COMMAND`.
- **No value.** A key with no value, such as `setup:` with nothing under the
  key, sets nothing. A config file that holds nothing but comments sets
  nothing too.
- **A required setting that is missing.** Where `--config` is not given and
  the working directory has no `linewright.yaml`, the error for the setting
  ends with "No config file was read: there is no `linewright.yaml` in DIR.",
  where DIR is the working directory.
- **A wrong value.** A setting can have a value that the setting does not
  take, such as an `effort` outside the levels of `effort`. In the operator's
  layers, that value is an error at startup ([Startup](repository.md#startup)).
  In the repository's file, that value is an error in the file
  ([Linewright's files](repository.md#linewrights-files)).
- **A feature's settings.** A setting that only one feature uses is an error
  at startup when the setting is not at the setting's default while that
  feature is off ([Startup](repository.md#startup)):
  - `webhook-address` without the webhook secret;
  - `ui-address` without `public-url`;
  - an identity provider's settings, or `manager`, without `public-url`;
  - a provider's sign-up rule or client secret without the provider's client
    ID;
  - a `manager` that names a provider without a client ID.
- **Settings that a feature needs.** A feature that is on without a setting
  that the feature needs is an error at startup:
  - `public-url` with `ui-address` empty;
  - `public-url` without an identity provider's client ID;
  - a provider's client ID without the provider's client secret.
- **Model and effort.** The operator's layers set `model` for the whole
  pipeline. A session's model and effort win over what the session's
  environment variables and the harness's own settings say. Linewright sets no
  model or effort for a session's sub-agents.
- **Credentials come from environment variables only.** The credentials are in
  the environment variables that the tools of the credentials already use, so
  Linewright picks up an existing setup: `GITHUB_TOKEN` or `GH_TOKEN` as `gh`
  reads them, and `ANTHROPIC_API_KEY`. The webhook secret has no such variable.
  The webhook secret is `LINEWRIGHT_WEBHOOK_SECRET`. The GitHub token that
  Linewright gives agent sessions in place of Linewright's own token
  ([What a session has](sessions.md#what-a-session-has)) is
  `LINEWRIGHT_SESSION_GITHUB_TOKEN`. The client secrets of the identity
  providers ([Signing in](access.md#signing-in)) are
  `LINEWRIGHT_GOOGLE_CLIENT_SECRET` and `LINEWRIGHT_GITHUB_CLIENT_SECRET`.
- **Linewright's GitHub token.** `serve` needs Linewright's GitHub token.
  Without that token, `serve` exits with an error at startup.
- **Times and durations.** Every time and duration that someone gives to
  Linewright, as a setting or as a command's argument, takes the same forms. A
  time is in RFC 3339 (`2026-10-14T12:00:00Z`), or is a date, which Linewright
  takes as midnight UTC (`2026-10-14`). A duration is as the defaults of the
  settings write a duration, such as `90s`, `30m`, `6h` or `7d`.

## Session settings

The session settings are `model`, `effort`, `session-timeout`, `session-env`
and `session-pass-env`. A session takes the session settings from the
session's worker ([Workers](pipeline.md#workers)).

- **A setting that the worker leaves out** is the whole pipeline's setting: the
  value that the layers give ([Configuration](#configuration)).
- **A worker's own value** takes the place of the value that the layers give.
  In a trial, the configuration's value takes the place of both values
  ([Configurations](benchmarks.md#configurations)).
- **The repository's variables.** For `session-env` and `session-pass-env`,
  the repository's value is the value that the worker, the configuration or
  `config.yaml` gives, as above. The operator's value, from the operator's
  layers, is a setting apart:
  - **Passed.** The operator's `session-pass-env` names the variables of
    Linewright's environment that Linewright may give a session. The
    repository's `session-pass-env` names the variables that Linewright gives
    the session. Where the repository's `session-pass-env` names no variable,
    Linewright gives the session none of those variables.
  - **Set.** The operator's `session-env` sets the operator's values in every
    session. The repository's `session-env` sets values for other names.
  - **A name that the operator's setting does not allow.** A name in the
    repository's `session-pass-env` that the operator's `session-pass-env`
    does not cover is a wrong value ([Configuration](#configuration)). A name
    in the repository's `session-env` that the operator's `session-env` sets
    is a wrong value too. A name covers itself. A pattern covers each name and
    each pattern that starts with the prefix of the pattern
    ([Environment variables](sessions.md#environment-variables)).
- **The scorer.** The session of a scorer belongs to no worker. The session
  takes the session settings from the mapping at `scorer` in the operator's
  config file. The mapping has the session settings as the mapping's keys. The
  session takes each setting that the mapping leaves out from the whole
  pipeline ([Scoring](benchmarks.md#scoring)). Only the operator's config file
  sets `scorer`.
- **The scorer's variables.** The mapping at `scorer` is the operator's. For
  the session of a scorer, the mapping's `session-pass-env` and `session-env`
  take the place of the repository's. Linewright gives the session each
  variable that the mapping's `session-pass-env` names. The operator's
  `session-env` sets the operator's values in the session, as in every
  session. Where the mapping's `session-env` sets the same name, the session
  has the mapping's value.
- **A wrong `scorer`.** A `scorer` that is not a mapping is a wrong value
  ([Configuration](#configuration)): "`scorer` is VALUE, not a mapping of
  session settings". A key of `scorer` that is not a session setting is a
  wrong value too: "`scorer` has an unknown setting `KEY`: it holds LIST",
  where LIST is the session settings, each in backticks, joined by ", ".

## The repository's file

The repository configures the work that the repository's agents do in
`.linewright/config.yaml` on the repository's default branch. The file is in
the same YAML as the operator's file.

- **The file's keys.** The session settings
  ([Session settings](#session-settings)), the `setup` settings and
  `maintenance`, each for the whole pipeline. Any other key is an error: the
  rest of the settings are the operator's.
- **The file's problems.** A problem in `config.yaml` is a problem of a
  pipeline's files
  ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)). The
  text of the problem is one of these:

  | The file | The problem |
  | --- | --- |
  | has a key that is a setting of the operator's | "the setting `KEY` is the operator's: the repository's file holds LIST", where LIST is each key that the file takes, as a list, with the session settings first, then `maintenance` and `setup` |
  | has any other key | "the repository's file has an unknown setting `KEY`: the repository's file holds LIST" |
  | has a `setup` that is not a mapping | "the setting `setup` is VALUE, not a mapping: `setup` is a mapping holding LIST; the command each session starts with is `maintenance`", where LIST is the keys of `setup` |
  | has a key in `setup` that `setup` does not take | "`setup` has an unknown setting `KEY`: it holds LIST" |
  | has a setting with a value that the setting does not take | "the setting `KEY` is VALUE, not WHAT", where WHAT is "a string, number or boolean", "a mapping of variables' values such as `RUST_LOG: info`", or, for a list, what the entries of the list are |
  | has an entry in a list that the setting does not take | "the setting `KEY` holds ENTRY, not WHAT" |
  | has a `session-env` entry that is not a string | "the setting `session-env` sets `NAME` to VALUE, not a string" |
  | has a `session-env` that is a list | as for a value that is not a mapping, then "; `session-pass-env` names variables to pass" |
  | has a `session-pass-env` name that the operator's `session-pass-env` does not cover | "the setting `session-pass-env` names `NAME`, which the operator's `session-pass-env` does not cover" |
  | has a `session-env` name that the operator's `session-env` sets | "the setting `session-env` sets `NAME`, which the operator's `session-env` sets" |
  | has a value for a duration that is not a duration | "the setting `KEY` is \"TEXT\": ERROR", where ERROR is the parser's error |
  | has an `effort` that is not a level | "the setting `effort` is \"TEXT\": it is `low`, `medium`, `high`, `xhigh` or `max`" |
  | has an empty `model` | "the setting `model` is empty: it names a model" |
- **When Linewright reads the file, and a file with an error.** As for every
  file of Linewright's in the repository
  ([Linewright's files](repository.md#linewrights-files)).

## Secrets

Linewright keeps secrets out of what Linewright and Linewright's sessions
produce.

- **Redaction.** Linewright replaces each secret with `[redacted]` in what
  Linewright and Linewright's sessions produce, before Linewright keeps, logs
  or posts this output. Linewright never changes a session's commits or
  attachments: Linewright refuses to push or upload a commit or an attachment
  that holds a secret ([Runs](runs.md)). Redaction is best effort. Linewright
  neither redacts nor refuses a secret of 1 to 5 characters. Linewright warns
  of such a secret at startup, and names the secret's variable. Linewright
  ignores an empty secret.
- **A secret** is a credential that Linewright reads
  ([Configuration](#configuration)) or passes to a session
  ([Environment variables](sessions.md#environment-variables)), or the value of
  a variable that `secrets` names.
- **The `secrets` setting.** `secrets` names the variables whose values are
  secrets. A name that ends in `*` names every variable with that prefix. A
  name without `*` whose variable is unset or empty is an error at startup.

## Running

Linewright runs wherever `git`, `bash`, the harness and the project's
toolchain are on the path: directly on a machine, or in a container. The
operator builds the container's image with those tools in the image.

- **The base image.** A published base image is the starting point for the
  operator's image. The base image holds `lw`, the harness, and the tools that
  coding agents expect, such as `git`, `gh`, `jq`, `python3` and `ripgrep`.
- **TLS.** Linewright listens over plain HTTP. Where someone wants TLS, a
  reverse proxy in front of Linewright gives TLS.
- **Certificate authorities.** Linewright trusts the host's certificate
  authorities, and only those certificate authorities.
- **Behind a proxy.** An event stream asks a reverse proxy in front of
  Linewright to pass each event on, unchanged, as soon as Linewright sends the
  event, and to keep no copy. The event stream also sends something at least
  every 15 seconds, so that the proxy never closes the event stream as idle.
- **Systems.** Unix-like systems: Linux and macOS.
- **The work directory.** The work directory is on a local filesystem
  ([Storage](architecture.md#storage)). When Linewright starts, Linewright
  warns when the work directory is on a network filesystem.
- **git.** Linewright finds, once, the git binary that the `git` on
  Linewright's path runs. From then on, Linewright runs that binary directly.

## Serving the UI

While `public-url` is set, `serve` serves the UI ([Shell](shell.md)) on
`ui-address`, a host and a port. People reach the UI at `public-url`.

- **The public URL.** The public URL has no path.
- **Access.** The people that Linewright signs in, each with what the
  person's role allows ([Access](access.md)).
- **Requests answered.** `serve` answers only the requests whose `Host` is the
  host of the public URL. The comparison ignores case, port and a trailing
  dot. The other requests get 421 Misdirected Request.

## Screens

| Screen | Reached from                                                                                      | Purpose                               |
| ------ | ------------------------------------------------------------------------------------------------- | ------------------------------------- |
| Server | the navigation ([Shell](shell.md)), and the notice of a hold or a problem that Server tells more about | see the facts about Linewright itself |

### Server

- **Address.** `/server`.
- **Layout.** The facts about Linewright itself, as
  [facts](components.md#facts) in a [card](components.md#card).
- **The facts.** Server shows each fact about Linewright that `status` shows,
  when `status` shows the fact ([`lw status`](#lw-status)). Server shows the
  environment with the environment's builds, as `environment` shows the builds
  ([`lw environment`](sessions.md#lw-environment)).
- **Builds.** A build of the environment shows as the maintenance command's
  entry of a [transcript](components.md#transcript) shows, and opens the same
  way. Server follows a build in progress.
- **The environment's status.** The environment's value is a status: the
  status of the first row below that holds ([Status](design_system.md#status)),
  as a [status text](components.md#status-text).

  | The environment                 | Shows as  |
  | ------------------------------- | --------- |
  | a build runs                    | in flight |
  | the latest build failed         | failed    |
  | there is no environment yet     | paused    |
  | otherwise                       | done      |

## The log

`serve` logs each decision and each action. Every other command logs nothing.

- **Format.** The `log-format` setting makes the log readable for a person
  who tails the log, or structured (JSON lines) for machines.
- **What `serve` logs.** The log includes:
  - while `serve` serves the UI, the UI's address, and each request that
    `serve` refuses and why;
  - while `serve` serves no UI, why `serve` serves no UI;
  - what [Access](access.md) says that Linewright logs, such as who did each
    action;
  - with webhooks on, the address that `serve` listens on for webhooks, each
    delivery and what the delivery names, and each delivery that `serve`
    refuses and why.
- **The first line.** The first line of the log names the version and the
  commit, as `--version` does.
- **The last line.** The last line of the log is the exit, with the exit
  status. An exit at once logs no such line.

## Out of scope

- Actions from the UI on `serve` or on the work, other than to resume or
  discard a failed run, to capture a run, and to work with benchmarks and
  benchmark runs.
- Caps on what the repository's file may set, such as the models that the
  repository's file may choose.
- A layer that takes away what a lower layer sets, such as a variable that the
  lower layer passes.
- A value that Linewright builds from other variables, such as a `PATH` with a
  directory added.
- The settings that hold for every run, such as `max-runs`, in the
  repository's file, other than the `setup` settings.
- How Linewright is released (`docs/releasing.md`).
- A way to call off a drain. The restart that the drain ends in takes the work
  up again.
- A setting that bounds every drain. Each request sets the drain's bound.
- A command that backs up the work directory.
- The monitoring commands from another host, other than through a shell on, or
  a tunnel to, Linewright's host.
- A liveness check for a container healthcheck or a supervisor.
- A record of each decision that Linewright makes on an item. The log holds
  those decisions.
- Direction, not the first version: commands that run single pieces of
  Linewright, so that a coding agent that changes Linewright can verify the
  agent's change.

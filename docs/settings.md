# Settings

The operator sets Linewright's settings as flags, environment variables or keys
in `linewright.yaml`. The repository sets some of them in
`.linewright/config.yaml`.

## Layers

Each place where a setting is set is a layer. Highest first:

1. a flag, such as `--max-runs 2`;
2. an environment variable, such as `LINEWRIGHT_MAX_RUNS=2`;
3. the repository's file, `.linewright/config.yaml` on the default branch, for
   the settings that it takes ([The repository's file](#the-repositorys-file));
4. the operator's file, `linewright.yaml` in the working directory, or the file
   that `--config` names;
5. the default.

In a trial, a configuration's settings override every layer.

- **A value** is the highest layer's.
- **A list** holds the entries of every layer.
- **A mapping** holds the names of every layer. Each name takes the highest
  layer's value.
- **Flags and variables.** A setting that holds a value or a list is also a
  flag, `--NAME`, and an environment variable, `LINEWRIGHT_NAME` (in capitals,
  with `_` for `-`). A list is comma-separated in a flag or a variable.
- **A mapping of values,** such as `session-env`, is a flag repeated once per
  entry, as `--session-env NAME=value`, and has no environment variable.
- **A mapping of settings,** such as `setup`, holds settings named with a dot:
  `setup.command` is `command` under `setup`. In its flag and variable, the dot
  becomes `-`: `--setup-command` and `LINEWRIGHT_SETUP_COMMAND`.
- **No value.** A key with no value, such as `setup:` with nothing under it,
  sets nothing.
- **A required setting that is missing** is an error naming it. Where
  `--config` is not given and the working directory has no `linewright.yaml`,
  the error ends with "No config file was read: there is no `linewright.yaml`
  in DIR.", DIR being the working directory.
- **`session-env` and `session-pass-env`** are not layered with the repository's
  file. The repository's value is a separate setting from the operator's
  ([Session settings](#session-settings)).

## The settings

| Setting | Default | What it is |
| --- | --- | --- |
| `repo` | required | the repository, as `owner/name` |
| `poll-interval` | `60s` | how often Linewright polls GitHub; a poll starts one interval after the previous one started |
| `webhook-address` | `0.0.0.0:8080` with `LINEWRIGHT_WEBHOOK_SECRET` set; none without it | the host and port that `serve` listens on for webhook deliveries |
| `ui-address` | `127.0.0.1:8081` | the host and port that `serve` serves the web UI on |
| `public-url` | none: no web UI | the HTTPS URL, with no path, that people reach the web UI at |
| `google-client-id` | none: no sign-in with Google | the client ID of Linewright's OAuth client at Google |
| `google-signup-domains` | none | a list of the domains whose people may sign in with Google |
| `github-client-id` | none: no sign-in with GitHub | the client ID of Linewright's OAuth app at GitHub |
| `github-signup-orgs` | none | a list of the organizations, and `org/team` for a team, whose members may sign in with GitHub |
| `manager` | none | the identity that is always a manager: `google:EMAIL` or `github:LOGIN` |
| `done-window` | `7d` | how long a finished item stays on the board |
| `max-runs` | `4` | how many runs work at once; a run that waits does not count |
| `max-daily-cost` | none: no limit | a number of US dollars above 0, such as `50` or `12.50`: once the turns of runs' sessions that ended since 00:00 UTC cost that much, no run starts until the next 00:00 UTC; working and resumed runs go on, and trials and scorers do not count |
| `max-trials` | `1` | how many trials and scorers of benchmark runs are in flight at once |
| `work-dir` | `linewright/` under the user's data directory | where Linewright keeps its database, clones, transcripts, the environment and tasks |
| `model` | required, for `serve` | a session setting: the harness and model of every session, as `HARNESS/MODEL`, such as `claude/opus` or `antigravity/gemini-4-neon`; the harnesses are `antigravity` and `claude` |
| `effort` | `medium` | a session setting: `low`, `medium`, `high`, `xhigh` or `max`; a model that lacks the level gets its nearest one, the lower of two as near, and a model without effort gets none |
| `session-timeout` | `6h` | a session setting: how long a session may work, summed over every stage of its worker in the run; waits between stages do not count |
| `session-env` | none | a session setting: a mapping of variables' values, set in every session |
| `session-pass-env` | none | a session setting: a list of Linewright's environment variables that a session may be given; a name ending in `*` names every variable with that prefix |
| `secrets` | none | a list of the variables whose values are secrets, beside the credentials that Linewright reads; a name ending in `*` names every variable with that prefix |
| `setup.command` | none: no environment | the command that builds the environment, run by `bash` in a clone of the default branch |
| `setup.max-age` | `24h` | how old the environment grows before it is built again |
| `setup.timeout` | `60m` | how long a build of the environment may run |
| `maintenance` | none | the command that runs once in each new clone, by `bash`, before the agent starts |
| `result-retries` | `2` | how many times Linewright sends an unusable result back to its session before the run fails |
| `scorer` | none: the whole pipeline's | a mapping of the session settings of a scorer; only in the operator's file |
| `require-label` | none | a label that an item needs before an event starts a run on it; Linewright adds it to each issue and pull request that a run creates |
| `log-format` | `text` on a terminal, `json` otherwise | `text` or `json` |

## Environment variables

Credentials come from environment variables only, never a flag or a file.

| Variable | What it is |
| --- | --- |
| `GH_TOKEN` or `GITHUB_TOKEN` | Linewright's GitHub token, as `gh` reads it; `serve` needs it |
| `ANTHROPIC_API_KEY` | the Anthropic API key, which Claude Code sessions are given |
| `GEMINI_API_KEY` | the Gemini API key, which Antigravity sessions are given and sign in with unless `AGY_ADC_AUTH` is set |
| `AGY_ADC_AUTH` | set, Antigravity sessions sign in with Google Cloud's Application Default Credentials |
| `LINEWRIGHT_SESSION_GITHUB_TOKEN` | the GitHub token that sessions are given in place of Linewright's |
| `LINEWRIGHT_WEBHOOK_SECRET` | the secret that the webhook signs its deliveries with; with it set, `serve` listens for deliveries |
| `LINEWRIGHT_GOOGLE_CLIENT_SECRET` | the secret of `google-client-id` |
| `LINEWRIGHT_GITHUB_CLIENT_SECRET` | the secret of `github-client-id` |

## Session settings

The session settings are `model`, `effort`, `session-timeout`, `session-env` and
`session-pass-env`. A session takes them from its worker (`workers.<worker_id>`
in
[Pipeline syntax](pipeline-syntax.md#workersworker_id)).

- **A setting that the worker leaves out** takes the whole pipeline's value,
  from the layers.
- **A worker's own value** replaces the layers' value. In a trial, a
  configuration's value replaces both.
- **A model or effort that Linewright sets** overrides `ANTHROPIC_MODEL`,
  `CLAUDE_CODE_EFFORT_LEVEL` and the repository's Claude Code settings. A
  session whose model has no effort is given no `CLAUDE_CODE_EFFORT_LEVEL`.
  An Antigravity session is given its model and effort as `agy`'s `--model`
  and `--effort`, and no `--effort` when its model has none, such as an
  Orchestrator model. Linewright sets no model or effort for a session's
  sub-agents.
- **`session-pass-env`.** The operator's setting lists the variables of
  Linewright's environment that a session may be given. The repository's
  setting, in `config.yaml` or a worker, lists the ones that it is given. If the
  repository's lists none, a session is given none of them.
- **`session-env`.** The operator's setting sets its values in every session.
  The repository's setting sets values for other names. A value is a string,
  used as written, and overrides a passed variable of the same name.
  `session-env` is not redacted.
- **What the operator does not allow.** A name in the repository's
  `session-pass-env` that the operator's does not cover is a problem in the
  repository's files. So is a name in the repository's `session-env` that the
  operator's already sets. A name covers itself, and a name ending in `*` covers
  every name with its prefix.
- **A change of the operator's.** A change to your `session-env` or
  `session-pass-env` applies to the runs that start after it. A run that started
  earlier keeps them as they were when it started, through a restart of `serve`
  and a resume.
- **`scorer`.** A scorer's session belongs to no worker. It takes `model`,
  `effort` and `session-timeout` from `scorer`, and the whole pipeline's for
  what `scorer` leaves out. `scorer`'s `session-pass-env` and `session-env` take
  the place of the repository's: a scorer's session is given the variables that
  `scorer`'s `session-pass-env` lists, and none of them if it lists none. The
  operator's `session-env` sets its values, as in every session, and
  `scorer`'s value wins where both set the same name. Your own
  `session-pass-env` does not reach a scorer, and neither do the repository's
  and the workers' `session-env` and `session-pass-env`.

```yaml
model: claude/sonnet
scorer:
  model: claude/opus
  effort: high
```

## The repository's file

The repository's file is `.linewright/config.yaml` on its default branch, in the
same YAML as the operator's file. Its keys are the session settings, `setup` and
`maintenance`, each for the whole pipeline. Any other key is a problem in the
repository's files ([Pipeline syntax](pipeline-syntax.md#the-files)).

```yaml
effort: high
maintenance: npm install
setup:
  command: npm ci
session-pass-env: [CARGO_HOME, RUSTUP_HOME]
session-env:
  CARGO_TERM_COLOR: never
```

## The environment and the maintenance command

Without `setup.command` there is no environment, and each run's clone is a plain
clone of its branch. A worker cannot set `setup` or
`maintenance`.

- **The setup command** runs with `bash` in the root of a clone of the default
  branch at its head, with empty standard input and a session's variables. A
  build that runs past `setup.timeout` fails. When the command ends, the
  processes that it left running are stopped: only its files are kept.
- **A run's clone** is a copy of the environment, with the run's branch checked
  out in it, sharing disk space with the environment where the filesystem
  allows. Files that the setup command writes outside its clone, such as in
  `~/.cache`, are not copied, but sessions on the same host can still read them.
- **A rebuild** happens when the setup command changes, when a variable that it
  gets from `session-pass-env` or `session-env` changes, when the environment is
  older than `setup.max-age`, and on `lw environment rebuild`. A build replaces
  the environment only once it succeeds. A build that fails shows in `lw status`
  and `lw environment`, and the last good environment stays in use.
- **`setup` is read** at each poll. `lw drain` waits for working runs, not for
  builds. An environment survives restarts.
- **The maintenance command** runs once in each new clone, with `bash`, in the
  clone's root, with empty standard input and the variables of the session that
  will work there. A run makes its clone when its first agent stage starts,
  and again for an agent stage after a wait.
- **Its timeout** is `session-timeout`, counted from when Linewright starts
  making the clone. A command that times out fails the run.
- **A maintenance command that exits with a status other than 0** does not stop
  the session. The agent starts in the clone as the command left it, and is not
  told. The command's output shows in the session's
  transcript, and is kept, redacted, in `setup.log` in the session's directory
  under `sessions/` in the work directory.
- **What it leaves running,** such as a dev server, ends when the run is done
  with the clone: Linewright sends its process group SIGTERM, then SIGKILL. A
  process that leaves the group, or a container that it starts, keeps running
  after the run.

## Secrets

A secret is a credential that Linewright reads or passes to a session, such as
Claude Code's login, `GEMINI_API_KEY` or a proxy's password, or the value of a
variable that `secrets` names. Before Linewright keeps, logs or posts what it or
its sessions produce, it replaces each secret with `[redacted]`. It refuses to
push a commit, or upload an attachment, that holds a secret.

- A secret of 1 to 5 characters is neither redacted nor refused. Linewright
  warns about it at startup and names the variable.
- A name in `secrets` without `*` whose variable is unset or empty is an error
  at startup.

## Errors at startup

`serve` exits at startup with a message when:

- a setting's value is not one that it takes, such as an `effort` outside its
  levels;
- `webhook-address` is set without `LINEWRIGHT_WEBHOOK_SECRET`;
- `ui-address` is not its default, or an identity provider's setting or
  `manager` is set, without `public-url`;
- a provider has a sign-up rule or a client secret but no client ID, or a client
  ID but no client secret;
- `manager` names a provider without a client ID;
- `public-url` is set with `ui-address` empty, or without a provider's client
  ID;
- Linewright's GitHub token is missing.

## Durations and times

A duration is written as `90s`, `30m`, `6h` or `7d`. A time is RFC 3339, such as
`2026-10-14T12:00:00Z`, or a date, such as `2026-10-14`, taken as midnight UTC.

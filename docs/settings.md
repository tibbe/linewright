# Settings

Operators configure Linewright through CLI flags, environment variables, or
`linewright.yaml`. Repositories can also configure a subset of settings in
`.linewright/config.yaml`.

## Layers

Settings are resolved in layers, from highest to lowest precedence:

1. a CLI flag, such as `--max-runs 2`;
2. an environment variable, such as `LINEWRIGHT_MAX_RUNS=2`;
3. the repository file, `.linewright/config.yaml` on the default branch, for
   supported settings ([The repository file](#the-repository-file));
4. the operator file, `linewright.yaml` in the working directory or the file
   specified by `--config`;
5. the default value.

In a benchmark trial, a configuration's settings override every layer.

- **Scalar values** use the highest layer.
- **Lists** combine entries from every layer.
- **Mappings** merge keys from every layer, with the highest layer winning for
  each key.
- **Flags and environment variables.** Every scalar or list setting has a CLI
  flag (`--NAME`) and an environment variable (`LINEWRIGHT_NAME`, uppercase
  with `_` replacing `-`). List values are comma-separated in flags and
  environment variables.
- **Value mappings,** such as `session-env`, use a repeated flag
  (`--session-env NAME=value`) and have no environment variable.
- **Nested setting groups,** such as `setup`, use dot notation in documentation
  (`setup.command` means `command` under `setup`) and hyphens in flags and
  environment variables (`--setup-command`, `LINEWRIGHT_SETUP_COMMAND`).
- **Empty keys.** A key with no value (such as `setup:` with nothing under it)
  sets nothing.
- **Missing required settings.** Omitting a required setting fails with an
  error naming it. If `--config` is not passed and the working directory has no
  `linewright.yaml`, the error ends with `"No config file was read: there is no
  linewright.yaml in DIR."` (where `DIR` is the working directory).
- **Non-layered session variables.** `session-env` and `session-pass-env` are
  not layered with `.linewright/config.yaml`; the repository setting is
  separate from the operator setting ([Session settings](#session-settings)).

## The settings

| Setting | Default | Description |
| --- | --- | --- |
| `repo` | required | Repository in `owner/name` format |
| `poll-interval` | `60s` | GitHub polling interval; each poll starts one interval after the previous poll started |
| `webhook-address` | `0.0.0.0:8080` when `LINEWRIGHT_WEBHOOK_SECRET` is set; none otherwise | Host and port where `lw serve` listens for webhook deliveries |
| `ui-address` | `127.0.0.1:8081` | Host and port where `lw serve` serves the web UI |
| `public-url` | none (web UI disabled) | External HTTPS URL (with no path) for reaching the web UI |
| `google-client-id` | none (Google sign-in disabled) | Google OAuth client ID |
| `google-signup-domains` | none | Email domains allowed to sign in with Google |
| `github-client-id` | none (GitHub sign-in disabled) | GitHub OAuth app client ID |
| `github-signup-orgs` | none | GitHub organizations (or `org/team` slugs) allowed to sign in with GitHub |
| `manager` | none | Identity always granted the manager role (`google:EMAIL` or `github:LOGIN`) |
| `done-window` | `7d` | How long a finished item stays on the board |
| `max-runs` | `4` | Maximum number of active runs at once |
| `max-daily-cost` | none (unlimited) | Positive USD amount (such as `50` or `12.50`). Once completed session turns for runs since 00:00 UTC reach this limit, no new runs start until the next 00:00 UTC. Active and resumed runs continue, and benchmark trials and scorers do not count. |
| `max-trials` | `1` | Maximum number of benchmark trials and scorers in flight at once |
| `work-dir` | `linewright/` under the user's data directory | Directory for the database, clones, transcripts, environment, and benchmark tasks |
| `model` | required for `lw serve` | Session setting: harness and model as `HARNESS/MODEL` (such as `claude/opus`, `antigravity/gemini-4-neon` or `codex/gpt-5.5`). Supported harnesses are `antigravity`, `claude` and `codex`. |
| `effort` | `medium` | Session setting: `low`, `medium`, `high`, `xhigh`, or `max`. Models that lack the chosen level use their nearest supported level (breaking ties downward); models without effort levels receive none. |
| `session-timeout` | `6h` | Session setting: maximum active working time per worker session across all its stages in a run (time between stages does not count) |
| `session-env` | none | Session setting: mapping of literal environment variables set in every session |
| `session-pass-env` | none | Session setting: host environment variables passed to sessions; a name ending in `*` matches every variable with that prefix |
| `secrets` | none | Additional environment variables whose values are treated as secrets alongside Linewright's credentials; a name ending in `*` matches every variable with that prefix |
| `setup.command` | none (no environment) | Command run by `bash` in a default-branch clone to build the shared environment |
| `setup.max-age` | `24h` | Maximum age of the environment before Linewright rebuilds it |
| `setup.timeout` | `60m` | Maximum duration of an environment build |
| `maintenance` | none | Command run once by `bash` in each new clone before the agent starts |
| `result-retries` | `2` | Maximum times Linewright returns an invalid result to a session before failing the run |
| `scorer` | none (uses pipeline settings) | Mapping of session settings for benchmark scorers; operator file only |
| `require-label` | none | Label an item must have before an event starts a run on it; Linewright adds this label to every issue and pull request a run creates |
| `log-format` | `text` on a terminal; `json` otherwise | Log output format (`text` or `json`) |

## Environment variables

Credentials come only from environment variables, never from flags or files.

| Variable | Description |
| --- | --- |
| `GH_TOKEN` or `GITHUB_TOKEN` | Linewright's GitHub token (as read by `gh`); required by `lw serve` |
| `ANTHROPIC_API_KEY` | Anthropic API key passed to Claude Code sessions |
| `GEMINI_API_KEY` | Gemini API key passed to Antigravity sessions (used for authentication unless `AGY_ADC_AUTH` is set) |
| `AGY_ADC_AUTH` | When set, Antigravity sessions authenticate with Google Cloud Application Default Credentials |
| `CODEX_API_KEY` | API key passed to Codex sessions, which sign in with it over `OPENAI_API_KEY` |
| `OPENAI_API_KEY` | OpenAI API key passed to Codex sessions (used for authentication unless `CODEX_API_KEY` is set) |
| `LINEWRIGHT_SESSION_GITHUB_TOKEN` | GitHub token passed to sessions instead of Linewright's own token |
| `LINEWRIGHT_WEBHOOK_SECRET` | Secret used to verify webhook signatures; when set, `lw serve` listens for webhook deliveries |
| `LINEWRIGHT_GOOGLE_CLIENT_SECRET` | Client secret for `google-client-id` |
| `LINEWRIGHT_GITHUB_CLIENT_SECRET` | Client secret for `github-client-id` |

## Session settings

The session settings are `model`, `effort`, `session-timeout`, `session-env`,
and `session-pass-env`. Each session inherits them from its worker
(`workers.<worker_id>` in
[Pipeline syntax](pipeline-syntax.md#workersworker_id)).

- **Inherited defaults.** Any setting omitted by the worker uses the
  pipeline-wide value from the layers.
- **Worker and trial overrides.** A worker's value overrides the layered value.
  In a benchmark trial, a configuration's value overrides both.
- **Harness overrides.** A `model` or `effort` set by Linewright overrides
  `ANTHROPIC_MODEL`, `CLAUDE_CODE_EFFORT_LEVEL`, and the repository's Claude
  Code settings. Sessions using a model without effort levels receive no
  `CLAUDE_CODE_EFFORT_LEVEL`. Antigravity sessions receive `--model` and
  `--effort` flags on `agy`, omitting `--effort` for models without effort
  levels (such as Orchestrator models). Codex sessions start their thread on
  the model and each turn at the effort. Linewright does not set a model or
  effort for a session's sub-agents.
- **`session-pass-env`.** The operator's setting lists which host variables
  sessions are allowed to receive. The repository's setting (in `config.yaml`
  or on a worker) lists which of those variables sessions actually receive. If
  the repository lists none, sessions receive none. Neither setting may name
  `GH_TOKEN`, `GITHUB_TOKEN`, or any name or pattern that starts with
  `LINEWRIGHT_`. A pattern such as `LINE*` or `*` never passes those variables.
- **`session-env`.** The operator's setting sets literal values in every
  session. The repository's setting sets values for additional variable names.
  Values are strings used verbatim and override passed variables of the same
  name. `session-env` values are never redacted. `session-env` may not set any
  `LINEWRIGHT_*` variable, nor any other variable Linewright sets for sessions
  except `GH_CONFIG_DIR`.
- **Disallowed repository values.** A name in the repository's
  `session-pass-env` that is not covered by the operator's `session-pass-env`
  is a repository configuration error. So is a name in the repository's
  `session-env` that the operator's `session-env` already sets. An exact name
  covers itself, and a name ending in `*` covers every name with that prefix.
- **Operator changes.** Changes to operator `session-env` or `session-pass-env`
  apply only to runs started afterward. Earlier runs keep their original values
  across restarts and resumes, except that upgrading Linewright drops any
  `LINEWRIGHT_*` entry an earlier release accepted, which sessions are never
  given.
- **`scorer`.** A scorer session does not belong to a worker. It reads `model`,
  `effort`, and `session-timeout` from `scorer`, falling back to pipeline-wide
  values for omitted keys. `scorer`'s `session-pass-env` and `session-env`
  replace the repository's: the scorer receives only variables listed in
  `scorer.session-pass-env` (none if omitted). The operator's `session-env`
  still applies, with `scorer.session-env` winning on key conflicts. Operator
  `session-pass-env` and repository or worker `session-env` /
  `session-pass-env` do not apply to scorers.

```yaml
model: claude/sonnet
scorer:
  model: claude/opus
  effort: high
```

## The repository file

The repository file is `.linewright/config.yaml` on the default branch, using
the same YAML syntax as `linewright.yaml`. It accepts only session settings,
`setup`, and `maintenance` (all pipeline-wide). Any other key is a repository
configuration error ([Pipeline syntax](pipeline-syntax.md#the-files)).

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

Without `setup.command`, there is no shared environment, and each run gets a
plain clone of its branch. Workers cannot set `setup` or `maintenance`.

- **Setup command.** Runs with `bash` in the root of a default-branch clone,
  with empty standard input and session environment variables. A build that
  exceeds `setup.timeout` fails. When the command finishes, Linewright stops
  any lingering processes and keeps only the files.
- **Run clones.** Each run's clone is copied from the environment with the
  run's branch checked out, sharing disk space via copy-on-write where the
  filesystem supports it. Files written outside the clone (such as in
  `~/.cache`) are not copied, though sessions on the same host can still read
  them.
- **Rebuilds.** Linewright rebuilds the environment when `setup.command`
  changes, when a variable it receives from `session-pass-env` or `session-env`
  changes, when the environment exceeds `setup.max-age`, or when you run
  `lw environment rebuild`. A new build replaces the environment only if it
  succeeds. Failed builds appear in `lw status` and `lw environment`, while the
  last good environment stays in use.
- **Lifecycle.** `setup` is read on every poll. `lw drain` waits for active
  runs, not environment builds. The environment persists across restarts.
- **Maintenance command.** Runs once with `bash` in the root of each new clone,
  with empty standard input and the session's environment variables. A run
  creates its clone when its first agent stage starts.
- **Maintenance timeout.** Uses `session-timeout`, measured from when
  Linewright begins creating the clone. A timeout fails the run.
- **Non-zero exit status.** A maintenance command that exits non-zero does not
  stop the session. The agent starts in the clone as left by the command
  without being notified. Output appears in the session transcript and is saved
  (redacted) to `setup.log` in the session directory under `sessions/` in
  `work-dir`.
- **Background processes.** Processes left running by the maintenance command
  (such as a dev server) keep running while the run uses the clone, and are
  terminated when the run finishes with the clone. Processes left running by
  the setup command are terminated when the build ends. Linewright sends them
  SIGTERM and then SIGKILL, including processes that left the command's process
  group or session, and terminates them too if `lw serve` itself is killed.
  - Each command runs with `LINEWRIGHT_CONTAIN_MARK` set to a value of its own.
    On macOS, Linewright cannot terminate an orphaned process whose environment
    lacks that variable, or whose environment macOS hides.
  - Containers started by the command are not Linewright's processes, and
    continue running after the run ends.

## Secrets

A secret is any credential Linewright reads or passes to a session (such as
Claude Code's login, `GEMINI_API_KEY`, or a proxy password) or the value of any
variable listed in `secrets`. Before saving, logging, or posting output from
Linewright or its sessions, Linewright replaces every secret with `[redacted]`.
It also refuses to push commits or upload attachments that contain a secret.

- Secrets of 1 to 5 characters are neither redacted nor blocked; Linewright
  logs a startup warning naming the variable.
- A name in `secrets` without `*` whose variable is unset or empty causes a
  startup error.

## Errors at startup

`lw serve` exits at startup with an error message when:

- a setting has an invalid value (such as an `effort` outside the supported
  levels);
- `webhook-address` is set without `LINEWRIGHT_WEBHOOK_SECRET`;
- `ui-address` is changed from its default, or an identity provider setting or
  `manager` is set, without `public-url`;
- an identity provider has a sign-up rule or client secret without a client ID,
  or a client ID without a client secret;
- `manager` specifies a provider without a client ID;
- `public-url` is set with `ui-address` empty or without any provider client
  ID;
- Linewright's GitHub token is missing.

## Durations and times

Write durations with `s`, `m`, `h`, or `d` suffixes (such as `90s`, `30m`,
`6h`, or `7d`). Write times in RFC 3339 format (such as `2026-10-14T12:00:00Z`)
or as a date (such as `2026-10-14`), interpreted as midnight UTC.

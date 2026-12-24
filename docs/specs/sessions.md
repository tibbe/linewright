# Sessions

Each agent session runs on a shared host inside an isolated clone and
environment that Linewright prepares for it. Linewright grants each session the
capabilities its work requires, and restricts anything else that costs the work
nothing.

For example, an operator passes `NPM_TOKEN` to sessions so that an `implement`
session can install the project's private packages.

## User Stories

1. As an operator, I want to control what agent sessions can do on GitHub, so
   that an agent cannot change more than I allow.
2. As an operator, I want to choose which of my environment variables reach
   sessions, so that sessions have the project's tools and credentials without
   receiving Linewright's own credentials unless I allow it.
3. As an operator, I want each run to start from a clean clone, so that its
   work does not depend on files left behind by an earlier run or by my
   personal host files.
4. As an operator, I want concurrent sessions kept apart from one another, so
   that parallel runs do not interfere.
5. As a maintainer, I want Linewright to prepare the repository once rather
   than in every session, so that sessions and the host do not spend time
   repeating the same preparation.

## Harnesses

Linewright runs each session through one of its supported harnesses, selected by
the prefix of the session's `model` (`HARNESS/MODEL`, split at the first `/`).
Each harness runs its unmodified program in headless mode.

| Harness | Program | Built-in pass-through variables |
| --- | --- | --- |
| `claude` | `claude` (Claude Code) | `ANTHROPIC_*`, `CLAUDE_*` |
| `antigravity` | `agy` (Google Antigravity) | `AGY_*`, `GEMINI_API_KEY`, `GOOGLE_GEMINI_BASE_URL`, `GOOGLE_APPLICATION_CREDENTIALS`, `GOOGLE_CLOUD_*`, `DBUS_SESSION_BUS_ADDRESS` |
| `codex` | `codex` (OpenAI Codex) | `CODEX_*`, `OPENAI_*`, `DBUS_SESSION_BUS_ADDRESS` |

- **Program lookup.** Each time a session runs a harness's program, Linewright
  looks up that program on `serve`'s `PATH`.
- **Effort mapping.** Each harness passes the session's resolved `effort` to its
  program. When a model supports only a subset of Linewright's `effort` levels,
  the harness maps the resolved `effort` to the nearest supported level for that
  model, breaking ties toward the lower level. When a model has no effort
  setting (such as Antigravity's orchestrator models), the harness omits
  `effort`.
- **Harness prompts.** When `prompts/HARNESS.md` exists for a session's harness
  (such as [`prompts/claude.md`](prompts/claude.md)), Linewright supplies it
  through the first mechanism the harness supports without replacing its
  built-in prompt: appending to the system prompt, setting the developer prompt,
  or prepending to the session's first prompt.
- **Antigravity authentication.** An Antigravity session authenticates using the
  first available mechanism: Google Cloud Application Default Credentials when
  `AGY_ADC_AUTH` is set, `GEMINI_API_KEY` (selecting the Gemini API provider)
  when set, or the host's Antigravity login.
- **Codex authentication.** A Codex session authenticates using the first
  available mechanism: `CODEX_API_KEY` when set, `OPENAI_API_KEY` when set, or
  the host's Codex login.

## Session capabilities

Linewright gives each session the capabilities required for its work and
restricts everything else that costs the work nothing.

- **Core capabilities.** A session has access to a shell, the web and GitHub,
  and Linewright trusts the agent to use them for its work.
- **Skills and tools.** A session and any sub-agents it spawns load only the
  skills that the harness reads from the repository, and receive only the tools
  their work requires.
- **Direct GitHub writes.** Linewright does not prevent an agent from writing
  to GitHub directly outside its result.
- **GitHub token.** By default, Linewright passes its own GitHub token to every
  session and warns at startup that sessions can write to GitHub. When the
  operator sets `LINEWRIGHT_SESSION_GITHUB_TOKEN`, Linewright passes that token
  instead so the operator can restrict what sessions can do on GitHub, such as
  limiting them to read-only access.
- **Shell.** Agent commands run in `bash` when the harness lets Linewright set
  the shell, regardless of the operator's shell. Otherwise, the harness chooses
  the shell.
- **Command timeouts.** When a harness limits a foreground command's default or
  maximum timeout below `session-timeout` and lets Linewright set that limit,
  Linewright raises the limit to `session-timeout`.
- **Installed harness.** Every session runs the harness installed by the
  operator and never updates it, whether in the background or on an agent's
  command.
- **No human participation.** No person takes part in a session; any question
  for a person comes back as the session's outcome.

## Environment variables

A session's environment contains only the variables permitted by its session
settings ([Session settings](operation.md#session-settings)), the built-in
pass-through variables listed below, and the variables set by Linewright.

- **Passed variables.** Linewright passes the host variables in the table below
  together with any variables allowed by `session-pass-env`
  ([Session settings](operation.md#session-settings)).
- **Configured variables.** Linewright sets the values defined in the
  operator's `session-env` and the repository's `session-env`
  ([Session settings](operation.md#session-settings)).
- **Linewright-managed variables.** Linewright sets:
  - `GH_TOKEN` and `GITHUB_TOKEN` to the session's GitHub token;
  - `TMPDIR` to the session's dedicated temporary directory;
  - `GH_CONFIG_DIR`, in trial and scorer sessions, to a `gh` settings directory
    created by Linewright
    ([GitHub isolation](benchmarks.md#github-isolation));
  - harness settings required by the rules under
    [Session capabilities](#session-capabilities), such as the shell;
  - `LINEWRIGHT_*` variables identifying the processes of each turn,
    environment build and maintenance command ([Isolation](#isolation)).

| Variables | Purpose |
| --- | --- |
| `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL` | Program lookup and user home directory |
| `LANG`, `LANGUAGE`, `LC_*`, `TZ` | Locale and time zone |
| `TERM` | Terminal type for tool formatting |
| `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` | Standard directories for tool settings and caches |
| `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY` (uppercase or lowercase) | Host network proxy settings |
| `SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS` | Trusted host certificate authorities |
| The session's harness variables ([Harnesses](#harnesses)) | Harness settings and credentials |

- **Prefix patterns.** A variable name ending in `*` matches every variable
  with that prefix.
- **Other harness variables.** The operator passes or sets harness variables not
  listed under [Harnesses](#harnesses), such as `DISABLE_TELEMETRY`, like any
  other variable. A setup command belongs to no harness and receives no built-in
  harness variables.
- **Precedence.** A variable set by Linewright replaces any passed variable of
  the same name from the table above or `session-pass-env`, and a value from
  `session-env` replaces a passed value.
- **Reserved variables.** Any `LINEWRIGHT_*` variable, or any other variable
  that Linewright may set except `GH_CONFIG_DIR`, is invalid in `session-env`
  ([Configuration](operation.md#configuration)). In trial and scorer sessions,
  Linewright's `GH_CONFIG_DIR` replaces any value from `session-env`.
- **Literal values.** `session-env` values are literal strings: `$` performs no
  variable expansion, and an empty string sets the variable to empty.
- **Invalid names and values.** Any `session-env` name or value that an
  environment variable cannot represent is invalid
  ([Configuration](operation.md#configuration)), such as an empty name, a name
  containing `=`, or a name or value containing a NUL byte.
- **Passed credentials.** The default pass-through variables above carry
  credentials extracted according to each variable's format:

  | Variables | Extracted credentials |
  | --- | --- |
  | Variables from which the harness reads a credential | The variable's value |
  | Proxy variables | The password in the URL, both as written and percent-decoded |
  | Variables from which the harness reads request headers | Each header's value, both in full and—when opening with a scheme, as in `Authorization: Bearer …`—without the scheme |

- **Excluded Linewright variables.** `session-pass-env` never passes `GH_TOKEN`,
  `GITHUB_TOKEN` or any `LINEWRIGHT_*` variable. Prefix patterns skip those
  variables. Specifying `GH_TOKEN`, `GITHUB_TOKEN`, or any name or pattern
  starting with `LINEWRIGHT_` in `session-pass-env` is invalid
  ([Configuration](operation.md#configuration)).
- **Startup log.** At startup, Linewright logs the names (never the values) of
  variables in Linewright's environment that sessions do not receive, along
  with the variable names set by `session-env` for the whole pipeline.

## Environment

When a setup command is set, every run's clone starts from the environment: a
copy of the repository prepared once by the setup command rather than in each
run, much as a container starts from an image.

- **Setup command.** `setup.command` sets the setup command
  ([Configuration](operation.md#configuration)). Linewright runs the setup
  command with `bash` in the root of a clone of the default branch at its head,
  with empty standard input, the pipeline-wide environment variables
  ([Environment variables](#environment-variables)) and a dedicated temporary
  directory as `TMPDIR`.
- **No setup command.** Without a setup command, a run's clone is a plain clone
  of its branch. Linewright retains any environment from an earlier build
  unused on disk until a setup command is set again.
- **Environment builds.** Running the setup command is a build of the
  environment, not a run. A build succeeds when the setup command exits with
  status 0 within `setup.timeout`; otherwise it fails. Linewright terminates
  the processes left running by a build when the build ends
  ([Isolation](#isolation)) and keeps only the build's files.
- **Run clones.** A run's clone is a copy of the environment with the run's
  branch checked out, sharing disk space with the environment where the
  filesystem allows.

### Building

Linewright rebuilds the environment when its build inputs change, when it ages
past `setup.max-age`, or on request. A build replaces the existing environment
only when it succeeds.

- **Rebuild conditions.** A build starts when any of the following occurs:
  - the setup command changes from what built the current environment, or a
    variable passed or set for the setup command via `session-env` or
    `session-pass-env` changes value;
  - the environment becomes older than `setup.max-age`;
  - an operator runs `lw environment rebuild`.

| State | Event | Next | Effect |
| --- | --- | --- | --- |
| none | `serve` starts, or a rebuild condition | building | the setup command starts; runs wait as under [Holds](runs.md#holds) |
| building | the build succeeds | ready | the build becomes the environment |
| building | the build fails | none | nothing more |
| ready | a rebuild condition | rebuilding | the setup command starts; sessions continue starting from the existing environment |
| rebuilding | the build succeeds | ready | the build replaces the environment |
| rebuilding | the build fails | ready | the environment from the last successful build remains active |
| building | a rebuild condition | building | another build starts once the current build ends |
| rebuilding | a rebuild condition | rebuilding | another build starts once the current build ends |
| building | `serve` exits | none | Linewright abandons the build |
| rebuilding | `serve` exits | ready | Linewright abandons the build |

- **Replaced environments.** Any run that has already copied the environment
  keeps its copy. Linewright deletes a replaced environment once no copy from
  it is underway.
- **Persisted state.** Across restarts, Linewright retains the environment, the
  commit and timestamp from which it was built, the output of the latest build
  and the output of the latest failed build, redacting any secrets in them
  ([Secrets](operation.md#secrets)).
- **Draining and restarts.** A drain neither waits for nor starts a build. If a
  rebuild condition occurred while `serve` was not running, a build starts when
  `serve` starts.
- **`lw environment rebuild`.** `lw environment rebuild` asks `serve` to rebuild
  the environment and waits until the build ends, or returns as soon as `serve`
  accepts the request when `--no-wait` is passed. If no build may start (such as
  during a drain), the command refuses the request with an explanation, and
  Linewright does not queue the request for later. Its output formatting and
  exit statuses follow the monitoring commands ([Output](operation.md#output)):
  it succeeds when a waited-for build succeeds or when `--no-wait` is accepted
  by `serve`, and fails otherwise (for example, when the build fails or no setup
  command is set).
- **Refusal messages.** `lw environment rebuild` fails and prints the message
  from the first matching row:

  | Condition | Message |
  | --- | --- |
  | No setup command is set, including when the repository has no valid Linewright files ([Linewright's files](repository.md#linewrights-files)) | "there is no setup command: set `setup.command` to build the environment" |
  | `serve` is draining or stopping | "`serve` is draining, and a drain starts no build" |
  | `serve` is exiting | "`serve` cannot rebuild: it is exiting" |

### `lw environment`

`lw environment` prints the same environment summary as `lw status`
([`lw status`](operation.md#lw-status)), followed by the output of the latest
build. If that build succeeded, it also prints the output of the latest failed
build.

- **Build details.** For each build, `lw environment` shows the setup command,
  start time, exit status, duration and output, formatted like a maintenance
  command in a transcript ([Transcripts](runs.md#transcripts)).
- **`--follow`.** With `--follow`, `lw environment` prints the output captured
  so far for a running build, streams further output, and exits when the build
  ends.
- **`--json`.** With `--json`, `lw environment` formats each build as a JSON
  object matching the maintenance command object in `logs --json`, plus the
  commit from which the build ran.
- **Line format.** Each build starts with "build N: started TIME", followed by
  ", from `COMMIT`" when the build has a commit. Next comes "setup: COMMAND →
  ACCOUNT", followed by the build's output indented by two spaces per line.
  ACCOUNT shows the command's exit status and duration just like a maintenance
  command in a transcript ([Transcripts](runs.md#transcripts)); while the build
  is running, ACCOUNT is "running", and when the build failed, ACCOUNT is red
  on a terminal.
- **No setup command.** When no setup command is set, `lw environment` prints
  "environment: there is no setup command".

## Isolation

Linewright keeps concurrent sessions apart so they do not disturb one another,
and ensures that a run depends neither on leftovers from earlier runs nor on
user-level host files. Isolation is best effort: it governs what sessions
observe of each other rather than sandboxing the host, because sessions share
the host and its OS user account. Anything a session accesses outside its clone
is not isolated.

- **Turn processes.** Whenever a turn ends, regardless of how it ends,
  Linewright terminates the processes started during that turn.
- **Detached and orphaned processes.** Linewright terminates the processes of a
  turn, an environment build ([Environment](#environment)) or a maintenance
  command ([Maintenance](runs.md#maintenance)) even after they leave their
  process group or process session. On macOS, Linewright cannot terminate an
  orphaned process if the process's environment lacks those `LINEWRIGHT_*`
  variables or macOS hides that environment.

## Out of scope

- Running one container per run instead of running agents as processes
  alongside Linewright.
- Copying files that the setup command wrote outside its own clone into session
  clones.
- Placing a session's clone at the environment's own filesystem path (which
  files recording absolute paths, such as virtual-environment scripts,
  require).
- Passing environment variables exclusively to the setup command and not to
  sessions, such as a package-registry token.
- Isolating sessions from—or redacting—credentials readable by Linewright's
  host user account, such as `~/.config/gh/hosts.yml`, `~/.aws/credentials` or
  the harness's own login. Isolation from host credentials requires running
  Linewright in a container or under a dedicated host user account with no
  other credentials.

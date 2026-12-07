# Sessions

An agent session works in a world that Linewright builds for the session. The
session runs on a host that the session shares with the sessions that run
beside it. Linewright gives a session what the session's work needs.
Linewright limits the session where the limit costs the session's work
nothing.

For example, the operator passes `NPM_TOKEN`, so that an implement session can
install the project's private packages.

## User Stories

1. As an operator, I want to choose what agent sessions can do on GitHub, so
   that an agent can't change more than I let the agent change.
2. As an operator, I want to choose which of my environment variables sessions
   get, so that sessions have the project's tools and credentials, and have
   Linewright's own credentials only where I let sessions have them.
3. As an operator, I want each run to start from a clean world, so that the
   run's work doesn't depend on what an earlier run or my own setup left
   behind.
4. As an operator, I want Linewright to keep sessions that run at the same
   time apart from each other, so that work in parallel doesn't interfere.
5. As a maintainer, I want Linewright to make the repository ready for agents
   once, not in every session, so that sessions don't spend the sessions' time
   and the host's time on the same setup.

## What a session has

A session gets the capabilities that the session's work needs. Linewright
limits the session where the limit costs the session's work nothing.

- **The session's capabilities.** A shell, the web and GitHub. Linewright
  trusts the session's agent to use these capabilities for the agent's work.
- **The skills and tools of a session.** A session or a sub-agent has only the
  skills that the harness reads from the repository. A session or a sub-agent
  has only the tools that the work of the session or sub-agent needs.
- **Not prevented.** An agent can write to GitHub outside the agent's result:
  Linewright does not prevent the write.
- **The session's GitHub token.** Linewright gives Linewright's GitHub token to
  every session. The operator can set a token for sessions
  (`LINEWRIGHT_SESSION_GITHUB_TOKEN`). Then Linewright gives a session that
  token in place of Linewright's own token. With that token, the operator
  chooses what a session can do on GitHub, such as only to read. Without that
  token, Linewright warns at startup that sessions can write to GitHub.
- **The shell.** The commands of agents run in `bash`, whatever shell the
  operator uses.
- **The installed harness.** A session never updates the harness, in the
  background or on an agent's command: every session runs the harness that
  the operator installed.
- **No person takes part in a session.** A question for a person comes back as
  the session's outcome.

## Environment variables

The environment variables of a session hold only the variables that the
session settings let through
([Session settings](operation.md#session-settings)) and the variables that
Linewright sets.

- **Passed.** The variables that the table below names, and the variables that
  the session settings give the session
  ([Session settings](operation.md#session-settings)).
- **Set.** The values that the operator's `session-env` and the repository's
  `session-env` set ([Session settings](operation.md#session-settings)).
- **Set by Linewright.** Linewright sets these variables:
  - `GH_TOKEN` and `GITHUB_TOKEN`: the session's GitHub token;
  - `TMPDIR`: the session's own temporary directory;
  - `GH_CONFIG_DIR`, in a session of a trial or of a scorer: a configuration
    of `gh` that Linewright makes
    ([The repository on GitHub](benchmarks.md#the-repository-on-github));
  - the harness's settings that the rules under
    [What a session has](#what-a-session-has) need, such as the shell.

| variables                                                              | what for                                         |
| ---------------------------------------------------------------------- | ------------------------------------------------ |
| `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`                             | to find programs and the user's home             |
| `LANG`, `LANGUAGE`, `LC_*`, `TZ`                                       | the locale and the time zone                     |
| `TERM`                                                                 | the terminal that tools format for               |
| `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME` | where tools keep their configuration and caches  |
| `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY`, in either case   | to reach the network through the host's proxy    |
| `SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`                 | to trust the host's certificate authorities      |
| `ANTHROPIC_*`, `CLAUDE_*`                                              | the harness's configuration and credentials      |

- **Patterns.** A name that ends in `*` names every variable with that prefix.
- **The harness's namespaces.** Of the harness's variables, the table passes
  the variables in the namespaces that the harness owns. The operator passes
  or sets a setting outside those namespaces, such as `DISABLE_TELEMETRY`, like
  any other variable.
- **Which value wins.** A variable that Linewright sets replaces a variable of
  the same name that the table or `session-pass-env` passes. A value that
  `session-env` sets replaces a passed value.
- **Linewright's own variables.** When `session-env` sets a variable that
  Linewright may set, that value is a wrong value
  ([Configuration](operation.md#configuration)). `GH_CONFIG_DIR` is the
  exception: in a session of a trial or of a scorer, Linewright's value
  replaces the value from `session-env`.
- **Set values.** The values of `session-env` are strings, and Linewright takes
  each string as written. For example, a `$` refers to no variable, and an
  empty string sets the variable empty.
- **What environment variables can't hold.** A name or a value that
  `session-env` sets is a wrong value when environment variables can't hold
  that name or value. Examples are an empty name, an `=` in a name, and a NUL
  byte in a name or a value.
- **Credentials passed.** The credentials that the table passes are the
  credentials that the table's variables hold, where the format of each variable
  puts the credentials:

  | variables                                              | the credentials                                                                                                                     |
  | ------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------- |
  | the variables that the harness reads a credential from | the value                                                                                                                           |
  | the proxy variables                                    | the password in the URL, both as written and percent-decoded                                                                        |
  | the variables that the harness reads request headers from | the value of each header, both whole and, when the value opens with a scheme, without the scheme, as in `Authorization: Bearer …` |
- **Never passed.** `session-pass-env` never passes Linewright's GitHub tokens,
  the webhook secret or the client secrets of the identity providers. A
  pattern skips these variables, and a name of one of these variables is a
  wrong value.
- **Logged at startup.** At startup, Linewright logs the names, never the
  values, of the variables in Linewright's environment that sessions do not
  get. Linewright also logs the names that `session-env` sets for the whole
  pipeline.

## Environment

When there is a setup command, the clone of every run starts from the
environment. The environment is the repository that the setup command made
ready for the work of agents once, and not in each run. A run's clone starts
from the environment much as a container starts from the container's image.

- **The setup command.** `setup.command`
  ([Configuration](operation.md#configuration)). Linewright runs the setup
  command with `bash`, in the root of a clone of the default branch at the
  branch's head. The setup command gets nothing on the command's standard
  input. The setup command gets the whole pipeline's environment variables
  ([Environment variables](#environment-variables)), and a temporary
  directory of the command's own as `TMPDIR`.
- **No setup command.** Without a setup command, a run's clone is a plain clone
  of the run's branch. Linewright keeps an environment that an earlier build
  made, unused, until someone sets a setup command again.
- **A build.** When Linewright runs the setup command, that is a build of the
  environment. A build succeeds when the setup command exits with status 0
  within `setup.timeout`. Otherwise, the build fails. A build is not a run.
  Processes that a build leaves running end when the build ends. Linewright
  keeps only the build's files.
- **A run's clone.** A copy of the environment, with the run's branch checked
  out in the copy. The copy shares the environment's disk space where the
  filesystem allows.

### Building

Linewright rebuilds the environment when what Linewright built the
environment from changes, when the environment grows old, or on request. A
build replaces the environment only when the build succeeds.

- **Triggers.** A build starts on any of these triggers:
  - a change, from what Linewright built the environment with, to the setup
    command or to a value that `session-env` or `session-pass-env` gives the
    variables that the setup command runs with;
  - the environment gets older than `setup.max-age`;
  - `lw environment rebuild`.

| State      | Event                        | Next       | Effect                                                                    |
| ---------- | ---------------------------- | ---------- | ------------------------------------------------------------------------- |
| none       | `serve` starts, or a trigger | building   | the setup command starts; runs wait as under [Holds](runs.md#holds)       |
| building   | the build succeeds           | ready      | the build becomes the environment                                         |
| building   | the build fails              | none       | nothing more                                                              |
| ready      | a trigger                    | rebuilding | the setup command starts; sessions still start from the environment       |
| rebuilding | the build succeeds           | ready      | the build replaces the environment                                        |
| rebuilding | the build fails              | ready      | the environment from the last build that succeeded stays                  |
| building   | a trigger                    | building   | another build starts once the current build ends                          |
| rebuilding | a trigger                    | rebuilding | another build starts once the current build ends                          |
| building   | `serve` exits                | none       | Linewright abandons the build                                             |
| rebuilding | `serve` exits                | ready      | Linewright abandons the build                                             |

- **A replaced environment.** A run that has already copied the environment
  keeps the run's copy. Linewright removes the replaced environment once no
  copy from the replaced environment is in progress.
- **Kept.** Linewright keeps these across restarts, and redacts the secrets in
  them ([Secrets](operation.md#secrets)): the environment, the commit and the
  time that Linewright built the environment from, the output of the latest
  build, and the output of the latest build that failed.
- **Stopping.** A drain waits for no build and starts no build. When a trigger
  came while `serve` was down, a build starts once `serve` starts.
- **`lw environment rebuild`.** `lw environment rebuild` asks `serve` to build
  the environment, and returns once the build ends. With `--no-wait`, the
  command returns once `serve` has taken the request. The command refuses a
  request at a time when no build may start, such as during a drain. The
  refusal says why, and Linewright does not keep the request for later. The
  output and the exit statuses of the command are those of the monitoring
  commands ([Output](operation.md#output)). The command succeeds when
  Linewright did what the command asked for: a build that succeeded or, with
  `--no-wait`, a request that `serve` took. Otherwise, the command fails, such
  as when the build failed or when there is no setup command.
- **What `lw environment rebuild` refuses.** `lw environment rebuild` prints the
  message of the first row that fits, and fails:

  | The request comes | Message |
  | --- | --- |
  | where there is no setup command, and also where the repository has no files that Linewright can use ([Linewright's files](repository.md#linewrights-files)) | "there is no setup command: set `setup.command` to build the environment" |
  | while `serve` drains or stops | "`serve` is draining, and a drain starts no build" |
  | while `serve` is exiting | "`serve` takes no rebuild: it is exiting" |

### `lw environment`

`lw environment` shows the environment as `lw status` shows the environment
([`lw status`](operation.md#lw-status)). Then `lw environment` shows the output
of the latest build. If that build succeeded, `lw environment` also shows the
output of the latest build that failed.

- **A build.** For each build, `lw environment` shows the build's command,
  when the build started, the build's exit status, how long the build ran and
  the build's output. `lw environment` shows the build as a transcript shows
  the transcript's maintenance command ([Transcripts](runs.md#transcripts)).
- **`--follow`.** With `--follow`, `lw environment` shows a build in progress
  so far, then follows the build, and ends when the build ends.
- **`--json`.** With `--json`, each build is an object, as the maintenance
  command is an object in `logs --json`. The object also holds the commit that
  the build built from.
- **A build's lines.** A build starts with "build N: started TIME", then ",
  from `COMMIT`" where the build has a commit. The command's line comes next,
  "setup: COMMAND → ACCOUNT". The build's output comes under the command's
  line, and two spaces indent each line of the output. ACCOUNT is the
  command's exit status and how long the command ran, as for the maintenance
  command in a transcript ([Transcripts](runs.md#transcripts)). While the
  build runs, ACCOUNT is "running". Where the build failed, ACCOUNT is red on a
  terminal.
- **No setup command.** When there is no setup command, `lw environment` says
  "environment: there is no setup command".

## Isolation

Linewright keeps sessions that run at the same time apart, so that the
sessions do not disturb each other. Linewright also makes sure that a run does
not depend on what an earlier run left behind, or on the host's user-level
setup. Isolation is best effort. Isolation covers what sessions can observe of
each other, and not where sessions run: sessions share the host and the host's
user. So what a session reaches outside the session's clone is not isolated.

When a turn ends, however the turn ends, every process that the turn started
ends with the turn. That includes the processes that left the turn's process
group or the turn's process session.

## Out of scope

- One container per run, in place of agents as processes beside Linewright.
- A copy, in a session's clone, of what the setup command wrote outside the
  setup command's own clone.
- A session's clone at the environment's own path. Files that record their
  absolute path, such as the scripts of a virtual environment, need that path.
- Variables that Linewright gives only to the setup command, and not to
  sessions, such as a registry token.
- Isolation of sessions from credentials that Linewright's user can read, such
  as `~/.config/gh/hosts.yml`, `~/.aws/credentials` or the harness's own login,
  and redaction of those credentials. A container is the isolation, or a user
  that Linewright alone runs as and that holds no other credentials.

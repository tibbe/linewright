# Sessions

An agent session works in a world Linewright builds for it, on a host it
shares with the sessions running beside it. Linewright gives a session what
its work needs, and limits it where that costs its work nothing.

For example, the operator passes `NPM_TOKEN` so that an implement session can
install the project's private packages.

## User Stories

1. As an operator, I want to choose what agent sessions can do on GitHub, so
   that an agent can't change more than I let it.
2. As an operator, I want to choose what of my environment variables sessions
   get, so that they have the project's tools and credentials, and Linewright's
   own only where I let them.
3. As an operator, I want each run to start from a clean world, so that
   its work doesn't depend on what an earlier run or my own setup left
   behind.
4. As an operator, I want sessions running at once kept from each other, so
   that work in parallel doesn't interfere.
5. As a maintainer, I want the repository made ready for agents once, not in
   every session, so that sessions don't spend their time and the host's on
   the same setup.

## What a session has

A session gets the capabilities its work needs, and is limited where that
costs its work nothing.

- **Its capabilities.** A shell, the web and GitHub, which its agent is
  trusted to use for its work.
- **A session's skills and tools.** A session or sub-agent has only the
  skills that the harness reads from the repository, and only the tools its
  work needs.
- **Not prevented.** An agent writing to GitHub outside its result is not
  prevented.
- **The session's GitHub token.** Linewright gives its GitHub token to every
  session. If the operator sets a token for sessions
  (`LINEWRIGHT_SESSION_GITHUB_TOKEN`), Linewright gives a session that token
  in place of its own token. With that token, the operator chooses what a
  session can do on GitHub, such as to read only. Without that token,
  Linewright warns at startup that sessions can write to GitHub.
- **The shell.** Agents' commands run in `bash`, whatever shell the operator
  uses.
- **As installed.** A session never updates the harness, in the background
  or on an agent's command: every session runs the harness the operator
  installed.
- **No person takes part in a session.** A question for a person comes back
  as the session's outcome.

## Environment variables

A session's environment variables hold only the variables that the session
settings let through ([Session settings](operation.md#session-settings)) and
those Linewright sets.

- **Passed.** The variables this table names, and those that the session
  settings give the session ([Session settings](operation.md#session-settings)).
- **Set.** The values that the operator's and the repository's `session-env`
  set ([Session settings](operation.md#session-settings)).
- **Set by Linewright.** Linewright sets these:
  - `GH_TOKEN` and `GITHUB_TOKEN`: the session's GitHub token;
  - `TMPDIR`: the session's own temporary directory;
  - `GH_CONFIG_DIR`, in a session of a trial or of a scorer: a configuration
    of `gh` that
    Linewright makes
    ([The repository on GitHub](benchmarks.md#the-repository-on-github));
  - the harness's settings that the rules under
    [What a session has](#what-a-session-has) need, such as the shell.

| variables                                                                | what for                                           |
| ------------------------------------------------------------------------ | -------------------------------------------------- |
| `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`                               | finding programs and the user's home               |
| `LANG`, `LANGUAGE`, `LC_*`, `TZ`                                         | locale and time zone                               |
| `TERM`                                                                   | the terminal tools format for                      |
| `XDG_CONFIG_HOME`, `XDG_CACHE_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`   | where tools keep their configuration and caches    |
| `HTTP_PROXY`, `HTTPS_PROXY`, `NO_PROXY`, `ALL_PROXY`, in either case     | reaching the network through the host's proxy      |
| `SSL_CERT_FILE`, `SSL_CERT_DIR`, `NODE_EXTRA_CA_CERTS`                   | trusting the host's certificate authorities        |
| `ANTHROPIC_*`, `CLAUDE_*`                                                | the harness's configuration and credentials        |

- **Patterns.** A name ending in `*` names every variable with that prefix.
- **The harness's namespaces.** Of the harness's variables, the table passes
  those in the namespaces it owns; a setting outside them, such as
  `DISABLE_TELEMETRY`, the operator passes or sets like any other variable.
- **Which value wins.** A variable Linewright sets itself replaces one of the
  same name the table or `session-pass-env` passes, and a value `session-env`
  sets replaces a passed one.
- **Linewright's own.** `session-env` setting a variable Linewright may set
  itself is a wrong value ([Configuration](operation.md#configuration)), but
  for `GH_CONFIG_DIR`: in a session of a trial or of a scorer, Linewright's
  value replaces it.
- **Set values.** `session-env`'s values are strings, taken as written, such
  as a `$`, which refers to no variable, or an empty string, which sets the
  variable empty.
- **What environment variables can't hold.** A name or value `session-env` sets
  that environment variables can't hold is a wrong value, such as an empty
  name, an `=` in a name or a NUL byte in either.
- **Credentials passed.** The credentials the table passes are those its
  variables hold, where each variable's format puts them:

  | variables                                    | the credentials                                                                                                  |
  | -------------------------------------------- | ---------------------------------------------------------------------------------------------------------------- |
  | those the harness reads a credential from    | the value                                                                                                        |
  | the proxy variables                          | the password in the URL, both as written and percent-decoded                                                     |
  | those the harness reads request headers from | each header's value, both whole and, when it opens with a scheme, without it, as in `Authorization: Bearer …` |
- **Never passed.** `session-pass-env` never passes Linewright's GitHub
  tokens, the webhook secret or the identity providers' client secrets: a
  pattern skips them, and naming one is a wrong value.
- **Logged at startup.** At startup Linewright logs the names, never the
  values, of the variables in its environment that sessions are not given,
  and the names that `session-env` sets for the whole pipeline.

## Environment

With a setup command, every run's clone starts from the environment: the
repository made ready for agents' work once, by the setup command, rather than
in each run, much as a container starts from its image.

- **The setup command.** `setup.command`
  ([Configuration](operation.md#configuration)), run by `bash` in the root of
  a clone of the default branch at its head, with nothing on its standard
  input, with the whole pipeline's environment variables
  ([Environment variables](#environment-variables)) and a temporary directory
  of its own as `TMPDIR`.
- **No setup command.** Without one, a run's clone is a plain clone of its
  branch. An environment built earlier is kept, unused, until a setup
  command is set again.
- **A build.** Running the setup command is a build of the environment. A
  build succeeds when the command exits with status 0 within
  `setup.timeout`, and fails otherwise. A build is not a run. Processes it
  leaves running end when it ends; only its files are kept.
- **A run's clone.** A copy of the environment with the run's branch
  checked out in it, sharing the environment's disk space where the filesystem
  allows.

### Building

The environment is rebuilt when what it was built from changes, when it grows
old, or on request, and a build replaces it only by succeeding.

- **Triggers.** A build starts on any of these:
  - the setup command, or a value `session-env` or `session-pass-env` gives
    the variables it runs with, changing from what the environment was built
    with;
  - the environment growing older than `setup.max-age`;
  - `lw environment rebuild`.

| State      | Event                        | Next       | Effect                                                                                       |
| ---------- | ---------------------------- | ---------- | -------------------------------------------------------------------------------------------- |
| none       | `serve` starts, or a trigger | building   | the setup command starts; runs wait as under [Holds](runs.md#holds)                          |
| building   | the build succeeds           | ready      | the build becomes the environment                                                            |
| building   | the build fails              | none       | nothing more                                                                                 |
| ready      | a trigger                    | rebuilding | the setup command starts; sessions go on starting from the environment                       |
| rebuilding | the build succeeds           | ready      | the build replaces the environment                                                           |
| rebuilding | the build fails              | ready      | the environment as last built stays                                                          |
| building   | a trigger                    | building   | another build starts once this one ends                                                      |
| rebuilding | a trigger                    | rebuilding | another build starts once this one ends                                                      |
| building   | `serve` exits                | none       | the build is abandoned                                                                       |
| rebuilding | `serve` exits                | ready      | the build is abandoned                                                                       |

- **A replaced environment.** A run that has already copied the
  environment keeps its copy, and the replaced environment is removed once no
  copy from it is in progress.
- **Kept.** The environment, the commit and time it was built from and the
  output of the latest build and of the latest that failed are kept across
  restarts, with secrets redacted ([Secrets](operation.md#secrets)).
- **Stopping.** A drain waits for no build and starts none. A trigger that
  came while `serve` was down builds once it starts.
- **`lw environment rebuild`.** It asks `serve` to build, and returns once the
  build ends; `--no-wait` returns once `serve` has taken the request. A
  request while no build may start, as under a drain, is refused, saying
  why, and is not kept for later. Its output and exit statuses are the
  monitoring commands' ([Output](operation.md#output)): it succeeds when what
  it asked for was done, a build that succeeded or, with `--no-wait`, a
  request `serve` took, and fails otherwise, such as when the build failed or
  there is no setup command.
- **What `lw environment rebuild` refuses.** It prints the message of the first
  row that fits, and fails:

  | The request comes | Message |
  | --- | --- |
  | where there is no setup command, also where the repository has no files that Linewright can use ([Linewright's files](repository.md#linewrights-files)) | "there is no setup command: set `setup.command` to build the environment" |
  | while `serve` drains or stops | "`serve` is draining, and a drain starts no build" |
  | while `serve` is exiting | "`serve` takes no rebuild: it is exiting" |

### `lw environment`

`environment` shows the environment as `status` does
([`lw status`](operation.md#lw-status)), then the output of its latest build.
If that build succeeded, it also shows the output of the latest build that
failed.

- **A build.** Each build shows its command, when it started, its exit
  status, how long it ran and its output, as a transcript shows its
  maintenance command ([Transcripts](runs.md#transcripts)).
- **`--follow`.** It shows a build in progress so far, then follows it, and
  ends when the build ends.
- **`--json`.** Each build is an object as the maintenance command's is in
  `logs --json`, with the commit it built from.
- **A build's lines.** A build starts with "build N: started TIME", then ", from
  `COMMIT`" where it has a commit. The command's line comes next, "setup:
  COMMAND → ACCOUNT", and the build's output under it, each line indented by two
  spaces. ACCOUNT is the command's exit status and how long it ran, as for the
  maintenance command in a transcript ([Transcripts](runs.md#transcripts)), or
  "running" while the build runs. Where the build failed, it
  is red on a terminal.
- **No setup command.** `environment` says "environment: there is no setup
  command".

## Isolation

Linewright keeps sessions running at once from disturbing each other, and a
run from depending on what an earlier run left behind or on the host's
user-level setup. Isolation is best effort, of what sessions can
observe of each other, not of where they run: sessions share the host and its
user, so what a session reaches outside its clone is not isolated.

When a turn ends, however it ends, every process it started ends with it,
including those that left its process group or session.

## Out of scope

- One container per run, instead of agents as processes beside Linewright.
- Carrying into a session's clone what the setup command wrote outside its
  own clone.
- Giving a session's clone the environment's own path, which files that
  record their absolute path, such as a virtual environment's scripts, need.
- Variables only the setup command is given, such as a registry token that
  sessions are not.
- Keeping sessions from, or redacting, credentials stored where Linewright's
  user can read them, such as `~/.config/gh/hosts.yml`, `~/.aws/credentials` or
  the harness's own login. A container, or a user of its own that holds no other
  credentials, is the isolation.

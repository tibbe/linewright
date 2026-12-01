# Running Linewright

This guide is for whoever runs Linewright. The [user guide](user-guide.md) is
for everyone who works with it on GitHub.

## Installing

You need `git` (2.45 or later), `bash` and
[Claude Code](https://code.claude.com) (`claude`) on the path, your project's
toolchain so agents can build and test it, and a GitHub user account for
Linewright with write access to the repository. Agents' commands run in
`bash`, whatever shell you use.

Download `lw` from a [release](https://github.com/tibbe/linewright/releases):
Linux on x86_64 and aarch64, `gnu` or static `musl` (for Alpine and older
distributions), and macOS on Apple silicon. Or build it from source with
`cargo install --path crates/linewright`.

```sh
export GH_TOKEN=...            # Linewright's account's token (or GITHUB_TOKEN)
export LINEWRIGHT_SESSION_GITHUB_TOKEN=...  # optional: agents' token, see Secrets
export ANTHROPIC_API_KEY=...   # or any login Claude Code already has
lw --repo owner/name --model opus serve
```

`lw serve` polls the repository until stopped, and runs the repository's
pipeline ([The repository's files](#the-repositorys-files)). One `serve` runs
per repository on a host, and it does all of Linewright's work: every other
command asks it to act, and fails when it is not running, or shows what
Linewright knows or keeps. `lw drain` stops it once no run is working: a run
that waits, such as for checks, stays in flight and goes on once `serve`
starts again.

## Settings

Every setting is a flag, a `LINEWRIGHT_<FLAG>` environment variable or a key in
`linewright.yaml`, except `session-env`, which has no variable, and `scorer`,
which is only a key in `linewright.yaml`; `lw --help` lists them with their
defaults. A setting in a mapping, such as `command` under `setup`, is the flag
`--setup-command` and the variable `LINEWRIGHT_SETUP_COMMAND`.

Some settings shape every run, whatever the pipeline:

- `max-runs` (4 unless set) bounds the runs that work at once. A run that
  waits, such as for checks, does not count, and a run about to start, or to
  go on after a wait or a resume, is queued until there is a place.
- `require-label`, where set, has an event start a run on an item only while
  the item has that label. Linewright adds it to every issue and pull request
  that a run creates.
- `result-retries` (1 unless set) is how many times a stage's result that
  Linewright cannot use goes back to its session before the run fails.
- `ci-grace` (2m unless set) is how long a wait for `checks` gives a pull
  request's checks to appear after its last push. Where none has appeared by
  then, the wait ends as `passed`.
- `merge-method` is how `pr.merge` merges, and how `pr.update-branch` brings a
  branch up to date: by default, the first of merge, rebase and squash that the
  repository allows, and merge only where it does not require linear history.

### Session settings

`model`, `effort` (`low`, `medium`, `high`, `xhigh` or `max`),
`session-timeout`, `session-env` and `session-pass-env` are the session
settings. What the layers give, from your flags, variables and
`linewright.yaml`, and the repository's `.linewright/config.yaml`, is the
whole pipeline's. `model` has no default: you set it for the whole pipeline,
to one your credentials can use, and Linewright starts no session without it.
`effort` is `medium` unless you set it, and `session-timeout` 6h.

A worker of the pipeline can set its own, in `.linewright/pipeline.yaml`, and
a setting it sets takes the place of the whole pipeline's for its sessions:

```yaml
workers:
  design:
    model: opus
    effort: high
    session-timeout: 2h
```

A session's timeout covers every stage of the worker's in the run, and only
the time that it works: a wait between two stages does not count.

A model or effort Linewright sets wins over `ANTHROPIC_MODEL`,
`CLAUDE_CODE_EFFORT_LEVEL` and the repository's Claude Code settings.

The repository can set `model`, `effort` and `session-timeout` too, and
`setup` and `maintenance`, in `.linewright/config.yaml` on its default branch.
Its settings win over your file, and your flags and variables win over its
settings. Any other key there, such as `max-runs`, is a problem of its files.

`session-env` and `session-pass-env` are different: the repository's, in
`config.yaml` or a worker's mapping, are settings apart from yours, and stay
within what yours allow. Your `session-pass-env` names the variables of
Linewright's environment that a session may be given, and the repository's
names those that it is given: where the repository's names none, sessions get
none of them. Your `session-env` sets its values in every session, and the
repository's sets others. A name in the repository's `session-pass-env` that
yours does not cover, or a name in its `session-env` that yours sets, is a
problem of its files.

A scorer ([Trials and scores](#trials-and-scores)) is of no worker. It takes
the session settings from the `scorer` mapping in `linewright.yaml`, and what
that mapping leaves out from the whole pipeline. `scorer` has no flag or
variable, and the repository's file cannot set it.

```yaml
model: sonnet
scorer:
  model: opus
  effort: high
```

### The environment

Instead of every session installing the project's dependencies, Linewright can
make the repository ready once, in the environment, and start every run's
clone from it. The setup command builds the environment, and the maintenance
command runs in each new clone to bring it up to date with its branch.

```yaml
maintenance: npm install

setup:
  command: npm ci
  max-age: 24h
  timeout: 60m
```

Neither can be set for a worker. Without a setup command there is no
environment, and each run's clone is a plain clone of its branch.

- **The setup command** runs with `bash` in the root of a clone of the default
  branch at its head, with nothing on its standard input and the sessions'
  variables (see [Variables your build needs](#variables-your-build-needs)).
  A build that runs past `timeout` (60m unless set) fails. Processes it leaves
  running end when it ends: only its files are kept, so start services, such
  as a database, in the maintenance command.
- **What a run's clone gets.** A copy of the environment, such as its
  `node_modules` or `.venv`, with the run's branch checked out in it,
  sharing the environment's disk space where the filesystem supports it. What
  the setup command writes outside its clone, such as in `~/.cache`, isn't
  copied, but sessions on the same host see it anyway. A copied file that
  holds the environment's absolute path, such as a script in a Python virtual
  environment, needs the maintenance command to fix it, as `uv sync` does.
- **When it is rebuilt.** When the setup command, or a variable it gets from
  `session-pass-env` or `session-env`, changes; once it is older than
  `max-age` (24h unless set); and on `lw environment rebuild`. A build
  replaces the environment only once it succeeds, so sessions keep starting
  from the last good one meanwhile. Until a first build succeeds, no run
  works.
- **A build that fails** shows in `lw status` and `lw environment`; the last
  good environment stays in use, and the next change, `max-age` or
  `lw environment rebuild` builds again.
- **Draining** waits for working runs, not builds, and starts none; an
  environment survives restarts.

### The maintenance command

`maintenance` is a command that runs once in each new clone, which brings it
up to date with its branch and ready for the agent, such as by installing
what its branch changes or starting a database. A run makes its clone when
its first agent stage starts, and again for an agent stage after a wait.
`bash` runs it in the root of the clone, with nothing on its standard input,
in the environment variables of the session about to work there (see
[Variables your build needs](#variables-your-build-needs)). Keep it quick
when nothing has changed.

- **Its timeout** is that session's, `session-timeout`, which counts from
  when the clone starts being made.
- **A command that fails**, not exiting with status 0, doesn't stop the
  session: the agent starts all the same, in the clone as the command left
  it, and isn't told. The command's output shows in the session's transcript.
  A command that times out fails the run.
- **What it leaves running**, such as a dev server, ends when the run is done
  with the clone: Linewright sends its process group SIGTERM, then SIGKILL. A
  process that leaves the group, or a container it starts, outlives the run.
- **Its output** is kept with the run, redacted, in `setup.log` in the
  session's directory under `sessions/` in the work directory.

## The repository's files

The repository tells Linewright what to do in `.linewright/` on its default
branch: its pipeline in `pipeline.yaml`, with the prompts and result schemas
that it names, and its settings in `config.yaml`. Any other file there, but
for a hidden one, is a problem.
[`examples/pipeline/`](../examples/pipeline/) is a pipeline to start from,
and the [user guide](user-guide.md#the-pipeline) says what it does.

A run reads the files as it starts, and works from them to its end, whatever
its branch holds. The `setup` settings are read at each poll.

`lw validate [DIR]` checks the files in DIR, `.linewright` by default, as
`serve` would, without `serve` or the network. It prints each problem as
`FILE: PROBLEM` and exits 1, or prints nothing and exits 0. Run it in the
repository's CI, so that a pipeline with a problem is not merged. It leaves
out what depends on your settings, such as which variables a session may be
given.

When the default branch has files that Linewright cannot use, `serve` goes on
with the files it last could use, and `lw status`, `lw explain`, Server and a
notice on every screen of the web UI name each file and its problem, until
the default branch fixes them. A repository that has never had files that
Linewright could use starts no run. A failed run keeps the files it started
with, and fails again on resume where this release cannot use them.

## The container image

The `Dockerfile` builds the base image, `ghcr.io/tibbe/linewright`: `lw`,
Claude Code, `git`, `gh`, `jq`, `python3` and `ripgrep` on Debian, without
Node.js. Build your own image from it with your project's toolchain added.

The image is published for `linux/amd64` and `linux/arm64` under one tag,
which pulls the host's architecture. If your image downloads tools built for
one architecture, pick the download by the `TARGETARCH` build argument, as
`deploy/Dockerfile` does for sccache.

It runs as the user `linewright`, uid and gid 1000. To give a work directory
on the host another owner, build it with the `LINEWRIGHT_UID` and
`LINEWRIGHT_GID` build arguments. [`deploy/`](../deploy/README.md) runs
Linewright on itself in a locked-down container.

## The work directory

`work-dir` holds Linewright's records of its runs and bookkeeping in one
database, `linewright.db` in each repository's work directory, and beside it
the runs' transcripts and attachments, the clones, the environment and the
tasks. Keep it on a local filesystem: the database does not work over NFS or
SMB, and Linewright warns at startup when it finds one. Under Docker Desktop
on macOS, put it in a named volume rather than a bind mount.

To back it up, copy the work directory while no `lw` command runs on it. While
`serve` runs, copy the database with SQLite's online backup, such as
`sqlite3 linewright.db ".backup COPY"`, then the rest of the directory.

Back up the work directory before you upgrade. Each release updates the
database to its own schema when it first opens it, but not while another `lw`
has it open, so upgrade once the earlier `serve` has exited. An earlier
release refuses the updated database: to go back, restore the backup. Runs
since the upgrade are lost.

## Agent sessions

Agent sessions ignore your user-level Claude Code setup: its settings,
skills, plugins, MCP servers, `CLAUDE.md` and claude.ai connectors, and the
`CLAUDE.md` files in directories above their clones. They read the
repository's `AGENTS.md`, `CLAUDE.md`, `.claude/` and `.mcp.json`, plus any
managed policy, and auto-memory is always off.

Put what sessions need in the repository (its `.claude/settings.json` or
`.mcp.json`) or in the environment: variables named in `session-pass-env` or
set in `session-env` (see
[Variables your build needs](#variables-your-build-needs)), and
`ANTHROPIC_API_KEY` in place of an `apiKeyHelper`.

## Secrets

Agent sessions get only the environment variables they need, and Linewright
redacts secrets from transcripts, its log and what it posts.

### A read-only GitHub token for sessions

Without `LINEWRIGHT_SESSION_GITHUB_TOKEN`, sessions use Linewright's own
token, which can write, and Linewright warns at startup. Where GitHub allows
it, set it to a read-only token:

| repository owned by | `LINEWRIGHT_SESSION_GITHUB_TOKEN` |
|---|---|
| an organization Linewright's account is a member of | a [fine-grained token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) from that account, for that repository, with Read-only access to Actions, Commit statuses, Contents, Issues and Pull requests |
| an organization Linewright's account is an outside collaborator of | a classic token with the `repo` scope from a second account that has the Read role on the repository |
| a personal account | leave it unset: GitHub offers no read-only token there |

A fine-grained token
[can't call the Checks API](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens),
so sessions holding one can't list a pull request's checks with `gh pr checks`.
They still read GitHub Actions' runs and logs and commit statuses, with
`gh run list` and `gh run view --log-failed`. An agent reads the failing checks
it is to fix itself, so say in your prompt how.

### Variables your build needs

Sessions get the basic variables of a shell (such as `PATH`, `HOME` and the
locale), the proxy and certificate variables, and Claude Code's own
`ANTHROPIC_*` and `CLAUDE_*`. Name the rest in your `session-pass-env` to let
sessions be given them from Linewright's environment, and in the repository's
`session-pass-env` to give them; a name ending in `*` names every variable
with that prefix. Claude Code's settings outside those prefixes, such as
`DISABLE_TELEMETRY`, are part of the rest: pass them too, or set them in a
[managed settings file](https://code.claude.com/docs/en/managed-settings),
which sessions read. At startup Linewright logs the names of the variables it
keeps from sessions, and the names `session-env` sets for the whole pipeline,
so a build that fails only in a session shows there what to add.

| for | name in your and the repository's `session-pass-env` |
|---|---|
| Rust | `CARGO_HOME`, `RUSTUP_HOME` |
| Java | `JAVA_HOME` |
| Claude Code on Amazon Bedrock | `AWS_*`, and its secrets, such as `AWS_BEARER_TOKEN_BEDROCK` or `AWS_SECRET_ACCESS_KEY`, to `secrets` |
| Claude Code on Google Vertex AI | `CLOUD_ML_REGION`, `GOOGLE_APPLICATION_CREDENTIALS` |
| Claude Code's other settings | their names, such as `DISABLE_TELEMETRY` or `BASH_DEFAULT_TIMEOUT_MS` |

To give sessions a value Linewright's environment doesn't hold, set it in
`session-env`, or with `--session-env NAME=value` once per variable. Values are
strings, used as written, and win over a variable of the same name passed from
Linewright's environment. For a Rust project, `linewright.yaml` would have:

```yaml
session-pass-env: [CARGO_HOME, RUSTUP_HOME]
session-env:
  RUST_LOG: info
```

and the repository's `.linewright/config.yaml`:

```yaml
session-pass-env: [CARGO_HOME, RUSTUP_HOME]
session-env:
  CARGO_TERM_COLOR: never
```

Credentials your agents need for other services, such as a cloud account or a
database, go in `session-pass-env` too; keep them out of `session-env`, which
is not redacted. Name the variables that hold
secrets in `secrets` as well, so that Linewright redacts them; it redacts on
its own those sessions get without your naming them, such as Claude Code's
login, a credential in its `ANTHROPIC_CUSTOM_HEADERS`, or a proxy's password:

```yaml
session-pass-env: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION]
secrets: [AWS_SECRET_ACCESS_KEY]
```

As with every variable you let through, a session gets them only where the
repository's `session-pass-env`, in its `config.yaml` or a worker's mapping,
names them too.

A `--secrets` flag and `LINEWRIGHT_SECRETS` add their names to those in
`linewright.yaml`.

### Credentials outside Linewright

Sessions can read Claude Code's credential and every file of the user
Linewright runs as. Give Linewright a Claude Code credential of its own, and
run it as a user, or in a container, that holds no credentials you don't mean
sessions to have, such as in `~/.config/gh`, `~/.netrc`, `~/.aws` or
`~/.git-credentials`.

## Trials and scores

A trial runs a task again
([Capturing a task](tuning-a-pipeline.md#capturing-a-task)), in place of GitHub:
the task's stage, or the whole pipeline from where its `on` sends the task's
event until the run ends or comes to a wait. No check runs in a trial, and
nobody reviews. A scorer then scores what it made against the task's
criteria. `serve` runs both, for a benchmark run
([Benchmark runs](#benchmark-runs)). A capture needs its criteria, as
`lw capture ID --benchmark BENCHMARK --name NAME --criteria FILE`, since they
are what the scorer scores by. The scorer is an agent in a session of its own:
it reads the trial's sessions and writes, and its clone has the branch the
trial pushed checked out, or the default branch when it pushed none. It also
looks for a leak: a session that learned how the work turned out, such as from
the merged pull request, whose trial says nothing about the work.

A trial's pipeline is the repository's files on the default branch as the
benchmark run starts. To try a change, run the trials under a configuration:
a directory laid out as `.linewright/`, holding the pipeline file, any prompt
or result schema, and a `config.yaml` that sets only `model`, `effort` and
`session-timeout`. Each file in it takes the place of the repository's, and
each setting overrides every worker's and every layer, flags included. A
benchmark run's launch refuses a configuration with an error, naming the file
and the error, and each trial keeps a copy of it in its output's
`configuration/`. The scorer does not take it.

A trial's and a scorer's sessions have a `gh` kept from the task's repository
on GitHub, and the scorer's session takes its settings from `scorer`
([Session settings](#session-settings)). A scorer scores only a trial whose
run ended done or came to a wait, and keeps the score in the trial's output:

```text
score.json  the verdict (pass or fail), whether a leak was found and the tool
            calls that show it, each with the scorer's reasoning, the
            scorer's model and effort, and the version of Linewright
scorer/     the record of the scorer's session, which score.json names
```

A scorer that gives up, fails, ends without a result Linewright accepts or is
stopped keeps nothing, and its trial shows why it has no score.

## Benchmark runs

A benchmark run makes a trial of each task of a benchmark under several
configurations, and scores each trial. `lw benchmark-run launch BENCHMARK`
launches one under `as-is`, which changes nothing, and a configuration for each
`--configuration NAME=DIR`, laid out as [a configuration](#trials-and-scores),
with `--repetitions N` trials of each task under each configuration, 1 by
default:

```sh
lw benchmark-run launch 1 --configuration "Shorter prompt=tries/short" --repetitions 3
```

The launch keeps a copy of each task of the benchmark and of each configuration
under `benchmark-runs/ID/` in the work directory, so a later change to the
benchmark, a task's criteria or a configuration's directory leaves the benchmark
run as it was. Only names follow: the benchmark run shows each task under its
name as it is now. It refuses a benchmark with no tasks, a configuration with an
error and two configurations with one name, `as-is` among them, and then writes
nothing. The trials' outputs are to go in `benchmark-runs/ID/CONFIG/TASK/REP`,
where CONFIG and TASK are the configuration's and the task's IDs.

`lw benchmark-run show ID` shows a benchmark run's state, each trial, and each
configuration's results: its pass rate and passes for each task, of the trials
with a score and no leak, the mean and total of its trials' cost and time, its
leaks and its trials without a score, with the scorers' cost apart. For a
benchmark of the whole pipeline, it also gives the mean cost of each stage
that its trials went through.
`lw benchmark show BENCHMARK` lists the benchmark's benchmark runs, latest
first, `lw benchmark-run rename-configuration ID CONFIGURATION NAME` changes
the name of a configuration, other than `as-is`, by its ID, and
`lw benchmark-run cancel ID` cancels one, stopping its trials and scorers in
flight. The commands that only show something work whether `serve` is
running or not; the others ask `serve`, and exit 3 when it is not running. They
exit 4 for a benchmark or a benchmark run that does not exist.

The web UI does the same from a benchmark's page: it lists the benchmark's
benchmark runs and launches one, with `as-is` first and each other configuration
given a name, its `model`, `effort` and `session-timeout`, and the text of the
pipeline file and of any prompt or result schema it names. Each setting starts
as the whole pipeline's, and each file as the repository's, when the form opens,
and only the settings and files you change go into it. Each benchmark run's page
follows it as it runs, with a chart of each configuration's mean cost against
its pass rate, the passes of each task under each configuration, each
configuration's figures, its cost by stage for a benchmark of the whole
pipeline, which open to its tasks and their trials, and from each trial to the
transcripts of its run and of its scorer. It renames a configuration and cancels
an open benchmark run too.

`serve` runs the benchmark runs' trials and scorers, oldest benchmark run
first, a trial's scorer before the next trial, and at most `max-trials` of them
at once (1 unless set). None starts while a run of the pipeline waits for a
place under `max-runs`. A drain and the usage limit hold them as they hold
runs, and the other holds do not. A benchmark run shows what it waits for: a
place under `max-trials`, the pipeline, a drain or the usage limit. An open
benchmark run waits while no `serve` runs, and a trial or scorer that a stop
interrupted starts again once `serve` does, a trial into a new output.

## Monitoring

`lw status` shows what the running `serve` is doing and what holds it back:
the working runs out of `max-runs`, each run in flight with its stage and
whether it works or waits, and each item that needs a person. `lw explain N`
shows where issue or pull request #N stands, its status as Board shows it,
what Linewright waits for before it acts on it next, its run in flight and a
failed run on it that can be resumed, or that Linewright leaves it alone.
`lw runs` lists the runs, each with the stage it is at or ended at, and
`--stage` keeps those that went through a stage; `lw logs N` shows a run's
transcript, with `--follow` as it happens. `lw environment` shows the
environment and its builds' output. `lw help COMMAND` has each one's options;
each takes `--json`.

A run that fails comments on its item and labels it `ready-for-human`.
`lw resume ID` resumes it at the stage where it failed, once you have fixed
what failed, and `lw discard ID` removes its clone, so that it cannot be
resumed. Each asks `serve`, and prints `Resumed run ID.` or `Discarded run
ID.`, or why `serve` refused, such as another run holding its item. The Run
screen does the same with "Resume" and "Discard".

The commands talk to `serve` over a Unix socket that only its user can open,
under `$XDG_RUNTIME_DIR/linewright/`, or `linewright-<uid>/` in the temporary
directory without it. `runs` and `logs` read the records `serve` keeps in the
work directory when no `serve` runs. They exit 3 when they need a `serve` and
none runs for the repository, and 4 when #N or the run ID names nothing.

`lw export ID DIR` writes a run's outcome, prompts, transcripts and attachments
into DIR as plain files, in the form a trial's output gives its run, whether
or not `serve` runs. DIR is made if missing and refused unless empty. A run
in flight is written as it is when the command
starts. It exits 4 when the run ID names nothing.

## The web UI

`serve` serves a web UI while `public-url` is set: the URL people reach it
at, an HTTPS URL with no path, such as `https://linewright.example.com`. It
listens on `ui-address`, a host and port, `127.0.0.1:8081` unless set
otherwise, and logs that address as it starts. It exits at startup if it
cannot listen there. Without `public-url`, it serves no web UI, and logs
why.

The UI signs people in through an identity provider, Google, GitHub or both.
Register Linewright with each provider as an OAuth app, with
`/auth/google/callback` or `/auth/github/callback` under the public URL as its
callback, such as `https://linewright.example.com/auth/google/callback`:

- **Google**: an OAuth client ID of the type "Web application", in the Google
  Cloud console. Set `google-client-id` to its client ID, and
  `LINEWRIGHT_GOOGLE_CLIENT_SECRET` to its secret. `google-signup-domains`
  names the domains, such as `example.com`, whose people may sign in.
- **GitHub**: an OAuth app, in your account's or your organization's
  developer settings. Set `github-client-id` to its client ID, and
  `LINEWRIGHT_GITHUB_CLIENT_SECRET` to its secret. `github-signup-orgs` names
  the organizations, and `org/team` for a team, whose members may sign in;
  while it is set, signing in asks the person to let Linewright read their
  organizations. An organization that restricts OAuth apps must approve
  Linewright's before its members can sign in by it.

`manager` names an identity that is always a manager, as `google:` and an
email or `github:` and a login, such as `github:octocat`. The client secrets
come from the environment only, never a flag or `linewright.yaml`, and
sessions are never given them.

```yaml
public-url: https://linewright.example.com
google-client-id: 1234-abcd.apps.googleusercontent.com
google-signup-domains: [example.com]
manager: google:alice@example.com
```

Linewright exits at startup when these settings do not fit together, such as
a provider's client ID without its secret, or a provider's setting without
`public-url`, and says which.

It answers only requests whose `Host` is the public URL's host, ignoring
case, port and a trailing dot, so that a web page elsewhere cannot read it
under a name it controls. Every other request gets `421 Misdirected
Request`, and `serve` logs each with the `Host` it named.

`serve` serves the UI over plain HTTP, so put a reverse proxy in front that
terminates TLS, such as Caddy, nginx or Nginx Proxy Manager, forwarding to
`ui-address`. Set `public-url` to the URL the proxy serves it at, such as
`https://linewright.example.com`, and open that URL as written: another name
for the same host gets 421.

For a UI reached only over a [Tailscale](https://tailscale.com) network,
[Tailscale Serve](https://tailscale.com/kb/1312/serve) gives the host's
`*.ts.net` name a trusted certificate, once the tailnet has HTTPS certificates
turned on: run `tailscale serve --bg 8081` on the host and set `public-url` to
`https://HOST.TAILNET.ts.net`. claude.ai cannot reach the MCP server there, but
Claude Code on a machine on the tailnet can.

In a container, set `ui-address` to `0.0.0.0:8081`, so the UI answers outside
the container. For a proxy on the host, publish the port on the host's
loopback, such as `127.0.0.1:8081:8081`; a proxy in a container reaches it
over a Docker network, as [`deploy/`](../deploy/README.md#the-web-ui) shows.

## Webhooks

Webhooks are optional. Without them, `serve` sees a change at its next poll,
every `poll-interval`. With them on, GitHub sends `serve` a delivery for each
change in the repository, and `serve` acts on it within seconds. The poll
still runs, for the reason [the spec](specs/webhooks.md) gives.

1. Choose a secret for the webhook to sign its deliveries with, such as one
   from `openssl rand -hex 32`.

2. Set `LINEWRIGHT_WEBHOOK_SECRET` to it where `serve` runs, and restart it.
   The secret comes from the environment only, never a flag or
   `linewright.yaml`. `serve` then also listens over plain HTTP on
   `webhook-address`, `0.0.0.0:8080` unless set otherwise, and logs
   `listening for webhook deliveries` with the address.

3. Put a reverse proxy in front for TLS, such as Caddy or nginx, forwarding
   HTTPS to `webhook-address`; [`deploy/`](../deploy/README.md#webhooks) does
   so with Nginx Proxy Manager. `serve` answers on any path.

4. As a repository admin, create the webhook in the repository's
   **Settings → Webhooks → Add webhook**. Linewright's account doesn't need
   admin rights, and where the pipeline merges pull requests must not have
   them. Set:
   - **Payload URL**: the reverse proxy's HTTPS URL, such as
     `https://linewright.example.com/`.
   - **Content type**: `application/json` or GitHub's default,
     `application/x-www-form-urlencoded`. Linewright reads either.
   - **Secret**: the secret from step 1.
   - **SSL verification**: enabled.
   - **Which events would you like to trigger this webhook?**: _Let me select
     individual events_, and tick **Issues**, **Issue comments**,
     **Pull requests**, **Pull request reviews**, **Pull request review
     comments**, **Check runs**, **Check suites**, **Statuses**,
     **Workflow runs** and **Pushes**. Linewright ignores any other event.
   - **Active**: ticked.

GitHub sends a `ping` delivery when the webhook is created. The log shows it
as `ignored: not a change Linewright acts on`, with the event `ping`, which
shows that the webhook reaches `serve` and the secrets match. Each later
delivery of a ticked event about an issue, a pull request or a branch shows as
`accepted`, with what it names, such as `issue 12`; a push of a tag shows as
ignored.

### Troubleshooting webhooks

A misconfigured webhook shows only in Linewright's log and in the webhook's
**Recent Deliveries** tab on GitHub, which lists each delivery with the answer
it got and can redeliver it:

- **Deliveries never show up in the log.** If GitHub lists them with a
  connection failure, a timeout or an error from the reverse proxy, GitHub
  cannot reach `serve`: check the payload URL, the reverse proxy and
  `webhook-address`. If GitHub lists none, the webhook is not active or does
  not send that event.
- **GitHub lists deliveries as refused, answered `401`.** The log has
  `refused`, with why: with no signature, the webhook has no secret; with a
  signature that does not match, the webhook's secret and
  `LINEWRIGHT_WEBHOOK_SECRET` differ.
- **GitHub lists deliveries as refused, answered `400`**, with a response that
  says why, which the log has too. With a content type that is neither
  `application/json` nor `application/x-www-form-urlencoded`, something
  between GitHub and `serve`, such as the reverse proxy, changed it.

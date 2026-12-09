# Running Linewright

How to install, configure and look after Linewright. For working with it on
GitHub, see the [user guide](user-guide.md). For every setting, see
[Settings](settings.md).

## Install Linewright

1. Put `git` (2.45 or later), `bash` and [Claude Code](https://code.claude.com)
   (`claude`) on the path, with your project's toolchain so agents can build
   and test it. Agents' commands run in `bash`, whatever shell you use.
2. Make a GitHub user account for Linewright with write access to the
   repository, and a token for it.
3. Download `lw` from a [release](https://github.com/tibbe/linewright/releases):
   Linux on x86_64 and aarch64, `gnu` or static `musl` (for Alpine and older
   distributions), and macOS on Apple silicon. Or build it from source with
   `cargo install --path crates/linewright`.
4. Give the repository a pipeline: copy what
   [`examples/default/`](../examples/default/) holds into it, `.linewright/`
   and the skills in `.claude/skills/`. In `.linewright/pipeline.yaml`, put
   the login of Linewright's account in place of `linewright-bot`. Check it
   with `lw validate`, and merge it into the default branch.
5. Start it:

   ```sh
   export GH_TOKEN=...            # Linewright's account's token (or GITHUB_TOKEN)
   export LINEWRIGHT_SESSION_GITHUB_TOKEN=...  # optional: agents' token, see below
   export ANTHROPIC_API_KEY=...   # or any login Claude Code already has
   lw --repo owner/name --model opus serve
   ```

`lw serve` polls the repository until stopped, and runs its pipeline. Run one
`serve` per repository on a host. It does all of Linewright's work. Every other
command either asks it to act, and fails when it is not running, or shows what
Linewright keeps.

To stop it, run `lw drain`: it stops `serve` once no run is working. A run that
waits, such as for checks, stays in flight and goes on once `serve` starts
again.

## Configure Linewright

Put your settings in `linewright.yaml` in the directory that you run `lw` in,
or give them as flags or `LINEWRIGHT_` variables. [Settings](settings.md) lists
every setting, its default, and which layer wins.

```yaml
repo: owner/name
model: sonnet
max-runs: 2
```

- **Models.** `model` has no default: set it to one your credentials can use.
  Give a worker of the pipeline its own `model`, `effort` or `session-timeout`
  in `.linewright/pipeline.yaml`, under `workers`.
- **The repository's settings.** The repository can set the session settings,
  `setup` and `maintenance`, in `.linewright/config.yaml` on its default branch.
- **A scorer's settings.** Set them under `scorer`, in `linewright.yaml` only.

## Set up the environment

Make the repository ready once, so that each session does not install the
project's dependencies again.

1. Set `setup.command` to the command that builds it, such as `npm ci`.
2. Set `maintenance` to a command that brings a clone up to date with its
   branch, quick when nothing has changed, such as `npm install`. Start
   services, such as a database, here.
3. Check the build with `lw environment`, and build it again at once with
   `lw environment rebuild`.

```yaml
maintenance: npm install

setup:
  command: npm ci
  max-age: 24h
  timeout: 60m
```

Until a first build succeeds, no run works. A file of the environment that holds
its absolute path, such as a script in a Python virtual environment, needs the
maintenance command to fix it, as `uv sync` does.
[Settings](settings.md#the-environment-and-the-maintenance-command) says when
each runs and what they keep.

## Run it in a container

The `Dockerfile` builds the base image, `ghcr.io/tibbe/linewright`: `lw`, Claude
Code, `git`, `gh`, `jq`, `python3` and `ripgrep` on Debian, without Node.js.
Build your own image from it with your project's toolchain added.

- **Architectures.** The image is published for `linux/amd64` and `linux/arm64`
  under one tag, which pulls the host's architecture. If your image downloads
  tools built for one architecture, pick the download by the `TARGETARCH` build
  argument, as `deploy/Dockerfile` does for sccache.
- **Its user.** It runs as the user `linewright`, uid and gid 1000. To give a
  work directory on the host another owner, build it with the `LINEWRIGHT_UID`
  and `LINEWRIGHT_GID` build arguments.
- **The work directory.** Under Docker Desktop on macOS, put it in a named
  volume rather than a bind mount.

[`deploy/`](../deploy/README.md) runs Linewright on itself in a locked-down
container.

## Back up and upgrade

`work-dir` holds Linewright's database, `linewright.db`, and beside it the runs'
transcripts and attachments, the clones, the environment and the tasks. Keep it
on a local filesystem: the database does not work over NFS or SMB, and
Linewright warns at startup when it finds one.

- **Back it up:** copy the work directory while no `lw` command runs on it.
  While `serve` runs, copy the database with SQLite's online backup, such as
  `sqlite3 linewright.db ".backup COPY"`, then the rest of the directory.
- **Upgrade:** back up the work directory, run `lw drain`, and start the new
  release once the earlier `serve` has exited. The new release's `serve`
  updates the database to its own schema when it first opens it, but not while
  another `lw` has it open. Until then, the release's other commands, such as
  `lw runs` and `lw export`, refuse the database and change nothing: "The
  database is from Linewright VERSION. Start `lw serve` once to upgrade it."
  `serve` removes each record that it can't make whole in its own form, with
  that record's files, and logs, as it starts, how many of each kind it removed
  and the item of each removed run that waited or had failed. From 0.27, that
  is every run, benchmark, task, benchmark run and trial, and the bookkeeping of
  the fixed stages and automations; people, their access and the environment
  are kept.
- **Go back:** restore the backup. An earlier release refuses the updated
  database, and runs since the upgrade are lost.

## Keep secrets from sessions

Sessions can read Claude Code's credential and every file of the user that
Linewright runs as. Give Linewright its own Claude Code credential. Run it as a
user, or in a container, that holds only the credentials that you want sessions
to have: check `~/.config/gh`, `~/.netrc`, `~/.aws` and `~/.git-credentials`.

### Give sessions a read-only GitHub token

Without `LINEWRIGHT_SESSION_GITHUB_TOKEN`, sessions use Linewright's own token,
which can write, and Linewright warns at startup. Where GitHub allows it, set it
to a read-only token:

| repository owned by | `LINEWRIGHT_SESSION_GITHUB_TOKEN` |
|---|---|
| an organization Linewright's account is a member of | a [fine-grained token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) from that account, for that repository, with Read-only access to Actions, Commit statuses, Contents, Issues and Pull requests |
| an organization Linewright's account is an outside collaborator of | a classic token with the `repo` scope from a second account that has the Read role on the repository |
| a personal account | leave it unset: GitHub offers no read-only token there |

A fine-grained token
[can't call the Checks API](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens),
so sessions holding one can't list a pull request's checks with `gh pr checks`.
They still read GitHub Actions' runs and logs and commit statuses, with
`gh run list` and `gh run view --log-failed`. Say in your prompt how an agent
reads the failing checks that it must fix.

### Give sessions the variables your build needs

Sessions get the basic variables of a shell (such as `PATH`, `HOME` and the
locale), the proxy and certificate variables, and Claude Code's own
`ANTHROPIC_*` and `CLAUDE_*`. For any other variable:

1. Name it in your `session-pass-env`.
2. Name it in the repository's `session-pass-env`, in `.linewright/config.yaml`
   or a worker's mapping.
3. For a scorer's session, name it in `scorer`'s `session-pass-env` in
   `linewright.yaml` instead: a scorer is given only the variables named
   there.

| for | name in your and the repository's `session-pass-env` |
|---|---|
| Rust | `CARGO_HOME`, `RUSTUP_HOME` |
| Java | `JAVA_HOME` |
| Claude Code on Amazon Bedrock | `AWS_*`, and its secrets, such as `AWS_BEARER_TOKEN_BEDROCK` or `AWS_SECRET_ACCESS_KEY`, to `secrets` |
| Claude Code on Google Vertex AI | `CLOUD_ML_REGION`, `GOOGLE_APPLICATION_CREDENTIALS` |
| Claude Code's other settings | their names, such as `DISABLE_TELEMETRY` or `BASH_DEFAULT_TIMEOUT_MS`, or set them in a [managed settings file](https://code.claude.com/docs/en/managed-settings) |

To give sessions a value that Linewright's environment doesn't hold, set it in
`session-env`. For a Rust project, `linewright.yaml` would have:

```yaml
session-pass-env: [CARGO_HOME, RUSTUP_HOME]
session-env:
  RUST_LOG: info
```

At startup Linewright logs the names of the variables that it keeps from
sessions, and the names that `session-env` sets for the whole pipeline, so a
build that fails only in a session shows there what to add.

Credentials that your agents need for other services, such as a cloud account
or a database, go in `session-pass-env` too, never in `session-env`, which is
not redacted. Name the variables that hold secrets in `secrets` as well, so that
Linewright redacts them:

```yaml
session-pass-env: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION]
secrets: [AWS_SECRET_ACCESS_KEY]
```

## Try a change with a benchmark

1. **Capture a run as a task.** Find the run's ID with `lw runs N`, make a
   benchmark, of an agent stage or a group with `--stage` or of the whole
   pipeline without it, and capture the run into it, with criteria that say what
   a good result would have been:

   ```sh
   lw benchmark add "Design" --stage design
   lw capture 1234 --benchmark 1 --name "Add invoices to the ledger" --criteria good-result.md
   ```

   The Run screen captures a run too.
2. **Write the change as a configuration:** a directory laid out as
   `.linewright/`, with the pipeline file, any prompt or result schema, and a
   `config.yaml` that sets only `model`, `effort` and `session-timeout`. Each
   file in it takes the place of the repository's, and each setting overrides
   every worker's and every layer.
3. **Launch a benchmark run** under `as-is`, which changes nothing, and your
   configurations, with `--repetitions N` trials of each task under each:

   ```sh
   lw benchmark-run launch 1 --configuration "Shorter prompt=tries/short" --repetitions 3
   ```

   Or launch it from the benchmark's page in the web UI. Its form starts with
   the whole pipeline's settings and the repository's files.
4. **Compare the results** with `lw benchmark-run show ID`, or on the benchmark
   run's page: each configuration's pass rate and passes for each task, of the
   trials with a score and no leak, its cost and time, and its leaks and trials
   without a score.

`serve` runs the trials and scorers, at most `max-trials` at once, and none
while a run of the pipeline waits for a place under `max-runs`.
`lw benchmark-run cancel ID` cancels a benchmark run, and
`lw benchmark show BENCHMARK` lists a benchmark's benchmark runs.

The launch copies each task and configuration, and Linewright's files on the
default branch as they are then, to `benchmark-runs/ID/` in the work directory:
every trial runs on those files. It refuses a launch before Linewright's first
poll since `serve` started, a benchmark with no tasks, a configuration with an
error, or two configurations with one name, and then writes nothing. Each
trial's output is in `benchmark-runs/ID/CONFIG/TASK/REP`, by the IDs of
the configuration and the task, with its score in
`score.json`: the verdict, whether a leak was found, the scorer's reasoning, its
model and effort, and the version of Linewright.

## Monitor it

- `lw status` shows what the running `serve` is doing and what holds it back:
  the working runs out of `max-runs`, each run in flight with its stage and
  whether it works or waits, and each item that needs a person.
- `lw explain N` shows where issue or pull request #N stands, and what
  Linewright waits for before it acts on it next.
- `lw runs` lists the runs, each with the stage that it is at or ended at, and
  `--stage` keeps those that went through a stage.
- `lw logs N` shows a run's transcript, and `--follow` follows it.
- `lw environment` shows the environment and its builds' output.
- `lw export ID DIR` writes a run's outcome, prompts, transcripts and
  attachments into an empty directory DIR as plain files.

`status`, `explain`, `runs`, `logs` and `environment` take `--json`. `status`
and `explain` exit with status 3 when no `serve` runs for the repository, and
`runs`, `logs`, `environment` and `export` work without it. A command exits with
status 4 when #N or the run ID names nothing.

## Serve the web UI

1. Register Linewright as an OAuth app with Google, GitHub or both. Its
   callback is `/auth/google/callback` or `/auth/github/callback` under the URL
   that people reach the UI at, such as
   `https://linewright.example.com/auth/google/callback`:
   - **Google:** an OAuth client ID of the type "Web application", in the
     Google Cloud console. Set `google-client-id` to its client ID,
     `LINEWRIGHT_GOOGLE_CLIENT_SECRET` to its secret, and
     `google-signup-domains` to the domains, such as `example.com`, whose
     people may sign in.
   - **GitHub:** an OAuth app, in your account's or your organization's
     developer settings. Set `github-client-id` to its client ID,
     `LINEWRIGHT_GITHUB_CLIENT_SECRET` to its secret, and `github-signup-orgs`
     to the organizations (or `org/team` for a team) whose members may sign in.
     An organization that restricts OAuth apps must approve Linewright's before
     its members can sign in by it.
2. Set `public-url` to that URL, and `manager` to the identity that is always a
   manager, `google:EMAIL` or `github:LOGIN`:

   ```yaml
   public-url: https://linewright.example.com
   google-client-id: 1234-abcd.apps.googleusercontent.com
   google-signup-domains: [example.com]
   manager: google:alice@example.com
   ```

3. Put a reverse proxy that terminates TLS in front, such as Caddy, nginx or
   Nginx Proxy Manager, forwarding to `ui-address`, `127.0.0.1:8081` unless set
   otherwise. `serve` serves the UI over plain HTTP.
4. Restart `serve`, and open the public URL as written. `serve` answers
   `421 Misdirected Request` to a request whose `Host` is not the public URL's
   host, so another name for the same host does not work.

**Over Tailscale.** For a UI reached only over a
[Tailscale](https://tailscale.com) network,
[Tailscale Serve](https://tailscale.com/kb/1312/serve) gives the host's
`*.ts.net` name a trusted certificate, once the tailnet has HTTPS certificates
turned on: run `tailscale serve --bg 8081` on the host and set `public-url` to
`https://HOST.TAILNET.ts.net`. claude.ai cannot reach the MCP server there, but
Claude Code on a machine on the tailnet can.

**In a container,** set `ui-address` to `0.0.0.0:8081`, so the UI answers
outside the container. For a proxy on the host, publish the port on the host's
loopback, such as `127.0.0.1:8081:8081`; a proxy in a container reaches it over
a Docker network, as [`deploy/`](../deploy/README.md#the-web-ui) shows.

## Turn on webhooks

Without webhooks, `serve` sees a change at its next poll, every
`poll-interval`. With them, it acts on a change within seconds. The poll keeps
running.

1. Choose a secret for the webhook to sign its deliveries with, such as one from
   `openssl rand -hex 32`.

2. Set `LINEWRIGHT_WEBHOOK_SECRET` to it where `serve` runs, and restart it.
   `serve` then also listens over plain HTTP on `webhook-address`,
   `0.0.0.0:8080` unless set otherwise, and logs
   `listening for webhook deliveries` with the address.

3. Put a reverse proxy in front for TLS, such as Caddy or nginx, forwarding
   HTTPS to `webhook-address`; [`deploy/`](../deploy/README.md#webhooks) does so
   with Nginx Proxy Manager. `serve` answers on any path.

4. As a repository admin, create the webhook in the repository's
   **Settings → Webhooks → Add webhook**. Linewright's account does not need
   admin rights. If the pipeline merges pull requests, it must not have them.
   Set:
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

GitHub sends a `ping` delivery when the webhook is created. The log shows it as
`ignored: not a change Linewright acts on`, with the event `ping`, which shows
that the webhook reaches `serve` and the secrets match. A later delivery about
an issue, a pull request or a branch shows as `accepted`, with what it names,
such as `issue 12`. A push of a tag shows as ignored.

### Troubleshoot webhooks

Check Linewright's log and the webhook's **Recent Deliveries** tab on GitHub,
which lists each delivery with its answer and can redeliver it:

- **Deliveries never show up in the log.** If GitHub lists them with a
  connection failure, a timeout or an error from the reverse proxy, GitHub
  cannot reach `serve`: check the payload URL, the reverse proxy and
  `webhook-address`. If GitHub lists none, the webhook is not active or does not
  send that event.
- **GitHub lists deliveries as refused, answered `401`.** The log has `refused`,
  with why: with no signature, the webhook has no secret; with a signature that
  does not match, the webhook's secret and `LINEWRIGHT_WEBHOOK_SECRET` differ.
- **GitHub lists deliveries as refused, answered `400`**, with a response that
  says why, which the log has too. With a content type that is neither
  `application/json` nor `application/x-www-form-urlencoded`, something between
  GitHub and `serve`, such as the reverse proxy, changed it.

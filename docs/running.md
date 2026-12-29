# Running Linewright

Practical guides for installing, configuring, securing, and operating
Linewright. For day-to-day work on GitHub and in the web UI, see
[Working with Linewright](user-guide.md). For core concepts, see
[How Linewright works](how-it-works.md). For every option and environment
variable, see [Settings](settings.md).

## Install and start Linewright

1. Install `git` (2.45 or later), `bash`, your project's build toolchain, and
   the agent harness your sessions use on `PATH`:
   [Claude Code](https://code.claude.com) (`claude`), Google Antigravity
   (`agy`; see
   [Run sessions on Google Antigravity](#run-sessions-on-google-antigravity))
   or OpenAI Codex (`codex`; see
   [Run sessions on OpenAI Codex](#run-sessions-on-openai-codex)).
   Claude Code and Antigravity sessions run commands in `bash`, regardless of
   your login shell; Codex chooses its own shell.
   `lw serve` looks up each harness executable on its own `PATH` every time a
   session starts. If the executable is missing, the session stops immediately
   without retrying and reports that the harness is not installed. The run fails
   (or, for a benchmark, the scorer produces no score). Install the missing
   harness and resume the run.
2. Create a dedicated GitHub user account for Linewright with write access to
   your repository, and generate a personal access token for that account.
3. Install `lw` from the
   [latest release](https://github.com/tibbe/linewright/releases) (available for
   Linux `x86_64` and `aarch64` in `gnu` or static `musl` builds, and for macOS
   on Apple silicon), or build it from source:

   ```sh
   cargo install --path crates/linewright
   ```

4. Add a pipeline to your repository. Copy the starter files from
   [`examples/default/`](../examples/default/) (which adds `.linewright/`,
   `.agents/skills/`, and symlinks in `.claude/skills/`), replace
   `linewright-bot` in `.linewright/pipeline.yaml` with Linewright's GitHub
   login, validate the files, and merge them into the default branch:

   ```sh
   cp -a path/to/linewright/examples/default/. .
   lw validate
   ```

5. Export your credentials and start `lw serve`:

   ```sh
   export GH_TOKEN=...            # Linewright's GitHub token (or GITHUB_TOKEN)
   export ANTHROPIC_API_KEY=...   # or use an existing Claude Code login
   lw --repo owner/name --model claude/opus serve
   ```

Run one `lw serve` process per repository on a host. `lw serve` polls GitHub and
runs the pipeline; every other `lw` command either talks to the running `serve`
process or reads local state from the work directory.

To shut down cleanly without losing active work, run `lw drain` (or send
`SIGTERM` or `SIGINT`). Linewright stops starting new runs and exits once active
runs finish. Pass `--timeout 2h` to set a drain deadline, or
send a second signal (`SIGTERM`, `SIGINT`, or `SIGQUIT`) to interrupt active
turns while preserving unfinished runs for the next startup.

## Configure Linewright

Place operator settings in `linewright.yaml` in the working directory where you
run `lw` (or pass `--config <path>`). You can also set options through command
flags or `LINEWRIGHT_*` environment variables. See [Settings](settings.md) for
all options, defaults, and layer precedence.

```yaml
repo: owner/name
model: claude/sonnet
max-runs: 2
```

- **Model selection:** `model` is required for `lw serve` and uses the
  `HARNESS/MODEL` format (such as `claude/opus` or `antigravity/gemini-4-neon`).
  Supported harnesses are `claude` (Claude Code), `antigravity` (Google
  Antigravity's `agy`) and `codex` (OpenAI Codex). Individual workers can
  override `model`, `effort`, or `session-timeout` under `workers` in
  `.linewright/pipeline.yaml`.
- **Repository defaults:** A repository can set pipeline-wide session settings,
  `setup`, and `maintenance` in `.linewright/config.yaml` on its default branch.
- **Benchmark scorers:** Configure scorer sessions under `scorer` in
  `linewright.yaml`.

## Run sessions on Google Antigravity

Linewright runs a session on Google Antigravity when its `model` starts with
`antigravity/`. It invokes Antigravity CLI's `agy` directly in headless mode
and never auto-updates it.

1. Install [Antigravity CLI](https://antigravity.google/docs/cli) so that `agy`
   is on `PATH` for the user running `lw serve`.
2. Configure one authentication method. Linewright uses the first method
   available in the session's environment:

   | Method | Configuration where `lw serve` runs |
   | --- | --- |
   | Google Cloud Application Default Credentials | Set `AGY_ADC_AUTH=true` after running `gcloud auth application-default login --project PROJECT`. Optionally set `GOOGLE_CLOUD_QUOTA_PROJECT` and `GOOGLE_CLOUD_LOCATION`. |
   | Gemini API | Set `GEMINI_API_KEY`. Optionally set `GOOGLE_GEMINI_BASE_URL` for another Gemini-compatible endpoint. |
   | Host Antigravity login | Leave both options above unset. Sign in once with `agy login` as the user running `lw serve`, and keep its keyring reachable via `DBUS_SESSION_BUS_ADDRESS`. |

   Sessions receive these variables automatically without `session-pass-env`.
   Linewright treats `GEMINI_API_KEY` as a secret and redacts it.
3. Choose a model slug listed by `agy models` and prefix it with
   `antigravity/`. Set it pipeline-wide in `linewright.yaml`, or for a single
   worker in `.linewright/pipeline.yaml`:

   ```yaml
   workers:
     implementer:
       model: antigravity/gemini-4-neon
       effort: high
   ```

   Linewright passes `effort` as `--effort`, mapped to the nearest level the
   model supports. Orchestrator models (such as
   `antigravity/gemini-pro-orchestrator`) do not support effort levels, so
   Linewright omits `--effort` and records no effort.

Because `agy` reports token counts without dollar costs, Linewright estimates
Antigravity session costs from its built-in pricing catalog. When Antigravity
stops a turn for a usage limit, the session waits until the reset time
Antigravity reports. This hold pauses only runs whose next session uses
Antigravity. If Antigravity reports a usage limit without a reset time, the
turn fails.

Linewright copies an Antigravity session by forking its conversation through
`agy acp`, then continues the fork in headless mode. Copying a session from an
earlier turn (such as a captured benchmark task) requires `agy` 1.6.0 or later.
If a run cannot fork the earlier conversation, it starts a fresh session and
records the reason.

## Run sessions on OpenAI Codex

Linewright runs a session on OpenAI Codex when its `model` starts with
`codex/`. Each turn runs `codex app-server`, which Linewright drives over its
standard input and output, and Linewright never updates Codex.

1. Install [Codex](https://developers.openai.com/codex/cli) so that `codex` is
   on `PATH` for the user running `lw serve`, for example with
   `npm install -g @openai/codex`.
2. Configure one authentication method. Linewright uses the first method
   available in the session's environment:

   | Method | Configuration where `lw serve` runs |
   | --- | --- |
   | Codex API key | Set `CODEX_API_KEY`. |
   | OpenAI API key | Set `OPENAI_API_KEY`. |
   | Host Codex login | Leave both keys above unset. Sign in once with `codex login` as the user running `lw serve`. |

   Sessions receive `CODEX_*`, `OPENAI_*` and `DBUS_SESSION_BUS_ADDRESS`
   automatically without `session-pass-env`. Linewright treats `CODEX_API_KEY`
   and `OPENAI_API_KEY` as secrets and redacts them. A session signed in with a
   key keeps the key in memory alone, so the key never replaces the host's Codex
   login.
3. Choose a model Codex lists and prefix it with `codex/`. Set it
   pipeline-wide in `linewright.yaml`, or for a single worker in
   `.linewright/pipeline.yaml`:

   ```yaml
   workers:
     implementer:
       model: codex/gpt-5.5
       effort: high
   ```

   Linewright passes `effort` as the turn's reasoning effort, mapped to the
   nearest level Codex lists for the model.

Sessions run without approvals or a sandbox: Linewright accepts every approval
Codex asks for, and declines its questions for a person. Codex runs commands in
the shell it chooses. Because Codex reports token counts without dollar costs,
Linewright estimates Codex session costs from its built-in pricing catalog,
counting sub-agents' tokens with their session's. When Codex stops a turn for
its usage limit, the session waits for the limit to reset and then continues.
Linewright copies a Codex session by forking its thread through `thread/fork`,
and leaves the thread it forked from as it was.

## Run it in a container

The published base image, `ghcr.io/tibbe/linewright`, includes `lw`, `git`,
`gh`, `jq`, `python3`, and `ripgrep` on Debian (without Node.js) for
`linux/amd64` and `linux/arm64`. It does not include any agent harness. Extend
the image with the harnesses your configuration and pipeline use, plus your
project's build toolchain:

```dockerfile
FROM ghcr.io/tibbe/linewright:latest
USER root
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl nodejs npm \
    && rm -rf /var/lib/apt/lists/*
USER linewright
ENV PATH=/home/linewright/.local/bin:$PATH
# Claude Code, for claude/ models
RUN curl -fsSL https://claude.ai/install.sh | bash && claude --version
# Antigravity CLI, for antigravity/ models
RUN curl -fsSL https://antigravity.google/cli/install.sh | bash && agy --version
# OpenAI Codex, for codex/ models
RUN npm install -g --prefix /home/linewright/.local @openai/codex && codex --version
```

Keep only the harnesses you use.

- **Architecture-specific downloads:** If your `Dockerfile` downloads prebuilt
  binaries, select the archive using Docker's `TARGETARCH` build argument
  (`amd64` or `arm64`), as [`deploy/Dockerfile`](../deploy/Dockerfile) does.
- **Container user:** The image runs as `linewright` (UID 1000, GID 1000). To
  match a different host owner on a mounted work directory, rebuild the base
  image with `--build-arg LINEWRIGHT_UID=... --build-arg LINEWRIGHT_GID=...`.
- **Work directory volume:** Keep `work-dir` on a local volume. On Docker
  Desktop for macOS, use a named Docker volume rather than a host bind mount.

See [`deploy/`](../deploy/README.md) for a complete production container setup.

## Keep secrets from sessions

Agent sessions can read your harness credentials and every file accessible to
the OS user running `lw serve`. Run Linewright under a dedicated OS user or
inside a container with dedicated harness credentials, and verify that
`~/.config/gh`, `~/.netrc`, `~/.aws`, and `~/.git-credentials` contain no extra
secrets.

### Give sessions a read-only GitHub token

By default, sessions receive Linewright's own GitHub token, which has write
access, and `lw serve` logs a warning at startup. Where GitHub supports it, set
`LINEWRIGHT_SESSION_GITHUB_TOKEN` to a read-only token instead:

| Repository owner | Recommended `LINEWRIGHT_SESSION_GITHUB_TOKEN` |
| --- | --- |
| Organization where Linewright's account is a member | A [fine-grained personal access token](https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/managing-your-personal-access-tokens) from that account, scoped to the repository, with Read-only access to Actions, Commit statuses, Contents, Issues, and Pull requests |
| Organization where Linewright's account is an outside collaborator | A classic token with `repo` scope from a second account granted Read access to the repository |
| Personal GitHub account | Leave unset (GitHub does not offer read-only tokens for private personal repositories) |

Linewright reads pull request checks with its own token and includes them in
`{{item}}`, so sessions do not need to fetch check lists themselves. With the
fine-grained token, a session can read a failed check's log with
`gh run view --job JOB --log`, using the check's `job` ID from `{{item}}`.

### Pass build variables and redact secrets

Sessions automatically receive standard shell variables (`PATH`, `HOME`,
locale, XDG paths), proxy and TLS certificate variables, and their harness's
own variables: `ANTHROPIC_*` / `CLAUDE_*` for Claude Code, `AGY_*`,
`GEMINI_API_KEY`, `GOOGLE_GEMINI_BASE_URL`, `GOOGLE_APPLICATION_CREDENTIALS`,
`GOOGLE_CLOUD_*` and `DBUS_SESSION_BUS_ADDRESS` for Antigravity, and `CODEX_*`,
`OPENAI_*` and `DBUS_SESSION_BUS_ADDRESS` for Codex. A session
receives only its own harness's variables. The setup command
belongs to no harness and receives no harness variables. To expose any other
host variable to agent sessions:

1. Allow the variable in `session-pass-env` in your operator `linewright.yaml`.
2. Request the variable in `session-pass-env` in the repository's
   `.linewright/config.yaml` (or on a specific worker in `pipeline.yaml`).
3. For benchmark scorers, list the variable under `scorer.session-pass-env` in
   `linewright.yaml` instead.

| Toolchain or provider | Add to operator and repository `session-pass-env` |
| --- | --- |
| Rust | `CARGO_HOME`, `RUSTUP_HOME` |
| Java | `JAVA_HOME` |
| Claude Code on Amazon Bedrock | `AWS_*` (and add secret variables such as `AWS_SECRET_ACCESS_KEY` or `AWS_BEARER_TOKEN_BEDROCK` to `secrets`) |
| Claude Code on Google Vertex AI | `CLOUD_ML_REGION`, `GOOGLE_APPLICATION_CREDENTIALS` |
| Other Claude Code flags | Variable names such as `DISABLE_TELEMETRY`, or use a [managed settings file](https://code.claude.com/docs/en/managed-settings) |

To set fixed non-secret values directly, use `session-env`:

```yaml
session-pass-env: [CARGO_HOME, RUSTUP_HOME]
session-env:
  RUST_LOG: info
```

At startup, `lw serve` logs the host variable names excluded from sessions so
you can spot missing build variables quickly.

Pass external service credentials (such as cloud or database keys) through
`session-pass-env`—never `session-env`, which is not redacted—and list every
secret variable name in `secrets` so Linewright redacts its value from logs,
transcripts, and GitHub posts and blocks commits containing it:

```yaml
session-pass-env: [AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY, AWS_REGION]
secrets: [AWS_SECRET_ACCESS_KEY]
```

## Set up the environment

Configure an environment to install dependencies once on the default branch
instead of repeating a full install in every run's clone:

1. Set `setup.command` to the command that installs or compiles dependencies
   from a clean checkout (for example, `npm ci`).
2. Set `maintenance` to a fast command that updates a new clone for its
   checked-out branch and starts any background services (for example,
   `npm install`).
3. Inspect build output with `lw environment`, or force an immediate rebuild
   with `lw environment rebuild`.

```yaml
maintenance: npm install

setup:
  command: npm ci
  max-age: 24h
  timeout: 60m
```

When `setup.command` is configured, no run starts until the first environment
build succeeds. If your build writes files containing absolute paths (such as
scripts inside a Python virtual environment), use `maintenance` to repair them
in each new clone (for example, `uv sync`). See
[Settings](settings.md#the-environment-and-the-maintenance-command) for rebuild
rules and timeouts.

## Serve the web UI

1. Register an OAuth application with Google, GitHub, or both. Set the callback
   URL to `/auth/google/callback` or `/auth/github/callback` under your external
   HTTPS origin (for example,
   `https://linewright.example.com/auth/google/callback`):
   - **Google:** Create a "Web application" OAuth client ID in the Google Cloud
     console. Set `google-client-id`, export `LINEWRIGHT_GOOGLE_CLIENT_SECRET`,
     and list allowed email domains in `google-signup-domains`.
   - **GitHub:** Create an OAuth App in your account or organization developer
     settings. Set `github-client-id`, export `LINEWRIGHT_GITHUB_CLIENT_SECRET`,
     and list allowed organizations or `org/team` slugs in
     `github-signup-orgs`. If your organization restricts OAuth Apps, approve
     the app there first.
2. Set `public-url` (with no path) and designate an initial `manager` identity
   (`google:EMAIL` or `github:LOGIN`) in `linewright.yaml`:

   ```yaml
   public-url: https://linewright.example.com
   google-client-id: 1234-abcd.apps.googleusercontent.com
   google-signup-domains: [example.com]
   manager: google:alice@example.com
   ```

3. Place a TLS-terminating reverse proxy (such as Caddy or nginx) in front of
   `ui-address` (`127.0.0.1:8081` by default, served over plain HTTP).
   - **Inside a container:** Set `ui-address: 0.0.0.0:8081` so the proxy can
     reach the container, and publish the port on host loopback
     (`127.0.0.1:8081:8081`) or connect over a private Docker network.
   - **On Tailscale:** Enable HTTPS certificates in your tailnet, run
     `tailscale serve --bg 8081` on the host, and set `public-url` to
     `https://<host>.<tailnet>.ts.net`. (Claude Code on the tailnet can reach
     the `/mcp` endpoint there, though `claude.ai` cannot.)
4. Restart `lw serve` and open `public-url`. Linewright rejects requests whose
   `Host` header does not match `public-url` with `421 Misdirected Request`.

## Turn on webhooks

Without webhooks, `lw serve` picks up repository changes every `poll-interval`
(`60s` by default), though a check suite or status on a commit whose CI had
finished can take up to an hour. With webhooks enabled, Linewright reacts to
changes within seconds while keeping regular polling active as a fallback.

1. Generate a random webhook secret:

   ```sh
   openssl rand -hex 32
   ```

2. Export `LINEWRIGHT_WEBHOOK_SECRET` in `lw serve`'s environment and restart
   `lw serve`. Linewright starts listening for plain HTTP deliveries on
   `webhook-address` (`0.0.0.0:8080` by default).
3. Terminate TLS in front of `webhook-address` with a reverse proxy such as
   Caddy or nginx. Linewright accepts webhook requests on any URL path.
4. Using a repository admin account (not Linewright's account—Linewright's
   account must not have admin rights or bypass branch protection if your
   pipeline merges pull requests), open **Settings → Webhooks → Add webhook**
   on GitHub:
   - **Payload URL:** Your reverse proxy's HTTPS URL, such as
     `https://hooks.example.com/`.
   - **Content type:** `application/json` (or
     `application/x-www-form-urlencoded`).
   - **Secret:** The secret from step 1.
   - **SSL verification:** Enable SSL verification.
   - **Events:** Choose _Let me select individual events_ and select **Check
     runs**, **Check suites**, **Issue comments**, **Issues**, **Pull request
     review comments**, **Pull request reviews**, **Pull requests**, **Pushes**,
     **Statuses**, and **Workflow runs**.
   - **Active:** Checked.

When you save the webhook, GitHub sends a `ping` delivery. Linewright logs
`ignored: not a change Linewright acts on` with event `ping`, confirming that
deliveries reach `lw serve` and the secrets match.

### Troubleshoot webhooks

Compare Linewright's server log with the webhook's **Recent Deliveries** tab on
GitHub:

- **Deliveries never appear in Linewright's log:** If GitHub shows a connection
  error, timeout, or proxy error, check the payload URL, your reverse proxy, and
  `webhook-address`. If GitHub lists no deliveries at all, verify that the
  webhook is marked **Active** and subscribed to the relevant events.
- **GitHub reports HTTP `401`:** Linewright refused the signature. Check the
  server log for `refused`: either the webhook on GitHub has no secret set, or
  its secret does not match `LINEWRIGHT_WEBHOOK_SECRET`.
- **GitHub reports HTTP `400`:** Both the HTTP response body on GitHub and
  Linewright's log state the reason. If the content type is rejected, check
  whether your reverse proxy rewrote the `Content-Type` header.

## Monitor Linewright

Use the `lw` monitoring commands on the server host (pass `--json` to any of
them except `export` for machine-readable JSON):

- **Check server health and holds:** Run `lw status` (or open **Server** in the
  web UI) to inspect active runs, poll status, environment builds, items waiting
  on a person, and active holds such as a drain or a harness usage limit (one
  line per held harness, such as `claude usage limit: in force until TIME`). A
  usage limit pauses only runs, trials, and scorers whose next session uses that
  harness. When `max-daily-cost` is set, `lw status` shows
  `cost today: $SPENT of $LIMIT`. Once daily spend reaches the limit, it appends
  `; no run starts until TIME` showing the next UTC midnight. To lift this hold
  early, restart `lw serve` with `max-daily-cost` unset or raised above the
  current spend.
- **Check why an item is not moving:** Run `lw explain <number>` to see an
  issue or pull request's status, active wait conditions, and recent runs.
- **List runs:** Run `lw runs` for all runs, `lw runs <number>` for one item's
  runs, or add `--stage <stage>` and `--since <time-or-duration>` to filter.
- **Stream a run's transcript:** Run `lw logs <number> --follow` (or
  `lw logs --run <run-id> --follow`) to watch an agent's tool calls and messages
  live. Add `--verbose` for full tool inputs and outputs.
- **Read a transcript as JSON:** Run `lw logs <number> --json` to output one
  JSON object per transcript entry (such as a message or a tool call with its
  arguments and summary) in Linewright's normalized format rather than raw
  harness output. It omits "thought" and "worked for" entries.
- **Inspect environment builds:** Run `lw environment` (or `lw environment
  --follow` during a build) to read setup command output.
- **Export a run to disk:** Run `lw export <run-id> <dir>` to write a run's
  outcome, prompts, transcripts, and attachments into an empty directory.

`lw runs`, `lw logs`, `lw environment`, and `lw export` also work while
`lw serve` is stopped.

## Test a change with a benchmark

Before rolling out a new prompt, model, or pipeline change, measure it against
captured runs from your repository:

1. **Create a benchmark and capture a run as a task:** Find a past run ID with
   `lw runs`, create a benchmark targeting a stage or group (`--stage`) or the
   whole pipeline, and capture the run with a Markdown file describing the
   criteria for a passing result:

   ```sh
   lw benchmark add "Design" --stage design
   lw capture 1234 --benchmark 1 --name "Add invoices to ledger" --criteria criteria.md
   ```

   You can also click **Add task** on any **Run** page in the web UI.
2. **Create a configuration directory:** Lay out a directory like `.linewright/`
   containing only the files you want to override (`pipeline.yaml`, modified
   prompts or result schemas, or a `config.yaml` setting `model`, `effort`, or
   `session-timeout`).
3. **Launch a benchmark run:** Compare the repository's current files and
   settings (`as-is`) against one or more configurations across `--repetitions`
   trials per task (or launch from the **Benchmarks** page in the web UI):

   ```sh
   lw benchmark-run launch 1 \
     --configuration "Shorter prompt=tries/short" \
     --repetitions 3
   ```

4. **Compare results:** Run `lw benchmark-run show <id>` (or open the benchmark
   run in the web UI) to compare pass rates, mean and total cost and duration,
   leaks, and unscored trials across configurations.

`lw serve` runs up to `max-trials` trials and scorers concurrently, pausing
benchmark work whenever a live pipeline run is waiting for a slot under
`max-runs`. Cancel an active benchmark run with `lw benchmark-run cancel <id>`.

## Back up, upgrade, and roll back

`work-dir` stores `linewright.db` alongside session transcripts, attachments,
clones, the environment, and captured benchmark tasks. Keep `work-dir` on a
local filesystem; SQLite WAL mode does not work reliably over NFS or SMB.

### Back up the work directory

- **While `lw serve` is stopped:** Copy `work-dir` directly while no other `lw`
  command is running.
- **While `lw serve` is running:** Back up `linewright.db` first using SQLite's
  online backup command, then copy the remaining files and directories:

  ```sh
  sqlite3 /path/to/work-dir/linewright.db ".backup /path/to/backup/linewright.db"
  ```

### Upgrade Linewright

1. Back up `work-dir`.
2. When upgrading from v0.30 or earlier, update `.linewright/pipeline.yaml` on
   the default branch to remove `wait` stages first. Delete every stage with
   `wait` and `deadline`, and trigger runs from events such as
   `pull_request_checks_completed` instead. Later releases reject `wait` stages
   as a pipeline error, so `lw serve` keeps using the last valid files and
   reports the error until the pipeline is updated.
3. Run `lw drain` and wait for the running `lw serve` process to exit.
4. Install the new `lw` binary (or pull the new container image) and start
   `lw serve` while no other `lw` process has `linewright.db` open.

On startup, `lw serve` automatically migrates `linewright.db` and `work-dir` to
the new release's format. Other `lw` commands refuse an older database until
`lw serve` upgrades it once. If an upgrade removes records that cannot be
migrated (for example, upgrading from 0.27 removes pre-pipeline runs and
benchmarks while keeping people, roles, and the environment), `lw serve` logs
the removed counts and any affected waiting or failed items at startup.

When upgrading from v0.30 or earlier, the migration keeps all runs and adjusts
any run whose snapshot pipeline included a `wait` stage:

- in-flight runs end with status `cancelled`;
- failed runs are discarded and can no longer be resumed;
- runs that passed through a `wait` stage no longer list that stage;
- benchmark trials that reached a `wait` stage count as ending `done`.

`lw serve` logs the item number for each run canceled or discarded during the
upgrade.

### Roll back to an earlier release

Stop `lw serve`, restore `work-dir` from your pre-upgrade backup, and start the
earlier `lw` release. Earlier releases refuse to open a database migrated by a
newer release, and runs recorded after the upgrade are not preserved.

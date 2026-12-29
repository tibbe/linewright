# Running Linewright

How-to guides for installing, configuring, securing, and operating Linewright.
For day-to-day GitHub and web UI usage, see
[Working with Linewright](user-guide.md). For concepts, see
[How Linewright works](how-it-works.md). For all options and environment
variables, see [Settings](settings.md).

## Install and start Linewright

1. Install `git` 2.45+, `bash`, your project's build toolchain, and your agent
   harness on `PATH`: [Claude Code](https://code.claude.com) (`claude`),
   [Google Antigravity](#run-sessions-on-google-antigravity) (`agy`), or
   [OpenAI Codex](#run-sessions-on-openai-codex) (`codex`).
2. Create a dedicated GitHub account for Linewright with write access to the
   repository and generate a personal access token for it.
3. Install `lw` from the
   [latest release](https://github.com/tibbe/linewright/releases) (Linux
   `x86_64`/`aarch64` or macOS Apple silicon), or build from source:

   ```sh
   cargo install --path crates/linewright
   ```

4. Copy the starter pipeline from [`examples/default/`](../examples/default/)
   (`.linewright/`, `.agents/skills/`, and symlinks in `.claude/skills/`),
   replace `linewright-bot` in `.linewright/pipeline.yaml` with Linewright's
   GitHub login, validate it, and merge it into the default branch:

   ```sh
   cp -a path/to/linewright/examples/default/. .
   lw validate
   ```

5. Export credentials and start `lw serve`:

   ```sh
   export GH_TOKEN=...            # Linewright's GitHub token (or GITHUB_TOKEN)
   export ANTHROPIC_API_KEY=...   # or use an existing Claude Code login
   lw --repo owner/name --model claude/opus serve
   ```

Run one `lw serve` process per repository. To shut down cleanly without losing
active work, run `lw drain` (or send `SIGTERM`/`SIGINT`); pass `--timeout 2h`
to cap the wait, or send a second signal to stop immediately while preserving
unfinished runs for the next startup.

## Configure Linewright

Put operator settings in `linewright.yaml` in the working directory (or pass
`--config <path>`), or set them via CLI flags or `LINEWRIGHT_*` environment
variables ([Settings](settings.md)):

```yaml
repo: owner/name
model: claude/sonnet
max-runs: 2
```

- **Models:** `model` uses `HARNESS/MODEL` (`claude/`, `antigravity/`, or
  `codex/`). Workers can override `model`, `effort`, or `session-timeout` in
  `.linewright/pipeline.yaml`.
- **Repository defaults:** Set pipeline-wide session settings, `setup`, and
  `maintenance` in `.linewright/config.yaml` on the default branch.
- **Benchmark scorers:** Configure scorer sessions under `scorer` in
  `linewright.yaml`.

## Run sessions on Google Antigravity

Sessions use [Antigravity CLI](https://antigravity.google/docs/cli) (`agy`)
when `model` starts with `antigravity/`.

1. Install `agy` on `PATH` for the user running `lw serve`.
2. Configure one authentication method (first match wins):

   | Method | Configuration |
   | --- | --- |
   | Google Cloud ADC | Set `AGY_ADC_AUTH=true` after `gcloud auth application-default login --project PROJECT`. Optionally set `GOOGLE_CLOUD_QUOTA_PROJECT` and `GOOGLE_CLOUD_LOCATION`. |
   | Gemini API | Set `GEMINI_API_KEY` (optionally `GOOGLE_GEMINI_BASE_URL`). |
   | Host login | Leave both unset, sign in once with `agy login`, and keep `DBUS_SESSION_BUS_ADDRESS` reachable. |

3. Pick a slug from `agy models` and prefix it with `antigravity/` in
   `linewright.yaml` or on a worker:

   ```yaml
   workers:
     implementer:
       model: antigravity/gemini-4-neon
       effort: high
   ```

## Run sessions on OpenAI Codex

Sessions use [Codex](https://developers.openai.com/codex/cli) (`codex`) when
`model` starts with `codex/`.

1. Install `codex` on `PATH` (for example, `npm install -g @openai/codex`).
2. Configure one authentication method (first match wins):

   | Method | Configuration |
   | --- | --- |
   | Codex API key | Set `CODEX_API_KEY`. |
   | OpenAI API key | Set `OPENAI_API_KEY`. |
   | Host login | Leave both unset and sign in once with `codex login`. |

3. Pick a model Codex lists and prefix it with `codex/`:

   ```yaml
   workers:
     implementer:
       model: codex/gpt-5.5
       effort: high
   ```

## Run it in a container

The base image `ghcr.io/tibbe/linewright` includes `lw`, `git`, `gh`, `jq`,
`python3`, and `ripgrep` on Debian (`linux/amd64` and `linux/arm64`), without
any harness. Extend it with the harnesses and build toolchain you need:

```dockerfile
FROM ghcr.io/tibbe/linewright:latest
USER root
RUN apt-get update \
    && apt-get install -y --no-install-recommends curl nodejs npm \
    && rm -rf /var/lib/apt/lists/*
USER linewright
ENV PATH=/home/linewright/.local/bin:$PATH
# Keep only the harnesses you use:
RUN curl -fsSL https://claude.ai/install.sh | bash && claude --version
RUN curl -fsSL https://antigravity.google/cli/install.sh | bash && agy --version
RUN npm install -g --prefix /home/linewright/.local @openai/codex && codex --version
```

- **Architecture:** Use Docker's `TARGETARCH` (`amd64` or `arm64`) for prebuilt
  downloads (see [`deploy/Dockerfile`](../deploy/Dockerfile)).
- **User IDs:** The image runs as `linewright` (`1000:1000`); override with
  `--build-arg LINEWRIGHT_UID=... --build-arg LINEWRIGHT_GID=...`.
- **Work directory:** Keep `work-dir` on a local volume (on Docker Desktop for
  macOS, use a named Docker volume rather than a bind mount).

See [`deploy/`](../deploy/README.md) for a locked-down Docker Compose setup.

## Keep secrets from sessions

Sessions can read their harness credentials and every file accessible to the OS
user running `lw serve`. Run Linewright under a dedicated OS user or container
with no unrelated credentials in `~/.config/gh`, `~/.netrc`, `~/.aws`, or
`~/.git-credentials`.

### Give sessions a read-only GitHub token

By default, sessions receive Linewright's write-capable GitHub token (logged as
a startup warning). Set `LINEWRIGHT_SESSION_GITHUB_TOKEN` to a read-only token
where GitHub supports it:

| Repository owner | Recommended `LINEWRIGHT_SESSION_GITHUB_TOKEN` |
| --- | --- |
| Org where Linewright is a member | Fine-grained PAT scoped to the repo with Read-only Actions, Commit statuses, Contents, Issues, and Pull requests |
| Org where Linewright is an outside collaborator | Classic `repo`-scoped token from a second account with Read access |
| Personal GitHub account | Leave unset (GitHub does not offer read-only tokens for private personal repos) |

### Pass build variables and redact secrets

Sessions automatically receive basic shell, proxy/TLS, and their own harness
variables. To pass any other host variable:

1. Allow it in `session-pass-env` in your operator `linewright.yaml`.
2. Request it in `session-pass-env` in `.linewright/config.yaml` (or on a
   worker in `pipeline.yaml`). For benchmark scorers, list it under
   `scorer.session-pass-env` instead.

| Toolchain or provider | Variables to allow and request |
| --- | --- |
| Rust / Java | `CARGO_HOME`, `RUSTUP_HOME` / `JAVA_HOME` |
| Claude Code on Bedrock | `AWS_*` (also add secret keys to `secrets`) |
| Claude Code on Vertex AI | `CLOUD_ML_REGION`, `GOOGLE_APPLICATION_CREDENTIALS` |
| Claude Code flags | e.g. `DISABLE_TELEMETRY`, or a [managed settings file](https://code.claude.com/docs/en/managed-settings) |

Use `session-env` for fixed non-secret values. Pass external credentials via
`session-pass-env` (never `session-env`) and list them in `secrets` so
Linewright redacts them and blocks commits containing them:

```yaml
session-pass-env: [CARGO_HOME, RUSTUP_HOME, AWS_ACCESS_KEY_ID, AWS_SECRET_ACCESS_KEY]
session-env:
  RUST_LOG: info
secrets: [AWS_SECRET_ACCESS_KEY]
```

## Set up the environment

Build dependencies once on the default branch instead of in every run's clone:

```yaml
maintenance: npm install
setup:
  command: npm ci
  max-age: 24h
  timeout: 60m
```

- `setup.command` builds the shared environment from the default branch; no run
  starts until the first build succeeds.
- `maintenance` updates each new clone for its branch (and repairs any absolute
  paths, such as `uv sync` for Python virtual environments).
- Inspect or trigger builds with `lw environment` and `lw environment rebuild`.

See [Settings](settings.md#the-environment-and-the-maintenance-command) for
rebuild rules and timeouts.

## Serve the web UI

1. Register a Google and/or GitHub OAuth app with callback URL
   `<public-url>/auth/google/callback` or `<public-url>/auth/github/callback`.
2. Configure `public-url` (no path), OAuth client ID/signup rules, and an
   initial `manager` (`google:EMAIL` or `github:LOGIN`) in `linewright.yaml`,
   and export `LINEWRIGHT_GOOGLE_CLIENT_SECRET` /
   `LINEWRIGHT_GITHUB_CLIENT_SECRET`:

   ```yaml
   public-url: https://linewright.example.com
   google-client-id: 1234-abcd.apps.googleusercontent.com
   google-signup-domains: [example.com]
   manager: google:alice@example.com
   ```

3. Put a TLS-terminating reverse proxy in front of `ui-address`
   (`127.0.0.1:8081` by default). In a container, set
   `ui-address: 0.0.0.0:8081`. On Tailscale, run `tailscale serve --bg 8081` and
   set `public-url` to `https://<host>.<tailnet>.ts.net`.
4. Restart `lw serve` and open `public-url`.

## Turn on webhooks

Webhooks let Linewright react within seconds instead of waiting for
`poll-interval` (`60s`), while keeping polling as a fallback.

1. Generate a secret (`openssl rand -hex 32`), export it as
   `LINEWRIGHT_WEBHOOK_SECRET`, and restart `lw serve` (listens on
   `webhook-address`, default `0.0.0.0:8080`, any path).
2. Terminate TLS in front of `webhook-address` with a reverse proxy.
3. As a repository admin (not Linewright's account), add a webhook under
   **Settings → Webhooks → Add webhook**:
   - **Payload URL:** Your proxy's HTTPS URL (e.g.
     `https://hooks.example.com/`).
   - **Content type:** `application/json` (or
     `application/x-www-form-urlencoded`).
   - **Secret:** The secret from step 1, with **SSL verification** enabled.
   - **Events:** Select **Check runs**, **Check suites**, **Issue comments**,
     **Issues**, **Pull request review comments**, **Pull request reviews**,
     **Pull requests**, **Pushes**, **Statuses**, and **Workflow runs**.

When saved, GitHub sends a `ping` delivery; Linewright logs that it ignored
`ping`, confirming connectivity and signature verification.

**Troubleshooting:** Compare Linewright's log with GitHub's
**Recent Deliveries**:
- No log entry: check payload URL, proxy, `webhook-address`, and Active/events.
- HTTP `401`: missing or mismatched `LINEWRIGHT_WEBHOOK_SECRET`.
- HTTP `400`: read the response body/log (often a proxy rewriting
  `Content-Type`).

## Monitor Linewright

Pass `--json` to any monitoring command (except `export`) for JSON output.
`runs`, `logs`, `environment`, and `export` work even while `lw serve` is
stopped.

- `lw status`: active runs, poll status, environment builds, items waiting on a
  person, and active holds (drain, harness usage limits, daily cost limit). To
  lift a daily cost hold early, restart with `max-daily-cost` raised or unset.
- `lw explain <number>`: item status, active waits, and recent runs.
- `lw runs [number] [--stage STAGE] [--since TIME]`: list runs.
- `lw logs <number> [--run ID] [--follow] [--verbose]`: stream or read a
  transcript (`--json` emits normalized entries).
- `lw environment [--follow]`: inspect setup command output.
- `lw export <run-id> <dir>`: export a run's outcome, prompts, transcripts, and
  attachments to an empty directory.

## Test a change with a benchmark

Measure prompt, model, or pipeline changes against captured past runs:

1. Create a benchmark and capture a run with pass criteria in Markdown (or click
   **Add task** on a **Run** page in the web UI):

   ```sh
   lw benchmark add "Design" --stage design
   lw capture 1234 --benchmark 1 --name "Add invoices to ledger" --criteria criteria.md
   ```

2. Create an override directory laid out like `.linewright/` containing only the
   files or `config.yaml` settings you want to test.
3. Launch a benchmark run comparing `as-is` against your overrides:

   ```sh
   lw benchmark-run launch 1 \
     --configuration "Shorter prompt=tries/short" \
     --repetitions 3
   ```

4. Compare pass rates, cost, duration, and leaks with
   `lw benchmark-run show <id>` (or in the web UI). Cancel an active run with
   `lw benchmark-run cancel <id>`.

Live pipeline runs take priority over benchmark trials under `max-runs`.

## Back up, upgrade, and roll back

Keep `work-dir` on a local filesystem (SQLite WAL mode is unreliable over
NFS/SMB).

- **Back up:** While stopped, copy `work-dir`. While running, back up the
  database online first, then copy the remaining files:

  ```sh
  sqlite3 /path/to/work-dir/linewright.db ".backup /path/to/backup/linewright.db"
  ```

- **Upgrade:** Back up `work-dir`, run `lw drain` and wait for `lw serve` to
  exit, install the new `lw` binary or image, and start `lw serve` (which
  migrates `linewright.db` and `work-dir` automatically). Check the release
  notes for any breaking pipeline or data changes.
- **Roll back:** Stop `lw serve`, restore `work-dir` from your pre-upgrade
  backup, and start the earlier release. Earlier releases refuse databases
  migrated by newer releases.

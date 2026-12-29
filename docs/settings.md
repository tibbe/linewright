# Settings

Reference for Linewright's operator settings (CLI flags, environment variables,
`linewright.yaml`) and repository settings (`.linewright/config.yaml`).

## Layers

Settings resolve from highest to lowest precedence:

1. CLI flag (`--NAME`)
2. Environment variable (`LINEWRIGHT_NAME`, uppercase with `_` for `-`)
3. Repository file (`.linewright/config.yaml` on the default branch, for
   supported keys)
4. Operator file (`linewright.yaml` in the working directory, or `--config`)
5. Default value

In a benchmark trial, configuration overrides take precedence over every layer.

- **Scalars** use the highest layer; **lists** concatenate across layers
  (comma-separated in flags/env vars); **mappings** merge by key with the
  highest layer winning (repeated `--NAME K=V` flag, no env var).
- **Nested keys** use dot notation here (`setup.command`) and hyphens in
  flags/env vars (`--setup-command`, `LINEWRIGHT_SETUP_COMMAND`).
- **Empty keys** (such as `setup:` with no value) set nothing.
- `session-env` and `session-pass-env` are not layered with
  `.linewright/config.yaml`; see [Session settings](#session-settings).

## The settings

| Setting | Default | Description |
| --- | --- | --- |
| `repo` | required | Repository in `owner/name` format |
| `poll-interval` | `60s` | GitHub polling interval (start-to-start) |
| `webhook-address` | `0.0.0.0:8080` if `LINEWRIGHT_WEBHOOK_SECRET` is set; none otherwise | Listen address for webhook deliveries |
| `ui-address` | `127.0.0.1:8081` | Listen address for the web UI |
| `public-url` | none (UI disabled) | External HTTPS origin (no path) for the web UI |
| `google-client-id` | none | Google OAuth client ID |
| `google-signup-domains` | none | Allowed email domains for Google sign-in |
| `github-client-id` | none | GitHub OAuth app client ID |
| `github-signup-orgs` | none | Allowed GitHub orgs or `org/team` slugs for GitHub sign-in |
| `manager` | none | Identity always granted the manager role (`google:EMAIL` or `github:LOGIN`) |
| `done-window` | `7d` | How long a finished item stays on the board |
| `max-runs` | `4` | Maximum concurrent active runs |
| `max-daily-cost` | none (unlimited) | Positive USD daily cap (UTC) for starting new runs; active/resumed runs continue and benchmarks do not count |
| `max-trials` | `1` | Maximum concurrent benchmark trials and scorers |
| `work-dir` | `linewright/` in user data dir | Directory for the database, clones, transcripts, environment, and benchmark tasks |
| `model` | required for `lw serve` | Session setting: `HARNESS/MODEL` (`claude`, `antigravity`, or `codex`) |
| `effort` | `medium` | Session setting: `low`, `medium`, `high`, `xhigh`, or `max` (maps to nearest supported level, ties downward; omitted if unsupported) |
| `session-timeout` | `6h` | Session setting: max active working time per worker session across all stages in a run |
| `session-env` | none | Session setting: literal environment variables set in every session (not redacted) |
| `session-pass-env` | none | Session setting: host environment variables passed to sessions (`PREFIX*` matches by prefix) |
| `secrets` | none | Additional host environment variables treated as secrets (`PREFIX*` matches by prefix) |
| `setup.command` | none | `bash` command run in a default-branch clone to build the shared environment |
| `setup.max-age` | `24h` | Max age before rebuilding the environment |
| `setup.timeout` | `60m` | Max duration of an environment build |
| `maintenance` | none | `bash` command run once in each new run clone before the agent starts |
| `result-retries` | `2` | Max times an invalid stage result is returned to the session before failing the run |
| `scorer` | none | Session settings mapping for benchmark scorers (operator file only) |
| `require-label` | none | Label required on an item to start a run; auto-added to created issues and PRs |
| `log-format` | `text` on TTY; `json` otherwise | Log output format (`text` or `json`) |

## Environment variables

Credentials are read only from environment variables, never from flags or files.

| Variable | Description |
| --- | --- |
| `GH_TOKEN` / `GITHUB_TOKEN` | Linewright's GitHub token (required by `lw serve`) |
| `ANTHROPIC_API_KEY` | Anthropic API key for Claude Code sessions |
| `GEMINI_API_KEY` | Gemini API key for Antigravity sessions (used unless `AGY_ADC_AUTH` is set) |
| `AGY_ADC_AUTH` | When set, Antigravity sessions use Google Cloud ADC |
| `CODEX_API_KEY` | API key for Codex sessions (takes precedence over `OPENAI_API_KEY`) |
| `OPENAI_API_KEY` | OpenAI API key for Codex sessions |
| `LINEWRIGHT_SESSION_GITHUB_TOKEN` | GitHub token passed to sessions instead of Linewright's own token |
| `LINEWRIGHT_WEBHOOK_SECRET` | Webhook signature secret; enables the webhook listener |
| `LINEWRIGHT_GOOGLE_CLIENT_SECRET` | Client secret for `google-client-id` |
| `LINEWRIGHT_GITHUB_CLIENT_SECRET` | Client secret for `github-client-id` |

## Session settings

Session settings are `model`, `effort`, `session-timeout`, `session-env`, and
`session-pass-env`. A worker
([`workers.<worker_id>`](pipeline-syntax.md#workersworker_id)) inherits omitted
keys from the layers and overrides those it sets; benchmark trial configurations
override both. Linewright's `model` and `effort` override harness defaults for
the session (not its sub-agents).

- **`session-pass-env`:** The operator setting is an allowlist; the repository
  or worker setting selects which allowed variables sessions receive (none if
  omitted). Requesting an unallowed name is a repository configuration error.
  `GH_TOKEN`, `GITHUB_TOKEN`, and `LINEWRIGHT_*` are never allowed or passed.
- **`session-env`:** Operator and repository settings must not overlap on the
  same key, and may not set `LINEWRIGHT_*` or variables Linewright manages
  (except `GH_CONFIG_DIR`). Values override passed variables and are never
  redacted.
- **Operator changes:** Changes to operator `session-env` or `session-pass-env`
  affect only new runs.
- **`scorer`:** Reads `model`, `effort`, and `session-timeout` from `scorer`
  (falling back to pipeline-wide values). `scorer.session-pass-env` and
  `scorer.session-env` replace repository/worker values; operator `session-env`
  still applies with `scorer.session-env` winning on conflicts.

```yaml
model: claude/sonnet
scorer:
  model: claude/opus
  effort: high
```

## The repository file

`.linewright/config.yaml` on the default branch accepts only session settings,
`setup`, and `maintenance`. Any other key is a repository configuration error
([The files](pipeline-syntax.md#the-files)).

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

Without `setup.command`, each run gets a plain clone. Workers cannot set
`setup` or `maintenance`.

- **Setup:** Runs in a default-branch clone with empty stdin and session env
  vars (no harness vars). Stops lingering processes when done. Rebuilds on
  changes to `setup.command` or its env vars, after `setup.max-age`, or via
  `lw environment rebuild`. Failed builds leave the last good environment in
  use. `lw drain` does not wait for environment builds.
- **Run clones:** Copied from the environment (using copy-on-write where
  supported) when the run's first agent stage starts; files outside the clone
  are not copied.
- **Maintenance:** Runs once per new clone with empty stdin and the session's
  env vars under `session-timeout`. A non-zero exit does not fail the run;
  output is logged to the transcript and `setup.log` (redacted). Background
  processes stay alive for the run and are terminated (`SIGTERM`, then
  `SIGKILL`) when the run ends (containers started by the command are not
  managed by Linewright).

## Secrets

Linewright treats all credentials it reads or passes to sessions, plus every
variable matching `secrets`, as secrets: it replaces them with `[redacted]` in
logs, transcripts, and GitHub posts, and blocks pushes or attachments
containing them. Secrets of 1–5 characters are not redacted or blocked (logged
as a startup warning). An exact (non-wildcard) name in `secrets` that is unset
or empty fails startup.

## Startup validation

`lw serve` exits on startup if `GH_TOKEN`/`GITHUB_TOKEN` is missing, any setting
is invalid, `webhook-address` is set without `LINEWRIGHT_WEBHOOK_SECRET`, or
web UI settings are incomplete (setting `ui-address`, `manager`, or an OAuth
option requires `public-url`; each configured OAuth provider needs both client
ID and client secret; `public-url` requires at least one provider).

## Durations and times

Durations use `s`, `m`, `h`, or `d` suffixes (`90s`, `30m`, `6h`, `7d`). Times
use RFC 3339 (`2026-10-14T12:00:00Z`) or a UTC date (`2026-10-14`).

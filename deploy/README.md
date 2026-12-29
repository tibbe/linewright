# Running Linewright on itself

`compose.yaml` runs Linewright on this repository in Docker behind
[Smokescreen](https://github.com/stripe/smokescreen), a proxy that blocks
private addresses so sessions reach the public internet but not the host, LAN,
or other containers.

CI pushes images to GHCR tagged `main` and `sha-<7-char>` (`compose.build.yaml`
builds them locally). `deploy/Dockerfile` extends the base image with Claude
Code and this repository's toolchain; to add another harness, see
[Run it in a container](../docs/running.md#run-it-in-a-container). Sessions run
as UID `10001` in group `users` (`100`).

Run the commands below from `deploy/` in a clone on the host (or over SSH).

## Setup

1. Copy `.env.example` to `.env` (`chmod 600`) and set:
   - `GH_TOKEN`: Linewright's GitHub token
   - `LINEWRIGHT_SESSION_GITHUB_TOKEN` (optional): read-only token for sessions
     ([Running Linewright](../docs/running.md#give-sessions-a-read-only-github-token))
   - `ANTHROPIC_API_KEY` or `CLAUDE_CODE_OAUTH_TOKEN` (from
     `claude setup-token`)
   - `LINEWRIGHT_WEBHOOK_SECRET` (for webhooks) and OAuth client secrets (for
     the web UI)
2. Optionally create `compose.override.yaml` for host paths (`chown 10001:100`)
   and limits. If deploying from another machine, record the host and clone path
   in `CLAUDE.local.md` at the repo root so agents can deploy over SSH.

   ```yaml
   services:
     linewright:
       volumes: ["/srv/linewright:/data"]
       mem_limit: 8g
       environment: {LINEWRIGHT_MAX_RUNS: 2}
   ```

3. Pull and start:

   ```sh
   docker compose pull && docker compose up -d
   docker compose logs -f
   ```

## Webhooks and web UI

Both `webhook-relay` (`:8080`) and `ui-relay` (`:8081`) bridge the external
`proxy` Docker network to the internal `fenced` network via socat so sessions
cannot reach [Nginx Proxy Manager](https://nginxproxymanager.com) (NPM). Create
the `proxy` network (`docker network create proxy`) and attach NPM to it before
running `docker compose up`.

- **Webhooks:** Set `LINEWRIGHT_WEBHOOK_SECRET` in `.env`, add an NPM proxy host
  forwarding `http://linewright-webhook:8080` with Force SSL, and configure the
  GitHub webhook ([Turn on webhooks](../docs/running.md#turn-on-webhooks)).
- **Web UI:** Add an NPM proxy host forwarding `http://linewright-ui:8081` with
  Force SSL, set your OAuth client secret in `.env`, and add the UI settings in
  `compose.override.yaml`
  ([Serve the web UI](../docs/running.md#serve-the-web-ui)):

  ```yaml
  services:
    linewright:
      environment:
        LINEWRIGHT_UI_ADDRESS: 0.0.0.0:8081
        LINEWRIGHT_PUBLIC_URL: https://linewright-ui.example.com
        LINEWRIGHT_GOOGLE_CLIENT_ID: 1234-abcd.apps.googleusercontent.com
  ```

  If a proxy puts its own login (such as Authelia) in front of the UI, bypass it
  for `/mcp`, `/.well-known/oauth-protected-resource/mcp`,
  `/.well-known/oauth-authorization-server`, `/oauth/token`, and
  `/oauth/register` so MCP clients can connect without a browser.

## Agents' browser

`deploy/playwright/` pins `playwright-cli` and `playwright`, and the image
installs their matching Chromium revision (run with `--no-sandbox`, since the
container drops all capabilities). When updating the pin, regenerate
`.agents/skills/playwright-cli/` with `playwright-cli install --skills agents`.

## Operating

From another machine, prefix with `ssh HOST 'cd DIR/deploy && ...'`.

- **Deploy:** `git pull && docker compose pull && docker compose up -d` (pin a
  commit with `LINEWRIGHT_TAG=sha-...`). Requires Compose v2.35+ so `up -d`
  drains active runs before replacing dependencies.
- **Running revision:**
  `docker inspect linewright-linewright-1 -f '{{index .Config.Labels "org.opencontainers.image.revision"}}'`
- **Server log:** `docker compose logs -f linewright`
- **Status, runs, transcripts:** `docker compose exec linewright lw status`,
  `lw runs [N]`, `lw logs N [--run ID] [--verbose]`
- **Proxy refusals:** `docker compose logs proxy | grep '"allow":false'`

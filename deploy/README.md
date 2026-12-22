# Running Linewright on itself

`compose.yaml` runs Linewright on this repository in Docker, locked down:
agents reach the network only through
[Smokescreen](https://github.com/stripe/smokescreen), a proxy that refuses
private addresses, so they get the public internet but not the host, the LAN,
or other containers. Tools that ignore `https_proxy`, or use SSH, cannot
connect.

The `linewright` image starts from the base image's `runtime` stage, which
carries no harness, and adds Claude Code at the version `deploy/Dockerfile`
pins, along with the tools this repository's sessions need. To run its sessions
on Antigravity too, add Antigravity CLI to the end of `deploy/Dockerfile`, as
the [running guide](../docs/running.md#run-it-in-a-container) shows:

```dockerfile
ENV PATH=/home/linewright/.local/bin:$PATH
RUN curl -fsSL https://antigravity.google/cli/install.sh | bash && agy --version
```

CI builds its images from each commit on `main` and pushes them to GHCR, tagged
`main` and `sha-` with the commit's first seven characters; a host pulls them;
`compose.build.yaml` builds them. The agents run as uid 10001 in the group
`users` (100). Run the commands here from `deploy/` in a clone of this
repository on the host, which keeps the host's `.env` and
`compose.override.yaml`; from another machine, run them there over SSH.

1. Copy `.env.example` to `.env`, readable by its owner alone (`chmod 600`), and
   fill it in: `GH_TOKEN`, the token of the factory's GitHub user, optionally
   `LINEWRIGHT_SESSION_GITHUB_TOKEN`, a read-only token for the agents (see the
   [running guide](../docs/running.md#give-sessions-a-read-only-github-token)),
   either `ANTHROPIC_API_KEY` or a `CLAUDE_CODE_OAUTH_TOKEN` from
   `claude setup-token`, for webhooks, `LINEWRIGHT_WEBHOOK_SECRET` (see
   [Webhooks](#webhooks)), and, for the web UI, its identity providers' client
   secrets (see [The web UI](#the-web-ui)).

2. Optionally, set what this host needs in `compose.override.yaml`, such as a
   directory of the host's for the work directory, in place of a volume, owned
   by the agents' user (`chown 10001:100`), and limits. If you work on
   another machine, name the host and the clone's directory in
   `CLAUDE.local.md` at the root of your checkout there, so coding agents
   deploy and watch it over SSH too.

   ```yaml
   services:
     linewright:
       volumes: ["/srv/linewright:/data"]
       mem_limit: 8g
       environment: {LINEWRIGHT_MAX_RUNS: 2}
   ```

3. Pull and start it, and follow its log:

   ```sh
   docker compose pull && docker compose up -d
   docker compose logs -f
   ```

## Webhooks

GitHub's deliveries reach Linewright through
[Nginx Proxy Manager](https://nginxproxymanager.com) (NPM), which terminates
TLS, and `webhook-relay`, a socat container that forwards to
`linewright:8080` and nowhere else. The relay is on both `fenced` and the
external Docker network `proxy`, where NPM reaches it as `linewright-webhook`;
`linewright` stays on `fenced` alone, so the agents cannot reach NPM.

The relay always runs, so `docker compose up` fails until the `proxy` network
exists, webhooks on or not. Create it with `docker network create proxy`, and
attach NPM's container to it, as an external network in NPM's own
`compose.yaml`.

1. Set `LINEWRIGHT_WEBHOOK_SECRET` in `.env`, as
   [Running Linewright](../docs/running.md#turn-on-webhooks) says, and rerun
   step 3 above.

2. In NPM, add a proxy host:
   - **Domain names**: the public name for the webhook, such as
     `linewright.example.com`.
   - **Scheme** `http`, **Forward hostname** `linewright-webhook`, **Forward
     port** `8080`.
   - Under **SSL**, a Let's Encrypt certificate, with **Force SSL** on.

3. Create the repository's webhook as
   [Running Linewright](../docs/running.md#turn-on-webhooks) says, with that
   domain name in the payload URL, such as `https://linewright.example.com/`,
   and the secret from step 1.

## The web UI

`linewright` serves the web UI once its public URL and an identity provider are
set ([Running Linewright](../docs/running.md#serve-the-web-ui)); until then it
serves none. Its public URL is HTTPS, so people reach it through NPM, which
terminates TLS. It serves the UI on `0.0.0.0:8081` in its container, and
`ui-relay`, a socat container like `webhook-relay`, forwards to it from the
`proxy` network, where NPM reaches it as `linewright-ui`: `fenced` is internal,
so nothing outside it reaches `linewright` itself.

1. In NPM, add a proxy host for it:
   - **Domain names**: the public name for the UI, such as
     `linewright-ui.example.com`.
   - **Scheme** `http`, **Forward hostname** `linewright-ui`, **Forward port**
     `8081`.
   - Under **SSL**, a Let's Encrypt certificate, with **Force SSL** on.

2. Set in `compose.override.yaml`:

   ```yaml
   services:
     linewright:
       environment:
         LINEWRIGHT_UI_ADDRESS: 0.0.0.0:8081
         LINEWRIGHT_PUBLIC_URL: https://linewright-ui.example.com
         LINEWRIGHT_GOOGLE_CLIENT_ID: 1234-abcd.apps.googleusercontent.com
   ```

   with `LINEWRIGHT_GOOGLE_CLIENT_SECRET` in `.env`, and rerun step 3 above.

Linewright signs people in itself. A proxy that puts its own login in front,
such as Authelia, must leave `/mcp`,
`/.well-known/oauth-protected-resource/mcp`,
`/.well-known/oauth-authorization-server`, `/oauth/token` and
`/oauth/register` open: MCP clients call them without a browser.

## The agents' browser

Agent sessions have a headless Chromium, which they drive with
[`playwright-cli`](https://github.com/microsoft/playwright-cli): they serve the
web UI with `serve-fake`, open its pages, take screenshots and videos, at a
narrow viewport too, and inspect the page (`.agents/skills/verify-web-ui/`).
`playwright` is installed too, with `NODE_PATH` and `PLAYWRIGHT_BROWSERS_PATH`
set, so an agent can run a Playwright script against the same Chromium
revision: `chromium.launch()` runs its headless shell, and
`channel: 'chromium'` the full browser that `playwright-cli` drives.
`deploy/playwright/` pins both packages, and the image installs the Chromium
revision they expect. `.agents/skills/playwright-cli/` is the skill
`playwright-cli install --skills agents` writes for the pinned version: write it
again when the pin moves.

Chromium runs with `--no-sandbox`. `linewright` drops every capability, sets
`no-new-privileges` and keeps Docker's default seccomp profile, which leaves
Chromium no sandbox it can start. The pages it loads are the agent's own code,
which already runs in the container without one.

## Deploying and watching it

From another machine, run each command in the host's clone:
`ssh HOST 'cd DIR/deploy && docker compose ...'`.

- Deploy another version: once CI has pushed its images, `git pull`, so
  `compose.yaml` matches them, and rerun step 3. For a commit other than the
  latest on `main`, check it out and set `LINEWRIGHT_TAG=sha-...`. `up -d`
  drains the old `linewright` before it replaces anything `linewright` needs,
  so its runs keep the network until they finish: it returns once they have,
  up to `stop_grace_period`; `lw status` shows them. This takes Compose v2.35
  or later.
- The commit it runs, from its image's labels:

  ```sh
  docker inspect linewright-linewright-1 \
    -f '{{index .Config.Labels "org.opencontainers.image.revision"}}'
  ```
- The server's log, a JSON line for each decision and action:
  `docker compose logs -f linewright`.
- What Linewright is doing: `docker compose exec linewright lw status`.
- What Linewright did: `docker compose exec linewright lw runs`, or
  `runs N` for issue or pull request #N's runs. Each run's record, with the
  sessions it started, is under `/data/OWNER/NAME/runs/` in the container.
- What an agent did: `docker compose exec linewright lw logs N`
  shows the transcript of #N's run in flight or else its latest run that
  started a session, `--run ID` another run's, and `--verbose` all of it.
- Each agent session's record, under
  `/data/OWNER/NAME/sessions/` in the container. There is a directory for
  each run, named by its run ID, and in it one for each stage that started a
  session (`stage-NAME`), with a directory for each session, named by its
  start time (UTC) and that stage:
  - `brief.md`: its first prompt, and `followup-N.md` for each prompt after
    it, such as a later stage's of the same worker, with `stages.jsonl`
    naming the files that hold a stage's prompt, and that stage;
  - `output.jsonl`: its output, written as it runs;
  - `result.json`, `transcript.jsonl` and `stderr.log`,
    written when it ends.

  For example, the sessions of run 1234:

  ```sh
  docker compose exec linewright bash -c \
    'ls -d /data/tibbe/linewright/sessions/1234/*/*'
  ```

- What the proxy refused: `docker compose logs proxy | grep '"allow":false'`.

# Linewright

Linewright is a spec-driven software factory: you write the specification, and
coding agents turn it into working software.

A pipeline file in your repository defines what GitHub events start a run and
which stages it executes. [Claude Code](https://code.claude.com),
[Google Antigravity](https://antigravity.google), or
[OpenAI Codex](https://developers.openai.com/codex) agents carry out each stage.
The starter pipeline turns a merged spec change or an issue into a pull request,
then handles checks, reviews, comments, and conflicts until it merges.

## How it works

- **Declarative pipeline.** `.linewright/pipeline.yaml` defines triggers,
  stages, prompts, result schemas, and transitions.
- **Agents judge, the pipeline decides, Linewright writes.** Each agent ends its
  stage with a structured result. The pipeline controls which GitHub writes are
  allowed and which stage runs next.
- **GitHub-native.** Linewright runs under its own GitHub account; you interact
  with it through issues, labels, and pull requests.
- **Resumable runs.** Failed runs keep their clone and completed stages so you
  can resume them after fixing the cause.
- **Benchmarks.** Capture past runs as benchmark tasks to test prompt, model, or
  pipeline changes before rolling them out.

## Requirements

- `git` 2.45+, `bash`, your project's toolchain, and a supported harness on
  `PATH` (`claude`, `agy`, or `codex`)
- A dedicated GitHub account with write access to the repository and a token for
  it
- Credentials for your chosen harness (see
  [Running Linewright](docs/running.md))

## Quick start

1. Download `lw` from the
   [latest release](https://github.com/tibbe/linewright/releases/latest), or
   build from source with `cargo install --path crates/linewright`.
2. Copy the starter pipeline (`.linewright/`, `.agents/skills/`, and symlinks in
   `.claude/skills/`) into your repository:

   ```sh
   cp -a path/to/linewright/examples/default/. .
   ```

3. Replace `linewright-bot` in `.linewright/pipeline.yaml` with Linewright's
   GitHub login.
4. Validate with `lw validate` and merge into the default branch.
5. Start Linewright:

   ```sh
   export GH_TOKEN=...            # Linewright's GitHub token
   export ANTHROPIC_API_KEY=...
   lw --repo owner/name --model claude/opus serve
   ```

6. Label an issue `needs-triage`. Linewright triages, designs, and implements it
   into a pull request, then responds to checks, reviews, and conflicts until it
   merges.

To run in a container, see
[Running Linewright](docs/running.md#run-it-in-a-container).

> [!WARNING]
> Agent sessions run commands and can read any file accessible to the OS user
> running Linewright. Run Linewright under a dedicated OS user or in a container
> without extra credentials, and use a read-only GitHub token for sessions where
> possible. See
> [Keep secrets from sessions](docs/running.md#keep-secrets-from-sessions).

## Documentation

- [Working with Linewright](docs/user-guide.md): start, review, track, and stop
  work on GitHub and in the web UI.
- [Running Linewright](docs/running.md): install, configure, secure, and operate
  Linewright.
- [How Linewright works](docs/how-it-works.md): pipelines, runs, sessions, and
  benchmarks.
- [Pipeline syntax](docs/pipeline-syntax.md): reference for
  `.linewright/pipeline.yaml`.
- [Settings](docs/settings.md): reference for every setting and environment
  variable.
- [`deploy/`](deploy/README.md): how Linewright runs on itself in Docker.

## License

[MIT](LICENSE)

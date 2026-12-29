# Linewright

Linewright is a spec-driven software factory: you write the specification, and
coding agents turn it into working software.

A single pipeline file in your repository defines the steps your work goes
through. A GitHub event, such as labeling an issue or merging a spec change,
starts a pipeline run. [Claude Code](https://code.claude.com),
[Google Antigravity](https://antigravity.google) or
[OpenAI Codex](https://developers.openai.com/codex) agents carry out each
stage.
The starter pipeline turns a merged spec change or an issue into a pull
request, then responds to finished checks, reviews, comments, and conflicts
until the pull request merges.

## How it works

- **Your pipeline.** `.linewright/pipeline.yaml` defines what starts a run, the
  stages a run executes, and which stage follows each outcome. Each agent stage
  has a prompt and a result schema.
- **Agents judge, the pipeline decides, Linewright writes.** An agent ends its
  stage with a result, such as `done`. The pipeline controls which GitHub writes
  the agent may request and which stage runs next.
- **Everything happens on GitHub.** Linewright runs under its own GitHub
  account, and you interact with it through issues, labels, and pull requests.
- **Failed runs can resume** from where they stopped.
- **Tuned against real work.** Save a run or a single stage as a benchmark task,
  then test prompt, setting, or pipeline changes against it before rolling them
  out.

## Requirements

- `git` 2.45 or later, `bash`, and a supported agent harness on `PATH`:
  [Claude Code](https://code.claude.com) (`claude`),
  [Google Antigravity](https://antigravity.google) (`agy`) or
  [OpenAI Codex](https://developers.openai.com/codex) (`codex`)
- your project's toolchain, so agents can build and test the repository
- a GitHub account for Linewright with write access to the repository, and a
  token for that account
- credentials for your chosen harness (such as `ANTHROPIC_API_KEY` or an
  existing Claude Code login, `GEMINI_API_KEY`, Google Cloud ADC, or an
  Antigravity login, or `CODEX_API_KEY`, `OPENAI_API_KEY`, or a Codex login)

## Quick start

1. Download `lw` from the
   [latest release](https://github.com/tibbe/linewright/releases/latest), or
   build it from source with `cargo install --path crates/linewright`.
2. Copy the starter pipeline into your repository. This adds `.linewright/`,
   the skills in `.agents/skills/`, and symlinks to them in `.claude/skills/`:

   ```sh
   cp -a path/to/linewright/examples/default/. .
   ```

3. In `.linewright/pipeline.yaml`, replace `linewright-bot` with the login of
   Linewright's GitHub account.
4. Check the pipeline with `lw validate`, and merge it into the default branch.
5. Start Linewright:

   ```sh
   export GH_TOKEN=...            # the token of Linewright's GitHub account
   export ANTHROPIC_API_KEY=...
   lw --repo owner/name --model claude/opus serve
   ```

6. Label an issue `needs-triage`. Linewright triages, designs, and implements
   the issue into a pull request. It then fixes failed checks, responds to
   reviews and comments, resolves conflicts, and merges the pull request.

To run Linewright in a container, see
[Running Linewright](docs/running.md#run-it-in-a-container).

> [!WARNING]
> Agent sessions run commands and can read every file accessible to the OS user
> running Linewright. Run Linewright under a dedicated OS user or in a
> container without extra credentials, and give sessions a read-only GitHub
> token where possible. See
> [Keep secrets from sessions](docs/running.md#keep-secrets-from-sessions).

## Documentation

- [Working with Linewright](docs/user-guide.md): how to start, follow and stop
  its work on GitHub, and what to do when a run fails.
- [Running Linewright](docs/running.md): how to install, configure and monitor
  it.
- [How Linewright works](docs/how-it-works.md): what pipelines, runs,
  sessions and benchmarks are, and why.
- [Pipeline syntax](docs/pipeline-syntax.md): every key, event and output of
  `.linewright/pipeline.yaml`.
- [Settings](docs/settings.md): every setting, its default and where it is
  set.
- [`deploy/`](deploy/README.md): how Linewright runs on itself, locked down
  in Docker.

## License

[MIT](LICENSE)

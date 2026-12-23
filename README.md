# Linewright

Linewright is a spec-driven software factory: you write the specification, and
coding agents turn it into working software.

A pipeline, one file in your repository, lists the steps that its work goes
through. An event on GitHub, such as a label on an issue or a merged change to
the spec, starts a run of it. [Claude Code](https://code.claude.com) or
[Google Antigravity](https://antigravity.google) agents do the work of each
stage. The pipeline to start from takes a merged spec change or an issue to a
pull request, then answers each finished check, review, comment and conflict on
that pull request until it merges.

## How it works

- **Your pipeline.** `.linewright/pipeline.yaml` lists what starts a run, the
  stages that it goes through, and which stage follows each. Each agent stage
  has a prompt and a result schema.
- **Agents judge, the pipeline decides, Linewright writes.** An agent ends its
  stage with a result, such as `done`. The pipeline says which writes to
  GitHub it may ask for, and which stage follows.
- **Everything happens on GitHub.** Linewright works as a GitHub user of its
  own, and you work with it through issues, labels and pull requests.
- **Failed runs can resume** where they stopped.
- **Tuned against real work.** Save a run, or one stage of it, as a task. Try a
  change to a prompt, a setting or the pipeline on it before the change
  reaches new work.

## Requirements

- `git` 2.45 or later, `bash` and Claude Code (`claude`) on the path
- your project's toolchain, so agents can build and test it
- a GitHub account for Linewright with write access to the repository, and its
  token
- an Anthropic API key, or any login Claude Code already has

## Quick start

1. Download `lw` from the
   [latest release](https://github.com/tibbe/linewright/releases/latest), or
   build it from source with `cargo install --path crates/linewright`.
2. Copy the pipeline to start from into your repository. This adds
   `.linewright/` and the skills in `.claude/skills/`:

   ```sh
   cp -r path/to/linewright/examples/default/. .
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

6. Label an issue `needs-triage`. Linewright triages it, designs it and builds
   it into a pull request. It then fixes the pull request's failed checks,
   answers your reviews and comments, resolves its conflicts and merges it.

To run it in a container, see
[Running Linewright](docs/running.md#run-it-in-a-container).

> [!WARNING]
> Agent sessions run commands and can read every file of the user Linewright
> runs as. Run it as its own user, or in a container, without other
> credentials, and give sessions a read-only GitHub token where you can. See
> [Keep secrets from sessions](docs/running.md#keep-secrets-from-sessions).

## Documentation

- [Working with Linewright](docs/user-guide.md): how to start, follow and stop
  its work on GitHub, and what to do when a run fails.
- [Running Linewright](docs/running.md): how to install, configure and monitor
  it.
- [How Linewright works](docs/how-it-works.md): what pipelines, runs,
  sessions and benchmarks are, and why.
- [Pipeline syntax](docs/pipeline-syntax.md): every key, event, output and
  wait of `.linewright/pipeline.yaml`.
- [Settings](docs/settings.md): every setting, its default and where it is
  set.
- [`deploy/`](deploy/README.md): how Linewright runs on itself, locked down
  in Docker.

## License

[MIT](LICENSE)

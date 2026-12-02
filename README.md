# Linewright

Linewright is a spec-driven software factory: you write the specification, and
coding agents turn it into working software.

Your repository says, in one file, which steps its work goes through: its
pipeline. Something that happens on GitHub, such as a label on an issue or a
merged change to the spec, starts a run of it, and
[Claude Code](https://code.claude.com) agents do each stage's work until a
pull request is ready for you.

## How it works

- **Your pipeline.** `.linewright/pipeline.yaml` names the stages, what
  follows each of them and what starts work, with a prompt and a result
  schema for each agent stage. Start from the one in
  [`examples/default/`](examples/default/), and change it to fit your
  project.
- **Agents judge, the pipeline decides, Linewright writes.** An agent ends its
  stage with a result, such as `done` or `gave-up`, and the pipeline says
  what Linewright then does on GitHub, such as opening a pull request, and
  which stage follows.
- **Everything happens on GitHub.** Linewright works as a GitHub user of its
  own, and is assigned to each item while a run holds it. You stop a run
  by closing the item or unassigning Linewright.
- **Runs that fail can go on.** When a run fails, Linewright says why on the
  item. Once you have fixed what failed, resume the run where it stopped.
- **Tuned against real work.** Capture a run, or one stage of it, as a task,
  and try a change to a prompt, a setting or the whole pipeline on it before
  it reaches new work.

## Requirements

- `git` 2.45 or later, `bash` and Claude Code (`claude`) on the path
- your project's toolchain, so agents can build and test it
- a GitHub account for Linewright with write access to the repository, and its
  token
- an Anthropic API key, or any login Claude Code already has

## Quick start

Download `lw` from the
[latest release](https://github.com/tibbe/linewright/releases/latest), or build
it from source with `cargo install --path crates/linewright`.

Give your repository a pipeline: copy what
[`examples/default/`](examples/default/) holds into it, `.linewright/` and the
skills in `.claude/skills/`. In `.linewright/pipeline.yaml`, put the login of
Linewright's GitHub account in place of `linewright-bot`. Then check it, and
merge it into the default branch.

```sh
cp -r path/to/linewright/examples/default/. .
lw validate
```

Then start Linewright:

```sh
export GH_TOKEN=...            # the token of Linewright's GitHub account
export ANTHROPIC_API_KEY=...
lw --repo owner/name --model opus serve
```

To run it in a container, build your own image from
`ghcr.io/tibbe/linewright`, adding your project's toolchain. See
[Running Linewright](docs/running.md#the-container-image).

With that pipeline, label an issue `needs-triage`: Linewright triages it,
designs it and builds it into a pull request. The
[user guide](docs/user-guide.md) shows how to work with it.

> [!WARNING]
> Agent sessions run commands and can read every file of the user Linewright
> runs as. Run it as its own user, or in a container, without other
> credentials, and give sessions a read-only GitHub token where you can. See
> [Secrets](docs/running.md#secrets).

## Documentation

- [Working with Linewright](docs/user-guide.md): starting, following and
  stopping its work on GitHub, and resuming a run that failed.
- [Running Linewright](docs/running.md): installation, configuration, GitHub
  setup and monitoring.
- [Tuning a pipeline](docs/tuning-a-pipeline.md): trying a change to its
  prompts, result schemas and workers against benchmarks.
- `lw --help`: every command and setting.
- [`deploy/`](deploy/README.md): how Linewright runs on itself, locked down
  in Docker.

## License

[MIT](LICENSE)

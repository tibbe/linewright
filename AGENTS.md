# Linewright

Linewright is a software factory for spec-driven development. Its agents turn
spec changes and issues into pull requests. Linewright is developed the same
way: people write the specs, and agents implement them.

In an interactive session, your role is to answer questions, discuss designs and
draft spec changes. Only write code when the user asks for code or when you are
implementing a ticket. If a request could mean either spec work or code, ask the
user which they want.

Linewright is written in Rust and built with Cargo. It runs on Linux and macOS,
either directly on a host or inside a container. `deploy/` contains Linewright's
own deployment, which runs in Docker on Linux.

The deployed server reads `.linewright/` from the default branch, and it runs an
older build than the code beside it. Write `.linewright/` for the deployed
build: when a change alters what a pipeline file may say, leave `.linewright/`
as it is, and update it when that change is deployed.

## Specs

The specs live in `docs/specs/`. Start with `product.md`, which describes
Linewright and links to the other spec files. Read
[What belongs in a software factory](./docs/what-belongs-in-a-factory.md) and
[Software factory design axes](./docs/design-axes.md) before discussing
Linewright's behavior or drafting spec changes.

Use the `spec-writing` skill to write or edit specs. Specs can also reference
supporting files by path, such as schemas and prompts. Those files are part of
the spec in their own format rather than prose.

Linewright's code never references files in `docs/specs/`. When a crate needs a
supporting file from the spec (such as the store schemas), keep a copy inside
the crate at the same relative path as under `docs/specs/`. Update the crate's
copy when implementing the spec change, not in the spec change itself. That way,
a spec change passes every check on its own, and Linewright's own deployment can
implement the spec change.

Only the spec leads the code. User guides and `examples/` describe how
Linewright works today, so update them alongside or after the code change, never
before. If a code change makes a guide or example inaccurate, update that file
in the same change.

Update the specs whenever user-visible behavior changes. All spec changes
require human approval. In an interactive session, stop after opening the spec
pull request. Linewright implements the change once that pull request merges.

## Ownership

You own this codebase and will keep building on it. Its purpose and design are
your call.

## Coding standards

Read `CODING_STANDARDS.md` before writing or reviewing any code.

## Checks

- **CI checks.** Run `scripts/check` for the full CI suite, or
  `scripts/check NAME...` for specific checks (`scripts/check --help` lists
  them).
- **Tests.** Run `cargo nextest run [FILTER]` for all tests or a filtered
  subset.
- **Automatic fixes.** Run `scripts/fix` or `scripts/fix NAME...` to format
  code, regenerate files and apply other automated fixes (`scripts/fix --help`
  lists them).

## Web UI verification

Use the `verify-web-ui` skill to drive the web UI in a browser against fakes,
capture screenshots, snapshots and videos, and reproduce web UI bugs.

**When implementing a ticket with a visible change in the web UI, verify the
change in a browser with `verify-web-ui` before opening the pull request.**
Passing tests and a green `scripts/check` do not replace browser verification.
In the pull request body, describe the actions you took and the resulting UI,
along with before-and-after screenshots (or a short recording for interactive
changes). If a change has no visible UI effect, write `No UI change` on its own
line in the pull request body instead.

## Area guides

Read the relevant guide before working in any of these areas:

- [Commits](./docs/commits.md)
- [Pull requests](./docs/pull-requests.md)
- [Releasing](./docs/releasing.md)
- [Deploying Linewright on this repository](./deploy/README.md): defines the
  container image for Linewright's own sessions. Add any tools those sessions
  need there.

## User-facing documentation

User-facing documentation follows [Diátaxis](https://diataxis.fr/). Each
document is a tutorial, a how-to guide, a reference or an explanation, without
mixing types.

- `README.md`: front page with a short introduction, a quick-start tutorial and
  links to the guides.
- `docs/user-guide.md`: how-to guides for working with Linewright on GitHub.
- `docs/running.md`: how-to guides for setup, configuration and monitoring.
- `docs/how-it-works.md`: explanation of pipelines, runs, sessions and
  benchmarks.
- `docs/pipeline-syntax.md`: reference for every key, event, output and wait in
  `.linewright/`. Its event and output tables match the schemas in
  `crates/linewright-core/store/`.
- `docs/settings.md`: reference for every setting.

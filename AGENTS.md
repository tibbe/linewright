# Linewright

Linewright is a software factory for spec-driven development: its agents turn
spec changes and issues into pull requests. It is developed the same way: its
specs decide what it does, and code follows them.
In an interactive session, your work is the conversation: answer questions,
discuss designs and draft spec changes. Write code when the user asks for code;
a ticket you are implementing is that ask. When a request could mean either, ask
which they want.

It is written in Rust and built with cargo. It runs on Linux and macOS alike, on
a machine or in a container. `deploy/` is one deployment among them:
Linewright's own, in Docker on Linux.

## Specs

The specs are in `docs/specs/`. `product.md` is the entry point: it says what
Linewright is and links the rest.

Write and change the specs with the `spec-writing` skill. Their supporting
material, the files they name by path, is part of what they decide, each in its
own form rather than spec prose.

Linewright's code never refers to a file in `docs/specs/`. Where it needs one
of the spec's files, such as the store's schemas, it has its own copy, at the
same path below the crate that uses it as the original has below
`docs/specs/`. The change that implements a spec change brings the copies in
step. So a spec change passes every check on its own, and Linewright's own
deployment can implement it.

Only the spec leads the code. The guides and `examples/` describe the product
as it is, so they change with the code that makes them true, or after it, never
before: a change that makes one of them wrong brings it in step.

Keep the specs in step with user-visible behavior changes. Changes to specs
require human approval. In an interactive session, a spec change ends at its
PR: Linewright implements it once it is merged.

## Ownership

This codebase is yours: what it's for and how it's built are your call, and
you'll keep building on it.

## Coding standards

`CODING_STANDARDS.md` should always be read before any code review.

## Checks

- Every check CI runs: `scripts/check`
- Tests alone, or only some: `cargo nextest run [FILTER]`
- Only the named checks (`scripts/check --help` lists them):
  `scripts/check NAME...`
- Fix what the checks report where a tool can, such as formatting and the
  generated files (`scripts/fix --help` lists them): `scripts/fix`, or
  `scripts/fix NAME...`
- The benchmark of copying the environment and removing a clone against the
  known ways (`docs/specs/runs.md`, Performance) runs only when named, on the
  host's filesystem, and takes minutes: `scripts/check bench`. It times them on
  the filesystem of `BENCH_DIR` (default `TMPDIR`), on the tree `BENCH_TREE` or
  a generated one.

## Verifying a change in the web UI

Call the Skill tool with "verify-web-ui" to drive the web UI in a browser over
fakes; it captures what the pages did. Use it to reproduce a web UI bug, too.

**Any change with a visible effect in the web UI, in a ticket you are
implementing, is checked in the browser with "verify-web-ui" before the PR is
opened.** Passing tests and a green `scripts/check` do not replace it. The PR
body states what you clicked and what you saw, with before and after
screenshots, or a short recording when the interaction is the change. A change
with no UI effect says so in one line — `No UI change` — instead.

## Area guides

Before working in one of these areas, read its guide:

- [Commits](./docs/commits.md)
- [Pull requests](./docs/pull-requests.md)
- [Releasing](./docs/releasing.md)
- [Deploying Linewright on this repository](./deploy/README.md): its image is
  what Linewright's own sessions run in, so a tool they need goes there

## User-facing documentation

It follows [Diátaxis](https://diataxis.fr/): each document is one of a tutorial,
a how-to guide, reference or explanation, and doesn't mix in the others.

- `README.md`: the front page: a short introduction, a tutorial (the quick
  start) and links to the guides.
- `docs/user-guide.md`: how-to guides for working with Linewright on GitHub.
- `docs/running.md`: how-to guides for operating it: setup, configuration and
  monitoring.
- `docs/how-it-works.md`: explanation of its ideas: pipelines, runs, sessions
  and benchmarks.
- `docs/pipeline-syntax.md`: reference for `.linewright/`: every key, event,
  output and wait. Its tables of events and outputs follow the schemas in
  `crates/linewright-core/store/`.
- `docs/settings.md`: reference for every setting.

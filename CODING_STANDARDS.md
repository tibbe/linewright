# Coding standards

## Correct by construction

- **Make illegal states unrepresentable.** Shape types so that only valid
  combinations of data can be constructed.
- **Parse, don't validate.** Parse raw input into a narrower type once at the
  system boundary. Validating input without narrowing its type still forces
  downstream code to handle the invalid cases.

## Functional core, imperative shell

Put decisions in pure functions. Keep I/O, time, randomness and UI in a thin
outer layer that calls those functions.

## Comments

These rules apply to comments in every file, including code and configuration.

Every comment must be one of four kinds:

- **Contract.** A doc comment states the promises an item makes to its callers,
  including errors and panics.
- **Outside constraint.** The comment explains behavior forced by a dependency,
  platform, vendor or protocol we cannot change. Link to the primary source
  instead of copying its content.
- **Directive.** A tool reads the comment, such as a shebang or
  `# shellcheck disable=`. Include a reason with every suppression.
- **License notice.** The comment states a file's license or copyright.

When unsure whether a comment fits one of these four kinds, delete it.

Fix surprising behavior in our own code with clearer names, stronger types or
tests, not comments.

Do not use comments to restate the code, mark sections or keep commented-out
code. Never reference a task, fix, change or caller (such as `"added for the Y
flow"` or `"now uses X"`), and never cite the spec.

## Testing

### Test seams

Test each promise the code makes to an outside party at the seam where the code
makes that promise. Derive expected values from that party's perspective, never
from the code itself. Do not test helpers, private functions or a module's
internals directly; cover them through these seams.

Test each case at the narrowest seam below that decides it. In full-system
tests, cover each execution path (such as a stage outcome) only once.
Full-system tests check only behavior that narrower seams cannot observe:
component wiring, write ordering and race conditions. Leave out cases already
covered at a narrower seam. If a decision is only reachable through a
full-system test, move that decision into the functional core.

- **Full system.** Drive Linewright through user actions (such as labeling an
  issue or merging a pull request) and check the user-visible behavior. Use
  fakes for every external system, including GitHub, the harness and the clock.
  Drive the web UI in-process through its router.
- **Functional core.** Pass a world state to a pure decision function and check
  the decisions it returns. Covering every case is cheap at this seam.
- **External adapters.** Test how an adapter parses and serializes external
  payloads, such as GitHub's GraphQL and REST JSON. Use recorded responses or
  documented examples from the external system, never hand-written payloads.
  Because fakes replace adapters in other tests, only adapter tests run the
  adapters themselves.
- **Internal libraries.** Test a shared internal library through its public
  interface. Do not treat helper functions as libraries.
- **Fakes against adapters.** Run the same contract tests against each fake and
  its real adapter so the fake stays faithful to the external system. For
  example, the local store and the GitHub store pass the same contract tests. A
  daily scheduled job runs those tests against GitHub and files an issue for
  each failure.

### Test setup

Set up initial state through the back door, and run only the behavior under test
through the front door.

- **Back door.** Write starting state directly into the fakes, such as a
  repository's history or a pull request Linewright opened.
- **Front-door parity.** Back-door helpers often write state that a stage or
  other operation would normally leave. For each such helper, test that running
  the real operation through the front door leaves the exact same state, field
  for field.
- **Real Git.** Run real Git in both the code under test and the fakes.
- **Fake programs.** Run only programs built by Cargo or already installed on
  the machine. Configure a fake program's behavior through data, such as a
  scenario file.

### Test failures

A failing test must report where it failed and the steps that led to the
failure.

- **Test logs.** Annotate every test with `#[test_log::test]`, wrapping
  `#[tokio::test]` for async tests (for example,
  `#[test_log::test(tokio::test)]`). `scripts/check test` enforces this rule.

### Anti-patterns

- **Racing transient states.** Do not wait for a fleeting state that the system
  immediately moves past, such as an assignment that a run then undoes. A test
  like that passes only when its check happens to land inside the timing window.
  Wait for the system's resting state instead, or script the subsequent steps so
  the target state persists.
- **Waiting on real time.** Tests must not sleep, poll or set wall-clock
  timeouts of their own. Route every wait in production code through `Clock`,
  and advance `FakeClock` once `next_wait` or `next_sleep` observes the wait.
  Pause fake programs at a `Turnstile` and have them signal readiness with a
  `Bell`. For in-process synchronization, wait on explicit signals such as
  watches, channel events or log lines. Use real time only when waiting on
  another process or the operating system, and annotate that wait with
  `#[expect]` stating the awaited condition.
- **Tautological assertions.** Do not compute an expected value using the same
  logic as the code under test. Such assertions pass by construction and can
  never catch a bug (for example, `assert_eq!(add(a, b), a + b)`, a constant
  compared to itself, or a snapshot hand-derived with the same formula). Take
  expected values from an independent source of truth, such as a known-good
  literal, a worked example or the spec.

## Existing code

Existing code that violates these standards sets no precedent. Do not copy that
pattern or cite it to justify new violations.

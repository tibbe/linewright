# Working with Linewright

How-to guides for starting, reviewing, tracking, and stopping Linewright's work
on GitHub and in the web UI. For concepts, see
[How Linewright works](how-it-works.md). For server setup, see
[Running Linewright](running.md).

## Start work on GitHub

Each repository's `.linewright/pipeline.yaml` defines which GitHub events start
a run. With the starter pipeline in [`examples/default/`](../examples/default/):

- **Triage an issue:** Add `needs-triage`. The agent either moves straight to
  design and implementation, posts questions with `needs-info` (reply to re-run
  triage), or hands off with `ready-for-human`.
- **Build an issue:** Add `ready-for-agent` (or assign Linewright to an issue
  that already has it). Add `linewright:designed` first to skip design.
- **Implement a spec change:** Merge a pull request into `main` that edits
  `docs/specs/` or `GLOSSARY.md`. Linewright designs the change and files issues
  to build it.

Linewright assigns itself while a run is active. When an agent is blocked or
gives up, it comments and adds `ready-for-human`.

## Review a pull request

Review Linewright's pull requests like any teammate's:

- **Request changes or comment:** Starts a `shepherd` run that updates the
  branch, replies to and resolves review threads, and re-requests review.
- **Push commits directly:** Allowed. Linewright refuses any agent push that
  would overwrite commits pushed by someone else.
- **Failed checks and conflicts:** `shepherd` fixes them automatically. After 5
  check-triggered runs without human activity, Linewright stops and adds
  `ready-for-human`; comment on the pull request to continue.
- **Merge or close:** `shepherd` merges once checks pass and nothing blocks
  merge (draft status, requested changes, unresolved threads). Close the pull
  request to stop work on it.

## Track work and costs

Open the web UI at your operator's `https://` address:

- **Items waiting on you:** Open **Board**, check **Needs a person**, and filter
  by **Person** (or filter by `ready-for-human` on GitHub).
- **Why an item is paused:** Open its **Item** page (or run
  `lw explain <number>`) to see active blockers, harness usage limits, daily
  cost limits, or `max-runs` waits.
- **Live transcripts and runs:** Open **Runs** and select a run.
- **Costs by stage:** Open **Dashboard** and select **7d**, **30d**, or **90d**
  to view stacked costs across stages and benchmarks (or call `get_dashboard`
  over MCP).

## Stop a run

Cancel an active run on GitHub by unassigning Linewright, closing the issue, or
closing or merging the pull request. If Linewright is partway through applying a
stage's outputs, it finishes those outputs and stops.

## Recover from a failed run

When a run fails, Linewright comments with the reason and adds
`ready-for-human`. After fixing the underlying cause, choose one option
(requires the `contributor` or `manager` role in the web UI):

- **Resume:** Click **Resume** on the **Run** page or run `lw resume <run-id>`.
  Restarts the failed stage (or retries failed outputs) while keeping completed
  stages and unpushed commits.
- **Start fresh:** Re-trigger the starting event on GitHub (for example, remove
  and re-add `ready-for-agent`). Starts in a clean clone from the pushed branch.
- **Discard:** Click **Discard** on the **Run** page, run `lw discard <run-id>`,
  or close the item. Deletes the run's clone and unpushed commits.

Linewright removes `ready-for-human` automatically when a run starts or resumes.

## Connect an agent over MCP

When the web UI is enabled, Linewright serves an MCP endpoint at
`<public-url>/mcp` over Streamable HTTP with your web UI permissions.

1. Register the endpoint in your MCP client, for example:

   ```sh
   claude mcp add --transport http linewright https://linewright.example.com/mcp
   ```

2. Approve the browser authorization prompt and sign in.

To revoke access, open your account menu in the web UI, select
**Authorizations**, and click **End**.

## Update the pipeline

1. Edit `.linewright/pipeline.yaml` (or its prompts/schemas) on a branch. See
   [Pipeline syntax](pipeline-syntax.md).
2. Run `lw validate` locally or in CI.
3. Merge the pull request into the default branch. New runs pick up the change
   immediately; active runs finish with the files they started with.

## Schedule recurring work

Add a `cron_fired` entry under `on` in `.linewright/pipeline.yaml` (five-field
cron in UTC):

```yaml
on:
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: missing-regression-tests
```

Because scheduled runs have no item, have the stage file issues with
`create_issue` instead of commenting. Validate with `lw validate` and merge.

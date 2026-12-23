# Working with Linewright

Practical guides for starting, reviewing, tracking, and stopping Linewright's
work on GitHub and in the web UI. For background on pipelines, runs, and
sessions, see [How Linewright works](how-it-works.md). For setup and server
administration, see [Running Linewright](running.md).

## Start work on GitHub

Each repository's pipeline defines which GitHub events start a run. Check
`.linewright/pipeline.yaml` (or ask a maintainer) to see which labels your
repository uses.

If your repository uses the starter pipeline in
[`examples/default/`](../examples/default/), start work as follows:

### Triage an issue

1. Add the `needs-triage` label to an open issue.
2. Wait for the triage agent to inspect the issue:
   - **Ready to build:** Triage hands the issue directly to design and
     implementation.
   - **Missing details:** The agent posts a comment with questions, assigns the
     people it asked, and adds `needs-info`. Reply in a comment to run triage
     again.
   - **Needs a decision:** The agent posts its findings and adds
     `ready-for-human`.

### Build an issue

- Add the `ready-for-agent` label to an open issue, or assign Linewright's
  GitHub account to an open issue that already has `ready-for-agent`.
- To skip the design stage and go straight to implementation, add
  `linewright:designed` before adding `ready-for-agent`.

During design, Linewright either moves straight to implementation or splits the
work into sub-issues and builds each one.

### Implement a spec change

Merge a pull request into `main` that modifies `docs/specs/` or `GLOSSARY.md`.
Linewright designs the spec change and files one or more issues to build it.

While Linewright works or waits on an item, it assigns itself on GitHub. If an
agent gets blocked or gives up, it explains why in a comment and adds the
`ready-for-human` label.

## Review a pull request

Review Linewright's pull requests on GitHub just as you would review a
teammate's:

- **Request changes or leave comments.** In the starter pipeline, a comment or
  review on Linewright's pull request starts a run of the `shepherd` stage. Its
  agent updates the branch, replies in your review threads, resolves addressed
  threads, and requests another review.
- **Push your own commits.** You can push commits directly to the pull request
  branch. Linewright refuses any push from an agent that would overwrite commits
  pushed by someone else.
- **Leave failed checks and conflicts to Linewright.** In the starter
  pipeline, when the checks on the pull request's head commit finish or the
  pull request comes to conflict with its base, a run of `shepherd` fixes the
  failure or resolves the conflict and pushes. After 5 runs from finished
  checks without a person acting on the pull request, Linewright stops,
  comments and adds `ready-for-human`. Comment on the pull request to let it
  go on.
- **Merge or close.** Merge the pull request with your preferred merge method,
  or close it to stop Linewright's work on it. In the starter pipeline,
  `shepherd` merges the pull request once its checks pass and nothing else
  blocks the merge, such as a review requesting changes, an unresolved thread
  or a draft. Where the merge waits for you, your next
  review or comment starts `shepherd` again, which merges it.

## Check where work stands

Open the web UI at the `https://` address provided by your operator.

- **Find items waiting on a person:** Open **Board** and check the **Needs a
  person** column. Use the **Person** filter to narrow the board to work you
  opened, are assigned to, or review. On GitHub, filter by the
  `ready-for-human` label.
- **See why an item is not moving:** Click the item's title on the board to open
  its **Item** page (or run `lw explain <number>` on the server). The page shows
  the item's current status (such as running CI checks or missing reviews) and a
  **Waiting for** table whenever an open blocking issue, the usage limit of the
  harness its next session uses, the daily cost limit, or the `max-runs` limit
  delays the next run.
- **Watch an agent or inspect a run:** Open **Runs** and select a run to view
  each stage's outcome, the issues and pull requests it created, and live agent
  transcripts.

## See where agent costs go

1. Open **Dashboard** in the web UI. Its **Cost by stage** chart stacks what
   every pipeline run and benchmark session cost, one band for each stage, with
   **Benchmarks** and **Other** beside them.
2. Choose **7d**, **30d** or **90d** to look over the last 7, 30 or 90 days.
   The address keeps the choice, so you can share or bookmark it.
3. Point at the chart, or tab into it and move along it with the arrow keys, to
   see a day's or week's total and what each stage cost of it, highest first.
4. Point at or tab to a stage in the legend to pick out its band.
5. Check the line under the total, such as **3 without a cost**: that many
   ended stage visits or benchmark sessions recorded no cost, so the total
   leaves them out.

To read the same figures from an agent, call `get_dashboard` over MCP.

## Stop a run

Do any of the following on GitHub to cancel an active or waiting run:

- Unassign Linewright from the issue or pull request.
- Close the issue.
- Close or merge the pull request.

If Linewright is partway through applying a stage's outputs (such as opening a
pull request), it finishes applying those outputs and makes no further changes.

## Recover from a failed run

When a run fails, Linewright posts a `"The run failed: ..."` comment on the item
and adds the `ready-for-human` label.

1. Read the failure reason in the GitHub comment or on the **Run** page in the
   web UI.
2. Fix the underlying problem, such as a missing token permission or a hanging
   CI check.
3. Choose how to continue (resuming or discarding in the web UI requires the
   `contributor` or `manager` role):
   - **Resume from the failed stage:** Click **Resume** on the **Run** page, or
     run `lw resume <run-id>`. Linewright restarts the failed stage with a fresh
     timeout or deadline while preserving completed stages and unpushed commits.
     If the run failed while applying outputs, Linewright retries only the
     failed outputs and any outputs that depend on them.
   - **Start a new run:** Cause a starting event on GitHub again, such as
     removing and re-adding `ready-for-agent`. The new run works in a fresh
     clone from the pushed branch. While the new run works on the item, you
     cannot resume the failed run.
   - **Discard the failed run:** Click **Discard** on the **Run** page, run
     `lw discard <run-id>`, or close the item on GitHub. Linewright deletes the
     run's clone and unpushed commits, so you can no longer resume the run.

Linewright removes `ready-for-human` automatically when a run starts or resumes
on the item.

## Connect an agent over MCP

When the web UI is enabled, Linewright serves a Model Context Protocol (MCP)
endpoint at `<public-url>/mcp` over Streamable HTTP. An authorized agent can
read and act with the same permissions you have in the web UI.

1. Add the `/mcp` endpoint to your MCP client. For example, in Claude Code:

   ```sh
   claude mcp add --transport http linewright https://linewright.example.com/mcp
   ```

2. Open the authorization prompt in your browser, click **Allow**, and sign in.

To revoke access later, open your account menu in the web UI, select
**Authorizations**, and click **End** next to the client.

## Update the pipeline

1. Edit `.linewright/pipeline.yaml`, or any prompt or result schema it
   references, on a branch. See [Pipeline syntax](pipeline-syntax.md) for all
   keys, events, outputs, and waits.
2. Run `lw validate` locally (or in CI) to check `.linewright/` for errors.
3. Open a pull request and merge it into the default branch.

New runs use the updated files as soon as the pull request merges. Runs already
in flight finish with the files they started with.

## Schedule recurring work

To run a stage on a recurring schedule, add a `cron_fired` entry under `on` in
`.linewright/pipeline.yaml` with a five-field cron expression in UTC.

For example, this entry starts a stage every Monday at 06:00 UTC to look for
bug fixes that landed without a regression test:

```yaml
on:
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: missing-regression-tests
```

Because a scheduled run starts without an issue or pull request, configure its
stage to file new issues with `create_issue` rather than commenting on an item.
Check the file with `lw validate`, then merge it into the default branch.

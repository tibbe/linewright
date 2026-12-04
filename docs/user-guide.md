# Working with Linewright

How to start, follow and stop Linewright's work on GitHub, and what to do when a
run fails. It is for anyone who files, decides or reviews work, in engineering,
sales or customer success. [How Linewright works](how-it-works.md) explains the
ideas behind it.

## Start work

Each repository's pipeline decides what starts work: ask whoever maintains it
which labels start what. In [`examples/default/`](../examples/default/), the
pipeline to start from:

- **Have an issue triaged:** label it `needs-triage`. Triage either asks for
  what is missing, usually of the issue's author, and assigns them
  (`needs-info`), hands the issue to a person (`ready-for-human`), or readies it
  and designs it. A reply to a `needs-info` issue triages it again.
- **Have an issue built:** label it `ready-for-agent`, or assign an issue with
  that label to Linewright. Linewright designs it, as one piece or as several
  issues that it works the same way. An issue that also has
  `linewright:designed` is built without designing it again.
- **Bring the code in step with the spec:** merge a pull request into `main`
  that changes `docs/specs/` or `GLOSSARY.md`. The design files an issue titled
  "Spec change: TITLE", built as one piece or cut into issues.

The work becomes a draft pull request. When its checks fail, an agent fixes
them, at most two times before the run fails. When the checks pass, an agent
marks the pull request ready for review. It rebases the branch if it is behind
the default branch, and merges the pull request once GitHub allows it. An agent
addresses each review, comment and conflict with the base branch, and the run
then waits for the checks again. A review or a comment waits while a run works
on the pull request, and starts its run once that run ends or comes to a wait; a
run that waits on it is cancelled once the new run comes to its own wait.

When an agent gives up or is blocked, it says why in a comment, and the run's
item gets the label `ready-for-human`. So it does when the pull request's checks
still fail after the fixes, or after its branch was brought up to date. For a
run that started on an issue, the label goes on the issue.

## Follow the work

- **Board,** the web UI's first screen, has one card for each item that a run
  holds or held, that a run filed, or on which an event waits to start a run.
  Filter it by a person to see the work that they opened, are assigned to or
  review. An issue whose sub-issues have cards heads a lane of them. A card is
  in the first of these columns that fits it:
  - **Done:** it is closed or merged, and none of its runs works. A closed or
    merged item whose last run started after it closed and failed is in Needs
    a person instead, until you discard that run.
  - **Working:** one of its runs is working. The card says the stage that the
    run is at and for how long, such as "implement · 12m": where more than one
    works, the run that started last.
  - **Needs a person:** it has the `ready-for-human` label, or its last run
    failed. A failed run that you resumed and that waits to go on says
    "paused until" what ends the hold, or "queued". The screen's title counts
    these cards.
  - **In review:** it is an open pull request, an open pull request will close
    it, or one of its runs is waiting.
  - **Ready:** an event waits to start a run on it, because an open issue
    blocks it, a hold is in force, or `max-runs` runs are working.

  An item's runs are the runs that held it. An issue's runs are also those of
  each pull request that closes it, where the run started while that pull
  request was open. A run that started on a pull request after it closed or
  merged, such as the design of a merged spec change, is the pull request's
  alone: the pull request gets a card and a lane of its own, and the issues
  that its merge closed stay in Done.
- **Item,** reached from a card's title, shows where one item stands, what
  Linewright waits for before it acts on it next, the items that it relates to
  and the runs that held it, not those of the pull requests that close it. On
  the command line: `lw explain N`.
- **Runs** lists every run, newest first. **Run** shows one: why it failed, if
  it did, its stages with each one's outcome and the issues and pull requests
  that its outputs made, and the agents' transcripts, which follow a run in
  flight.

## Stop a run

Do one of these on GitHub:

- close the run's item;
- merge or close the run's pull request;
- unassign Linewright from the run's item or from its pull request.

Linewright cancels the run. If it was part-way through the outputs of a result,
such as pushing and opening a pull request, it finishes those outputs, and then
writes nothing more.

## Handle a failed run

A failed run comments on its item, "The run failed:" and why, with the end of
the session's log where there is one, and labels the item `ready-for-human`.

1. Read why it failed, in the comment or on its Run screen.
2. Fix what failed, such as a permission of Linewright's token or a check that
   hangs.
3. Then do one of these:
   - **Resume it,** with "Resume" on its Run screen, or `lw resume ID`. It
     restarts at the stage that failed. An agent goes on in its session with a
     fresh timeout, and a wait gets a fresh deadline. If the run failed at its
     outputs, Linewright makes again only those that failed and those that
     depended on them.
   - **Discard it,** with "Discard" on its Run screen, or `lw discard ID`.
     Linewright removes its clone and its unpushed work, and it can no longer
     be resumed. Closing its item after the run started discards it too.
   - **Start over:** start a new run on the item, such as by labeling it again.
     While the new run holds the item, the failed one cannot be resumed.

Linewright removes `ready-for-human` from an item when a run starts on it, or
is resumed on it.

## Review Linewright's pull requests

Review them as you would anyone's, by commenting or reviewing. In the pipeline
to start from, your feedback starts a rework: an agent makes the change, replies
in your threads and asks you to review again. You can push commits to its
branch. A push from Linewright never removes them.

Merge the pull request with whichever method you like, or close it to stop its
run. If the pipeline merges pull requests itself, Linewright's account must not
be able to bypass the default branch's rules, or the reviews that they require
do not hold.

## Open the web UI

Open the `https://` address that whoever runs Linewright gives you. If it is a
`*.ts.net` name, open it from a machine on the tailnet.

## Change the pipeline

1. Change `.linewright/pipeline.yaml`, or a prompt or result schema that it
   names, on a branch. [Pipeline syntax](pipeline-syntax.md) has every key,
   event, output and wait.
2. Check it with `lw validate`, or in the repository's CI. It prints each
   problem with its file, and fails if it found any.
3. Open a pull request, and merge it. Linewright uses the pipeline once it is
   on the default branch. A run in flight keeps the files that it started with.

## Set up recurring work

For engineering. Add an entry to `on` for one of two events: `cron_fired`, with
a `schedule` whose `cron` is a cron expression in UTC, or
`workflow_run_completed`, filtered by `workflows`, `branches` and `conclusions`.
This entry has an agent look every Monday for bugs fixed without a regression
test:

```yaml
on:
  - event: cron_fired
    schedule:
      cron: "0 6 * * 1"
    then: missing-regression-tests
```

A run of a schedule has no item: it can file issues, which are worked like any
others. A time of a schedule that passed while Linewright was not running starts
one run when it runs again.

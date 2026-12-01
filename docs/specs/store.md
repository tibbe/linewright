# Store

Someone who writes a pipeline needs to know what it can be built from: what
can start a run, what a run can do and what a run can wait for. This area is
that list. A pipeline's names do not say GitHub. They name things that happen
where the work lives, such as an issue getting a label, and things to do
there, such as opening a pull request. Linewright calls that place the store:
the issues, pull requests, branches and checks of the repository.

For example, a maintainer wants triage to run again when a reporter answers a
question. They find the event for a new comment on an issue,
`workitem.commented`, and see that it can be limited to the issues that hold
a label. They add an entry for it to their pipeline's `on`.

## User Stories

1. As a maintainer, I want one list of what can start a run, what a run can
   write and what it can wait for, so that I know what a pipeline can be built
   from.
2. As a maintainer, I want to know what an agent is told about the event that
   started its run, so that I can write its prompt.
3. As an operator, I want a pipeline's names not to say GitHub, so that a
   pipeline reads the same on another store.

## Items

An item is an issue or a pull request: what a run is about
([A run](runs.md#a-run)). In the name of an event, `workitem` means an issue
and `pr` means a pull request.

Each of these is a JSON object, and its schema defines it. The schemas are
Linewright's own, and a repository does not copy them.

| What           | Its schema                                                               |
| -------------- | ------------------------------------------------------------------------ |
| an issue       | [`store/issue.schema.json`](store/issue.schema.json)               |
| a pull request | [`store/pull-request.schema.json`](store/pull-request.schema.json) |
| what a run holds: its issue, its pull request or both | [`store/item.schema.json`](store/item.schema.json) |

## Events

An event is something that happens in the store and can start a run
([What starts a run](pipeline.md#what-starts-a-run)).

| Event | Happens when | Filters | The run's item |
| --- | --- | --- | --- |
| `workitem.labeled` | an issue gets a label, or is opened with one | `labels`: the issue has each of them, and the one given is among them | the issue |
| `workitem.assigned` | Linewright is assigned to an issue | `labels`: the issue has each of them | the issue |
| `workitem.commented` | a comment is posted on an issue | `labels`: the issue has each of them | the issue |
| `pr.merged` | a pull request is merged into the default branch | `paths`: it changed a file that matches one of the globs | the pull request |
| `pr.feedback` | an account other than Linewright's comments on, or reviews, a pull request that Linewright opened; a review that only approves is not feedback |  | the pull request |
| `pr.conflict` | a pull request that Linewright opened comes to conflict with the default branch |  | the pull request |
| `workflow-run.completed` | an attempt of a workflow run completes | `workflows`, `branches`, `conclusions` | none |

- **A closed item.** An event on a closed issue or a closed pull request
  starts no run. The merge of a pull request is an event of its own,
  `pr.merged`.
- **What an event carries.** What started a run is a JSON object: an event,
  or a time of a schedule.
  [`store/event.schema.json`](store/event.schema.json) defines each.
- **Already there.** What is in the store when Linewright first sees a
  repository starts no run. Only what happens after that does. For example,
  an issue that already holds a label starts nothing until it gets the label
  again.
- **While Linewright was not running.** A change that the store still shows
  when Linewright runs again is an event then. A change that was undone
  before then is no event. For a workflow run, the store still shows only
  the latest attempt of each workflow on each branch.
- **Told twice.** Something that Linewright is told of twice is one event.
- **The filters of `workflow-run.completed`.** Each is a list, and fits what is
  equal to one of its values. A filter that an entry leaves out fits everything.

  | Filter        | Fits                                    | Values |
  | ------------- | --------------------------------------- | ------ |
  | `workflows`   | the name of the workflow run's workflow | any    |
  | `branches`    | the workflow run's branch               | any    |
  | `conclusions` | the conclusion that GitHub gives the attempt | `success`, `failure`, `cancelled`, `skipped`, `timed_out`, `action_required`, `neutral`, `stale`, `startup_failure` |

- **A workflow run's branch** is the head branch that GitHub gives it. A
  workflow run for a fork's commit has none.
- **New feedback.** `pr.feedback` carries the feedback that is new. Feedback
  stays new until a run that was given it ends as done
  ([Ending](runs.md#ending)). A `pr.feedback` event starts no run if no
  feedback is new when Linewright handles it.
- **Linewright's own writes.** A change that Linewright makes, such as a
  run's comment or the label on the item of a failed run, starts no run, but
  for a merge: a pull request that a
  run merges is `pr.merged` like any other. An issue that a run files is a
  new issue like any other: it is opened with its labels, which is
  `workitem.labeled` for each of them.

## Operations

An operation is one thing that Linewright does in the store, as an action of
a pipeline ([Actions](pipeline.md#actions)).

The key that an operation reads is defined in
[`store/operations.schema.json`](store/operations.schema.json), under
the key's name ([Results](pipeline.md#results)).

| Operation | Reads | Does | Settings |
| --- | --- | --- | --- |
| `comment` | `comment` | posts the comment on the run's item | |
| `workitem.create` | `issues` | files each as an issue, with the labels its entry gives | |
| `workitem.close` | | closes the run's item | |
| `workitem.label.add` | | adds labels to the run's item | the labels |
| `workitem.label.remove` | | removes labels from the run's item | the labels |
| `workitem.type` | `type` | sets the issue type of the run's item, which is an issue | |
| `workitem.assign` | `assignees` | assigns them to the run's item | |
| `branch.push` | | pushes the commits of the run's branch | |
| `pr.create` | `pull_request` | opens a pull request from the run's branch to the default branch | `draft` |
| `pr.edit-body` | `pull_request_body` | puts it in place of the pull request's description | |
| `pr.update-branch` | | has the store bring the pull request's branch up to date with the default branch | |
| `pr.ready` | | marks the pull request ready for review | |
| `pr.merge` | | merges the pull request | |
| `pr.close` | | closes the pull request | |
| `pr.thread.reply` | `replies` | answers each thread, and resolves it where the reply asks | |
| `pr.request-review` | | asks for review again from each person whose feedback the run was given, and does nothing where there is none | |

- **What it works on.** The run's item is an issue or a pull request
  ([A run](runs.md#a-run)). "The pull request" in the table is the run's
  pull request.
- **Already so.** Where the store is already as an operation would make it, the
  operation does nothing more, and is done: a label that the item already has,
  or a pull request that is already ready for review. `pr.create` on a branch
  that has an open pull request takes that pull request as the run's.
- **A push.** `branch.push` makes the store's branch the same as the run's
  branch, with any commits that the agent rewrote.
- **Commits that someone else pushed.** A push does not remove a commit that
  someone else pushed to the branch after the run last pushed it or took it.
  The store refuses such a push, and the result goes back to the session
  ([Contract](runs.md#contract)).
- **The merge method.** `pr.merge` merges with the `merge-method` setting
  ([Configuration](operation.md#configuration)). By default that is the
  first of merge, rebase and squash that the repository allows, and merge
  only where the repository does not require linear history.
- **How a branch is brought up to date.** `pr.update-branch` rebases the
  branch onto the default branch where the merge method is merge or rebase,
  so that the branch holds no merge commit. It merges the default branch
  into the branch where the merge method is squash, so that reviewed
  commits stay as they are. The store does it, so the run needs no clone for
  it. The run goes on from the branch as the store left it.
- **A type.** `workitem.type` sets one of the repository's issue types
  ([The repository's properties](repository.md#the-repositorys-properties)).
  A `type` that the repository does not have goes back to the session
  ([Contract](runs.md#contract)).
- **An issue's `parent`.** `item` stands for the run's item, and an `id` for
  an earlier issue of the same list. Linewright makes the issue a sub-issue
  of its parent. Where the run's item is not an issue, `item` goes back to
  the session.
- **An issue's `blocked_by`.** Each `id` stands for another issue of the
  same list. Linewright marks the issue as blocked by each of them
  ([What starts a run](pipeline.md#what-starts-a-run)).

## What a run can wait for

A wait pauses its run until one of these happens in the store
([Waits](pipeline.md#waits)).

| `wait` | Waits for | Its outcomes |
| --- | --- | --- |
| `checks` | every check on the pull request's head to finish | `passed`, `failed` |
| `merge-allowed` | the store to allow the pull request's merge | `allowed`; `behind`, where the store would allow the merge if the branch were not behind the default branch |

- **The pull request.** A wait is for the run's pull request.
- **`checks`.** The wait ends as `failed` if a check failed, and as `passed`
  if none did.
- **No check at all.** Where no check has appeared `ci-grace` after the
  pull request's last push ([Configuration](operation.md#configuration)), a
  wait for `checks` ends as `passed`.

## In GitHub

GitHub is the one store. This is what the words of this area mean there.

| Word | In GitHub |
| --- | --- |
| a check | a check run or a commit status on the head commit of the pull request |
| the store allows the merge | GitHub reports that the pull request can be merged by the merge method, under the rules of the default branch |
| one issue blocks another | GitHub's issue dependencies |
| a sub-issue | GitHub's sub-issues |
| an issue's type | GitHub's issue types |
| a thread | a review thread of the pull request |
| the store brings a pull request's branch up to date | GitHub updates the pull request's branch, by rebase or by merge |

## How Linewright sees the store

Linewright polls GitHub at an interval (`poll-interval`). With webhooks on,
it also acts on GitHub's deliveries as they arrive ([Webhooks](webhooks.md)).

- **The interval.** A poll starts one interval after the previous poll
  started.
- **One poll at a time.** When a poll takes longer than the interval, the next
  poll starts as soon as it ends.
- **What a poll reads.** The issues and pull requests that changed since the
  last poll, and what the runs in flight hold and wait for. It does not grow
  with the rest of the repository.
- **Reaction time.** Without webhooks, Linewright starts to do what a change
  asks of it at most one interval and 10 s after the change. A change that
  waits, such as for a run to end or for a hold, counts from the end of its
  wait. This bound holds when a poll reads at most 100 issues, pull requests
  and branches, and GitHub answers each request within 1 s.
- **Beyond these conditions.** With more to read, or with slower answers from
  GitHub, the 10 s grows in proportion to them.

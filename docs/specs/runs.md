# Runs

Work on an issue spans many steps and can take days: one agent designs the
change, another builds it, CI checks run and a maintainer may ask for revisions.
Anyone checking what Linewright is doing on an issue, or why it stopped, needs
one place to look.

That place is the item's runs. A run starts from an event, such as a label added
to an issue or a review of a pull request, and carries Linewright's work through
each stage of the pipeline until no stage follows. Each later event on the item
starts another run, and each worker's session in that run continues from that
worker's session in the earlier run. Linewright records every run, including the
stages it went through, what each agent did and how it ended. Regardless of the
pipeline, the same rules govern how many runs work at once, how long a session
may run, and what happens when a run cannot finish.

For example, an operator sees that issue #43 has been open for two days and
wonders whether work on it is still moving. Its runs show that the implement
stage opened a pull request yesterday, the checks failed once, and a second run
fixed the failure and pushed the fix an hour ago.

## User Stories

1. As an operator, I want Linewright to work on several items at once, up to a
   ceiling I set, so that I control throughput.
2. As an operator, I want a failed run to explain why on its item, so that
   nothing stalls silently.
3. As an operator, I want Linewright to retry a failure only when retrying could
   succeed, so that it does not spend sessions on runs bound to fail again.
4. As an operator, I want Linewright to wait out a usage limit and continue
   where it stopped, so that hitting the limit loses no work and needs no
   person.
5. As an operator, I want Linewright to record each run's outcome and
   transcript, so that I can see what it did and why.
6. As a maintainer, I want agent comments and pull requests to display the
   screenshots and videos the agent captured, so that I can see what a change
   does without running it myself.
7. As an operator, I want to see what each session of a run cost, so that I know
   where time and tokens go.
8. As an operator, I want to follow an agent's activity while it works, so that
   I can tell productive work from a stuck agent.
9. As an operator, I want to see earlier runs on an item with their outcomes and
   transcripts, so that I understand how the item got to where it stands.
10. As a maintainer, I want to read agent transcripts, so that I can tune the
    repository's skills and guidance files.
11. As an operator, I want no run to work while a pull request's checks run or
    its review is pending, so that other work can start in the meantime.
12. As an operator, I want a restart to lose no runs, so that I can upgrade
    Linewright while runs are in flight.
13. As an operator, I want to resume a failed run from where it stopped with its
    unpushed work intact, so that a late failure does not cost the whole run.
14. As a maintainer, I want the agent that answers my review to remember
    writing the pull request, so that no round of feedback starts with exploring
    the code again.
15. As an operator, I want a daily cost limit for runs, so that a mistake in a
    pipeline cannot spend without bound.

## Run lifecycle

A run starts when an event matches an entry in the pipeline's `on` section, such
as someone adding a label to an issue
([Starting events](pipeline.md#starting-events)). It begins at the stage
specified by that entry, advances from stage to stage according to the pipeline,
and ends when no stage follows.

- **Item.** The run's item is the issue or pull request from its starting event,
  and the run works on that item until it ends. If the starting event has no
  item, the run has no item ([Events](store.md#events)).
- **Pull request.** If a run opens a pull request, it works on that pull request
  as well. When the run's item is a pull request, that item is also the run's
  pull request.
- **In flight.** A run that has not ended is in flight.
- **Stage.** For an in-flight run, the run's stage is the stage it is currently
  at; for an ended run, it is the last stage the run reached. When that stage
  sits inside one or more groups, the run's stage is the outermost enclosing
  group ([Groups](pipeline.md#groups)). For example, a run at `revise` inside
  the `review-rounds` loop and the `build` group has the stage `build`.

## One run at a time

At most one run works on an issue or pull request at a time.

- **Held items.** From start to end, a run holds its item and its pull request,
  and no other run starts on either. For example, a run that starts on issue
  #43 and opens pull request #50 holds both #43 and #50 until it ends.
- **Overlapping events.** When an `on` entry would start a run on an item held
  by another run, the entry's `overlap` setting governs what happens
  ([Starting events](pipeline.md#starting-events)):

  | `overlap` | Behavior |
  | --- | --- |
  | `queue` | The event waits until the holding run ends. Linewright then handles the event as if it had just occurred, handling several waiting events in the order they occurred. |
  | `skip` | Linewright drops the event. |

- **One waiting event per entry.** For each `on` entry and item, at most one
  event waits to start a run. This rule applies whether the event waits for a
  holding run, a blocking issue
  ([Starting events](pipeline.md#starting-events)), a hold ([Holds](#holds)) or
  a place under `max-runs` ([Limits](#limits)). When another event matches the
  same entry on the same item, the newer event replaces the waiting event.
- **Runs without an item.** A run without an item holds the `on` entry that
  started it in the same way a run holds its item. For example, if a schedule
  reaches a scheduled time while the entry's previous run is in flight, that
  firing follows the entry's `overlap` setting.

## Session continuation

A worker keeps its context across the runs on an item: its session in a run
continues from the session it last had on that item. For example, the
`implement` worker opens pull request #50 in a run on issue #43. When a review
of #50 starts another run, that run's `implement` session continues from the
session that opened #50, so the agent answers the review knowing why it wrote
the change as it did.

- **Earlier session.** A worker's earlier session on an item is the most
  recently started session of that worker among the earlier runs that held the
  item, whatever the outcomes of those runs. A session that ended before its
  first turn started, such as on a failed clone, does not count. Workers match
  by name ([Workers](pipeline.md#workers)).
- **Continuing.** When a run starts a session for a worker
  ([Workers](pipeline.md#workers)), the session starts with a copy of the
  earlier session's context and continues from where the earlier session ended.
  The copy carries the whole context: the prompts, the agent's messages, and
  the tool calls with their results. The earlier session's record stays as it
  ended.
- **Fresh sessions.** A session starts fresh, with no earlier context, in the
  cases below. Linewright records the reason from the first matching row on the
  session, with `ID` as the earlier session's run.

  | Case | Recorded reason |
  | --- | --- |
  | The run has no item, or the worker has no earlier session on the run's item | None |
  | The earlier session ran on a different harness from the new session ([Harnesses](sessions.md#harnesses)) | "the session of run ID ran on HARNESS", where `HARNESS` is the earlier session's harness |
  | The earlier session last worked more than 14 days before the new session starts | "the session of run ID last worked more than 14 days ago" |
  | The harness cannot continue the earlier session | "the session of run ID could not be continued: ERROR", where `ERROR` is the harness's error |

- **Interrupted earlier sessions.** A session continues an earlier session that
  ended in the middle of a turn, such as in a failed run, from the point where
  that session ended.
- **A session of its own.** A continuing session is a new session in its run's
  record. It may work for the full `session-timeout` ([Limits](#limits)), its
  cost counts only its own turns ([Cost](#cost)), and its transcript contains
  only its own turns ([Transcripts](#transcripts)).

## Clones and branches

A run's agents work inside a repository clone on a dedicated or default branch.

- **Branch.** A run on an issue works on a branch Linewright creates for that
  issue from the default branch, and any later run on the same issue continues
  from that branch. A run on an open pull request works on the pull request's
  branch. Every other run, such as one started by a schedule or a merged pull
  request, works directly on the current default branch and has no branch of its
  own.
- **Branch name.** For an issue, the branch name is `linewright/NUMBER-SLUG`,
  such as `linewright/42-fix-login`, where `NUMBER` is the issue number and
  `SLUG` is derived from the issue's title when Linewright creates the branch:
  1. Convert the title to lowercase.
  2. Replace each sequence of characters other than ASCII letters and digits
     with a single `-`.
  3. Truncate the result to 40 characters.
  4. Strip any leading or trailing `-`.

  If `SLUG` is empty, the branch name is `linewright/NUMBER`. A later run on the
  issue reuses the branch matching the issue's number regardless of the issue's
  current title.
- **Clone.** Each run has at most one clone at a time. Linewright creates the
  clone when the run's first agent stage starts, with the run's branch checked
  out ([Environment](sessions.md#environment)), and every session in the run
  works in that clone.
- **Cleanup on end.** Linewright removes the clone when the run ends as `done`
  or `cancelled`, and also removes any partially created clone. A failed run
  keeps its clone ([Failed runs](#failed-runs)).
- **Orphaned clones.** At startup, Linewright removes every clone belonging to
  neither an in-flight run nor a failed run, such as a clone it was removing
  when `serve` exited ([Stopping](operation.md#stopping)). This cleanup runs
  alongside other work; Linewright logs the orphaned clones when removal starts
  and logs how long removal took when it finishes.

An agent stage runs in four steps:

1. Linewright creates the run's clone if the run does not already have one.
2. In a newly created clone, Linewright runs the maintenance command
   ([Maintenance](#maintenance)).
3. Linewright sends the stage's prompt ([Contract](#contract)) to the session
   for the stage's worker ([Workers](pipeline.md#workers)).
4. The agent finishes the stage with a result, and Linewright applies the
   outputs requested in that result ([Outputs](store.md#outputs)).

- **1a. Clone creation fails.** The stage ends as an infrastructure failure
  ([Ending](#ending)).
- **2a. The maintenance command exits with a non-zero status.** Linewright sends
  the prompt to the agent anyway.

## Maintenance

The maintenance command runs in every newly created clone to prepare it for the
agent, such as installing dependencies needed on the clone's branch.

- **Command.** The `maintenance` setting defines the command
  ([Configuration](operation.md#configuration)). Linewright runs it with `bash`
  in the root of the clone, with empty standard input and the environment
  variables of the session about to work in the clone
  ([Environment variables](sessions.md#environment-variables)). When
  `maintenance` is empty, nothing runs.
- **Timing.** The command runs once immediately after Linewright creates the
  clone, on the clone's checked-out branch.
- **Background processes.** Linewright terminates the processes the maintenance
  command leaves running once the run finishes with the clone
  ([Isolation](sessions.md#isolation)).
- **Output.** Linewright records the command's output with the transcript of the
  stage session for which the clone was created ([Transcripts](#transcripts)).

## Performance

Linewright copies the environment and removes clones within a bounded margin of
the fastest known way on the host's filesystem.

- **Fastest known way.** The fastest known way is the fastest method that works
  on the host's filesystem among those documented by the host operating system
  or used by other software.
- **Margin.** Copying the environment ([Environment](sessions.md#environment))
  or removing a clone takes at most 1.2 times as long as the fastest known way.

## Contract

Each agent stage gets its prompt and result schema from the pipeline
([Stages](pipeline.md#stages)). Linewright fills in the prompt's placeholders,
tells the session the required shape of the result, and reads the result when
the turn ends. The prompt itself tells the agent what work to do.

- **Placeholders.** A prompt may use the three placeholders below, which
  Linewright replaces with their values before sending the prompt. Any other
  placeholder makes the prompt invalid
  ([Linewright's files](repository.md#linewrights-files)).

  | Placeholder | Value |
  | ----------- | ----- |
  | `{{facts}}` | [`prompts/parts/facts.md`](prompts/parts/facts.md), filled in |
  | `{{item}}`  | the items held by the run (its issue, its pull request or both), as JSON ([Items](store.md#items)) |
  | `{{event}}` | the event that started the run, as JSON ([Events](store.md#events)) |

- **JSON formatting.** [Store](store.md) defines the shape of each JSON value.
  Linewright formats each JSON value with a two-space indent and writes object
  keys in the order listed by the schema. It inserts no surrounding markup such
  as code fences; the prompt template provides whatever surrounds the value.
- **Fresh reads.** Linewright reads placeholder values when sending each prompt,
  so later stages in the same run see the item as it stands at that time.
- **Built-in prompts.** The files under `prompts/` contain the messages
  Linewright sends to a session in its own words; they belong to Linewright and
  are not copied into repositories. Linewright sends the files below to run
  sessions (along with any harness prompt under
  [Harnesses](sessions.md#harnesses), and the files in
  [Scoring](benchmarks.md#scoring) to scorers), filling in each placeholder as
  listed.

  | File | Sent when | Placeholders |
  | --- | --- | --- |
  | [`prompts/parts/facts.md`](prompts/parts/facts.md) | substituted for `{{facts}}` | `{{repo}}`: the repository, as `OWNER/NAME`. `{{default_branch}}`: the repository's default branch. `{{attachments}}`: `attachments.md`, filled in |
  | [`prompts/parts/attachments.md`](prompts/parts/attachments.md) | included in `facts.md` | `{{directory}}`: the session's attachments directory. `{{kinds}}`: the supported attachment extensions ([Attachments](#attachments)). `{{videos}}`: the video extensions. Both lists follow the order in [Attachments](#attachments), with each extension in backticks and joined by ", " |
  | [`prompts/parts/result.md`](prompts/parts/result.md) | appended after each stage's prompt | `{{schema}}`: the result schema against which Linewright validates the result ([Results](pipeline.md#results)), as a single JSON Schema with its `$ref`s left intact |
  | [`prompts/follow-ups/result-error.md`](prompts/follow-ups/result-error.md) | sent with a rejected result returned to the session | `{{error}}`: every failure reason for the result, joined by "; " |
  | [`prompts/follow-ups/usage-limit-reset.md`](prompts/follow-ups/usage-limit-reset.md) | sent to a session continuing after a usage limit ([Usage limit](#usage-limit)) | |
  | [`prompts/parts/no-json-object.md`](prompts/parts/no-json-object.md) | error reason when the result is not a standalone JSON object | |
  | [`prompts/parts/no-outcome.md`](prompts/parts/no-outcome.md) | error reason when the result has no `outcome` | `{{outcomes}}`: the outcomes allowed by the schema, formatted as a list ([Pipeline errors](pipeline.md#pipeline-errors)) |
  | [`prompts/parts/unknown-outcome.md`](prompts/parts/unknown-outcome.md) | error reason when the result's `outcome` is not allowed by the schema | `{{outcome}}`: the `outcome`. `{{outcomes}}`: as in `no-outcome.md` |
  | [`prompts/parts/too-many-outputs.md`](prompts/parts/too-many-outputs.md) | error reason when the result requests more outputs of one type than its `max` allows, except `assign_to_user` and `add_reviewer` | `{{output}}`: the output's `type`. `{{count}}`: how many of that output the result requests. `{{max}}`: the output's `max` |
  | [`prompts/parts/too-many-accounts.md`](prompts/parts/too-many-accounts.md) | error reason when `assign_to_user` or `add_reviewer` specifies more accounts and teams than its `max` allows ([Outputs](store.md#outputs)) | `{{output}}`: the output's `type`. `{{count}}`: how many accounts and teams the result specifies with that output. `{{max}}`: the output's `max` |
  | [`prompts/parts/duplicate-id.md`](prompts/parts/duplicate-id.md) | error reason when two outputs share the same `output_id` or `temporary_id` | `{{key}}`: `output_id` or `temporary_id`. `{{id}}`: the duplicate value |
  | [`prompts/parts/unknown-id.md`](prompts/parts/unknown-id.md) | error reason when an output references a `temporary_id` not defined by any `create_issue` in the result | `{{id}}`: that `temporary_id` |
  | [`prompts/parts/unknown-dependency.md`](prompts/parts/unknown-dependency.md) | error reason when `depends-on` references an `output_id` not defined on any output in the result | `{{id}}`: that `output_id` |
  | [`prompts/parts/dependency-cycle.md`](prompts/parts/dependency-cycle.md) | error reason when outputs form a dependency cycle ([Applying outputs](store.md#applying-outputs)), reported once per cyclic group | `{{cycle}}`: the outputs of one cycle in the group, each as `outputs[N]` in backticks (`0`-indexed by position in the output list), joined by " → ". Each output depends on the next or runs in the same step with it. The cycle starts at its earliest output in the list and repeats that output at the end; a review without a list position is omitted. Linewright picks the shortest cycle containing the group's earliest output in the list, breaking ties at the first differing position in favor of the output that appears earlier in the list |
  | [`prompts/parts/unknown-type.md`](prompts/parts/unknown-type.md), [`prompts/parts/no-types.md`](prompts/parts/no-types.md) | error reason when `issue_type` is not one of the repository's issue types: the first file when the repository defines issue types, the second when it defines none | `{{type}}`: the `issue_type`. `{{types}}`: the repository's issue types, each in backticks, joined by ", " |
  | [`prompts/parts/unknown-review-comment.md`](prompts/parts/unknown-review-comment.md) | error reason when `comment_id` matches no review comment on the pull request | `{{id}}`: the `comment_id` |
  | [`prompts/parts/unknown-thread.md`](prompts/parts/unknown-thread.md) | error reason when `thread_id` matches no thread on the output's pull request | `{{thread}}`: the `thread_id` |
  | [`prompts/parts/unknown-thread-any.md`](prompts/parts/unknown-thread-any.md) | error reason when the output's `target` is `"*"` and `thread_id` matches no thread on any pull request in the repository | `{{thread}}`: the `thread_id` |
  | [`prompts/parts/status-closes.md`](prompts/parts/status-closes.md), [`prompts/parts/status-reopens.md`](prompts/parts/status-reopens.md) | error reason when `set_issue_status` would close an open issue without `allow-close` or reopen a closed issue without `allow-reopen` ([Outputs](store.md#outputs)) | `{{status}}`: the `status`. `{{number}}`: the issue's number |
  | [`prompts/parts/held-credential.md`](prompts/parts/held-credential.md) | error reason when commits to push contain a secret ([Secrets](operation.md#secrets)) | `{{commit}}`: the commit adding the secret. `{{variable}}`: the variable containing that secret. `{{file}}`: the file containing the secret |
  | [`prompts/parts/pushed-secret.md`](prompts/parts/pushed-secret.md) | error reason when GitHub rejects a push because of a secret | `{{secrets}}`: each secret GitHub found, formatted with `pushed-secret-found.md` and joined by "; " |
  | [`prompts/parts/pushed-secret-found.md`](prompts/parts/pushed-secret-found.md) | included in `pushed-secret.md` | `{{kind}}`: the secret type as named by GitHub. `{{commit}}`: the commit. `{{path}}`: the file |
  | [`prompts/parts/pushed-over.md`](prompts/parts/pushed-over.md) | error reason when the store rejects a push that would overwrite commits pushed by someone else ([Outputs](store.md#outputs)) | `{{commits}}`: those commits, each as its commit ID in backticks, joined by ", " |
  | [`prompts/parts/attachment-invalid-url.md`](prompts/parts/attachment-invalid-url.md) | error reason when an attachment reference is not a valid URL string or includes a host, query or fragment ([Attachments](#attachments)) | `{{file}}`: the reference as written in the result |
  | [`prompts/parts/attachment-outside.md`](prompts/parts/attachment-outside.md) | error reason when the attachment path lies outside the attachments directory | `{{file}}`: the path |
  | [`prompts/parts/attachment-not-a-file.md`](prompts/parts/attachment-not-a-file.md) | error reason when the path is inside the attachments directory but is not a regular file there | `{{file}}`: the path |
  | [`prompts/parts/attachment-kind.md`](prompts/parts/attachment-kind.md) | error reason when the file does not have a supported attachment extension | `{{file}}`: the path. `{{kinds}}`: as in `attachments.md` |
  | [`prompts/parts/attachment-refused.md`](prompts/parts/attachment-refused.md) | error reason when GitHub rejects the file | `{{file}}`: the path. `{{reason}}`: GitHub's rejection reason |
  | [`prompts/parts/attachment-secret.md`](prompts/parts/attachment-secret.md) | error reason when the attachment file contains a secret | `{{file}}`: the path. `{{variable}}`: the variable containing that secret |

- **No extra context.** Linewright puts nothing else into the prompt. The agent
  reads any additional context it needs from the store itself, such as other
  issues, pull request diffs or a check's full log
  ([Session capabilities](sessions.md#session-capabilities)).
- **Result schema.** Linewright appends each stage's result schema after the
  stage's prompt using [`prompts/parts/result.md`](prompts/parts/result.md).
- **Background work.** A turn ends only after all background work started by the
  agent during that turn has stopped running.
- **Result format.** The agent ends the stage with the final message of its
  turn, which must be a standalone JSON object.
- **Pre-write checks.** Linewright validates the result against the schema and
  runs every pre-write output check before applying any outputs. For example, it
  verifies `max` limits, checks that each replied-to review comment exists, and
  scans commits to push for secrets ([Secrets](operation.md#secrets)).
- **Rejected results.** Linewright returns a result to the session with the
  failure reasons whenever validation fails, or whenever the store rejects an
  output for a reason the session can fix (such as a push rejected by GitHub for
  containing a secret). When the result violates the result schema, each
  validator message is a reason. Once the agent replies with a corrected result,
  Linewright applies its outputs
  ([Applying outputs](store.md#applying-outputs)). Linewright returns a result
  at most `result-retries` times per stage; after that, the run fails
  ([Ending](#ending)).
- **Uncreated issues in reasons.** An issue requested in the result has no issue
  number yet while Linewright validates the result. Any failure reason that
  would mention its number uses its `temporary_id` verbatim instead, such as
  "the issue #lw_abc12".
- **Schema failure reasons.** When a result fails schema validation, Linewright
  uses the reasons from the first matching row:

  | Condition | Reasons |
  | --- | --- |
  | `outcome` is not allowed by the schema | [`prompts/parts/unknown-outcome.md`](prompts/parts/unknown-outcome.md) |
  | `outcome` is missing | [`prompts/parts/no-outcome.md`](prompts/parts/no-outcome.md) |
  | Schema violation at a specific path in the result | "`POINTER`: MESSAGE" for each validator message, where `POINTER` is the JSON Pointer to that path |
  | Schema violation on the result as a whole | each validator message verbatim |

## Attachments

Markdown posted to GitHub from a session's result displays the attachments it
references.

- **Directory.** Each session gets its own attachments directory outside its
  clone.
- **Supported types.** Linewright attaches images and videos, identified by file
  extension in any letter case: `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`,
  `.svg`, `.mp4`, `.mov` and `.webm`.
- **References.** A reference is a Markdown image or link destination, or an
  HTML `img` `src`. It refers to an attachment when it is a `file` URL (with the
  `file` scheme in any letter case) or an absolute path starting with a single
  `/`. Linewright leaves all other references, and any mentions outside
  references, unchanged.
- **Parsing references.** Linewright parses each attachment reference with the
  [URL Standard](https://url.spec.whatwg.org/#concept-url-parser) parser against
  base URL `file:///`, using the percent-decoded URL path as the attachment
  path. It parses Markdown destinations according to CommonMark, so a space
  inside an angle-bracketed destination becomes a space in the path.
- **Validation.** Linewright returns the result to the session
  ([Contract](#contract)) if an attachment reference fails any of these checks:
  - An HTML `src` must be a
    [valid URL string](https://url.spec.whatwg.org/#valid-url-string), such as a
    string with no unencoded spaces.
  - The URL must have no host, query or fragment (`localhost` parses as no
    host).
  - The path must resolve to a regular file inside the session's attachments
    directory with a supported extension; missing files and symlinks are not
    regular files.
  - GitHub must accept the file (it may reject a file for reasons such as size).
- **Uploading and rewriting.** Linewright uploads each referenced attachment to
  GitHub once, regardless of how many times the posted Markdown references it,
  and replaces each attachment reference with its GitHub URL. Where the Markdown
  embeds a video alone in a paragraph, Linewright replaces the embed with the
  video's bare URL; where it embeds a video anywhere else, Linewright replaces
  the embed with a link to the video.
- **Upload order.** When applying a result, Linewright uploads all of its
  attachments before performing any other write, including pushing commits.
- **Unused uploads.** If Linewright uploads an attachment for a result and then
  does not post that result, it leaves the uploaded attachment unused.

## Limits

Three limits bound what runs cost: how many runs can work concurrently, how
long a session may work, and how much runs may cost in a day.

- **Concurrency.** At most `max-runs` runs work at the same time. While
  `max-runs` runs are working, Linewright queues any run ready to start or to
  continue after a resume until one of the working runs ends.
- **Session timeout.** A session may work for at most `session-timeout` across
  all stages that use it. Only active working time counts; idle time between two
  stages does not. Because the timeout bounds run cost and stops stalled
  sessions, Linewright does not retry a run when a session hits the timeout;
  the run fails and reports the timeout ([Ending](#ending)).
- **Daily cost.** When `max-daily-cost` is set, Linewright starts no run once
  the day's cost has reached `max-daily-cost` ([Holds](#holds)). A day runs
  from 00:00 UTC to the next 00:00 UTC.
- **Day's cost.** The day's cost is the sum of the dollar costs ([Cost](#cost))
  of every turn that ended during the day in a session of a run. A turn without
  a dollar cost counts as zero. Sessions of trials and scorers
  ([Benchmarks](benchmarks.md)) do not count.
- **Raising the limit.** An operator ends the hold before the next day by
  restarting `serve` with `max-daily-cost` unset or above the day's cost.

## Cost

A session's cost comprises how long it worked, the tokens it used per model, and
the estimated dollar cost of those tokens. A run's cost is the sum of its
sessions' costs.

- **Time.** A session's duration is the working time counted toward
  `session-timeout` ([Limits](#limits)).
- **Tokens.** Linewright counts four non-overlapping token categories: input
  (uncached), output (including reasoning or thinking tokens), cache-write and
  cache-read. When a harness reports token usage without a category that does
  not apply to that harness (such as cache-write), Linewright records that
  category as zero.
- **Money.** Token cost is the US dollar estimate reported by the harness. When
  a harness omits dollar cost, Linewright estimates it from the session's
  reported per-model token counts using a compiled-in pricing catalog. The
  operator may pay a different amount, such as under a subscription.
- **Stages.** An agent stage's cost is the cost of the turns that worked on that
  stage in its session: the turn started by the stage's prompt plus each turn
  started by a rejected result ([Contract](#contract)).
- **Groups.** A group's cost is the sum of the costs of every agent stage the
  run ran inside that group, at any depth ([Groups](pipeline.md#groups)). If the
  run ran no agent stages in the group, the group's time, tokens and money are
  zero.
- **Follow-ups and sub-agents.** A session's cost includes its follow-ups and
  sub-agents, counting each model request once.
- **Run totals.** For each run, Linewright sums tokens and token cost per model
  and across all models. A run that started no sessions used zero tokens.
- **Missing figures.** Any figure neither the harness nor the pricing catalog
  provides is absent rather than zero. This happens, for example, when a session
  crashes, when a model is not in the pricing catalog, or when a composite model
  does not break down tokens by underlying model. A sum containing an absent
  term is itself absent, while unaffected sums remain intact. Because a session
  without usage figures could have used any model, it makes every token and cost
  total for the run absent.

## Ending

A run remains in flight until it ends in one of three ways: no stage follows,
the run fails, or Linewright cancels it. Every run, whether ended or in flight,
has an outcome with a corresponding JSON value.

| Outcome   | In JSON     | Meaning                                                                           | Shows as ([Status](design_system.md#status)) |
| --------- | ----------- | --------------------------------------------------------------------------------- | -------------------------------------------- |
| done      | `done`      | The run reached its end with no stage following.                                  | done                                         |
| failed    | `failed`    | The run could not continue; a person can resume it ([Failed runs](#failed-runs)). | failed                                       |
| cancelled | `cancelled` | The run was stopped before finishing.                                             | cancelled                                    |
| working   | `working`   | The run is in flight.                                                             | in flight                                    |

Runs transition between outcomes as follows:

| Outcome | Event | Next | Effect |
| --- | --- | --- | --- |
| none | an event starts the run | working | starts the run ([Run lifecycle](#run-lifecycle)) |
| working | a stage ends, and an agent stage follows | working | |
| working | a stage ends, and no stage follows | done | removes the clone ([Clones and branches](#clones-and-branches)) |
| working | the run cannot continue | failed | records the reason and notifies on any item ("Run failure" below) |
| working | a person stops the run ([Stopping a run](repository.md#stopping-a-run)) | cancelled | finishes in-progress outputs and removes the clone ("Cancellation" below; [Clones and branches](#clones-and-branches)) |
| failed | a person resumes the run | working | resumes from the failed stage ([Failed runs](#failed-runs)) |
| failed | a person discards the run, or its item closes after the run started | failed | follows the discard rules ([Failed runs](#failed-runs)) |

- **Run failure.** A run fails when any of the following occurs:
  - A session cannot start or ends unexpectedly.
  - A loop runs out of rounds.
  - An output fails.
  - An output requires a pull request that the run lacks.
  - A required GitHub read fails.

  Linewright records the failure reason on the run. If the run has an item,
  Linewright also comments on the item and adds the `ready-for-human` label. It
  formats the reason using the first matching row:

  | Cause | Reason |
  | --- | --- |
  | a session reached `session-timeout` | "it timed out after DURATION", where `DURATION` is `session-timeout`, such as "30m" |
  | a session's result remained invalid after `result-retries` retries ([Contract](#contract)) | "its result was not accepted: WHY", where `WHY` joins the failure reasons of the session's final result with "; " |
  | a session's harness program is not on `serve`'s `PATH` ([Harnesses](sessions.md#harnesses)) | "the harness HARNESS is not installed: PROGRAM is not on `PATH`", where `HARNESS` is the harness name and `PROGRAM` is the harness's program |
  | a session failed on its infrastructure, and failed again on retry ("Retries" below) | "it failed on its infrastructure: ERROR", where `ERROR` is the error reported by the failing component, such as the harness API |
  | a required GitHub read failed, and failed again on retry ("GitHub failures" below) | "the request to GitHub failed: ERROR", where `ERROR` is GitHub's error message |
  | the harness ended a session with an error | "the harness ended it with `KIND`", where `KIND` is the harness's error name, such as `error_max_turns` |
  | the harness stopped without a result, such as on a crash | "the harness stopped without a result" |
  | a loop ran out of rounds | "the loop `NAME` did not end in ROUNDS rounds" |
  | an output needed a pull request, and the run has none | "`NAME` needs a pull request, and the run has none", where `NAME` is the output's `type` |
  | outputs failed, including on retry when retried ("Retries" below) | "outputs failed: LIST", where `LIST` joins each failed output as "`TYPE`: ERROR" with "; ". `ERROR` is the store's error message, the guidance text under "Retries" below for a non-retryable failure, or "`ID` did not succeed" for an output depending on failed output `ID` |
  | a push was rejected over a secret when no stage's result applies | "a push was refused over a secret where no stage's result is applied" |

- **Failure comment.** On a failed run's item, Linewright posts "The run
  failed: REASON." When the run failed on a timeout, the comment continues with
  " The work may need cutting smaller, or `session-timeout` may need to be
  longer." When a session ends unexpectedly with a non-empty log, the comment
  appends a blank line, "The end of the session's log:", another blank line,
  and the last 40 lines of the log inside a code fence. If the session ended
  while the maintenance command was running, that heading is "The end of the
  maintenance command's output:" instead, followed by the last 40 lines of the
  command's output.
- **Retries.** Linewright retries a failure once, and only when a retry could
  succeed, such as on an infrastructure failure. Unlike an infrastructure
  failure, a missing harness program is not retried. For the non-retryable store
  failures below, the comment explains how a maintainer can fix them:

  | Non-retryable failure | Guidance text |
  | --- | --- |
  | push rejected by GitHub because Linewright's token lacks a permission | "GitHub refused the push for a missing permission: REASON; grant Linewright's token that permission, then resume the run", where `REASON` is GitHub's message identifying the permission. This text serves as `ERROR` for the push output |
  | attachment upload rejected by GitHub due to Linewright's token | "GitHub refused Linewright's token the upload of the attachment `NAME` (REASON). Linewright's token needs write access to the repository, in a classic or fine-grained personal access token, to attach files to what it posts", where `REASON` is GitHub's rejection message |

- **GitHub failures.** A request can fail because of GitHub rather than the
  request itself—when GitHub does not respond, returns a server error, or
  refuses the request because of GitHub's rate limit. Every such error counts as
  an infrastructure failure:
  - **Required run reads** (such as reading the item for a prompt): Linewright
    retries the read once; if the second read also fails, the run fails.
  - **Polls:** Linewright polls again after `poll-interval`, and no run fails.
  - **Linewright's own comments and labels:** When Linewright cannot post one
    of its own comments
    ([Linewright's own comments](repository.md#comments)) or add
    `ready-for-human`, Linewright retries the write once and then leaves the
    item unchanged. A failed run remains failed either way, and [Run](#run)
    still displays the reason.
- **GitHub's rate limit.** When a response shows that Linewright's account has
  reached GitHub's rate limit, Linewright sends no further requests to GitHub
  until the limit lifts. Requests that Linewright needs in the meantime wait
  until then. A response shows that the account has reached GitHub's rate
  limit in any of these cases:
  - the response has status 429;
  - the response has status 403 and either a `retry-after` header or a message
    containing "rate limit";
  - the response has the header `x-ratelimit-remaining: 0`, whatever the
    response's status;
  - a GraphQL response contains an error of type `RATE_LIMIT` or
    `RATE_LIMITED`.

  The first matching row decides when the limit lifts:

  | Response | The limit lifts |
  | --- | --- |
  | Has a `retry-after` header | After that many seconds |
  | Has `x-ratelimit-remaining: 0` and an `x-ratelimit-reset` header | At the time in `x-ratelimit-reset`, or immediately if that time has passed |
  | Any other response | After one minute |
- **Cancellation.** When a person stops a run
  ([Stopping a run](repository.md#stopping-a-run)) while Linewright is applying
  a result's outputs, Linewright finishes applying the remaining outputs of
  that result before ending the run.
- **Restarts.** Restarting `serve` ends no runs. A working run restarts its
  current stage in its existing clone: if an earlier stage in the run already
  used the session for that stage's worker, the restarted stage continues in
  that session. Otherwise, the restarted stage starts a new session as the
  interrupted session started ([Session continuation](#session-continuation)),
  while keeping the interrupted session in the run's record. If Linewright
  stopped partway through applying a result's outputs, it applies the remaining
  outputs without applying any output twice.
- **Persisted records.** Linewright retains every run across restarts, except
  runs removed during a release upgrade ([Upgrades](architecture.md#upgrades)).
  For each run, it keeps the outcome, each stage the run went through with its
  stage outcome, and everything the outputs wrote to the store (such as issues
  filed).
  For each session, it keeps the transcript, the attachments directory, the cost
  ([Cost](#cost)), the model and effort (as reported by the harness, or else
  from settings), the layer each setting came from (the worker, the
  repository, the operator or Linewright's default), and either the run whose
  session it continues or the reason it started fresh
  ([Session continuation](#session-continuation)). Effort is absent when the
  model has no effort setting.

## Failed runs

A failed run is not lost: Linewright preserves its work so a person can either
resume the same run from where it failed or discard it.

- **Preserved work.** Linewright keeps the run's clone, including unpushed work,
  along with its sessions and the record of its completed stages.
- **Resuming.** A person resumes a failed run with "Resume" on [Run](#run) or
  `lw resume ID`. Resuming continues the same run under the same run ID,
  restarting at the stage where it failed without repeating earlier stages.
- **Restarted stage.** An agent stage continues in the run's clone and in the
  session for that stage's worker, receiving the full `session-timeout` again. A
  loop resets its round count, counting
  the round in which the run failed as the first round. If the run failed while
  applying outputs, the stage's agent does not run again; Linewright retries
  only the failed outputs and any outputs that depended on them.
- **Queued or held resumes.** When a hold or `max-runs` prevents a resumed run
  from continuing immediately ([Holds](#holds), [Limits](#limits)), the run
  remains `failed` until it can proceed, including across restarts. For example,
  a run resumed during a drain continues after `serve` restarts. Resuming a run
  that is already waiting to proceed has no effect.
- **Starting a separate run instead.** An event can still start a new run on the
  item ([Starting events](pipeline.md#starting-events)), working in a fresh
  clone from the pushed branch. While that run
  holds the item, nobody can resume the failed run.
- **Discarding.** A person discards a failed run with "Discard" on [Run](#run)
  or `lw discard ID`. Linewright removes the run's clone; the run remains
  `failed` and cannot be resumed.
- **Closed items.** If a failed run's item closes after the run started,
  Linewright discards the run unless an output of that run closed the item. For
  example, if a run merges its pull request—closing its issue—and then fails at
  a later stage, a person can still resume it.
- **Refusals.** Linewright rejects a resume or discard request with the first
  matching message below:

  | Rejection reason | Message |
  | --- | --- |
  | run does not exist | "No such run ID." |
  | run is not failed | "Run ID is not failed." |
  | run was already discarded | "Run ID was discarded." |
  | resuming while another run holds the item | "Run OTHER holds #N.", where `OTHER` is the holding run's ID and `#N` is the item |
  | `serve` is shutting down | "`serve` took no request: it is exiting" |

## Holds

A hold temporarily prevents runs from starting or continuing. While a hold is in
force, no affected run starts or continues after a resume; those runs proceed
once the hold ends.

| Hold | In force when | Applies to | Ends when |
| --- | --- | --- | --- |
| a drain | `serve` is draining or stopping ([Stopping](operation.md#stopping)) | every run | `serve` restarts |
| a harness's usage limit | a session on that harness is waiting for its usage limit ([Usage limit](#usage-limit)) | runs whose next step runs a session on that harness | no session on that harness is waiting for its usage limit |
| the daily cost limit | the day's cost has reached `max-daily-cost` ([Limits](#limits)) | runs about to start | the next day begins |
| the environment | a setup command is configured and no environment exists ([Building](sessions.md#building)) | every run | the environment is built |
| the files | the repository has never had valid `.linewright/` files ([Linewright's files](repository.md#linewrights-files)) | runs about to start | the default branch has valid `.linewright/` files |

- **Next step.** When a resumed run failed while applying outputs, its next step
  retries those outputs ([Failed runs](#failed-runs)) and runs no session.
  Otherwise, a starting or resumed run's next step is the agent stage it enters
  or restarts next.
- **Rank.** Holds rank in the table's top-to-bottom order, with active
  usage-limit holds ranked alphabetically by harness name. When multiple holds
  are in force, a single-hold summary line displays only the highest-ranked
  active hold affecting the item, whereas a list displays every active hold in
  rank order.

## Usage limit

A session reaches its harness's usage limit when the harness rejects a request
because of the usage limit. The session then waits for that limit to lift
([Holds](#holds)).
If the harness can check whether the limit has lifted, the session continues
once the harness reports it lifted; otherwise, it continues at the reset time
stated by the harness.

- **Waiting in place.** Reaching the usage limit does not fail the session; it
  waits inside its turn and continues once the limit lifts.
- **Session timeout.** Time spent waiting for the usage limit does not count
  toward `session-timeout` ([Limits](#limits)).
- **Reset time.** Linewright displays the latest reset time stated by the
  harness. If the limit has not lifted when that time arrives, the harness may
  state a later reset time.
- **Turns ended by the harness.** If the harness ends a turn because of the
  usage limit and states a reset time, the session waits in its clone until that
  time, then resumes as the same session with
  [`prompts/follow-ups/usage-limit-reset.md`](prompts/follow-ups/usage-limit-reset.md).
- **Past reset time.** When the stated reset time has already passed, the
  session waits briefly before continuing.
- **Missing reset time.** A session waiting inside its turn with no reset time
  waits as long as the harness waits, and Linewright shows no reset time for it.
  If the harness ends a turn for the usage limit without stating a reset time,
  the turn fails as an infrastructure failure.
- **Restarts.** On restart, Linewright clears all active usage limits.

## Transcripts

- **Views.** [Run](#run) and [`lw logs`](#lw-logs) each lay out transcripts for
  their own medium and may include details beyond the shared rules below.
- **Sessions and turns.** A run's transcripts appear in the order its sessions
  started. Where the rules below leave
  formatting open, a transcript follows the agent's own rendering. Every turn
  after the first begins with the prompt or follow-up that started it.
- **Entries.** Agent messages appear in full. Each tool call appears on a single
  line containing the tool name (as reported by the agent), the call's argument
  and the call's account. Sub-agent work appears indented under the call that
  started the sub-agent.
- **Call arguments.** Each harness maps its tools to the tool kinds below. A
  call's argument is the value listed for its kind, or the first text input for
  any other tool (empty if none exists). When the argument is a path inside the
  session's clone, it omits the clone's root path.

  | Tool kind | Argument |
  | --- | --- |
  | Shell command | the command |
  | File read, write or edit | the file or notebook path |
  | File or content search | the search pattern or query |
  | Sub-agent | the sub-agent's description or role |
  | Skill load | the skill name |
  | Web fetch | the URL |
  | Web or tool search | the query |

- **Single-line truncation.** A call argument, maintenance command, or
  result-quoting account appears on one line: the first line of text truncated
  to 80 characters, ending with "…" whenever any text was omitted.
- **Call accounts.** For a call that returned without error, its account comes
  from the first matching row below, where `N` is a count and "line" and "tool
  use" take "s" for any `N` other than `1`:

  | Call | Account |
  | --- | --- |
  | Shell command interrupted by the agent | "interrupted" |
  | Shell command moved to the background | "moved to the background" |
  | any other shell command | "exit 0, N lines", or "exit 0, no output" |
  | File read | "N lines" (the line count read) |
  | File write | "wrote N lines" |
  | File or notebook edit | "edited" |
  | Skill load | "loaded" |
  | Sub-agent call whose sub-agent finished | "done, N tool uses" (counting the sub-agent's tool calls) |
  | Sub-agent call whose sub-agent continued in the background | "started in the background" |
  | any other call | the result on one line, or "done" when empty |

- **Failed calls.** For a call that returned an error, the account is
  "exit CODE" for a shell command exiting with `CODE`, and "failed: " followed
  by the single-line error for any other call.
- **Background completion.** Once a backgrounded call finishes, its account is
  "END in the background", where `END` is how the call ended as reported by
  the agent, such as "completed".
- **Thinking.** When the agent thought before its next step, a "thought" entry
  records how long it thought, measured from the preceding event—such as the
  prompt, a returning tool call, or the call that started a sub-agent before its
  first thought—until thinking ended.
- **Turn duration.** Each turn ends with a "worked for" entry showing the
  elapsed time from the turn's prompt to its final entry.
- **Interrupted turns.** If a turn ends before a "thought" entry finishes—for
  example, when the session ends or the harness stops the turn at the usage
  limit—the "thought" entry shows its duration up to that point and
  `interrupted`. A "worked for" entry whose session ends first shows the same.
- **Usage-limit waits.** Each completed wait for the usage limit appears as an
  entry showing how long the wait lasted ([Usage limit](#usage-limit)). It
  precedes the step that waited (such as a "thought" entry), or precedes the
  follow-up after a turn ended by the harness. All other session, turn and entry
  durations exclude usage-limit waits, whereas timestamps recording when an
  event occurred include them.
- **Unknown durations.** When Linewright does not know how long an entry
  took—for example, when the agent's record lacks timestamps or a restart ends a
  usage-limit wait—the entry omits its duration. A usage-limit wait ended by a
  restart does not show `interrupted`.
- **Session start.** A session's transcript begins with a session start entry
  in two cases: when the session continues an earlier session, and when the
  session starts fresh for a recorded reason
  ([Session continuation](#session-continuation)). The entry states the
  continued session's run or the recorded reason.
- **Clone creation.** Creating a clone for a stage
  ([Clones and branches](#clones-and-branches)) adds an entry to that stage
  session's transcript showing how long creation took, followed by the error if
  creation failed.
- **Maintenance.** Running the maintenance command ([Maintenance](#maintenance))
  adds an entry showing the command, its exit status and how long it ran,
  followed by its output. The output renders like a full tool-call result and
  always appears when the command fails; empty output shows nothing.
- **Runnable entries.** Tool calls, clone creation and the maintenance command
  are runnable entries. Each shows `running` in place of its account until it
  ends, or `interrupted` if its session ends first.
- **Full view.** A transcript shown in full includes every recorded detail: the
  agent's thinking, full tool inputs and results, prompts and follow-ups.
- **Followed transcripts.** A followed transcript emits each entry as it occurs.
  A runnable entry appears as soon as it starts and updates immediately with its
  account when it ends—either when the call returns or when a backgrounded call
  finishes.

## `lw runs`

`runs` lists every run from newest to oldest, including runs that started no
sessions. For each run, it shows the run ID, item, stage, start time, duration
and outcome.

- **Line format.** Each run appears on one line as "ID: OUTCOME — WHERE,
  started TIME, ran DURATION", such as "1234: done — #12 implement, started
  2026-10-14 12:00:00 UTC, ran 12m". `WHERE` is the run's item formatted as
  "#N" (or "no item"), followed by a space and the run's stage
  ([Run lifecycle](#run-lifecycle)); for a run that reached no stage, `WHERE` is
  the item alone. On a terminal, `OUTCOME` is red for a failed run and bold for
  a working run.
- **Single-item view.** `runs N` lists every run that held `#N` and adds a line
  under each run for every session in that run: " WORKER: model MODEL, effort
  EFFORT" (omitting ", effort EFFORT" when the model has no effort setting).
  `--json` also includes the stages each run went through with their outcomes
  and the layer each setting came from ([Ending](#ending)), nesting stages
  inside their enclosing group.
- **Filtering.** `--stage`, `--since` and `--limit` narrow the list: `--stage`
  keeps runs that went through that stage, and `--since` keeps runs started at
  or after a timestamp or relative duration ago. The `--stage` help text reads
  "Only the runs that went through this stage."
- **Truncated lists.** When `--limit` truncates the list, it ends with "left
  out: N earlier runs; show them with --limit K" (using "1 earlier run" when
  `N` is `1`), where `N` is the number of omitted runs and `K` is the total run
  count including omitted runs. In `explain`, the trailing line reads "left
  out: N earlier runs; show them with lw runs N", substituting the item's
  number for the final `N`.
- **Outcome.** Each run displays the outcome names in [Ending](#ending), and
  their JSON names under `--json`.
- **Duration.** Duration is the elapsed time from the run's start to its end,
  or the elapsed time so far for an in-flight run.
- **Run ID.** Linewright assigns each run a permanent, unique numeric ID when it
  starts, such as `1234`. Any command rejects a non-run-ID value `X` with
  `"X" is not a run ID`.

## `lw logs`

`logs N` shows the transcript of the run working on `#N`, or if none is
working, the latest run on `#N` that started a session.

- **Selecting a run.** `--run ID` selects a specific run.
- **Transcript format.** `logs` renders the run's transcripts according to
  [Transcripts](#transcripts), within the limits of append-only text.
  `logs --json` emits Linewright's normalized JSON transcript entry objects
  across all harnesses, omitting "thought" and "worked for" entries because
  Linewright generates them.
- **Timestamps.** Each entry starts with the elapsed time since its session
  started, formatted as `h:mm:ss` (omitting hours under one hour, such as `2:10`
  or `1:02:10`) rather than a duration string so entries align. The timestamp
  records when the entry occurred.
- **`--verbose`.** `--verbose` shows transcripts in full.
- **`--follow`.** `--follow` prints the transcripts so far and continues
  streaming new entries until the run ends. While a turn is running with no
  active runnable entry, `logs --follow` prints no line for the turn.
- **Following in JSON.** `logs --json --follow` emits two JSON objects for each
  runnable entry at the moments defined for followed transcripts
  ([Transcripts](#transcripts)): the first when the entry starts, containing the
  fields known at start, and the second when it ends, containing the complete
  entry.
- **In-progress entries in JSON.** Without `--follow`, `logs --json` emits a
  still-running entry as a single object containing the fields known so far and
  `null` for the remaining fields.
- **Session start entries in JSON.** In `logs --json`, the session start
  entry's object records the ID of the continued session's run, or the reason
  the session started fresh.
- **Clone entries in JSON.** In `logs --json`, the clone object records how long
  clone creation took, plus the error if creation failed.
- **Maintenance entries in JSON.** In `logs --json`, the maintenance command's
  object records the command, exit status, duration and output, including the
  output even when plain-text `logs` omits it.
- **Headers and entry lines.** `logs` begins each run with "Run ID", or "Run
  ID (it started no session)" when the run started no sessions. It begins each
  session with "Session N, started TIME", numbering the run's sessions from
  `1`, and formats each Linewright-written entry as listed below.
- **First prompt.** A session's first prompt appears in `logs` only with
  `--verbose`; every subsequent prompt always appears.

| Entry | Line |
| --- | --- |
| "thought" entry | "Thought for DURATION" |
| "thought" entry cut short | "Thought for DURATION, interrupted" |
| "worked for" entry | "Worked for DURATION" |
| "worked for" entry whose session ended first | "Worked for DURATION, interrupted" |
| usage-limit wait | "Waited DURATION for the usage limit" |
| session start, continuing | "Continued from run ID" |
| session start, fresh for a recorded reason | "Started fresh: REASON" |
| clone creation | "Clone → DURATION" |
| maintenance command | "Maintenance: COMMAND → STATUS, DURATION" |
| stage prompt | "STAGE: LINE" |
| non-stage prompt, such as a scorer's prompt | "Prompt: LINE" |
| follow-up | "Follow-up: LINE" |
| tool call | "TOOL(ARGUMENT) → ACCOUNT" |
| tool call whose sub-agent finished | "TOOL(ARGUMENT) → ACCOUNT, DURATION" |
| non-prompt context given to the agent, with `--verbose` | "Context: TEXT" |
| agent event not covered by another entry, with `--verbose` | "Event: JSON" |
| unrecognized agent output part, with `--verbose` | "Other: JSON" |

- **Line fields.** `DURATION` is how long the entry took, such as "4s". An entry
  with an unknown duration ([Transcripts](#transcripts)) omits `DURATION` along
  with the preceding "for" or comma, producing "Thought", "Thought, interrupted"
  or "Waited for the usage limit". `STAGE` is the stage name with an initial
  capital letter, such as "Implement". `LINE` is the first line of the prompt or
  follow-up. `COMMAND` is the single-line maintenance command
  ([Transcripts](#transcripts)). `STATUS` is how the command ended: "exit CODE",
  "signal SIGNAL", "timed out" or "cancelled". `TOOL`, `ARGUMENT` and `ACCOUNT`
  are the call's tool, argument and account ([Transcripts](#transcripts)). `ID`
  is the ID of the continued session's run, and `REASON` is the recorded reason
  ([Session continuation](#session-continuation)). `TEXT` is the context text
  given to the agent, and `JSON` is the raw agent event or output part.
- **Indented details.** Lines shown beneath an entry are indented. Clone errors
  (red on a terminal) and maintenance command output appear indented beneath
  their entry lines. With `--verbose`, each full call section appears indented
  under the call's line after "Input: ", "Result: ", "Content: " or
  "Details: ", and thinking text appears indented under a "thought" entry
  (or as "Other: JSON" when Linewright does not recognize the thinking
  format).

## `lw resume` and `lw discard`

`resume ID` resumes failed run `ID`, and `discard ID` discards failed run `ID`
([Failed runs](#failed-runs)).

- **Response and exit status.** Each command returns once `serve` accepts the
  request: `resume` prints "Resumed run ID.", and `discard` prints
  "Discarded run ID." Exit statuses follow the monitoring commands
  ([Output](operation.md#output)).
- **Refusals.** When `serve` rejects the request, the command prints the
  matching refusal message from [Failed runs](#failed-runs) and fails. If a
  request fails inside `serve`, the command prints `serve`'s error.
- **Help text.** `lw resume --help` reads "Resume the failed run ID: it goes on
  from where it failed." `lw discard --help` reads "Discard the failed run ID:
  its clone is removed, and it cannot be resumed." The `--json` help text reads
  "Print serve's answer as JSON, as it sent it."

## `lw export`

`export ID DIR` writes run `ID` into `DIR` using the trial output layout, which
contains the run's outcome and each session's record
([Trial output](benchmarks.md#trial-output)).

- **Target directory.** Linewright creates `DIR` if it does not exist and
  rejects any non-empty `DIR`.
- **In-flight runs.** Linewright exports an in-flight run as it stands when the
  command starts.

## Screens

| Screen | Reached from | Purpose |
| --- | --- | --- |
| Runs | navigation ([Shell](shell.md)), and the last row of an item's runs on [Item](board.md#item) | find and filter runs |
| Run | a run row, Benchmark, or "Filed by" or Waiting for on [Item](board.md#item) | inspect a run's stages and transcripts, follow an in-flight run, resume or discard a failed run, and capture a run as a task |
| Add task | "Add task" on [Run](#run) | capture the run into a new or existing benchmark |
| Discard run | "Discard" on [Run](#run) | confirm discarding a failed run |

### Runs

- **Address.** `/runs`.
- **Layout.** A single runs table filling the screen.
- **Runs table.** A [table](components.md#table):
  - Name: "Runs", hidden visually (used as the card's accessible name).
  - Filters: `Item` (`w-16` numeric text `input`), `Stage` (`select`) and
    `Since` (`w-72` text `input` with placeholder `"2h, 2026-10-14 or
    2026-10-14T12:00:00Z"`). They keep runs that held the item, went through the
    selected stage, and started at or after the given time. `Stage` lists every
    stage reached by at least one run, ordered by stage name.
  - Columns: as listed below, with Duration right-aligned and all other columns
    left-aligned.
  - Rows: one row per run, newest first.
  - Row screen: the run's [Run](#run).
  - Invalid stage filter: when the URL specifies a `Stage` value that is not a
    valid stage name, a `px-4 pb-4` paragraph replaces the table inside the card
    and displays the value in double quotes, a space, and the naming error
    ([Pipeline errors](pipeline.md#pipeline-errors)).

| Column   | Content                                                                                     |
| -------- | ------------------------------------------------------------------------------------------- |
| Outcome  | the run's outcome as a [status badge](components.md#status-badge)                           |
| Run      | the run ID                                                                                  |
| Item     | the run's item as an [item name](components.md#item-name), or empty when the run has no item |
| Stage    | the run's stage ([Run lifecycle](#run-lifecycle))                                           |
| Started  | when the run started                                                                        |
| Duration | the run's duration                                                                          |

### Run

- **Address.** `/runs/ID`.
- **Layout.** Stacked from top to bottom: the heading, the failure notice (when
  failed), the stages card, the verbose switch, and the transcripts
  ([Transcripts](#transcripts)).
- **Heading.** A [heading](components.md#heading):
  - Icon: `command-line`.
  - Title: "Run" and the run ID (such as "Run 1234"), followed by
    "(it started no session)" when the run ended without starting a session.
  - State: the [status badge](components.md#status-badge) for the run's outcome
    ([Ending](#ending)).
  - Line: the run's item as an
    [item name in text](components.md#item-name-in-text), or for a run without
    an item, its starting event kind: "schedule" (for `cron_fired`), "workflow
    run", "check suite", "commit status" or "push".
- **Failure notice.** Shown on a failed run as a [notice](components.md#notice)
  with the `failed` status:
  - Text: "Run failed: REASON", where `REASON` is the failure reason
    ([Ending](#ending)).
- **Stages.** A [card](components.md#card) with `pt-4` and accessible name
  "Stages":
  - When the run has reached no stage, the card contains a paragraph with
    `px-4 pb-4` reading "No stages".
  - Otherwise, the card contains a daisyUI `table` inside an `overflow-x-auto`
    wrapper:
    - Columns: as listed below, with Duration right-aligned and all other
      columns left-aligned. Stage cells serve as row headers (`th` in bold).
    - Rows: one row each time the run reached an agent stage or entered a
      group, in order. A stage repeated in a loop gets one row per round. Rows
      for stages inside a group follow that group's row and appear only while
      every enclosing group row is open. Within a row, only buttons and links
      act on click.

  | Column   | Content |
  | -------- | ------- |
  | Stage    | an inline row (`flex items-center`) with one `w-6` `shrink-0` spacer per enclosing group, followed by the chevron slot and the stage's name `gap-1` apart (`flex items-center gap-1`) |
  | Outcome  | the stage's outcome, by its pipeline outcome name |
  | Outputs  | every issue and pull request created by the stage result's outputs, each an [item name](components.md#item-name) stacked vertically `gap-1` apart in creation order, or empty if none were created. For a group, lists those created by stages inside the group during that visit, at any depth |
  | Started  | when the run reached the stage, or entered the group |
  | Duration | how long the run spent at the stage, or has spent so far |

  - **Group rows.** On a group row, the chevron slot contains a daisyUI `btn`
    (`btn-ghost` `btn-xs` `btn-square`) that toggles the row open and closed.
    Its icon is `chevron-right` while closed and `chevron-down` while open, with
    accessible name "Show the stages of NAME" while closed and "Hide the
    stages of NAME" while open, where `NAME` is the group's name. On every
    other row, the chevron slot is an empty `size-6` box. A group row starts
    open when the run is currently at a stage in that visit to the group, or
    failed or was cancelled during that visit, and starts closed otherwise. As
    the run progresses, each group row follows this rule until the reader opens
    or closes it.
  - **Current stage.** For the stage the run is currently at, Outcome is a
    [status text](components.md#status-text) reading "working" with the
    `in flight` status. Every enclosing group row for that active visit displays
    the same Outcome.
  - **Failed stage.** For the last stage of a failed run, Outcome is a
    [status text](components.md#status-text) reading "failed" with the
    `failed` status. Every enclosing group row in which the run failed displays
    the same Outcome.
  - **Cancelled stage.** For the last stage of a cancelled run, Outcome is a
    [status text](components.md#status-text) reading "cancelled" with the
    `cancelled` status. Every enclosing group row in which the run was cancelled
    displays the same Outcome.
- **Resume.** Shown on a resumable failed run ([Failed runs](#failed-runs)) as
  the first of the screen's buttons ([Shell](shell.md)). Clicking it resumes the
  run. A [button](components.md#button):
  - Icon: `play`.
  - Label: "Resume".
- **Action confirmation.** After resuming or discarding, the screen stays open
  and displays a [success message](components.md#success-message) in the shell's
  feedback slot ([Shell](shell.md)): "Resumed run ID." or "Discarded run ID."
- **Action refusal.** When Linewright rejects a resume or discard request, a
  daisyUI `alert` (`alert-error`) appears in the shell's feedback slot reading
  "Not resumed: REASON" or "Not discarded: REASON", where `REASON` is the
  matching refusal message from [Failed runs](#failed-runs).
- **Discard.** Shown on an undiscarded failed run among the screen's buttons,
  after "Resume". Clicking it opens [Discard run](#discard-run). A
  [button](components.md#button):
  - Icon: `trash`.
  - Label: "Discard".
- **Verbose switch.** A `role="switch"` link (`inline-flex items-center gap-2`)
  containing a small daisyUI `toggle` (`toggle-sm`) followed by "verbose",
  reopening the screen with verbose mode toggled.
- **Transcripts.** A [transcript](components.md#transcript), shown in verbose
  mode while the verbose switch is on.
- **Following.** The screen follows an in-flight run and stays scrolled to the
  bottom until the reader scrolls up. While scrolled up, a fixed
  [button](components.md#button) with `shadow-md` appears at the bottom right of
  the screen (`bottom-6` and `right-6`):
  - Icon: `arrow-down`.
  - Label: "Jump to the latest entry".
- **Add task.** Shown on a capturable run ([Capturing](benchmarks.md#capturing))
  as the last of the screen's buttons ([Shell](shell.md)). A
  [button](components.md#button) labeled "Add task" that opens
  [Add task](#add-task).

### Add task

- **Layout.** A [form dialog](components.md#form-dialog):
  - Title: "Add task to a benchmark".
  - Fields: as listed below.
  - Submit button: "Add task".

| Field | Control | Content |
| --- | --- | --- |
| Benchmark | `select` | benchmarks compatible with the run ([Capturing](benchmarks.md#capturing))—whole-pipeline benchmarks and benchmarks targeting any agent stage or group the run went through—followed by "New benchmark" |
| Benchmark name | `input` | name of the new benchmark, shown and enabled only while "New benchmark" is selected |
| Target | `select` | target of the new benchmark, shown and enabled only while "New benchmark" is selected: starting on "Whole pipeline", followed by the agent stages and groups the run went through in the order the run first reached or entered each one |
| Name | `input` | the task's name ([Names and IDs](benchmarks.md#names-and-ids)) |
| Criteria | `textarea` (6 rows) | the scoring criteria |

- **New benchmark refusals.** Linewright validates and rejects a new benchmark
  using the refusal messages in [Benchmarks](benchmarks.md#benchmarks-1).
- **Capture confirmation.** Submitting displays a
  [success message](components.md#success-message) in the shell's feedback slot
  ([Shell](shell.md)): "Captured run ID as the task NAME in the benchmark
  BENCHMARK.", or "Captured run ID as the task NAME in the new benchmark
  BENCHMARK." when creating a benchmark, where `BENCHMARK` is a daisyUI `link`
  to that benchmark's Tasks screen.

### Discard run

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Discard run ID? This removes its unpushed work."
  - Dismiss button: "Cancel".
  - Confirm button: "Discard".

## Out of scope

- Resuming a session that was waiting out the usage limit across a restart.
- Slowing down as the usage limit approaches before a session hits it.
- Informing the agent when its session's maintenance command failed.
- Running a teardown command on clone removal to release external resources
  started by the maintenance command, such as containers.
- Bounding how long a plain network clone of a branch takes.
- Keeping a run's clone for a later run on the same item.
- Continuing a session of a different worker, or a session from a different
  item.
- Limiting cost per run or per item.
- Stopping a run from Linewright's web UI, command line or labels.
- Preempting a working run so a run started by a later event can start
  immediately.
- Automatically resuming a failed run without a person.
- Expiring a failed run's clone based on age.
- Purging old runs, transcripts or attachments.
- Displaying run costs on Runs, on Run, or in `lw runs` and `lw logs`.
- Linking directly to individual transcript entries.
- Custom or fetched token pricing catalogs beyond the compiled-in fallback
  catalog.

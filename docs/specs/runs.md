# Runs

Work on one issue takes many steps and can take days. One agent designs the
change and another builds it, the checks run, and a reviewer may ask for
changes. Someone who wants to know what Linewright is doing with an issue, or
why it stopped, needs one place to look.

That place is the run. A run is Linewright's work from the event that started
it, such as a label on an issue, through each stage of the pipeline, until
nothing follows. Linewright keeps every run, with the stages it went through,
what each agent did and how it ended. The same rules hold for every run,
whatever its pipeline: how many work at the same time, how long a session may
work, and what happens when a run cannot finish.

For example, an operator sees that issue #43 has been open for two days, and
wonders whether anything is happening. The run on #43 shows that the implement
stage opened a pull request yesterday, that the checks failed once and were
fixed, and that the run now waits for the checks again.

## User Stories

1. As an operator, I want several items worked at once up to a ceiling I set,
   so that throughput is mine to choose.
2. As an operator, I want a run that cannot finish to say why on its item, so
   that nothing stalls silently.
3. As an operator, I want a failure retried only when a retry could help, so
   that no session is spent on a run that must fail again.
4. As an operator, I want Linewright to wait out the usage limit and carry on
   where it stopped, so that hitting the limit costs no work and needs no
   person.
5. As an operator, I want each run's outcome and transcript kept, so that I
   can see what Linewright did and why.
6. As a maintainer, I want an agent's comments and pull requests to show the
   screenshots and videos it made, so that I see what a change does without
   running it.
7. As an operator, I want to know what each session of a run cost, so that I
   see where the time and the tokens go.
8. As an operator, I want to follow what an agent is doing as it does it, so
   that I can tell an agent working hard from one that is stuck.
9. As an operator, I want to see what Linewright did on an item before, with
   each run's outcome and transcript, so that I understand how it got where it
   is.
10. As a maintainer, I want to read agents' transcripts, so that I can tune
    the repository's skills and instructions.
11. As an operator, I want a run that waits, such as for checks, not to
    count toward my ceiling, so that waiting work does not keep new work from
    starting.
12. As an operator, I want a restart to lose no run, so that I can upgrade
    Linewright while runs wait.
13. As an operator, I want to resume a failed run where it stopped, with the
    work that it had, so that a failure near the end does not cost the whole
    run.

## A run

A run starts when something happens that the pipeline's `on` has an entry for,
such as an issue getting a label
([What starts a run](pipeline.md#what-starts-a-run)). It begins at the stage
that the entry names, and goes from stage to stage as the pipeline says. It ends
when no stage follows.

- **Its item.** The issue or pull request that the event was about. The run
  works on that item to its end. A run whose event has no item has none
  ([Events](store.md#events)).
- **Its pull request.** A run that opens a pull request works on that pull
  request too. Where the run's item is a pull request, that item is its pull
  request.
- **Working and waiting.** A run that has not ended is in flight. It is
  waiting while it is at a wait, such as for checks
  ([Waits](pipeline.md#waits)). The rest of the time it is working.

## One run at a time

An issue or a pull request has at most one run that works on it, and a pull
request has at most one run that waits on it.

- **What a run holds.** A run holds its item and its pull request while it
  works, from its start to its end. At a wait, it holds neither, so an event on
  either starts its run as on an item that no run holds. For example, a run
  that started on issue #43 and opened pull request #50 holds both until it
  comes to a wait.
- **A later wait.** When a run comes to a wait on a pull request on which
  another run waits, Linewright cancels the other run.
- **A wait that ends while another run holds the item.** The run goes on once
  that run ends, ahead of the events that wait for that run.
- **An event on an item that a run holds.** Where an entry of `on` would start a
  run on an item that a run holds, the entry's `overlap` says what happens
  ([What starts a run](pipeline.md#what-starts-a-run)):

  | `overlap` | What happens |
  | --- | --- |
  | `queue` | The event waits until the run that holds the item ends or comes to a wait. Then Linewright handles it as if it had just happened. Where several events wait, it handles them in the order in which they happened. |
  | `skip` | Linewright drops the event. |

- **Runs without an item.** A run without an item is held by the entry of
  `on` that started it, in the same way. For example, a time of a schedule
  that comes while the entry's last run is in flight follows the entry's
  `overlap`.

## Where a run works

The agents of a run work in a clone of the repository, on a branch.

- **The branch.** A run on an issue works on a branch that Linewright makes
  for that issue from the default branch. A later run on the same issue goes
  on from that branch. A run on an open pull request works on the pull
  request's branch. Any other run, such as one that a schedule or a merged
  pull request started, works on the default branch as it is, and has no
  branch of its own.
- **The branch's name.** `linewright/NUMBER-SLUG`, such as
  `linewright/42-fix-login`, where NUMBER is the issue's number and SLUG is
  its title when Linewright makes the branch: in lowercase, with each run of
  characters other than ASCII letters and digits as one `-`, cut to 40
  characters, and with no `-` at either end. Where SLUG is empty, the name is
  `linewright/NUMBER`. A later run on the issue takes the branch of the
  issue's number, whatever the issue's title is by then.
- **The clone.** A run has one clone. Linewright makes it when the run's
  first agent stage starts, with the run's branch checked out
  ([Environment](sessions.md#environment)). Every session of the run works
  in it.
- **During a wait.** Linewright removes the clone when the run starts to
  wait, and makes a new one if an agent stage follows the wait. A session
  that goes on after a wait goes on in the new clone.
- **At the end.** Linewright removes the clone when the run ends as done or
  cancelled. A failed run keeps its clone ([A failed run](#a-failed-run)).
  Linewright also removes a clone that it could only make partway.
- **Clones that belong to no run.** As it starts, Linewright removes every
  clone that belongs to no run in flight and to no failed run, such as one
  that it was removing when it exited ([Stopping](operation.md#stopping)).
  It does this alongside its work. It logs the clones as it begins and how
  long it took as it ends.

An agent stage goes through these steps:

1. Linewright makes the run's clone, if the run has none.
2. The maintenance command runs in a clone that was just made
   ([Maintenance](#maintenance)).
3. Linewright sends the stage's prompt ([Contract](#contract)) to the session
   of the stage's worker ([Workers](pipeline.md#workers)).
4. The agent ends the stage with a result. Linewright makes the outputs that
   the result asks for ([Outputs](store.md#outputs)).

- **1a. Linewright cannot make the clone.** The stage ends as an
  infrastructure failure ([Ending](#ending)).
- **2a. The maintenance command does not exit with status 0.** The agent is
  sent the prompt all the same.

## Maintenance

The maintenance command runs in every new clone. It gets the clone ready for
the agent, such as by installing what the clone's branch needs.

- **The command.** The `maintenance` setting
  ([Configuration](operation.md#configuration)), run by `bash` in the root of
  the clone, with nothing on its standard input. It runs with the environment
  variables of the session that is about to work in the clone
  ([Environment variables](sessions.md#environment-variables)). With an empty
  one, nothing runs.
- **When.** Once, as soon as the clone is made, on the branch that the clone
  has checked out.
- **What it leaves running.** Processes the maintenance command leaves running
  end once the run is done with the clone.
- **Its output** is kept with the transcript of that session
  ([Transcripts](#transcripts)).

## Performance

Linewright copies the environment and removes clones within a margin of the
fastest known way.

- **The fastest known way.** The fastest way that works on the host's
  filesystem, of those its platform documents or other software uses.
- **The margin.** Making a copy of the environment
  ([Environment](sessions.md#environment)), or removing a clone, takes at most
  1.2 times as long as the fastest known way to do it.

## Contract

A stage's prompt and its result schema come from the pipeline
([Stages](pipeline.md#stages)). Linewright fills in the prompt's
placeholders, tells the session what shape the result must have, and reads
the result. The prompt says what the agent does in between.

- **Placeholders.** A prompt can use three placeholders. Linewright puts the
  value in place of each one when it sends the prompt. A prompt that uses any
  other placeholder is a file that Linewright cannot use
  ([Linewright's files](repository.md#linewrights-files)).

  | Placeholder | Value                                                                                                                                                                   |
  | ----------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
  | `{{facts}}` | [`prompts/parts/facts.md`](prompts/parts/facts.md), filled in |
  | `{{item}}`  | what the run holds: its issue, its pull request or both, as JSON ([Items](store.md#items))                                                                              |
  | `{{event}}` | what started the run, as JSON ([Events](store.md#events))                                                                                                               |

- **The JSON.** The store area defines the shape of each JSON value.
  Linewright writes it with an indent of two spaces, and with the keys of
  each object in the order in which the schema lists them. It puts nothing
  around the value, such as a code fence: that is for the prompt to give.
- **Up to date.** Linewright reads the values when it sends the prompt. So a
  later stage of the same run sees the item as it is then.
- **Linewright's own prompts.** What Linewright says to a session in its own
  words is in the files of `prompts/`. They are Linewright's own, and a
  repository does not copy them. A run's sessions are sent these, and a scorer's
  those of [Scoring](benchmarks.md#scoring). Linewright fills in each
  placeholder as the table says.

  | File | Linewright sends it | Its placeholders |
  | --- | --- | --- |
  | [`prompts/parts/facts.md`](prompts/parts/facts.md) | as `{{facts}}` | `{{repo}}`: the repository, as OWNER/NAME. `{{default_branch}}`: its default branch. `{{attachments}}`: `attachments.md`, filled in |
  | [`prompts/parts/attachments.md`](prompts/parts/attachments.md) | in `facts.md` | `{{directory}}`: the session's attachments directory. `{{kinds}}`: the extensions of the kinds that Linewright attaches ([Attachments](#attachments)). `{{videos}}`: those of videos. Each list in the order of [Attachments](#attachments), each extension in backticks, joined by ", " |
  | [`prompts/parts/result.md`](prompts/parts/result.md) | after the prompt of each stage, and of a scorer ([Scoring](benchmarks.md#scoring)) | `{{schema}}`: the result schema, as Linewright checks the result against it ([Results](pipeline.md#results)), one JSON Schema whose `$ref`s stay as they are |
  | [`prompts/follow-ups/result-error.md`](prompts/follow-ups/result-error.md) | with a result that it sends back | `{{error}}`: each reason that the result failed for, joined by "; " |
  | [`prompts/follow-ups/usage-limit-reset.md`](prompts/follow-ups/usage-limit-reset.md) | to a session that carries on after the usage limit ([Usage limit](#usage-limit)) | |
  | [`prompts/parts/no-json-object.md`](prompts/parts/no-json-object.md) | as the reason when the result is not a JSON object alone | |
  | [`prompts/parts/no-outcome.md`](prompts/parts/no-outcome.md) | as the reason when the result has no `outcome` | `{{outcomes}}`: the outcomes that the schema allows, as a list ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)) |
  | [`prompts/parts/unknown-outcome.md`](prompts/parts/unknown-outcome.md) | as the reason when the result's `outcome` is not one that the schema allows | `{{outcome}}`: the `outcome`. `{{outcomes}}`: as in `no-outcome.md` |
  | [`prompts/parts/too-many-outputs.md`](prompts/parts/too-many-outputs.md) | as the reason when the result asks for more of an output than its `max` | `{{output}}`: the output's `type`. `{{count}}`: how many the result asks for. `{{max}}`: its `max` |
  | [`prompts/parts/duplicate-id.md`](prompts/parts/duplicate-id.md) | as the reason when two outputs have the same `output_id`, or the same `temporary_id` | `{{key}}`: `output_id` or `temporary_id`. `{{id}}`: its value |
  | [`prompts/parts/unknown-id.md`](prompts/parts/unknown-id.md) | as the reason when an output names a `temporary_id` that no `create_issue` of the result has | `{{id}}`: that `temporary_id` |
  | [`prompts/parts/unknown-dependency.md`](prompts/parts/unknown-dependency.md) | as the reason when a `depends-on` names an `output_id` that no earlier output has | `{{id}}`: that `output_id` |
  | [`prompts/parts/unknown-type.md`](prompts/parts/unknown-type.md), [`prompts/parts/no-types.md`](prompts/parts/no-types.md) | as the reason when an `issue_type` is not one of the repository's issue types: the first where it has some, the second where it has none | `{{type}}`: the `issue_type`. `{{types}}`: the repository's issue types, each in backticks, joined by ", " |
  | [`prompts/parts/unknown-review-comment.md`](prompts/parts/unknown-review-comment.md) | as the reason when a `comment_id` is no review comment of the pull request | `{{id}}`: the `comment_id` |
  | [`prompts/parts/unknown-thread.md`](prompts/parts/unknown-thread.md) | as the reason when a `thread_id` is no thread of the pull request | `{{thread}}`: the `thread_id` |
  | [`prompts/parts/held-credential.md`](prompts/parts/held-credential.md) | as the reason when the work to push holds a secret ([Secrets](operation.md#secrets)) | `{{commit}}`: the commit that adds it. `{{variable}}`: the variable whose value it is. `{{file}}`: the file it is in |
  | [`prompts/parts/pushed-secret.md`](prompts/parts/pushed-secret.md) | as the reason when GitHub refuses a push over a secret | `{{secrets}}`: each secret that GitHub found, as `pushed-secret-found.md`, joined by "; " |
  | [`prompts/parts/pushed-secret-found.md`](prompts/parts/pushed-secret-found.md) | in `pushed-secret.md` | `{{kind}}`: the kind of secret, as GitHub names it. `{{commit}}`: the commit. `{{path}}`: the file |
  | [`prompts/parts/pushed-over.md`](prompts/parts/pushed-over.md) | as the reason when the store refuses a push that would remove commits that someone else pushed ([Outputs](store.md#outputs)) | `{{commits}}`: those commits, each as its ID in backticks, joined by ", " |
  | [`prompts/parts/attachment-invalid-url.md`](prompts/parts/attachment-invalid-url.md) | as the reason when a reference to an attachment is not a valid URL string, or has a host, a query or a fragment ([Attachments](#attachments)) | `{{file}}`: the reference, as written |
  | [`prompts/parts/attachment-outside.md`](prompts/parts/attachment-outside.md) | as the reason when the path is not in the attachments directory | `{{file}}`: the path |
  | [`prompts/parts/attachment-not-a-file.md`](prompts/parts/attachment-not-a-file.md) | as the reason when the path is in the directory but is not a regular file there | `{{file}}`: the path |
  | [`prompts/parts/attachment-kind.md`](prompts/parts/attachment-kind.md) | as the reason when the file is not of a kind that Linewright attaches | `{{file}}`: the path. `{{kinds}}`: as in `attachments.md` |
  | [`prompts/parts/attachment-refused.md`](prompts/parts/attachment-refused.md) | as the reason when GitHub refuses the file | `{{file}}`: the path. `{{reason}}`: GitHub's reason |
  | [`prompts/parts/attachment-secret.md`](prompts/parts/attachment-secret.md) | as the reason when the file holds a secret | `{{file}}`: the path. `{{variable}}`: the variable whose value it holds |
- **Everything else.** A prompt is given nothing more. The agent reads what
  else it needs from the store itself, such as the failing checks and their
  logs, another issue or a pull request's diff
  ([What a session has](sessions.md#what-a-session-has)).
- **The result schema.** Linewright sends the result schema of each stage after
  the stage's prompt, in [`prompts/parts/result.md`](prompts/parts/result.md).
- **Work in the background.** A turn ends only when no work that its agent
  started in the background still runs.
- **The result.** The agent ends the stage with the last message of its turn,
  which is a JSON object alone.
- **Checked first.** Before it makes any output of the result, Linewright
  checks the result against the schema. It also checks what the outputs
  give, where it can before it writes, such as that each `max` holds, that
  each review comment of a reply exists and that the work to push holds no
  secret ([Secrets](operation.md#secrets)).
- **A result that Linewright cannot use.** A result that fails a check goes back
  to the session with the reason. So does a result with an output that the store
  refuses for a reason that the session can fix, such as a push that GitHub
  refuses over a secret. Where the result does not match its schema, each
  message of the schema's validator is a reason. The agent answers again, and
  Linewright makes the outputs of the new result from the first. Linewright
  sends a result back at most `result-retries` times for a stage. After that the
  run fails ([Ending](#ending)).
- **The reasons that a result fails its schema.** The reasons are those of the
  first row that fits:

  | The result | The reasons |
  | --- | --- |
  | has an `outcome` that the schema does not allow | [`prompts/parts/unknown-outcome.md`](prompts/parts/unknown-outcome.md) |
  | has no `outcome` | [`prompts/parts/no-outcome.md`](prompts/parts/no-outcome.md) |
  | breaks the schema at a place in the result | for each message of the validator, "`POINTER`: MESSAGE", where POINTER is the place as a JSON Pointer |
  | breaks the schema in the result as a whole | each message of the validator, as it is |

## Attachments

Markdown that Linewright posts to GitHub from a session's result shows the
attachments it refers to.

- **The directory.** Each session has an attachments directory of its own,
  outside its clone.
- **Kinds.** Linewright attaches images and videos, which it tells by the
  file's extension, whatever its letter case: `.png`, `.jpg`, `.jpeg`, `.gif`,
  `.webp`, `.svg`, `.mp4`, `.mov` and `.webm`.
- **References.** A reference is the destination of a Markdown image or
  link, or an HTML `img`'s `src`. A reference refers to an attachment when it
  is a file URL, with the scheme `file` in any letter case, or an absolute
  path, which starts with one `/`. Linewright leaves every other reference,
  and every mention outside a reference, as written.
- **Reading a reference.** Linewright reads a reference with the parser of
  the [URL Standard](https://url.spec.whatwg.org/#concept-url-parser), with
  `file:///` as the base. The path of the attachment is the URL's path,
  percent-decoded. A Markdown destination is read as CommonMark reads it, so
  a space between its angle brackets is a space in the path.
- **Refused.** The result goes back to its session ([Contract](#contract)) when
  a reference to an attachment fails one of these tests:
  - An HTML `src` is a
    [valid URL string](https://url.spec.whatwg.org/#valid-url-string), such
    as one with no space in it.
  - The URL has no host, no query and no fragment. The parser reads
    `localhost` as no host.
  - The path is a regular file in the directory, not a missing file or a
    symlink, of a kind that Linewright attaches.
  - GitHub takes the file. GitHub can refuse a file, such as for its size.
- **Posting.** Linewright uploads each attachment that the posted Markdown
  refers to as a GitHub attachment. It uploads the attachment once, however
  many references it has. It puts the GitHub URL in place of each file URL.
  A video embedded alone in its paragraph becomes its bare URL; embedded
  anywhere else, it becomes a link to it.
- **Uploads first.** Applying a result uploads its attachments before any
  other write it makes, the push included.
- **Unused uploads.** An attachment uploaded for a result that is not then
  posted is left unused.

## Limits

Two limits bound what runs cost: how many work at the same time, and how long
a session may work.

- **Concurrency.** At most `max-runs` runs work at the same time. While that
  many work, a run that is about to start, or to go on after a wait or a
  resume, is queued until one of them stops working.
- **Session timeout.** A session may work for at most `session-timeout`.
  This covers all the stages that the session works on, and only the time
  that it works: the time between two of its stages does not count. The
  timeout bounds what a run costs and ends a session that stalls, so a run
  whose session reaches it is not tried again. The run fails, and
  Linewright's comment says so ([Ending](#ending)).

## Cost

The cost of a session is how long it ran, the tokens it used for each model,
and what those tokens cost. The cost of a run is the sum of the costs of its
sessions.

- **Time.** The time of a session is the time that the session timeout counts
  ([Limits](#limits)).
- **Tokens.** Linewright counts four kinds of tokens: input, output,
  cache-write and cache-read tokens.
- **Money.** The cost of the tokens is the estimate in US dollars that the
  harness gives. The operator can pay a different amount, for example under a
  subscription.
- **Stages.** The cost of a stage is the cost of the turns of its session
  that worked on it: the turn that the stage's prompt started, and each turn
  that a result sent back started ([Contract](#contract)).
- **Follow-ups and subagents.** The cost of a session includes its follow-ups
  and its subagents. Linewright counts each request to the model one time.
- **Run totals.** For a run, Linewright adds up the tokens and their cost for
  each model and for all the models. A run without a session used no tokens.
- **Missing figures.** A figure that the harness does not give is absent, not
  zero. For example, the harness gives no figures for a session that crashed,
  and no cost for a model that it cannot price. A sum with an absent part is
  absent, and the other sums stay. A session without figures makes every sum
  of tokens and of money of its run absent, because it can have used any
  model.

## Ending

A run is in flight until it ends. It ends in one of three ways: no stage
follows, it fails or it is stopped. A run's outcome says how it ended, or
that it is in flight. Each outcome has its name in JSON.

| Outcome   | In JSON     | Meaning                                                                                                              | Shows as ([Status](design_system.md#status)) |
| --------- | ----------- | -------------------------------------------------------------------------------------------------------------------- | --------- |
| done      | `done`      | The run came to its end: no stage followed.                                                                          | done      |
| failed    | `failed`    | The run could not go on. A person can resume it ([A failed run](#a-failed-run)).                                     | failed    |
| cancelled | `cancelled` | The run was stopped before its end.                                                                                  | cancelled |
| working   | `working`   | The run is in flight, and not at a wait.                                                                             | in flight |
| waiting   | `waiting`   | The run is in flight, at a wait.                                                                                     | paused    |

A run goes from one outcome to the next as this table says.

| Outcome | Event | Next | Effect |
| --- | --- | --- | --- |
| none | an event starts the run | working | as under [A run](#a-run) |
| working | a stage ends, and an agent stage follows | working | |
| working | a stage ends, and a wait follows | waiting | as under [Where a run works](#where-a-run-works) |
| working | a stage ends, and no stage follows | done | as under [Where a run works](#where-a-run-works) |
| working | the run cannot go on | failed | as under "A run that fails" below |
| working | a person stops the run ([Stopping a run](repository.md#stopping-a-run)) | cancelled | as under "Stopping" below |
| waiting | what the run waits for happens while another run holds its item | waiting | goes on once that run ends ([One run at a time](#one-run-at-a-time)) |
| waiting | what the run waits for happens, and an agent stage follows | working | as under [Where a run works](#where-a-run-works) |
| waiting | what the run waits for happens, and a wait follows | waiting | |
| waiting | what the run waits for happens, and no stage follows | done | |
| waiting | the wait's deadline passes | failed | as under "A run that fails" below |
| waiting | a person stops the run, or another run comes to a wait on its pull request ([One run at a time](#one-run-at-a-time)) | cancelled | |
| failed | a person resumes the run | working, or waiting where it failed at a wait | as under [A failed run](#a-failed-run) |
| failed | a person discards the run, or its item closes after the run started | failed | as under [A failed run](#a-failed-run) |

- **A run that fails.** A run fails when a session ends unexpectedly, a wait
  passes its deadline, a loop runs out of rounds, an output fails, the run lacks
  the pull request that an output or a wait needs, or a read of GitHub that the
  run needs fails. Linewright records the reason with the run. If the run has an
  item, Linewright also comments on the item and adds the `ready-for-human`
  label to it. The reason is worded as in the first row of this table that fits.

  | What happened | The reason |
  | --- | --- |
  | a session reached its `session-timeout` | "it timed out after DURATION", where DURATION is the `session-timeout`, such as "30m" |
  | Linewright could not use a session's result, and again after it sent the result back ([Contract](#contract)) | "its result was not accepted: WHY", where WHY is what Linewright last sent back to the session |
  | a session failed on its infrastructure, and again on the retry ([Retries](#ending)) | "it failed on its infrastructure: ERROR", where ERROR is what the part that failed gives, such as the harness's API |
  | a read of GitHub that the run needed failed, and again on the retry ("GitHub fails" below) | "the request to GitHub failed: ERROR", where ERROR is what GitHub gives |
  | the harness ended a session with an error | "the harness ended it with `KIND`", where KIND is the harness's name for the error, such as `error_max_turns` |
  | the harness stopped without a result, such as in a crash | "the harness stopped without a result" |
  | a wait for `checks` passed its deadline | "the checks did not finish within DEADLINE: CHECKS", where CHECKS names the checks that are still running |
  | a wait for `merge-allowed` passed its deadline | "the merge was not allowed within DEADLINE: WHY", where WHY is what the store requires |
  | a loop ran out of rounds | "the loop `NAME` did not end in ROUNDS rounds" |
  | an output or a wait needed a pull request, and the run has none | "`NAME` needs a pull request, and the run has none", where NAME is the output's `type`, or the stage of the wait |
  | outputs failed, each again on its retry if it was retried ([Retries](#ending)) | "outputs failed: LIST", where LIST is each output that failed, as "`TYPE`: ERROR", joined by "; ". ERROR is what the store gives, or "`ID` did not succeed" for an output that depends on the output `ID` |
  | a push was refused over a secret, and no stage's result applies | "a push was refused over a secret where no stage's result is applied" |

  Where a wait passes its deadline, CHECKS or WHY is one of these, the first row
  that fits:

  | What the wait lacks | CHECKS or WHY |
  | --- | --- |
  | the wait's commit is not the head of the pull request | "the head of the pull request is not COMMIT", where COMMIT is the wait's commit, as its ID in backticks |
  | a wait for `checks`, and Linewright cannot read which checks the base branch requires | "the checks that the base branch requires could not be read: ERROR", where ERROR is what the store gives |
  | a wait for `checks`, and no check has appeared | "no check has appeared" |
  | a wait for `checks`, and some checks are running | their names, each in backticks, joined by ", " |
  | a wait for `checks`, and checks that the base branch requires have not reported | "LIST, which the base branch requires, have not reported", where LIST is their names, each in backticks, joined by ", " |
  | a wait for `checks`, and runs of the store's CI on the commit have not finished | "LIST have not finished", where LIST is the names of their workflows, each in backticks, joined by ", " |
  | a wait for `merge-allowed`, and the pull request conflicts with the default branch | "the pull request conflicts with the default branch" |
  | a wait for `merge-allowed`, and GitHub requires something | "GitHub requires LIST", where LIST is each requirement's name, joined by " and " |
  | a wait for `merge-allowed`, and GitHub has not said | "GitHub has not said whether the pull request can merge" |

- **The comment.** The comment that Linewright posts on the item of a failed
  run is "The run failed: REASON." Where the run failed on a timeout, the
  comment goes on with " The work may need cutting smaller, or
  `session-timeout` may need to be longer." Where a session ended
  unexpectedly and its log is not empty, the comment ends with the log's tail:
  an empty line, then "The end of the session's log:", an empty line, and the
  last 40 lines of the log in a code fence. For a session that ended while
  the maintenance command ran, the heading is "The end of the maintenance
  command's output:" and the tail is that of the command's output.
- **Retries.** A failure is retried once first only when a retry could end
  differently, as an infrastructure failure could. One a retry cannot change
  fails the run at once, and the comment says what the maintainer can do about
  it:

  | A failure that a retry cannot change | The reason ends with |
  | --- | --- |
  | a push that GitHub refuses because Linewright's token lacks a permission | "`TYPE` failed: GitHub refused the push for a missing permission: REASON; grant Linewright's token that permission, then resume the run", where TYPE is the output that pushed and REASON is GitHub's reason, which names the permission |
  | an attachment that GitHub refuses over Linewright's token | "GitHub refused Linewright's token the upload of the attachment `NAME` (REASON). Linewright's token needs write access to the repository, in a classic or fine-grained personal access token, to attach files to what it posts", where REASON is GitHub's reason |
- **GitHub fails.** A request can fail because of GitHub at that moment, not
  because of the request: GitHub does not answer, answers with a server
  error, or limits Linewright's requests. That is an infrastructure failure,
  wherever it happens.
  - **A read that a run needs to go on**, such as the read of the item for a
    prompt. Linewright reads once more. Where the second read fails too, the
    run fails.
  - **A poll.** Linewright polls again after `poll-interval`, and no run
    fails.
  - **A wait.** A failed read before the deadline is as a failed poll. Once
    the deadline has passed, the read is one that the run needs to go on.
  - **The comment and the label of a failed run.** Linewright writes once
    more, and then leaves the item as it is. The run has failed either way,
    and Linewright shows the reason ([Run](#run)).
- **Stopping.** If a run is stopped while Linewright makes the outputs of a
  result, Linewright makes the rest of them first. A cancelled run makes no
  output after that.
- **Restarts.** A restart ends no run. A run that was waiting goes on
  waiting. A run that was working starts the stage it was at again, in the
  run's clone. If an earlier stage of the run already used the session of
  that stage's worker, the stage goes on in that session. If not, it starts
  a new session. The session that the restart ended stays in the run's
  record.
  If Linewright stopped partway through the outputs of a result, it makes
  the ones that are left, and makes none twice.
- **Kept.** Linewright keeps every run across restarts, except the runs that a
  release removes at an upgrade ([Upgrades](architecture.md#upgrades)). For the
  run, it keeps the outcome, the stages that the run went through with the
  outcome of each, and what the outputs wrote to the store, such as the issues
  that they filed. For each session, it keeps the transcript, the attachments
  directory, the cost ([Cost](#cost)), and the model and effort, as the harness
  reports them or else as they were set. It also keeps where each setting came
  from: the worker, the repository, the operator or Linewright's own default.

## A failed run

A run that fails is not lost. Linewright keeps what the run had, and a person
can have the same run go on from where it failed, or discard it.

- **What is kept.** The run's clone, with the work in it that was not
  pushed, the run's sessions, and the record of the stages that it
  completed.
- **Resuming.** A person resumes a failed run with "Resume" on [Run](#run),
  or with `lw resume ID`. It is the same run, with the same run ID. It
  starts again at the stage where it failed, and does not repeat the stages
  before that one.
- **The stage that starts again.** An agent stage goes on in the run's clone
  and in its worker's session, and the session gets its full
  `session-timeout` again. A wait gets its full deadline again. A loop counts
  its rounds again, with the round in which the run failed as its first.
  Where the run failed at its outputs, the stage's agent does not work
  again: Linewright makes the outputs that failed, and those that depended
  on them, again.
- **A resumed run that cannot go on yet.** Where a hold or `max-runs` keeps
  a resumed run from going on ([Holds](#holds), [Limits](#limits)), the run
  stays failed until it goes on. It goes on once it can, also after a
  restart. For example, a run that a person resumes during a drain goes on
  after `serve` restarts. Resuming the run again changes nothing.
- **Starting over instead.** An event can still start a new run on the item
  ([What starts a run](pipeline.md#what-starts-a-run)). The new run works in
  a new clone, from what was pushed. While it holds the item, the failed run
  cannot be resumed.
- **Discarding.** A person discards a failed run with "Discard" on
  [Run](#run), or with `lw discard ID`. Linewright removes the run's clone.
  The run stays failed, and cannot be resumed.
- **A closed item.** When the item of a failed run closes after the run
  started, Linewright discards the run, unless an output of that run closed
  the item. For example, a run merges its pull request, and the merge
  closes the run's issue. If the run then fails at a later stage, a person
  can still resume it.

## Holds

A hold keeps runs from working for a while. While a hold is in force, no run
that it applies to starts, and none goes on after a wait or a resume. They
start, or go on, once the hold ends.

| Hold            | In force                                                                      | Applies to                  | Ends when                |
| --------------- | ----------------------------------------------------------------------------- | --------------------------- | ------------------------ |
| a drain         | `serve` is draining or stopping ([Stopping](operation.md#stopping))           | every run                   | `serve` restarts         |
| the usage limit | a session waits for the usage limit ([Usage limit](#usage-limit))                          | every run                   | no session waits for the usage limit |
| the environment | there is a setup command and no environment ([Building](sessions.md#building)) | every run                  | the environment is built |
| the files       | the repository has never had files that Linewright could use ([Linewright's files](repository.md#linewrights-files)) | every run that is about to start | the default branch has files that Linewright can use |

- **Rank.** The holds are ranked as the table lists them. Where more than one
  is in force, a line with room for one hold names the first, and a list
  names each in that order.

## Usage limit

A session reaches the usage limit when the harness refuses one of its
requests for it. The session then waits for the limit to lift
([Holds](#holds)). If the harness can check whether the limit has lifted, the
session carries on within one minute of the lift. If the harness can't check,
the session carries on at the reset time that the harness stated.

- **Waiting.** A session that reaches the usage limit has not failed. It
  waits in its turn and, once the limit lifts, carries on.
- **The session timeout.** A session's waits for the usage limit do not count
  toward its `session-timeout` ([Limits](#limits)).
- **The reset time.** The reset time that Linewright shows is the last one
  that the harness stated. If the limit has not lifted at that time, the
  harness can state a later one.
- **A turn the harness ends.** If the harness ends a turn for the usage limit
  and states a reset time, the session waits in its clone until that time. It
  then resumes as the same session and is sent
  [`prompts/follow-ups/usage-limit-reset.md`](prompts/follow-ups/usage-limit-reset.md).
- **A reset time already passed.** It is waited out for a short time.
- **No reset time.** A session that waits in its turn with no reset time
  waits as long as the harness does, and Linewright shows no reset time for
  it. A turn that the harness ends for the usage limit with no reset time is
  an infrastructure failure.
- **Restarts.** A restart forgets the limit.

## Transcripts

- **Where it shows.** [Run](#run) and [`logs`](#lw-logs) each lay out a
  transcript in their own way, and each can show more than the rules below.
- **Sessions and turns.** A run's transcripts show in the order in which its
  sessions started. Where the rules below leave a choice, a transcript shows
  as the agent itself shows it. Each turn after the first starts with the
  prompt or follow-up that started it.
- **Entries.** The agent's messages show in full. Each tool call shows on one
  line: the tool, its main argument and a short account of its result, such
  as the lines read, the exit status or, for a sub-agent, the count of its
  tool calls and how long it ran. A sub-agent's work shows indented under the
  call that started it.
- **Thinking.** Where the agent thought before its next step, a "thought"
  entry shows how long it thought. The time starts at the last event before
  the thinking, such as the prompt, a tool call that returned or, for a
  sub-agent's first thought, the call that started the sub-agent. The time
  ends when the thinking ends.
- **A turn's length.** Each turn ends with an entry saying "worked for" and
  how long the turn took, from its prompt to its last entry.
- **Cut short.** A turn can end before its "thought" entry ends, such as
  when the session ends or the harness ends the turn for the usage limit.
  The entry then shows `interrupted` and how long it went on until the turn
  ended. A "worked for" entry whose session ends first shows the same. Where
  Linewright does not know when the turn or session ended, the entry shows
  no time.
- **Waits for the usage limit.** Each wait for the usage limit that has ended
  is an entry: "waited for the usage limit", with how long it lasted
  ([Usage limit](#usage-limit)). It comes before the entry of the step that
  waited, such as a "thought" entry, or, after a turn that the harness ended,
  before the follow-up. Each other time that Linewright shows for a
  session, a turn or an entry leaves out the session's waits for the usage
  limit.
- **The clone.** When Linewright makes a clone for a stage
  ([Where a run works](#where-a-run-works)), that is an entry in the
  transcript of the stage's session: a line with how long it took, then the
  error if it failed.
- **Maintenance.** The maintenance command is an entry
  ([Maintenance](#maintenance)): a line with the command, its exit status
  and how long it ran, then its output, which shows as a tool call's full
  result does, and always when the command failed. An empty one shows
  nothing.
- **Running.** A tool call, the clone and the maintenance command are entries
  that run. Each shows `running` in place of its account until it ends. An
  entry whose session ends first shows `interrupted`. `running` shows as in
  flight, and `interrupted` as cancelled ([Status](design_system.md#status)).
- **In full.** A transcript in full shows everything it holds, including the
  agent's thinking, each tool's full input and result, and the prompts and
  follow-ups.
- **Followed.** A followed transcript shows each entry as it happens. An entry
  that runs shows once it starts, and again with its account, at the time,
  once it ends: a tool call when it returns or ends in the background.

## `lw runs`

`runs` lists every run, newest first, including runs that started no session:
its run ID, item, stage, start, duration and outcome.

- **A line.** A run is one line, "ID: OUTCOME — WHERE, started TIME, ran
  DURATION", such as "1234: done — #12 implement, started 2026-10-14 12:00:00
  UTC, ran 12m". WHERE is the run's item, as "#N", or "no item", then a space
  and the run's stage. A run that has no stage has the item alone. On a
  terminal, OUTCOME of a failed run is red, and that of a working run is
  bold.
- **Stage.** For a run in flight, the stage that it is at. For a run that
  ended, the last stage that it was at.
- **One item.** `runs N` lists the runs that held #N. For each, it adds the
  worker, model and effort of its sessions, a line under the run for each
  session: " WORKER: model MODEL, effort EFFORT". `--json`
  also gives the stages that each run went through, with their outcomes, and
  where each setting came from ([Kept](#ending)).
- **Narrowing.** `--stage`, `--since` and `--limit` narrow the list.
  `--stage` keeps the runs that went through that stage. `--since` keeps the
  runs that started at or after a time, or a duration ago. The help of
  `--stage` says "Only the runs that went through this stage."
- **A list that was cut.** A list of runs cut to `--limit` ends with the line
  "left out: N earlier runs; show them with --limit K", where N is how many
  runs it left out, "1 earlier run" where N is 1, and K is how many it would
  show with them. The list in `explain` ends with "left out: N earlier runs;
  show them with lw runs N", with the item's number for N in the command.
- **Outcome.** A run's outcome is one of those under [Ending](#ending), by its
  name, and in JSON by its name in JSON.
- **Duration.** The time from the run's start to its end, waits included.
  For a run in flight, the time so far.
- **Run ID.** A number that Linewright gives the run when it starts, such as
  `1234`. Each run has its own, and it does not change. A command refuses a
  value that is not a run ID with `"X" is not a run ID`, where X is the
  value.

## `lw logs`

`logs N` shows the transcript of the run that works on #N, else of the run
that waits on it. If there is none, it shows that of the latest run on #N that
started a session.

- **Another run.** `--run ID` picks another run.
- **The transcripts.** `logs` shows the run's transcripts as
  [Transcripts](#transcripts) says, as far as text that only
  ever grows allows. `logs --json` gives what the agent gives about them,
  following the agent's own JSON output, and so leaves out the "thought" and
  "worked for" entries, which are Linewright's.
- **Times.** Each entry starts with the time since its session started, as
  h:mm:ss with the hours left out under an hour, such as `2:10` or
  `1:02:10`, not as a duration is shown, so that the entries align.
- **`--verbose`.** It shows the transcripts in full.
- **`--follow`.** It shows the transcripts so far, then follows them, and ends
  when the run ends.
- **Following in JSON.** `logs --json --follow` gives an entry that runs as
  two objects, at the times [Followed](#transcripts) says:
  one as it starts, with what it holds then, and one as it ends, with the
  whole entry.
- **Running in JSON.** Read without following, `logs --json` gives an entry
  still running as one object with what it holds so far and null for the
  rest.
- **The clone.** In `logs --json`, the clone's object holds how long it took
  and, when it failed, the error.
- **Maintenance.** In `logs --json`, the maintenance command's object holds
  the command, its exit status, how long it ran and its output, even where
  the transcript as text wouldn't show the output.
- **Its lines.** `logs` starts each run's transcripts with the line "run:
  ID", or "run: ID (it started no session)" for a run that started none, and
  each session with "session N: started TIME", where N counts the run's
  sessions from 1. A prompt's entry begins with "STAGE: " and a follow-up's
  with "follow-up: ", then the first line of its text. A prompt that no
  stage sent, such as a scorer's, begins with "prompt: ".
- **The first prompt.** A session's first prompt shows in `logs` only with
  `--verbose`. Each later prompt shows always.
- **No session.** For a run that started no session, `logs` says so.

## `lw resume` and `lw discard`

`resume ID` resumes the failed run ID, and `discard ID` discards it
([A failed run](#a-failed-run)).

- **The answer.** Each command returns once `serve` has taken the request.
  `resume` prints "Resumed run ID.", and `discard` prints "Discarded run
  ID." Each exits as the monitoring commands do
  ([Output](operation.md#output)).
- **A run that `serve` refuses.** The command prints the message of the first
  row that fits, and fails.

  | `serve` refuses | Message |
  | --- | --- |
  | a run that does not exist | "No such run ID." |
  | a run that is not failed | "Run ID is not failed." |
  | a run that was discarded | "Run ID was discarded." |
  | to resume a run while another run holds its item | "Run OTHER holds #N.", where OTHER is that run's ID and #N is the item |
  | `serve` is exiting | "`serve` took no request: it is exiting" |

  A request that fails inside `serve` prints the error that `serve` gives.
- **Their help.** `lw resume --help` says "Resume the failed run ID: it goes
  on from where it failed." `lw discard --help` says "Discard the failed run
  ID: its clone is removed, and it cannot be resumed." The help of `--json`
  says "Print serve's answer as JSON, as it sent it."

## `lw export`

`export ID DIR` writes run ID into DIR in the form that the output of a
trial gives its run. That is the outcome of the run and the record of each
session ([The output of a trial](benchmarks.md#the-output-of-a-trial)).

- **DIR.** Linewright makes DIR if there is none, and refuses a DIR that
  holds anything.
- **A run in flight.** Linewright writes the run as it is when the command
  starts.

## Screens

| Screen | Reached from                                                                                 | Purpose                                                                    |
| ------ | -------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| Runs   | the navigation ([Shell](shell.md)), and the last row of Item's runs ([Item](board.md#item)) | find a run                                                                 |
| Run    | a run in a list of runs, on Benchmark, or "Filed by" or Waiting for on Item ([Item](board.md#item)) | read a run's stages and transcripts, follow a run in flight, resume or discard a failed run, and capture a run as a task |
| Discard run | "Discard" on Run                                                                        | confirm discarding a failed run                                            |

### Runs

- **Address.** `/runs`.
- **Layout.** The list of runs.
- **The list of runs.** A [table](components.md#table):
  - Name: "Runs", which the screen does not show.
  - Filters: Item and Since, each an `input`, and Stage, a `select`. They keep
    the runs that held the item, that went through the stage, and that
    started since the time. Stage lists the stages that a run went through,
    in the order of their names.
  - Columns: those of the table below. Duration aligns right, and the others
    left.
  - Rows: a row per run, newest first.
  - A row's screen: the run's [Run](#run).
  - A stage that is not a name. Where the address names a Stage that is not a
    stage's name, Linewright refuses it. The message is the text between
    double quotes, a space, then the name's problem
    ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)).

| Column   | Holds                                                                                          |
| -------- | ---------------------------------------------------------------------------------------------- |
| Outcome  | the run's outcome, as a [status badge](components.md#status-badge)                             |
| Run      | the run ID                                                                                     |
| Item     | the run's item, as an [item name](components.md#item-name); empty for a run without an item    |
| Stage    | the run's stage ([`lw runs`](#lw-runs))                                                        |
| Started  | when the run started                                                                           |
| Duration | the run's duration                                                                             |

### Run

- **Address.** `/runs/ID`.
- **Layout.** The heading at the top, then why the run failed, then the run's
  stages, then the run's transcripts ([Transcripts](#transcripts)).
- **Heading.** A [heading](components.md#heading):
  - Icon: `command-line`.
  - Title: "Run" and the run ID, such as "Run 1234", then "(it started no
    session)" for a run that ended without a session.
  - State: the [status badge](components.md#status-badge) of the run's
    outcome ([Ending](#ending)).
  - Line: the run's item, an
    [item name in text](components.md#item-name-in-text). For a run without an
    item, it is what started the run: "schedule" for `cron_fired`, "workflow
    run", "check suite", "commit status" or "push".
- **Why the run failed.** A failed run has a
  [notice](components.md#notice) that shows as failed:
  - Text: "Run failed: REASON", where REASON is the reason
    ([Ending](#ending)).
- **The stages.** A [table](components.md#table):
  - Name: "Stages", which the screen does not show.
  - Columns: those of the table below. Duration aligns right, and the others
    left.
  - Rows: one row for each time that the run came to an agent stage or a
    wait, in order. A stage that a loop repeated has a row for each round.

  | Column   | Holds                                                                    |
  | -------- | ------------------------------------------------------------------------ |
  | Stage    | the stage's name                                                         |
  | Outcome  | the stage's outcome, by its name in the pipeline                         |
  | Outputs  | each issue and pull request that the outputs of its result made, each an [item name](components.md#item-name), one under another, `gap-1` apart, in the order in which they were made; empty where they made none |
  | Started  | when the run came to the stage                                           |
  | Duration | how long the run was at the stage, or has been so far                    |

  - **The stage that the run is at.** Its Outcome is a
    [status text](components.md#status-text): "working" for an agent stage,
    which shows as in flight, and "waiting" for a wait, which shows as
    paused.
  - **Where the run failed.** The Outcome of the last stage that a failed
    run was at is a [status text](components.md#status-text), "failed",
    which shows as failed.
  - **Where the run was cancelled.** The Outcome of the last stage that a
    cancelled run was at is a [status text](components.md#status-text),
    "cancelled", which shows as cancelled.
- **Resume.** A failed run that can be resumed
  ([A failed run](#a-failed-run)) has "Resume", a
  [button](components.md#button), the first of the screen's buttons
  ([Shell](shell.md)). It resumes the run:
  - Icon: `play`.
  - Label: "Resume".
- **After "Resume" or "Discard".** The screen stays, with a
  [success message](components.md#success-message) under the screen's
  buttons: "Resumed run ID." or "Discarded run ID."
- **A refusal on the screen.** Where Linewright refuses to resume or to
  discard the run, a [notice](components.md#notice) that shows as failed
  stands under the screen's buttons, with the text "Not resumed" or "Not
  discarded", then the message of the refusal as `lw resume` prints it
  ([`lw resume` and `lw discard`](#lw-resume-and-lw-discard)).
- **Discard.** A failed run that was not discarded has "Discard", a
  [button](components.md#button), with the screen's buttons, after "Resume".
  It opens [Discard run](#discard-run):
  - Icon: `trash`.
  - Label: "Discard".
- **The transcripts.** A [transcript](components.md#transcript), verbose while
  the verbose switch is on.
- **The verbose switch.** A daisyUI `toggle`, set once for the screen.
- **Following.** A run in flight is followed. The screen stays at the bottom
  until the reader scrolls up, and then offers "Jump to the latest entry", a
  [button](components.md#button) with `shadow-md`, fixed at the bottom right
  of the screen, `bottom-6` and `right-6`:
  - Icon: `arrow-down`.
  - Label: "Jump to the latest entry".
- **Capturing.** A run that can be captured
  ([Capturing](benchmarks.md#capturing)) has "Add task", a
  [button](components.md#button), the last of the screen's buttons
  ([Shell](shell.md)). It opens a [form dialog](components.md#form-dialog):
  - Title: "Add task to a benchmark".
  - Fields: those of the table below.
  - The dialog's button: "Add task".

  | Field          | Holds                                                                                                   |
  | -------------- | ------------------------------------------------------------------------------------------------------- |
  | Benchmark      | a choice of the benchmarks that can take the run ([Capturing](benchmarks.md#capturing)): those of the whole pipeline, and those of a stage that the run went through; then "New benchmark" |
  | Benchmark name | the name of the new benchmark, shown while "New benchmark" is chosen                                    |
  | Target         | the target of the new benchmark, shown while "New benchmark" is chosen: a `select` of "Whole pipeline", then the agent stages that the run went through, in the order in which it first came to each. It starts on "Whole pipeline" |
  | Name           | the task's name ([Names and IDs](benchmarks.md#names-and-ids))                                          |
  | Criteria       | the criteria                                                                                            |

  - **A new benchmark's refusals.** Linewright refuses a new benchmark as on
    [New benchmark](benchmarks.md#new-benchmark).
  - **What was made.** A [success message](components.md#success-message):
    "Captured run ID as the task NAME in the benchmark BENCHMARK." For a new
    benchmark, it is "Captured run ID as the task NAME in the new benchmark
    BENCHMARK." BENCHMARK links to the benchmark's Tasks.

### Discard run

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Discard run ID? This removes its unpushed work."
  - The button that turns it down: "Cancel".
  - The button that goes ahead: "Discard".

## Out of scope

- Resuming, after a restart, a session that was waiting out the usage limit.
- Slowing down as the usage limit approaches, before a session reaches it.
- Telling the agent that its session's maintenance command failed.
- A teardown command, run as a clone is removed to release what lives outside
  it, such as a container its maintenance command started.
- A bound on how long a plain clone of a branch takes, which the network sets.
- Keeping a run's clone during a wait.
- Stopping a run in Linewright's UI, with a command or with a label.
- Stopping a working run so that the run of a new event can start at once.
- Resuming a failed run without a person.
- Removing the clone of a failed run because of its age.
- Removing old runs, with their transcripts and attachments.
- Showing what a run cost, on Runs and Run or in the output of `runs` and
  `logs`.
- A link of its own to each transcript entry.
- Pricing tokens at prices other than the harness's own.

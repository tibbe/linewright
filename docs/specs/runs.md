# Runs

Work on one issue takes many steps and can take days. One agent designs the
change, and another agent builds the change. The checks run, and a reviewer may
ask for changes. A person who wants to know what Linewright does with an issue,
or why Linewright stopped, needs one place to look.

That place is the run. A run starts at an event, such as a label on an issue.
The run is Linewright's work from that event, through each stage of the
pipeline, until no stage follows. Linewright keeps every run, with the stages
that the run went through, what each agent did and how the run ended. The same
rules hold for every run, whatever the pipeline of the run. The rules say how
many runs work at the same time and how long a session may work. The rules also
say what happens when a run cannot finish.

For example, an operator sees that issue #43 has been open for two days. The
operator wonders whether anything happens on #43. The run on #43 shows that the
implement stage opened a pull request yesterday. The run also shows that the
checks failed once and that the run fixed the failure. Last, the run shows that
the run now waits for the checks again.

## User Stories

1. As an operator, I want Linewright to work on several items at once, up to a
   ceiling that I set, so that I choose the throughput.
2. As an operator, I want a run that cannot finish to say why on its item, so
   that nothing stalls silently.
3. As an operator, I want Linewright to retry a failure only when a retry could
   help, so that Linewright spends no session on a run that must fail again.
4. As an operator, I want Linewright to wait out the usage limit and then carry
   on where Linewright stopped, so that the usage limit costs no work and needs
   no person.
5. As an operator, I want Linewright to keep the outcome and the transcript of
   each run, so that I can see what Linewright did and why.
6. As a maintainer, I want an agent's comments and pull requests to show the
   screenshots and videos that the agent made, so that I see what a change
   does, and I do not have to run the change.
7. As an operator, I want to know what each session of a run cost, so that I
   see where the time and the tokens go.
8. As an operator, I want to follow what an agent does while the agent works,
   so that I can tell an agent that works hard from an agent that is stuck.
9. As an operator, I want to see what Linewright did on an item before, with
   each run's outcome and transcript, so that I understand how the item got to
   where it is now.
10. As a maintainer, I want to read the transcripts of agents, so that I can
    tune the skills and the instructions of the repository.
11. As an operator, I want a run that waits, such as for checks, not to count
    toward my ceiling, so that new work can start while other work waits.
12. As an operator, I want a restart to lose no run, so that I can upgrade
    Linewright while runs wait.
13. As an operator, I want to resume a failed run where the run stopped, with
    the work that the run had, so that a failure near the end does not cost the
    whole run.

## A run

A run starts when an event happens that has an entry in the pipeline's `on`,
such as when someone adds a label to an issue
([What starts a run](pipeline.md#what-starts-a-run)). The run begins at the
stage that the entry names. Then the run goes from stage to stage as the
pipeline says. The run ends when no stage follows.

- **The run's item.** The run's item is the issue or the pull request that the
  event was about. The run works on that item until the run ends. A run whose
  event has no item has no item ([Events](store.md#events)).
- **The run's pull request.** A run that opens a pull request works on that
  pull request too. Where the run's item is a pull request, that item is the
  run's pull request.
- **Working and waiting.** A run that has not ended is in flight. A run in
  flight is waiting while the run is at a wait, such as a wait for checks
  ([Waits](pipeline.md#waits)). At all other times, a run in flight is working.
- **The run's stage.** For a run in flight, the run's stage is the stage that
  the run is at. For a run that ended, the run's stage is the last stage that
  the run was at. Where that stage is inside one or more groups, the run's
  stage is the outermost group that contains it ([Groups](pipeline.md#groups)).
  For example, a run at `fix-ci`, inside the loop `fix-checks` and the group
  `implement`, has the stage `implement`.

## One run at a time

At most one run works on an issue or a pull request. At most one run waits on a
pull request.

- **What a run holds.** While a run works, the run holds its item and its pull
  request, from the start of the run to the end of the run. At a wait, the run
  holds neither the item nor the pull request. So an event on the item or on the
  pull request starts a run, as if no run held that item. For example, a run
  starts on issue #43 and opens pull request #50. The run holds #43 and #50
  until the run comes to a wait.
- **A later wait.** A run can come to a wait on a pull request while another run
  waits on that pull request. Then Linewright cancels the other run.
- **A wait that ends while another run holds the item.** The run that waited
  goes on once the other run ends. The run that waited goes ahead of the events
  that wait for the other run.
- **An event on an item that a run holds.** Where an entry of `on` would start a
  run on an item that a run holds, the entry's `overlap` says what happens
  ([What starts a run](pipeline.md#what-starts-a-run)):

  | `overlap` | What happens |
  | --- | --- |
  | `queue` | The event waits until the run that holds the item ends or comes to a wait. Then Linewright handles the event as if the event had just happened. Where several events wait, Linewright handles the events in the order in which the events happened. |
  | `skip` | Linewright drops the event. |

- **Runs without an item.** A run without an item holds the entry of `on` that
  started the run, in the same way as a run holds its item. For example, a
  schedule can reach one of its times while the last run of the entry is in
  flight. Then that time follows the entry's `overlap`.

## Where a run works

The agents of a run work in a clone of the repository, on a branch.

- **The branch.** A run on an issue works on a branch that Linewright makes for
  that issue from the default branch. A later run on the same issue goes on from
  that branch. A run on an open pull request works on the branch of the pull
  request. Any other run works on the default branch as the default branch is,
  and has no branch of its own. For example, a run that a schedule or a merged
  pull request started is such a run.
- **The branch's name.** The name is `linewright/NUMBER-SLUG`, such as
  `linewright/42-fix-login`. NUMBER is the issue's number. SLUG is the issue's
  title at the time when Linewright makes the branch, changed in these steps:
  1. Linewright writes the title in lowercase.
  2. Linewright makes each sequence of characters other than ASCII letters and
     digits one `-`.
  3. Linewright cuts the title to 40 characters.
  4. Linewright removes each `-` at either end.

  Where SLUG is empty, the name is `linewright/NUMBER`. A later run on the issue
  takes the branch with the issue's number, whatever the title of the issue is
  at that time.
- **The clone.** A run has one clone. Linewright makes the clone when the first
  agent stage of the run starts, with the run's branch checked out
  ([Environment](sessions.md#environment)). Every session of the run works in
  that clone.
- **During a wait.** Linewright removes the clone when the run starts to wait.
  Linewright makes a new clone if an agent stage follows the wait. A session
  that goes on after a wait goes on in the new clone.
- **At the end.** Linewright removes the clone when the run ends as done or
  cancelled. A failed run keeps its clone ([A failed run](#a-failed-run)).
  Linewright also removes a clone that Linewright could make only partway.
- **Clones that belong to no run.** When Linewright starts, Linewright removes
  every clone that belongs to no run in flight and to no failed run. An example
  is a clone that Linewright was removing when Linewright exited
  ([Stopping](operation.md#stopping)). Linewright does this removal alongside
  its other work. Linewright logs the clones when the removal begins. Linewright
  logs how long the removal took when the removal ends.

An agent stage goes through these steps:

1. Linewright makes the run's clone, if the run has no clone.
2. The maintenance command runs in a clone that Linewright just made
   ([Maintenance](#maintenance)).
3. Linewright sends the stage's prompt ([Contract](#contract)) to the session
   of the stage's worker ([Workers](pipeline.md#workers)).
4. The agent ends the stage with a result. Linewright makes the outputs that
   the result asks for ([Outputs](store.md#outputs)).

- **1a. Linewright cannot make the clone.** The stage ends as an
  infrastructure failure ([Ending](#ending)).
- **2a. The maintenance command does not exit with status 0.** Linewright sends
  the prompt to the agent all the same.

## Maintenance

The maintenance command runs in every new clone. The maintenance command gets
the clone ready for the agent. For example, the command installs what the
branch of the clone needs.

- **The command.** The maintenance command is the `maintenance` setting
  ([Configuration](operation.md#configuration)). `bash` runs the command in the
  root of the clone, with nothing on the command's standard input. The command
  runs with the environment variables of the session that is about to work in
  the clone ([Environment variables](sessions.md#environment-variables)). Where
  the `maintenance` setting is empty, nothing runs.
- **When.** The command runs once, as soon as Linewright makes the clone, on the
  branch that the clone has checked out.
- **What the command leaves running.** Processes that the maintenance command
  leaves running end once the run is done with the clone.
- **The output.** Linewright keeps the output of the command with the
  transcript of the session of the stage for which Linewright made the clone
  ([Transcripts](#transcripts)).

## Performance

Linewright copies the environment and removes clones within a margin of the
fastest known way.

- **The fastest known way.** The fastest known way is the fastest way that
  works on the host's filesystem, among the ways that the host's platform
  documents or that other software uses.
- **The margin.** A copy of the environment
  ([Environment](sessions.md#environment)), or the removal of a clone, takes at
  most 1.2 times as long as the fastest known way.

## Contract

The prompt and the result schema of a stage come from the pipeline
([Stages](pipeline.md#stages)). Linewright fills in the placeholders of the
prompt. Linewright tells the session what shape the result must have, and
Linewright reads the result. The prompt says what the agent does between these
steps.

- **Placeholders.** A prompt can use three placeholders. When Linewright sends
  the prompt, Linewright puts the value of each placeholder in place of the
  placeholder. A prompt that uses any other placeholder is a file that
  Linewright cannot use ([Linewright's files](repository.md#linewrights-files)).

  | Placeholder | Value                                                                                                                                                                   |
  | ----------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
  | `{{facts}}` | [`prompts/parts/facts.md`](prompts/parts/facts.md), filled in |
  | `{{item}}`  | what the run holds: the run's issue, the run's pull request or both, as JSON ([Items](store.md#items))                                                                  |
  | `{{event}}` | what started the run, as JSON ([Events](store.md#events))                                                                                                               |

- **The JSON.** The store area defines the shape of each JSON value. Linewright
  writes each JSON value with an indent of two spaces. Linewright writes the
  keys of each object in the order in which the schema lists the keys.
  Linewright puts nothing around the value, such as a code fence. The prompt
  gives what goes around the value.
- **Up to date.** Linewright reads the values when Linewright sends the prompt.
  So a later stage of the same run sees the item as the item is at that later
  time.
- **Linewright's own prompts.** The files of `prompts/` hold what Linewright
  says to a session in Linewright's own words. These files are Linewright's own,
  and a repository does not copy these files. Linewright sends the files of this
  table to the sessions of a run. Linewright sends a scorer the files of
  [Scoring](benchmarks.md#scoring). Linewright fills in each placeholder as the
  table says.

  | File | Linewright sends the file | The file's placeholders |
  | --- | --- | --- |
  | [`prompts/parts/facts.md`](prompts/parts/facts.md) | as `{{facts}}` | `{{repo}}`: the repository, as OWNER/NAME. `{{default_branch}}`: the default branch of the repository. `{{attachments}}`: `attachments.md`, filled in |
  | [`prompts/parts/attachments.md`](prompts/parts/attachments.md) | in `facts.md` | `{{directory}}`: the session's attachments directory. `{{kinds}}`: the extensions of the kinds that Linewright attaches ([Attachments](#attachments)). `{{videos}}`: the extensions of videos. Each list is in the order of [Attachments](#attachments), with each extension in backticks, and with the extensions joined by ", " |
  | [`prompts/parts/result.md`](prompts/parts/result.md) | after the prompt of each stage | `{{schema}}`: the result schema against which Linewright checks the result ([Results](pipeline.md#results)), as one JSON Schema whose `$ref`s stay as they are |
  | [`prompts/follow-ups/result-error.md`](prompts/follow-ups/result-error.md) | with a result that Linewright sends back to the session | `{{error}}`: each reason for which the result failed, joined by "; " |
  | [`prompts/follow-ups/usage-limit-reset.md`](prompts/follow-ups/usage-limit-reset.md) | to a session that carries on after the usage limit ([Usage limit](#usage-limit)) | |
  | [`prompts/parts/no-json-object.md`](prompts/parts/no-json-object.md) | as the reason when the result is not a JSON object alone | |
  | [`prompts/parts/no-outcome.md`](prompts/parts/no-outcome.md) | as the reason when the result has no `outcome` | `{{outcomes}}`: the outcomes that the schema allows, as a list ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)) |
  | [`prompts/parts/unknown-outcome.md`](prompts/parts/unknown-outcome.md) | as the reason when the result's `outcome` is not one that the schema allows | `{{outcome}}`: the `outcome`. `{{outcomes}}`: as in `no-outcome.md` |
  | [`prompts/parts/too-many-outputs.md`](prompts/parts/too-many-outputs.md) | as the reason when the result asks for more of an output than the output's `max`, but for `assign_to_user` and `add_reviewer` | `{{output}}`: the output's `type`. `{{count}}`: how many of the output the result asks for. `{{max}}`: the output's `max` |
  | [`prompts/parts/too-many-accounts.md`](prompts/parts/too-many-accounts.md) | as the reason when the result names more accounts and teams with `assign_to_user` or `add_reviewer` than the output's `max` ([Outputs](store.md#outputs)) | `{{output}}`: the output's `type`. `{{count}}`: how many accounts and teams the result names with the output. `{{max}}`: the output's `max` |
  | [`prompts/parts/duplicate-id.md`](prompts/parts/duplicate-id.md) | as the reason when two outputs have the same `output_id`, or the same `temporary_id` | `{{key}}`: `output_id` or `temporary_id`. `{{id}}`: the value of the key |
  | [`prompts/parts/unknown-id.md`](prompts/parts/unknown-id.md) | as the reason when an output names a `temporary_id` that no `create_issue` of the result has | `{{id}}`: that `temporary_id` |
  | [`prompts/parts/unknown-dependency.md`](prompts/parts/unknown-dependency.md) | as the reason when a `depends-on` names an `output_id` that no output of the result has | `{{id}}`: that `output_id` |
  | [`prompts/parts/dependency-cycle.md`](prompts/parts/dependency-cycle.md) | as the reason when outputs depend on each other in a cycle ([How Linewright makes the writes](store.md#how-linewright-makes-the-writes)), once for each group | `{{cycle}}`: the outputs of one cycle of the group, each as `outputs[N]` in backticks, joined by " → ". N is the place of the output in the list, counted from 0. Each output depends on the next output, or is in one step with the next output. The first output is the output of the cycle that is first in the list. The last output is that output again. A review that has no place in the list does not show. Linewright takes the shortest cycle that contains the group's first output in the list. Two cycles can be equally short. Linewright then finds the first place where the two cycles differ, and takes the cycle whose output at that place is earlier in the list |
  | [`prompts/parts/unknown-type.md`](prompts/parts/unknown-type.md), [`prompts/parts/no-types.md`](prompts/parts/no-types.md) | as the reason when an `issue_type` is not one of the repository's issue types: the first file where the repository has issue types, the second file where the repository has none | `{{type}}`: the `issue_type`. `{{types}}`: the repository's issue types, each in backticks, joined by ", " |
  | [`prompts/parts/unknown-review-comment.md`](prompts/parts/unknown-review-comment.md) | as the reason when a `comment_id` is no review comment of the pull request | `{{id}}`: the `comment_id` |
  | [`prompts/parts/unknown-thread.md`](prompts/parts/unknown-thread.md) | as the reason when a `thread_id` is no thread of the output's pull request | `{{thread}}`: the `thread_id` |
  | [`prompts/parts/unknown-thread-any.md`](prompts/parts/unknown-thread-any.md) | as the reason when the output's `target` is `"*"`, and a `thread_id` is no thread of a pull request of the repository | `{{thread}}`: the `thread_id` |
  | [`prompts/parts/status-closes.md`](prompts/parts/status-closes.md), [`prompts/parts/status-reopens.md`](prompts/parts/status-reopens.md) | as the reason when a `set_issue_status` would close an open issue without `allow-close`, or open a closed issue without `allow-reopen` ([Outputs](store.md#outputs)) | `{{status}}`: the `status`. `{{number}}`: the issue's number |
  | [`prompts/parts/held-credential.md`](prompts/parts/held-credential.md) | as the reason when the work to push holds a secret ([Secrets](operation.md#secrets)) | `{{commit}}`: the commit that adds the secret. `{{variable}}`: the variable whose value the secret is. `{{file}}`: the file that holds the secret |
  | [`prompts/parts/pushed-secret.md`](prompts/parts/pushed-secret.md) | as the reason when GitHub refuses a push over a secret | `{{secrets}}`: each secret that GitHub found, as `pushed-secret-found.md`, joined by "; " |
  | [`prompts/parts/pushed-secret-found.md`](prompts/parts/pushed-secret-found.md) | in `pushed-secret.md` | `{{kind}}`: the kind of secret, as GitHub names the kind. `{{commit}}`: the commit. `{{path}}`: the file |
  | [`prompts/parts/pushed-over.md`](prompts/parts/pushed-over.md) | as the reason when the store refuses a push that would remove commits that someone else pushed ([Outputs](store.md#outputs)) | `{{commits}}`: those commits, each commit as its ID in backticks, joined by ", " |
  | [`prompts/parts/attachment-invalid-url.md`](prompts/parts/attachment-invalid-url.md) | as the reason when a reference to an attachment is not a valid URL string, or has a host, a query or a fragment ([Attachments](#attachments)) | `{{file}}`: the reference, as the result writes the reference |
  | [`prompts/parts/attachment-outside.md`](prompts/parts/attachment-outside.md) | as the reason when the path is not in the attachments directory | `{{file}}`: the path |
  | [`prompts/parts/attachment-not-a-file.md`](prompts/parts/attachment-not-a-file.md) | as the reason when the path is in the directory but is not a regular file in the directory | `{{file}}`: the path |
  | [`prompts/parts/attachment-kind.md`](prompts/parts/attachment-kind.md) | as the reason when the file is not of a kind that Linewright attaches | `{{file}}`: the path. `{{kinds}}`: as in `attachments.md` |
  | [`prompts/parts/attachment-refused.md`](prompts/parts/attachment-refused.md) | as the reason when GitHub refuses the file | `{{file}}`: the path. `{{reason}}`: GitHub's reason |
  | [`prompts/parts/attachment-secret.md`](prompts/parts/attachment-secret.md) | as the reason when the file holds a secret | `{{file}}`: the path. `{{variable}}`: the variable whose value the file holds |
- **Everything else.** Linewright gives a prompt nothing more. The agent itself
  reads from the store anything else that the agent needs. Examples are the
  checks that fail and the logs of those checks, another issue or the diff of a
  pull request ([What a session has](sessions.md#what-a-session-has)).
- **The result schema.** Linewright sends the result schema of each stage after
  the stage's prompt, in [`prompts/parts/result.md`](prompts/parts/result.md).
- **Work in the background.** A turn ends only when no work that the agent of
  the turn started in the background still runs.
- **The result.** The agent ends the stage with the last message of the agent's
  turn. That message is a JSON object alone.
- **Checked first.** Linewright checks the result against the schema before
  Linewright makes any output of the result. Linewright also checks what the
  outputs give, where Linewright can do so before Linewright writes. For
  example, Linewright checks that each `max` holds, that each review comment of
  a reply exists and that the work to push holds no secret
  ([Secrets](operation.md#secrets)).
- **A result that Linewright cannot use.** Linewright sends a result that fails
  a check back to the session, with the reason. Linewright also sends back a
  result with an output that the store refuses for a reason that the session can
  fix. An example is a push that GitHub refuses over a secret. Where the result
  does not match the result schema, each message of the schema's validator is a
  reason. The agent answers again. Then Linewright makes each output of the new
  result
  ([How Linewright makes the writes](store.md#how-linewright-makes-the-writes)).
  Linewright sends a result back at most `result-retries` times for a stage.
  After that, the run fails ([Ending](#ending)).
- **An issue that the result files.** An issue that the result files has no
  number while Linewright checks the result. A reason that would contain the
  number of such an issue contains the issue's `temporary_id` instead, exactly
  as the output writes the `temporary_id`. For example, a reason says "the
  issue #lw_abc12".
- **The reasons that a result fails its schema.** The reasons are those of the
  first row of this table that fits:

  | The result | The reasons |
  | --- | --- |
  | has an `outcome` that the schema does not allow | [`prompts/parts/unknown-outcome.md`](prompts/parts/unknown-outcome.md) |
  | has no `outcome` | [`prompts/parts/no-outcome.md`](prompts/parts/no-outcome.md) |
  | breaks the schema at a place in the result | for each message of the validator, "`POINTER`: MESSAGE", where POINTER is the place as a JSON Pointer |
  | breaks the schema in the result as a whole | each message of the validator, as the validator gives the message |

## Attachments

Markdown that Linewright posts to GitHub from a session's result shows the
attachments that the Markdown refers to.

- **The directory.** Each session has an attachments directory of its own,
  outside the session's clone.
- **Kinds.** Linewright attaches images and videos. Linewright tells the kind of
  a file by the file's extension, in any letter case: `.png`, `.jpg`, `.jpeg`,
  `.gif`, `.webp`, `.svg`, `.mp4`, `.mov` and `.webm`.
- **References.** A reference is the destination of a Markdown image or link, or
  the `src` of an HTML `img`. A reference refers to an attachment when the
  reference is a file URL or an absolute path. A file URL has the scheme `file`,
  in any letter case. An absolute path starts with one `/`. Linewright changes
  no other reference, and no mention outside a reference.
- **How Linewright reads a reference.** Linewright reads a reference with the
  parser of the [URL Standard](https://url.spec.whatwg.org/#concept-url-parser),
  with `file:///` as the base. The path of the attachment is the URL's path,
  percent-decoded. Linewright reads a Markdown destination as CommonMark reads a
  destination. So a space between the angle brackets of a destination is a
  space in the path.
- **Refused.** Linewright sends the result back to the session
  ([Contract](#contract)) when a reference to an attachment fails one of these
  tests:
  - An HTML `src` is a
    [valid URL string](https://url.spec.whatwg.org/#valid-url-string), such as
    a string with no space in it.
  - The URL has no host, no query and no fragment. The parser reads
    `localhost` as no host.
  - The path is a regular file in the directory, of a kind that Linewright
    attaches. A missing file or a symlink is not a regular file.
  - GitHub takes the file. GitHub can refuse a file, such as for the file's
    size.
- **Posting.** Linewright uploads each attachment that the posted Markdown
  refers to, as a GitHub attachment. Linewright uploads each attachment once,
  however many references the attachment has. Linewright puts the GitHub URL in
  place of each file URL. Where the Markdown embeds a video alone in a
  paragraph, Linewright puts the bare URL of the video in place of the embed.
  Where the Markdown embeds a video anywhere else, Linewright puts a link to the
  video in place of the embed.
- **Uploads first.** When Linewright applies a result, Linewright uploads the
  attachments of the result before any other write of the result, the push
  included.
- **Unused uploads.** Linewright can upload an attachment for a result and then
  not post the result. Then Linewright leaves the attachment unused.

## Limits

Two limits bound what runs cost: how many runs work at the same time, and how
long a session may work.

- **Concurrency.** At most `max-runs` runs work at the same time. While
  `max-runs` runs work, Linewright queues a run that is about to start, or to go
  on after a wait or a resume. The run stays in the queue until one of the runs
  that work stops work.
- **Session timeout.** A session may work for at most `session-timeout`. The
  session timeout covers all the stages that the session works on. The timeout
  counts only the time that the session works. The time between two stages of
  the session does not count. The timeout bounds what a run costs and ends a
  session that stalls. So Linewright does not try a run again when the run's
  session reaches the timeout. The run fails, and Linewright's comment says so
  ([Ending](#ending)).

## Cost

The cost of a session is how long the session ran, the tokens that the session
used for each model, and what those tokens cost. The cost of a run is the sum
of the costs of the run's sessions.

- **Time.** The time of a session is the time that the session timeout counts
  ([Limits](#limits)).
- **Tokens.** Linewright counts four kinds of tokens: input, output,
  cache-write and cache-read tokens.
- **Money.** The cost of the tokens is the estimate in US dollars that the
  harness gives. The operator can pay a different amount, for example under a
  subscription.
- **Stages.** The cost of an agent stage is the cost of the turns that worked
  on the stage, in the stage's session. These turns are the turn that the
  stage's prompt started, and each turn that a result sent back started
  ([Contract](#contract)). A wait runs no session and has no cost.
- **Groups.** The cost of a group is the sum of the costs of the agent stages
  inside the group, at any depth, that the run went through
  ([Groups](pipeline.md#groups)). Where the run went through no agent stage in
  the group, the group's time, tokens and money are zero.
- **Follow-ups and sub-agents.** The cost of a session includes the follow-ups
  and the sub-agents of the session. Linewright counts each request to the
  model one time.
- **Run totals.** For a run, Linewright adds up the tokens and the cost of the
  tokens, for each model and for all the models. A run without a session used
  no tokens.
- **Missing figures.** A figure that the harness does not give is absent, not
  zero. For example, the harness gives no figures for a session that crashed.
  The harness also gives no cost for a model that the harness cannot price. A
  sum with an absent part is absent, and the other sums stay. A session without
  figures makes absent every sum of tokens and of money of the session's run.
  The reason is that the session can have used any model.

## Ending

A run is in flight until the run ends. A run ends in one of three ways: no stage
follows, the run fails, or Linewright cancels the run. The outcome of a run says
how the run ended, or says that the run is in flight. Each outcome has a name in
JSON.

| Outcome   | In JSON     | Meaning                                                                                                              | Shows as ([Status](design_system.md#status)) |
| --------- | ----------- | -------------------------------------------------------------------------------------------------------------------- | --------- |
| done      | `done`      | The run came to its end: no stage followed.                                                                          | done      |
| failed    | `failed`    | The run could not go on. A person can resume the run ([A failed run](#a-failed-run)).                                | failed    |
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
| waiting | what the run waits for happens while another run holds the run's item | waiting | the run goes on once the other run ends ([One run at a time](#one-run-at-a-time)) |
| waiting | what the run waits for happens, and an agent stage follows | working | as under [Where a run works](#where-a-run-works) |
| waiting | what the run waits for happens, and a wait follows | waiting | |
| waiting | what the run waits for happens, and no stage follows | done | |
| waiting | the wait's deadline passes | failed | as under "A run that fails" below |
| waiting | a person stops the run, or another run comes to a wait on the run's pull request ([One run at a time](#one-run-at-a-time)) | cancelled | |
| failed | a person resumes the run | working, or waiting where the run failed at a wait | as under [A failed run](#a-failed-run) |
| failed | a person discards the run, or the run's item closes after the run started | failed | as under [A failed run](#a-failed-run) |

- **A run that fails.** A run fails when one of these things happens:
  - A session ends unexpectedly.
  - A wait passes its deadline.
  - A loop runs out of rounds.
  - An output fails.
  - The run lacks the pull request that an output or a wait needs.
  - A read of GitHub that the run needs fails.

  Linewright records the reason with the run. If the run has an item,
  Linewright also comments on the item and adds the `ready-for-human` label to
  the item. Linewright words the reason as in the first row of this table that
  fits.

  | What happened | The reason |
  | --- | --- |
  | a session reached its `session-timeout` | "it timed out after DURATION", where DURATION is the `session-timeout`, such as "30m" |
  | Linewright could not use a session's result, after Linewright sent results back `result-retries` times ([Contract](#contract)) | "its result was not accepted: WHY", where WHY is each reason for which the session's last result failed, joined by "; " |
  | a session failed on its infrastructure, and again on the retry ([Retries](#ending)) | "it failed on its infrastructure: ERROR", where ERROR is what the part that failed gives, such as the harness's API |
  | a read of GitHub that the run needed failed, and again on the retry ("GitHub fails" below) | "the request to GitHub failed: ERROR", where ERROR is what GitHub gives |
  | the harness ended a session with an error | "the harness ended it with `KIND`", where KIND is the harness's name for the error, such as `error_max_turns` |
  | the harness stopped without a result, such as in a crash | "the harness stopped without a result" |
  | a wait for `checks` passed its deadline | "the checks did not finish within DEADLINE: CHECKS", where CHECKS names the checks that still run |
  | a wait for `merge-allowed` passed its deadline | "the merge was not allowed within DEADLINE: WHY", where WHY is what the store requires |
  | a loop ran out of rounds | "the loop `NAME` did not end in ROUNDS rounds" |
  | an output or a wait needed a pull request, and the run has no pull request | "`NAME` needs a pull request, and the run has none", where NAME is the output's `type`, or the stage of the wait |
  | outputs failed, each output again on its retry if Linewright retried the output ([Retries](#ending)) | "outputs failed: LIST", where LIST is each output that failed, as "`TYPE`: ERROR", joined by "; ". ERROR is what the store gives, the text under [Retries](#ending) for a failure that a retry cannot change, or "`ID` did not succeed" for an output that depends on the output `ID` |
  | a push was refused over a secret, and no stage's result applies | "a push was refused over a secret where no stage's result is applied" |

  Where a wait passes its deadline, CHECKS or WHY is the text of the first row
  of this table that fits:

  | What the wait lacks | CHECKS or WHY |
  | --- | --- |
  | the wait's commit is not the head of the pull request | "the head of the pull request is not COMMIT", where COMMIT is the wait's commit, as the commit's ID in backticks |
  | a wait for `checks`, and Linewright cannot read which checks the base branch requires | "the checks that the base branch requires could not be read: ERROR", where ERROR is what the store gives |
  | a wait for `checks`, and no check has appeared | "no check has appeared" |
  | a wait for `checks`, and some checks still run | the names of the checks that still run, each in backticks, joined by ", " |
  | a wait for `checks`, and checks that the base branch requires have not reported | "LIST, which the base branch requires, have not reported", where LIST is the names of those checks, each in backticks, joined by ", " |
  | a wait for `checks`, and runs of the store's CI on the commit have not finished | "LIST have not finished", where LIST is the names of the workflows of those runs, each in backticks, joined by ", " |
  | a wait for `merge-allowed`, and the pull request conflicts with the default branch | "the pull request conflicts with the default branch" |
  | a wait for `merge-allowed`, and GitHub requires something | "GitHub requires LIST", where LIST is each requirement's name, joined by " and " |
  | a wait for `merge-allowed`, and GitHub has not said | "GitHub has not said whether the pull request can merge" |

- **The comment.** The comment that Linewright posts on the item of a failed
  run is "The run failed: REASON." Where the run failed on a timeout, the
  comment goes on with " The work may need cutting smaller, or
  `session-timeout` may need to be longer." A session can end unexpectedly with
  a log that is not empty. Then the comment ends with the tail of the log: an
  empty line, then "The end of the session's log:", then an empty line, and
  then the last 40 lines of the log in a code fence. A session can end while
  the maintenance command runs. For such a session, the heading is "The end of
  the maintenance command's output:", and the tail is the tail of the command's
  output.
- **Retries.** Linewright first retries a failure once only when a retry could
  end differently, as a retry of an infrastructure failure could. For a failure
  that a retry cannot change, the comment says what the maintainer can do about
  the failure:

  | A failure that a retry cannot change | The text |
  | --- | --- |
  | a push that GitHub refuses because Linewright's token lacks a permission | "GitHub refused the push for a missing permission: REASON; grant Linewright's token that permission, then resume the run", where REASON is GitHub's reason, which names the permission. The text is the ERROR of the output that pushed |
  | an attachment that GitHub refuses over Linewright's token | "GitHub refused Linewright's token the upload of the attachment `NAME` (REASON). Linewright's token needs write access to the repository, in a classic or fine-grained personal access token, to attach files to what it posts", where REASON is GitHub's reason |
- **GitHub fails.** A request can fail because of GitHub at that moment, not
  because of the request. In such a failure, GitHub does not answer, GitHub
  answers with a server error, or GitHub limits Linewright's requests. Such a
  failure is an infrastructure failure, wherever the failure happens.
  - **A read that a run needs to go on**, such as the read of the item for a
    prompt. Linewright reads once more. Where the second read fails too, the
    run fails.
  - **A poll.** Linewright polls again after `poll-interval`, and no run
    fails.
  - **A wait.** Linewright handles a failed read before the deadline as a
    failed poll. After the deadline, the read is a read that the run needs to
    go on.
  - **The comment and the label of a failed run.** Linewright writes once
    more, and then leaves the item as the item is. The run has failed either
    way, and Linewright shows the reason ([Run](#run)).
- **Stopping.** If Linewright cancels a run while Linewright makes the outputs
  of a result, Linewright first makes the rest of those outputs. After that, a
  cancelled run makes no output.
- **Restarts.** A restart ends no run. A run that waited before the restart goes
  on with the wait. A run that worked before the restart starts again the stage
  that the run was at, in the run's clone. If an earlier stage of the run
  already used the session of the restarted stage's worker, the restarted stage
  goes on in that session. Otherwise, the restarted stage starts a new session.
  The session that the restart ended stays in the run's record. If Linewright
  stopped partway through the outputs of a result, Linewright makes the outputs
  that are left, and makes no output twice.
- **Kept.** Linewright keeps every run across restarts, except the runs that a
  release removes at an upgrade ([Upgrades](architecture.md#upgrades)). For
  each run, Linewright keeps the outcome, the stages that the run went through
  with the outcome of each stage, and what the outputs wrote to the store. An
  example of what the outputs wrote is the issues that the outputs filed. For
  each session, Linewright keeps the transcript, the attachments directory, the
  cost ([Cost](#cost)), and the model and the effort. Linewright keeps the model
  and the effort as the harness reports them, or else as the settings set them.
  Linewright also keeps where each setting came from: the worker, the
  repository, the operator or Linewright's own default.

## A failed run

A run that fails is not lost. Linewright keeps what the run had. A person can
have the same run go on from where the run failed. Or the person can discard
the run.

- **What is kept.** Linewright keeps the run's clone, with the work in the
  clone that the run did not push. Linewright also keeps the run's sessions,
  and the record of the stages that the run completed.
- **Resuming.** A person resumes a failed run with "Resume" on [Run](#run), or
  with `lw resume ID`. The resumed run is the same run, with the same run ID.
  The run starts again at the stage where the run failed. The run does not
  repeat the stages before that stage.
- **The stage that starts again.** An agent stage goes on in the run's clone
  and in the session of the stage's worker. The session gets the full
  `session-timeout` again. A wait gets the full deadline of the wait again. A
  loop counts its rounds again, with the round in which the run failed as the
  first round. Where the run failed at its outputs, the agent of the stage does
  not work again. Linewright makes again the outputs that failed and the
  outputs that depended on those outputs.
- **A resumed run that cannot go on yet.** Where a hold or `max-runs` does not
  let a resumed run go on ([Holds](#holds), [Limits](#limits)), the run stays
  failed until the run goes on. The run goes on once the run can, also after a
  restart. For example, a run that a person resumes during a drain goes on
  after `serve` restarts. A second resume of the run changes nothing.
- **Starting over instead.** An event can still start a new run on the item
  ([What starts a run](pipeline.md#what-starts-a-run)). The new run works in a
  new clone, from the work that was pushed. While the new run holds the item,
  nobody can resume the failed run.
- **Discarding.** A person discards a failed run with "Discard" on
  [Run](#run), or with `lw discard ID`. Linewright removes the run's clone. The
  run stays failed, and nobody can resume the run.
- **A closed item.** The item of a failed run can close after the run started.
  Then Linewright discards the run, unless an output of that run closed the
  item. For example, a run merges its pull request, and the merge closes the
  run's issue. If the run then fails at a later stage, a person can still
  resume the run.

## Holds

A hold keeps runs from work for a while. While a hold is in force, no run that
the hold applies to starts. And no such run goes on after a wait or a resume.
Those runs start, or go on, once the hold ends.

| Hold            | In force                                                                      | Applies to                  | Ends when                |
| --------------- | ----------------------------------------------------------------------------- | --------------------------- | ------------------------ |
| a drain         | `serve` is draining or stopping ([Stopping](operation.md#stopping))           | every run                   | `serve` restarts         |
| the usage limit | a session waits for the usage limit ([Usage limit](#usage-limit))                          | every run                   | no session waits for the usage limit |
| the environment | there is a setup command and no environment ([Building](sessions.md#building)) | every run                  | the environment is built |
| the files       | the repository has never had files that Linewright could use ([Linewright's files](repository.md#linewrights-files)) | every run that is about to start | the default branch has files that Linewright can use |

- **Rank.** The rank of the holds is the order in which the table lists the
  holds. Where more than one hold is in force, a line with room for one hold
  names the first hold in force. A list names each hold in force, in that
  order.

## Usage limit

A session reaches the usage limit when the harness refuses a request of the
session because of the usage limit. The session then waits for the limit to
lift ([Holds](#holds)). If the harness can check whether the limit has lifted,
the session carries on when the harness finds that the limit has lifted. If the
harness can't check, the session carries on at the reset time that the harness
stated.

- **Waiting.** A session that reaches the usage limit has not failed. The
  session waits in its turn. Once the limit lifts, the session carries on.
- **The session timeout.** A session's waits for the usage limit do not count
  toward the session's `session-timeout` ([Limits](#limits)).
- **The reset time.** The reset time that Linewright shows is the last reset
  time that the harness stated. If the limit has not lifted at that time, the
  harness can state a later reset time.
- **A turn that the harness ends.** The harness can end a turn for the usage
  limit and state a reset time. Then the session waits in its clone until that
  time. Then the session resumes as the same session, and Linewright sends the
  session
  [`prompts/follow-ups/usage-limit-reset.md`](prompts/follow-ups/usage-limit-reset.md).
- **A reset time already passed.** When the reset time has already
  passed, the session waits for a short time.
- **No reset time.** A session that waits in its turn with no reset time waits
  as long as the harness waits. Linewright shows no reset time for the session.
  A turn that the harness ends for the usage limit with no reset time is an
  infrastructure failure.
- **Restarts.** At a restart, Linewright forgets the limit.

## Transcripts

- **Where a transcript shows.** [Run](#run) and [`logs`](#lw-logs) each lay out
  a transcript in their own way. Each of the two can show more than the rules
  below.
- **Sessions and turns.** The transcripts of a run show in the order in which
  the sessions of the run started. Where the rules below leave a choice, a
  transcript shows as the agent itself shows a transcript. Each turn after the
  first starts with the prompt or the follow-up that started the turn.
- **Entries.** The agent's messages show in full. Each tool call shows on one
  line. The line has the tool, the call's argument and the call's account. The
  line gives the tool's name as the agent gives the name. The work of a
  sub-agent shows indented under the call that started the sub-agent.
- **A call's argument.** The argument is the input of the call that the table
  below lists. For any other tool, the argument is the first input that is text.
  A call with no such input has an empty argument. Where the argument is a path
  in the session's clone, the argument leaves out the clone's path.

  | Tool | Argument |
  | --- | --- |
  | Bash | `command` |
  | Read, Write, Edit, MultiEdit | `file_path` |
  | NotebookEdit | `notebook_path` |
  | Grep, Glob | `pattern` |
  | Agent, Task | `description` |
  | Skill | `skill` |
  | WebFetch | `url` |
  | WebSearch, ToolSearch | `query` |

- **One line.** A call's argument, a command, and an account that quotes a
  result each show as one line: the first line of the text, cut at 80
  characters. Where that line leaves out some of the text, the line ends with
  "…".
- **A call's account.** The account of a call that returned with no error is the
  first row of the table below that fits. N is a count, and "line", "use" and
  "tool use" take "s" for any N but 1.

  | Call | Account |
  | --- | --- |
  | a Bash command that the agent interrupted | "interrupted" |
  | a Bash command that went on in the background | "moved to the background" |
  | any other Bash command | "exit 0, N lines", or "exit 0, no output" |
  | Read | "N lines", the lines that the call read |
  | Write | "wrote N lines" |
  | Edit, MultiEdit, NotebookEdit | "edited" |
  | Skill | "loaded" |
  | an Agent or Task call whose sub-agent finished | "done, N tool uses", with how many tool calls the sub-agent made |
  | an Agent or Task call whose sub-agent went on in the background | "started in the background" |
  | any other call | the result, as one line, or "done" for an empty result |

- **A failed call.** The account of a call that returned an error is "exit
  CODE" for a Bash command that exited with CODE. For any other call, the
  account is "failed: ", then the error, as one line.
- **The background.** Once a call that went on in the background ends, the
  account is "END in the background". END is how the call ended, as the agent
  reports it, such as "completed".
- **Thinking.** Where the agent thought before the agent's next step, a
  "thought" entry shows how long the agent thought. The time starts at the last
  thing that happened before the thinking. Examples are the prompt and a tool
  call that returned. For the first thought of a sub-agent, an example is the
  call that started the sub-agent. The time ends when the thinking ends.
- **A turn's length.** Each turn ends with a "worked for" entry that shows how
  long the turn took, from the turn's prompt to the turn's last entry.
- **Cut short.** A turn can end before a "thought" entry of the turn ends. For
  example, the session ends, or the harness ends the turn for the usage limit.
  The "thought" entry then shows how long the entry lasted until the turn
  ended, and `interrupted`. A "worked for" entry whose session ends first shows
  the same.
- **Waits for the usage limit.** Each wait for the usage limit that has ended is
  an entry that shows how long the wait lasted ([Usage limit](#usage-limit)).
  The entry comes before the entry of the step that waited, such as a
  "thought" entry. After a turn that the harness ended, the entry comes before
  the follow-up. Each other time that says how
  long a session, a turn or an entry took leaves out the session's waits for the
  usage limit. A time that says when something happened includes those waits.
- **Unknown times.** Where Linewright does not know how long an entry took,
  the entry shows no time. This happens when the agent's record has no times,
  for example, or when a restart ends a wait for the usage limit. A wait that
  a restart ends does not show `interrupted`.
- **The clone.** When Linewright makes a clone for a stage
  ([Where a run works](#where-a-run-works)), the clone is an entry in the
  transcript of the stage's session. The entry is a line with how long
  Linewright took to make the clone. Then comes the error, if Linewright could
  not make the clone.
- **Maintenance.** The maintenance command is an entry
  ([Maintenance](#maintenance)). The entry is a line with the command, the
  command's exit status and how long the command ran. Then comes the output of
  the command. The output shows as the full result of a tool call shows, and
  the output always shows when the command failed. An empty output shows
  nothing.
- **Running.** A tool call, the clone and the maintenance command are entries
  that run. Each entry that runs shows `running` in place of the entry's
  account until the entry ends. An entry whose session ends first shows
  `interrupted`. `running` shows as in flight, and `interrupted` shows as
  cancelled ([Status](design_system.md#status)).
- **In full.** A transcript in full shows everything that the transcript holds.
  This includes the agent's thinking, the full input and the full result of
  each tool, and the prompts and the follow-ups.
- **Followed.** A followed transcript shows each entry when the entry happens.
  An entry that runs shows once the entry starts. The entry shows again, with
  the entry's account, at once when the entry ends. A tool call ends when the
  call returns, or when the call ends in the background.

## `lw runs`

`runs` lists every run, newest first, with the runs that started no session.
For each run, `runs` lists the run ID, the item, the stage, the start, the
duration and the outcome.

- **A line.** Each run is one line, "ID: OUTCOME — WHERE, started TIME, ran
  DURATION", such as "1234: done — #12 implement, started 2026-10-14 12:00:00
  UTC, ran 12m". WHERE is the run's item, as "#N", or "no item", then a space
  and the run's stage ([A run](#a-run)). For a run that has no stage, WHERE is
  the item alone. On a terminal, the OUTCOME of a failed run is red, and the
  OUTCOME of a working run is bold.
- **One item.** `runs N` lists the runs that held #N. For each run, `runs N`
  adds the worker, the model and the effort of each session of the run. Each
  session is a line under the run: " WORKER: model MODEL, effort EFFORT".
  `--json` also lists the stages that each run went through, with the outcome
  of each stage, and where each setting came from ([Kept](#ending)). The stages
  of a group that the run went through appear under that group.
- **Narrowing.** `--stage`, `--since` and `--limit` narrow the list.
  `--stage` keeps the runs that went through that stage. `--since` keeps the
  runs that started at or after a time, or a duration ago. The help of
  `--stage` says "Only the runs that went through this stage."
- **A list that was cut.** Where `--limit` cuts a list of runs, the list ends
  with the line "left out: N earlier runs; show them with --limit K". N is how
  many runs the list left out. Where N is 1, the line says "1 earlier run". K is
  how many runs the list would show with the runs that the list left out. The
  list in `explain` ends with "left out: N earlier runs; show them with lw runs
  N", with the item's number for N in the command.
- **Outcome.** A run's outcome is one of those under [Ending](#ending), by the
  outcome's name, and in JSON by the outcome's name in JSON.
- **Duration.** The duration is the time from the run's start to the run's end,
  waits included. For a run in flight, the duration is the time so far.
- **Run ID.** A run ID is a number that Linewright gives the run when the run
  starts, such as `1234`. Each run has a run ID of its own, and the run ID does
  not change. A command refuses a value that is not a run ID with
  `"X" is not a run ID`, where X is the value.

## `lw logs`

`logs N` shows the transcript of the run that works on #N. If no run works on
#N, `logs N` shows the transcript of the run that waits on #N. If no run waits
on #N either, `logs N` shows the transcript of the latest run on #N that
started a session.

- **Another run.** `--run ID` picks another run.
- **The transcripts.** `logs` shows the run's transcripts as
  [Transcripts](#transcripts) says, as far as text that only ever grows allows.
  `logs --json` gives what the agent gives about the transcripts, in the form
  of the agent's own JSON output. So `logs --json` leaves out the "thought" and
  "worked for" entries, because those entries are Linewright's.
- **Times.** Each entry starts with the time since the entry's session started.
  The time is in the form h:mm:ss, such as `2:10` or `1:02:10`. Under an hour,
  the time leaves out the hours. The time is not in the form of a duration, so
  that the entries align. The time says when the entry happened.
- **`--verbose`.** `--verbose` shows the transcripts in full.
- **`--follow`.** `--follow` shows the transcripts so far, then follows the
  transcripts. `logs --follow` ends when the run ends. While a turn goes on
  and no entry runs, `logs --follow` shows no line for the turn.
- **Following in JSON.** `logs --json --follow` gives an entry that runs as two
  objects, at the times that [Followed](#transcripts) says. The first object
  comes when the entry starts, and holds what the entry holds then. The second
  object comes when the entry ends, and holds the whole entry.
- **Running in JSON.** Without `--follow`, `logs --json` gives an entry that
  still runs as one object. The object holds what the entry holds so far, and
  null for the rest.
- **The clone.** In `logs --json`, the clone's object holds how long Linewright
  took to make the clone. When Linewright could not make the clone, the object
  also holds the error.
- **Maintenance.** In `logs --json`, the maintenance command's object holds the
  command, the command's exit status, how long the command ran and the
  command's output. The object holds the output even where the transcript as
  text wouldn't show the output.
- **The lines of `logs`.** `logs` starts the transcripts of each run with the
  line "Run ID". For a run that started no session, the line is "Run ID (it
  started no session)". `logs` starts each session with the line "Session N,
  started TIME", where N counts the sessions of the run from 1. The line of
  each entry that Linewright writes is in the table below.
- **The first prompt.** The first prompt of a session shows in `logs` only with
  `--verbose`. Each later prompt always shows.
- **No session.** For a run that started no session, `logs` says so.

| Entry | Line |
| --- | --- |
| a "thought" entry | "Thought for DURATION" |
| a "thought" entry that was cut short | "Thought for DURATION, interrupted" |
| a "worked for" entry | "Worked for DURATION" |
| a "worked for" entry whose session ended first | "Worked for DURATION, interrupted" |
| a wait for the usage limit | "Waited DURATION for the usage limit" |
| the clone | "Clone → DURATION" |
| the maintenance command | "Maintenance: COMMAND → STATUS, DURATION" |
| a stage's prompt | "STAGE: LINE" |
| a prompt that no stage sent, such as a scorer's prompt | "Prompt: LINE" |
| a follow-up | "Follow-up: LINE" |
| a tool call | "TOOL(ARGUMENT) → ACCOUNT" |
| a tool call whose sub-agent finished | "TOOL(ARGUMENT) → ACCOUNT, DURATION" |
| what the agent was told other than a prompt, with `--verbose` | "Context: TEXT" |
| an event of the agent's that no other entry shows, with `--verbose` | "Event: JSON" |
| a part of the agent's output that Linewright does not know, with `--verbose` | "Other: JSON" |

- **The parts of a line.** DURATION is how long the entry took, such as "4s".
  A line with no time ([Transcripts](#transcripts)) leaves out DURATION, and
  the "for" or the comma before DURATION. Examples are "Thought", "Thought,
  interrupted" and "Waited for the usage limit".
  STAGE is the stage's name, with a capital first letter, such as "Implement".
  LINE is the first line of the prompt or the follow-up. COMMAND is the
  maintenance command, as one line ([Transcripts](#transcripts)). STATUS is how
  the command ended: "exit CODE", "signal SIGNAL", "timed out" or "cancelled".
  TOOL, ARGUMENT and ACCOUNT are the call's tool, argument and account
  ([Transcripts](#transcripts)). TEXT is the text that the agent was told, and
  JSON is the event or the part as the agent gives it.
- **Under a line.** What shows under an entry's line is indented. The clone's
  error and the maintenance command's output show under the entry's line. On
  a terminal, the clone's error is red. With
  `--verbose`, each part of a call in full is under the call's line, after a
  label: "Input: ", "Result: ", "Content: " or "Details: ". With `--verbose`,
  the thinking of a "thought" entry is under the entry's line. Linewright may
  not know the form of the thinking. Then the line under the entry's line is
  "Other: JSON".

## `lw resume` and `lw discard`

`resume ID` resumes the failed run ID, and `discard ID` discards the failed run
ID ([A failed run](#a-failed-run)).

- **The answer.** Each command returns once `serve` has taken the request.
  `resume` prints "Resumed run ID.", and `discard` prints "Discarded run
  ID." Each command exits as the monitoring commands exit
  ([Output](operation.md#output)).
- **A run that `serve` refuses.** The command prints the message of the first
  row of this table that fits, and then the command fails.

  | `serve` refuses | Message |
  | --- | --- |
  | a run that does not exist | "No such run ID." |
  | a run that is not failed | "Run ID is not failed." |
  | a run that was discarded | "Run ID was discarded." |
  | to resume a run while another run holds the run's item | "Run OTHER holds #N.", where OTHER is the other run's ID and #N is the item |
  | `serve` is exiting | "`serve` took no request: it is exiting" |

  For a request that fails inside `serve`, the command prints the error that
  `serve` gives.
- **The help of the commands.** `lw resume --help` says "Resume the failed run
  ID: it goes on from where it failed." `lw discard --help` says "Discard the
  failed run ID: its clone is removed, and it cannot be resumed." The help of
  `--json` says "Print serve's answer as JSON, as it sent it."

## `lw export`

`export ID DIR` writes the run ID into DIR in the form that the output of a
trial gives the trial's run. That form holds the outcome of the run and the
record of each session
([The output of a trial](benchmarks.md#the-output-of-a-trial)).

- **DIR.** Linewright makes DIR if DIR does not exist. Linewright refuses a DIR
  that holds anything.
- **A run in flight.** Linewright writes the run as the run is when the command
  starts.

## Screens

| Screen | Reached from                                                                                 | Purpose                                                                    |
| ------ | -------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
| Runs   | the navigation ([Shell](shell.md)), and the last row of Item's runs ([Item](board.md#item)) | find a run                                                                 |
| Run    | a run in a list of runs, on Benchmark, or "Filed by" or Waiting for on Item ([Item](board.md#item)) | read a run's stages and transcripts, follow a run in flight, resume or discard a failed run, and capture a run as a task |
| Discard run | "Discard" on Run                                                                        | confirm the discard of a failed run                                        |

### Runs

- **Address.** `/runs`.
- **Layout.** The list of runs.
- **The list of runs.** A [table](components.md#table):
  - Name: "Runs", which the screen does not show.
  - Filters: Item and Since, each an `input`, and Stage, a `select`. The
    filters keep the runs that held the item, that went through the stage, and
    that started since the time. Stage lists the stages that a run went
    through, in the order of the names of the stages.
  - Columns: those of the table below. Duration aligns right, and the other
    columns align left.
  - Rows: a row per run, newest first.
  - A row's screen: the run's [Run](#run).
  - A stage that is not a name. Where the address names a Stage that is not the
    name of a stage, Linewright refuses the Stage. The message is the text
    between double quotes, a space, then the name's problem
    ([The problems of a pipeline](pipeline.md#the-problems-of-a-pipeline)).

| Column   | Holds                                                                                          |
| -------- | ---------------------------------------------------------------------------------------------- |
| Outcome  | the run's outcome, as a [status badge](components.md#status-badge)                             |
| Run      | the run ID                                                                                     |
| Item     | the run's item, as an [item name](components.md#item-name); empty for a run without an item    |
| Stage    | the run's stage ([A run](#a-run))                                                              |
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
    item, the line is what started the run: "schedule" for `cron_fired`,
    "workflow run", "check suite", "commit status" or "push".
- **Why the run failed.** A failed run has a
  [notice](components.md#notice) that shows as failed:
  - Text: "Run failed: REASON", where REASON is the reason
    ([Ending](#ending)).
- **The stages.** A [card](components.md#card) with `pt-4` and the accessible
  name "Stages":
  - When the run has reached no stage, the card contains a paragraph with
    `px-4 pb-4` reading "No stages".
  - Otherwise, the card contains a daisyUI `table`, in a wrapper with
    `overflow-x-auto`:
    - Columns: those of the table below. Duration aligns right, and the other
      columns align left. The cells of Stage are the rows' headers, each a `th`
      in bold.
    - Rows: one row for each time that the run came to an agent stage or a
      wait, or entered a group, in order. A stage that a loop repeated has a
      row for each round. The rows for the stages inside a group follow that
      group's row, and a row inside one or more groups shows only while every
      enclosing group's row is open. In a row, only a button or a link acts on
      a click.

  | Column   | Content                                                                  |
  | -------- | ------------------------------------------------------------------------ |
  | Stage    | an inline row (`flex items-center`) with one `w-6` `shrink-0` spacer for each enclosing group, followed by the chevron slot and the stage's name `gap-1` apart (`flex items-center gap-1`) |
  | Outcome  | the stage's outcome, by the outcome's name in the pipeline               |
  | Outputs  | each issue and pull request that the outputs of the stage's result created, each an [item name](components.md#item-name), one under another, `gap-1` apart, in the order in which the outputs created them; empty when the outputs created none. For a group, Outputs lists those created by the stages inside the group during that visit, at any depth |
  | Started  | when the run came to the stage or, for a group, entered the group        |
  | Duration | how long the run was at the stage, or has been so far                    |

  - **A group's row.** On a group's row, the chevron slot contains a daisyUI
    `btn`, `btn-ghost` `btn-xs` `btn-square`, that opens and closes the row.
    The button's icon is `chevron-right` while the row is closed, and
    `chevron-down` while the row is open. Its accessible name is "Show the
    stages of NAME" while closed and "Hide the stages of NAME" while open,
    where NAME is the group's name. On any other row, the chevron slot is an
    empty `size-6` box. A group's row starts open when the run is at a stage in
    that visit to the group, or failed or was cancelled in that visit, and
    starts closed otherwise. As the run continues, each group's row follows
    this rule until the reader opens or closes that row.
  - **The stage that the run is at.** The Outcome of this stage is a
    [status text](components.md#status-text): "working" for an agent stage,
    and "waiting" for a wait. "working" shows as in flight, and "waiting" shows
    as paused. Each enclosing group's row for that active visit shows the same
    Outcome.
  - **Where the run failed.** The Outcome of the last stage that a failed
    run was at is a [status text](components.md#status-text), "failed",
    which shows as failed. Each enclosing group's row in which the run failed
    shows the same Outcome.
  - **Where the run was cancelled.** The Outcome of the last stage that a
    cancelled run was at is a [status text](components.md#status-text),
    "cancelled", which shows as cancelled. Each enclosing group's row in which
    the run was cancelled shows the same Outcome.
- **Resume.** A failed run that a person can resume
  ([A failed run](#a-failed-run)) has "Resume", a
  [button](components.md#button), the first of the screen's buttons
  ([Shell](shell.md)). "Resume" resumes the run:
  - Icon: `play`.
  - Label: "Resume".
- **After "Resume" or "Discard".** The screen stays, with a
  [success message](components.md#success-message) under the screen's
  buttons: "Resumed run ID." or "Discarded run ID."
- **A refusal on the screen.** Where Linewright refuses to resume or to
  discard the run, a [notice](components.md#notice) that shows as failed
  stands under the screen's buttons. The notice has the text "Not resumed" or
  "Not discarded", then the message of the refusal as `lw resume` prints the
  message ([`lw resume` and `lw discard`](#lw-resume-and-lw-discard)).
- **Discard.** A failed run that a person or Linewright has not discarded has
  "Discard", a [button](components.md#button), with the screen's buttons, after
  "Resume". "Discard" opens [Discard run](#discard-run):
  - Icon: `trash`.
  - Label: "Discard".
- **The transcripts.** A [transcript](components.md#transcript), verbose while
  the verbose switch is on.
- **The verbose switch.** A daisyUI `toggle`, set once for the screen.
- **Following.** The screen follows a run in flight. The screen stays at the
  bottom until the reader scrolls up. Then the screen offers "Jump to the
  latest entry", a [button](components.md#button) with `shadow-md`, fixed at
  the bottom right of the screen, `bottom-6` and `right-6`:
  - Icon: `arrow-down`.
  - Label: "Jump to the latest entry".
- **Capturing.** A run that a person can capture
  ([Capturing](benchmarks.md#capturing)) has "Add task", a
  [button](components.md#button), the last of the screen's buttons
  ([Shell](shell.md)). "Add task" opens a
  [form dialog](components.md#form-dialog):
  - Title: "Add task to a benchmark".
  - Fields: those of the table below.
  - The dialog's button: "Add task".

  | Field          | Holds                                                                                                   |
  | -------------- | ------------------------------------------------------------------------------------------------------- |
  | Benchmark      | a choice of the benchmarks that can take the run ([Capturing](benchmarks.md#capturing)): the benchmarks of the whole pipeline, and the benchmarks of an agent stage or a group that the run went through; then "New benchmark" |
  | Benchmark name | the name of the new benchmark, shown while "New benchmark" is the choice                                |
  | Target         | the target of the new benchmark, shown while "New benchmark" is the choice: a `select` of "Whole pipeline", then the agent stages and the groups that the run went through, in the order in which the run first came to each agent stage and first entered each group. The `select` starts on "Whole pipeline" |
  | Name           | the task's name ([Names and IDs](benchmarks.md#names-and-ids))                                          |
  | Criteria       | the criteria                                                                                            |

  - **A new benchmark's refusals.** Linewright refuses a new benchmark as on
    [New benchmark](benchmarks.md#new-benchmark).
  - **What was made.** A [success message](components.md#success-message):
    "Captured run ID as the task NAME in the benchmark BENCHMARK." For a new
    benchmark, the message is "Captured run ID as the task NAME in the new
    benchmark BENCHMARK." BENCHMARK links to the benchmark's Tasks.

### Discard run

- **Layout.** A [confirmation](components.md#confirmation):
  - Question: "Discard run ID? This removes its unpushed work."
  - The button that turns it down: "Cancel".
  - The button that goes ahead: "Discard".

## Out of scope

- Resuming, after a restart, a session that was waiting out the usage limit.
- Slowing down as the usage limit approaches, before a session reaches it.
- Telling the agent that its session's maintenance command failed.
- A teardown command that runs when Linewright removes a clone, to release what
  lives outside the clone, such as a container that the clone's maintenance
  command started.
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

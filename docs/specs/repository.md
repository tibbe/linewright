# Repository

Linewright joins a repository the way a new teammate would. Linewright is a
GitHub user of its own, beside the people who already work in the repository.
Linewright works through the issues, labels, assignees and pull requests that
those people already use. Linewright shares the repository and does not own
the repository. People start Linewright's work in GitHub and stop the work in
GitHub. The assignees of an item show when Linewright is working on the item.
Linewright records what each run did ([Runs](runs.md)).

For example, a maintainer labels an issue to hand the issue to Linewright. The
maintainer sees that Linewright has taken the issue on, because the issue is
assigned to Linewright.
When Linewright cannot finish the issue, a comment on the issue says why.

## User Stories

1. As an operator, I want Linewright to create each label when Linewright
   first uses the label, so that I create no label by hand.
2. As an operator, I want the repository to stay usable by people at the same
   time, so that the factory shares the repository and does not own the
   repository.
3. As an operator, I want Linewright to refuse to start when Linewright cannot
   work, so that a misconfiguration is loud.
4. As an operator, I want to close an item or unassign Linewright to stop
   Linewright's work on the item, so that a stop needs nothing but GitHub.
5. As an operator, I want Linewright to start work only on the issues and pull
   requests that I mark for Linewright, so that I can adopt Linewright a
   little at a time in a repository whose people already use the repository's
   labels.
6. As a maintainer, I want a run that cannot finish to say why on the run's
   issue or pull request, so that I see the reason where I work.

## Requirements

Linewright needs a GitHub repository and a GitHub user account of its own in
that repository.

- **Linewright's account.** The account's token lets Linewright push
  branches, open pull requests, read and write issues and labels, and attach
  files to what Linewright posts ([Attachments](runs.md#attachments)).
  Everything that Linewright does on GitHub carries that identity, so a
  maintainer can review Linewright's PRs and see Linewright's work as
  assignments. Where the pipeline merges ([Outputs](store.md#outputs)), the
  account must not be able to bypass the rules of the default branch (no
  admin rights, not on a ruleset's bypass list). Otherwise, the reviews that
  those rules require are skipped.
- **The token for sessions.** The token for sessions is optional
  ([What a session has](sessions.md#what-a-session-has)).
- **The pipeline.** The repository's pipeline, on the default branch of the
  repository ([Linewright's files](#linewrights-files)).
- **Used when present.** CI, as checks on pull requests. The agent instructions,
  skills and configuration that the harness reads from the repository apply as
  in any session. The operator's own Claude Code setup does not apply.
  Sessions keep no memory of their own: what later sessions should know
  belongs in the repository.

## The repository's properties

The repository's properties are what Linewright reads from GitHub about the
repository and about Linewright's account in the repository.

| Property                                                                            | Decides                                                                |
| ----------------------------------------------------------------------------------- | ---------------------------------------------------------------------- |
| the repository's name and its default branch                                        | where the work is, as a prompt says ([Contract](runs.md#contract))     |
| the repository's issue types                                                        | the types that an issue can be given ([Outputs](store.md#outputs)) |
| Linewright's account                                                                | which work on GitHub is Linewright's ([Requirements](#requirements))   |

## Linewright's files

Under `.linewright/` on its default branch, the repository holds what the
repository tells Linewright. The repository's pipeline is in `pipeline.yaml`,
with the prompts and result schemas that the pipeline names
([Pipeline](pipeline.md)). The repository's settings for the work are in
`config.yaml` ([The repository's file](operation.md#the-repositorys-file)).
Any other file under `.linewright/`, except a hidden file, is an error.

- **When Linewright reads its files.** Linewright reads its files as a run
  starts, from the default branch as the branch is at that time. So a change
  takes effect once the change is merged. And a run works from the same files
  to the end of the run, whatever the run's branch holds. Linewright reads
  the `setup` settings in `config.yaml`
  ([Environment](sessions.md#environment)) at each poll instead.
- **Checked once.** Linewright checks its files before a run starts from
  those files. Linewright does not check the files again for that run when
  `serve` restarts or when a person resumes the run. A change to the
  operator's `session-env` or `session-pass-env`
  ([Session settings](operation.md#session-settings)) applies to the runs
  that start after the change. Linewright gives a session of an earlier run
  what those settings allowed when that run started.
- **Files that Linewright cannot use.** Linewright takes its files as one
  whole. When there is a file that Linewright cannot use, Linewright goes on
  with all of the files as Linewright last could use the files. `status` and
  `explain` name the file and the error until the default branch fixes the
  error.
- **No files that Linewright can use.** A repository that has never had files
  that Linewright could use starts no run ([Holds](runs.md#holds)).

## Labels

Every label is the repository's: Linewright leaves each label as the people
in the repository keep the label. The pipeline says which labels start work
and which labels a run adds ([Pipeline](pipeline.md)). Two labels mean
something to Linewright itself, whatever the pipeline says.

| label                                        | meaning                                | set by                              |
| -------------------------------------------- | -------------------------------------- | ----------------------------------- |
| `ready-for-human`                            | needs a person's decision or action    | Linewright, the pipeline, a person  |
| the required label, named by `require-label` | Linewright may start work on this item | a person, Linewright                |

- **`ready-for-human`.** Linewright removes the label from an item as a run
  starts on the item, or is resumed on the item.
  [Ending](runs.md#ending) says when Linewright adds the label.
- **The required label.** When `require-label` is set, an event starts a run
  on an item only where the item has the required label. A run that has
  started goes on without the label. Linewright adds the label to every issue
  and pull request that a run creates. A run without an item starts either
  way. When `require-label` is unset, an event starts a run on any item.
- **A label that the repository does not have.** Linewright creates
  `ready-for-human` or the required label the first time that Linewright adds
  that label.
  [How Linewright makes the writes](store.md#how-linewright-makes-the-writes)
  covers a label that an output gives.

## Assignment

Linewright assigns itself to an item for as long as a run on the item is in
flight ([One run at a time](runs.md#one-run-at-a-time)), beside any other
assignee. The assignment shows people in GitHub that Linewright is working on
the item.

- **A person assigns Linewright.** An assignment to an issue is an event,
  `issue_assigned`, which can start a run
  ([What starts a run](pipeline.md#what-starts-a-run)).

## Stopping a run

A person stops a run in GitHub, by one of the acts in this table.

| A person                                                                | Linewright      |
| ----------------------------------------------------------------------- | --------------- |
| closes the run's item                                                   | cancels the run |
| merges or closes the run's pull request                                 | cancels the run |
| unassigns Linewright from the run's item or from the run's pull request | cancels the run |

- **When a stop takes effect.** [Ending](runs.md#ending) says when a stop
  takes effect.

## Comments

Comments are for people. Linewright never reads what a comment says to
decide what to do, not even a comment that Linewright wrote. A comment can
start a run, and the agent of that run then reads the comment.

- **Linewright's own comments.** Linewright comments in its own words when a
  run fails ([Ending](runs.md#ending)). Every other comment of a run
  is an output that an agent asked for, in the agent's words
  ([Outputs](store.md#outputs)).
- **Contents.** Linewright's own comments contain only what belongs to the
  repository: no run IDs, hosts or links to the factory.

## Startup

Linewright exits with an error at startup when Linewright cannot work.

- **Checks.** Linewright checks that:
  - the token can push to the repository;
  - the token for sessions, when set, can read the repository;
  - with webhooks on, `serve` can listen on `webhook-address`;
  - every setting's value is a value that the setting takes, and every setting
    of a feature that is off is at its default
    ([Configuration](operation.md#configuration));
  - while Linewright serves the UI
    ([Serving the UI](operation.md#serving-the-ui)), `serve` can listen on
    `ui-address`.
- **One Linewright per repository.** A `serve` that starts for a repository
  whose `serve` already runs on the same host exits with an error that says
  so.

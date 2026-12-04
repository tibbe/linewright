# Repository

Linewright joins a repository the way a new teammate would: as a GitHub user
of its own, beside the people already working there, through the issues,
labels, assignees and pull requests they already use. It shares the
repository rather than owning it. People start its work in GitHub and stop it
there, and an item's assignees show when Linewright is working on it.
Linewright records what each run did ([Runs](runs.md)).

For example, a maintainer hands an issue to Linewright by labeling it, and
sees that Linewright has taken it on because the issue is assigned to
Linewright.
When Linewright cannot finish it, a comment on the issue says why.

## User Stories

1. As an operator, I want Linewright to create the labels it uses as it first
   uses them, so that I create no label by hand.
2. As an operator, I want the repository to stay usable by people at the same
   time, so that the factory shares the repository rather than owning it.
3. As an operator, I want Linewright to refuse to start when it cannot work, so
   that a misconfiguration is loud.
4. As an operator, I want to stop Linewright's work on an item by closing the
   item or unassigning Linewright, so that stopping needs nothing but GitHub.
5. As an operator, I want Linewright to start work only on the issues and pull
   requests I mark for it, so that I can adopt it a little at a time in a
   repository whose people already use its labels.
6. As a maintainer, I want a run that cannot finish to say why on its issue or
   pull request, so that I see it where I work.

## Requirements

Linewright needs a GitHub repository and a GitHub user account of its own in
it.

- **Linewright's account.** Its token lets it push branches, open pull
  requests, read and write issues and labels, and attach files to what it
  posts ([Attachments](runs.md#attachments)). Everything Linewright does
  on GitHub carries that identity, so a maintainer can review its PRs and
  see its work as assignments. Where the pipeline merges
  ([Outputs](store.md#outputs)), the account must not be able to
  bypass the default branch's rules (no admin rights, not on a ruleset's
  bypass list), or the reviews they require are skipped.
- **The token for sessions.** Optional
  ([What a session has](sessions.md#what-a-session-has)).
- **The pipeline.** The repository's pipeline, on its default branch
  ([Linewright's files](#linewrights-files)).
- **Used when present.** CI, as checks on pull requests. The agent instructions,
  skills and configuration that the harness reads from the repository apply as
  in any session. The operator's own Claude Code setup does not, and sessions
  keep no memory of their own: what later sessions should know belongs in the
  repository.

## The repository's properties

The repository's properties are what Linewright reads from GitHub about the
repository and about Linewright's account in the repository.

| Property                                                                            | Decides                                                                |
| ----------------------------------------------------------------------------------- | ---------------------------------------------------------------------- |
| the repository's name and its default branch                                        | where the work is, as a prompt says ([Contract](runs.md#contract))     |
| its issue types                                                                     | the types that an issue can be given ([Outputs](store.md#outputs)) |
| Linewright's account                                                                | which work on GitHub is Linewright's ([Requirements](#requirements))   |

## Linewright's files

The repository holds, under `.linewright/` on its default branch, what it
tells Linewright: its pipeline in `pipeline.yaml`, with the prompts and
result schemas that the pipeline names ([Pipeline](pipeline.md)), and its
settings for the work in `config.yaml`
([The repository's file](operation.md#the-repositorys-file)). Any other file
under `.linewright/`, but for a hidden one, is an error.

- **When they are read.** As a run starts, from the default branch as it is
  then, so that a change takes effect once merged and a run works from the
  same files to its end, whatever its branch holds. The `setup` settings in
  `config.yaml` ([Environment](sessions.md#environment)) are read at each
  poll instead.
- **Checked once.** Linewright checks its files before a run starts from
  them. It does not check them again for that run when `serve` restarts or
  when a person resumes the run. A change to the operator's `session-env`
  or `session-pass-env` ([Session settings](operation.md#session-settings))
  applies to the runs that start after the change: a session of an earlier
  run is given what those settings allowed when the run started.
- **Files that Linewright cannot use.** Linewright takes its files as one
  whole. When any of them cannot be used, Linewright goes on with them all
  as it last could use them, and `status` and `explain` name the file and
  the error until the default branch fixes it.
- **No files that it can use.** A repository that has never had files that
  Linewright could use starts no run ([Holds](runs.md#holds)).

## Labels

Every label is the repository's: Linewright leaves it as the people there
keep it. The pipeline says which labels start work and which labels a run
adds ([Pipeline](pipeline.md)). Two labels mean something to Linewright
itself, whatever the pipeline.

| label                                        | meaning                                | set by                              |
| -------------------------------------------- | -------------------------------------- | ----------------------------------- |
| `ready-for-human`                            | needs a person's decision or action    | Linewright, the pipeline, a person  |
| the required label, named by `require-label` | Linewright may start work on this item | a person, Linewright                |

- **`ready-for-human`.** Linewright removes the label from an item as a run
  starts on the item, or is resumed on it. When Linewright adds the label
  is under [Ending](runs.md#ending).
- **The required label.** With `require-label` set, an event starts a run on
  an item only where the item has the required label. A run that has
  started goes on without it. Linewright adds the label to every issue and
  pull request that a run creates. A run without an item starts either way.
  Unset, an event starts a run on any item.
- **A label that the repository does not have.** Linewright creates
  `ready-for-human` or the required label the first time that it adds it. A
  label that an output gives is under
  [How Linewright makes the writes](store.md#how-linewright-makes-the-writes).

## Assignment

Linewright assigns itself to an item for as long as a run on it is in flight
([One run at a time](runs.md#one-run-at-a-time)), beside any other assignee,
so that people see in GitHub that it is working on the item.

- **A person assigns Linewright.** An assignment to an issue is an event,
  `issue_assigned`, which can start a run
  ([What starts a run](pipeline.md#what-starts-a-run)).

## Stopping a run

A person stops a run in GitHub, by one of the acts in this table.

| A person                                                           | Linewright      |
| ------------------------------------------------------------------ | --------------- |
| closes the run's item                                              | cancels the run |
| merges or closes the run's pull request                            | cancels the run |
| unassigns Linewright from the run's item or from its pull request  | cancels the run |

- **When a stop takes effect** is under [Ending](runs.md#ending).

## Comments

Comments are for people. Linewright never reads what a comment says to
decide what to do, not even a comment that it wrote. A comment can start a
run, and the agent of that run then reads it.

- **Linewright's own comments.** Linewright comments in its own words when a
  run fails ([Ending](runs.md#ending)). Every other comment of a run
  is an output that an agent asked for, in the agent's words
  ([Outputs](store.md#outputs)).
- **Contents.** Linewright's own comments contain only what belongs to the
  repository: no run IDs, hosts or links to the factory.

## Startup

Linewright exits with an error at startup when it cannot work.

- **Checks.** Linewright checks that:
  - the token can push to the repository;
  - the token for sessions, when set, can read it;
  - with webhooks on, `serve` can listen on `webhook-address`;
  - every setting's value is one it takes, and every setting of a feature that
    is off is at its default ([Configuration](operation.md#configuration));
  - while it serves the UI ([Serving the UI](operation.md#serving-the-ui)),
    `serve` can listen on `ui-address`.
- **One Linewright per repository.** A `serve` started for a repository whose
  `serve` already runs on the same host exits with an error saying so.

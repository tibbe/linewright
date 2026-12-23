# Repository

Adopting Linewright should not force a team out of GitHub or take over their
repository. Linewright joins a repository like a teammate with its own GitHub
account, sharing the issues, labels, assignees and pull requests the team
already uses. People start and stop its work directly in GitHub, see active
work through item assignments, and check [Runs](runs.md) for the full record of
each run.

For example, a maintainer adds a label to an issue to hand it to Linewright.
Linewright assigns itself to the issue while it works, so the maintainer sees
at a glance that it picked the issue up. If Linewright cannot finish the issue,
it posts a comment explaining why.

## User Stories

1. As an operator, I want Linewright to create missing labels the first time it
   uses them, so that I do not have to create them by hand.
2. As an operator, I want people to keep working normally in the repository
   alongside Linewright, so that Linewright shares the repository rather than
   owning it.
3. As an operator, I want Linewright to refuse to start when it cannot operate,
   so that startup errors surface immediately.
4. As an operator, I want closing an item or unassigning Linewright to stop its
   work on that item, so that I can stop work directly in GitHub.
5. As an operator, I want Linewright to start work only on items marked with a
   chosen label, so that I can adopt it gradually in a repository that already
   uses other labels.
6. As a maintainer, I want a failed run to explain why on its issue or pull
   request, so that I see the reason where I already work.

## Requirements

Linewright requires a GitHub repository and a dedicated GitHub user account
with access to that repository.

- **Linewright's account.** The account's token lets Linewright push branches,
  open pull requests, read and write issues and labels, and upload attachments
  for the Markdown it posts ([Attachments](runs.md#attachments)). Linewright
  performs all of its GitHub activity under this account, so maintainers can
  review its pull requests and see its active work through assignments. If the
  pipeline merges pull requests ([Outputs](store.md#outputs)), the account must
  not be able to bypass default-branch protection rules, whether through admin
  rights or a ruleset bypass list. Otherwise, GitHub skips the reviews those
  rules require.
- **Session token.** A separate GitHub token for sessions is optional
  ([Session capabilities](sessions.md#session-capabilities)).
- **Pipeline.** Linewright reads the repository's pipeline from the default
  branch ([Linewright's files](#linewrights-files)).
- **Repository CI and harness files.** Linewright uses pull request CI checks
  when the repository defines them. The harness reads its guidance files,
  skills and settings from the repository as in any session, while ignoring the
  operator's personal harness files.

## Repository properties

Linewright reads three properties from GitHub for the repository and its own
account.

| Property                           | Purpose                                                                               |
| ---------------------------------- | ------------------------------------------------------------------------------------- |
| Repository name and default branch | Fills the repository name and default branch in prompts ([Contract](runs.md#contract)) |
| Issue types                        | Determines which types an output can assign to an issue ([Outputs](store.md#outputs)) |
| Linewright's account               | Identifies Linewright's assignments and authored work ([Requirements](#requirements)) |

## Linewright's files

The repository stores Linewright's files under `.linewright/` on its default
branch. `pipeline.yaml` defines the pipeline alongside the prompts and result
schemas it references ([Pipeline](pipeline.md)), and `config.yaml` sets
repository settings
([Repository settings file](operation.md#repository-settings-file)). Any other
non-hidden file under `.linewright/` is an error.

- **Reading at run start.** Linewright reads `.linewright/` from the default
  branch when a run starts, so changes take effect once merged. The run keeps
  using those same files until it ends, regardless of changes on the run's
  branch. By contrast, Linewright reads the `setup` settings in `config.yaml`
  ([Environment](sessions.md#environment)) on every poll.
- **Validation at run start.** Linewright validates `.linewright/` before
  starting a run and does not re-validate those files for that run when `serve`
  restarts or when a person resumes the run. Changes to the operator's
  `session-env` or `session-pass-env`
  ([Session settings](operation.md#session-settings)) likewise apply only to
  runs that start after the change; sessions of an earlier run receive the
  variables allowed when that run started.
- **Invalid files.** Linewright loads `.linewright/` as an atomic set. If any
  file under `.linewright/` is invalid, Linewright continues using the last
  valid set of files, and `status` and `explain` report the invalid file and
  its error until the default branch fixes it.
- **No valid files.** A repository that has never had a valid set of
  `.linewright/` files starts no runs ([Holds](runs.md#holds)).

## Labels

Labels belong to the repository, and Linewright leaves existing label
definitions untouched. The pipeline defines which labels start runs and which
labels a run adds ([Pipeline](pipeline.md)), while two labels have built-in
meaning to Linewright regardless of the pipeline.

| Label                                      | Meaning                                | Set by                             |
| ------------------------------------------ | -------------------------------------- | ---------------------------------- |
| `ready-for-human`                          | Needs a person's decision or input     | Linewright, the pipeline, a person |
| The required label, set by `require-label` | Linewright may start work on this item | A person, Linewright               |

- **`ready-for-human`.** Linewright removes `ready-for-human` from an item when
  a run starts or resumes on it. [Ending](runs.md#ending),
  [Entry limits](pipeline.md#entry-limits) and "Skipped merges" under
  [Applying outputs](store.md#applying-outputs) specify when Linewright adds
  `ready-for-human`.
- **Required label.** When `require-label` is set, an event starts a run on an
  item only if the item has that label. A run without an item still starts, and
  an already-started run continues even without the label. Linewright adds the
  required label to every issue and pull request a run creates. When
  `require-label` is unset, an event can start a run on any item.
- **Missing labels.** Linewright creates `ready-for-human` or the required
  label the first time it applies that label.
  [Applying outputs](store.md#applying-outputs) covers missing labels requested
  by outputs.

## Assignment

Linewright keeps itself assigned to an item alongside any other assignees while
a run on that item is in flight
([One run at a time](runs.md#one-run-at-a-time)), showing people in GitHub that
it is working on the item.

- **Assigning Linewright.** Assigning an issue produces the `issue_assigned`
  event, which can start a run ([Starting events](pipeline.md#starting-events)).

## Stopping a run

A person stops a run directly in GitHub.

- **Closing or merging.** Closing the run's item, or merging or closing the
  run's pull request, cancels the run.
- **Unassigning Linewright.** Unassigning Linewright from the run's item or
  pull request cancels the run.
- **Timing.** [Ending](runs.md#ending) specifies when cancellation takes
  effect.

## Comments

Comments are for people. Linewright never parses comment text to decide its own
behavior, even in comments it wrote itself. Posting a comment can start a run,
and that run's agent then reads the comment.

- **Linewright's own comments.** Linewright comments in its own words only when
  a run fails ([Ending](runs.md#ending)), when an `on` entry reaches the
  entry's `limit` on an item ([Entry limits](pipeline.md#entry-limits)) and
  when Linewright skips a merge
  ([Applying outputs](store.md#applying-outputs)). Every other
  comment is an output requested and worded by an agent
  ([Outputs](store.md#outputs)).
- **Comment contents.** Linewright's own comments mention only repository
  concepts, omitting run IDs, hostnames and links to Linewright.

## Startup

Linewright validates its access, settings, required programs and network
listeners at startup and exits with an error if any check fails.

- **Startup checks.** Linewright verifies that:
  - its GitHub token can push to the repository;
  - the session GitHub token, when set, can read the repository;
  - every setting has a valid value, and every setting for a disabled feature
    remains at its default ([Configuration](operation.md#configuration));
  - `git`, `bash` and the program of each harness specified in the operator's
    settings ([Harnesses](sessions.md#harnesses)) are on `serve`'s `PATH`;
  - `serve` can listen on `webhook-address` when webhooks are enabled;
  - `serve` can listen on `ui-address` when the web UI is enabled
    ([Serving the UI](operation.md#serving-the-ui)).
- **Single instance per repository.** Starting `serve` for a repository that
  already has a `serve` process running on the same host exits with an error
  reporting the conflict.

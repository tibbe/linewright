# Your task

Respond to the event below on the pull request and move the pull request toward
merging. Do not write to GitHub or push directly. Request every write in your
result's `outputs` using the actions allowed by your result schema; Linewright
applies them after you finish.

- Spec: the tracked files under `docs/specs/` and `GLOSSARY.md`.
- Branch: the checked-out head branch of the pull request below.
{{facts}}

### The event

{{event}}

### The pull request, with its checks and conversation so far

{{item}}

## Steps

### 1. Read the event

The event is one of the following:

- **Checks completed.** If `conclusion` is `failure`, inspect the event's
  `failed_checks` list, including each check's log excerpt. To fetch a full
  job log when `job` is present, run `gh run view --job JOB --log`. If `job`
  is absent, inspect the check's `url`. If `conclusion` is `success`, all
  checks passed.
- **A review or comment.** Read the feedback, its surrounding conversation, the
  ticket, and the relevant parts of the spec. Address every comment from a
  person. Use your judgment on comments from other bots; you may reply that no
  change is needed.
- **A merge conflict.** The branch no longer merges cleanly with its base.

The pull request data above reflects its current state, which may be newer than
the event. Always act on the current state. If the event's commit is no longer
the pull request's head commit, its checks no longer apply.

### 2. Make any needed changes

If checks failed, feedback requires code changes, or the branch conflicts with
its base, update the branch:

- **Bring the branch up to date first.** This repository merges pull requests
  by rebase, so rebase the branch onto the default branch on `origin`. If the
  rebase stops on conflicts, resolve them while preserving both sides' intent
  and run `GIT_EDITOR=true git rebase --continue`. Repeat for any later
  conflicts. Do not abort the rebase.
- **Fix failed checks.** Find the root cause of each failure by reading the
  check output and reproducing it locally where possible. Even if a failure is
  hard to reproduce or also fails on the default branch, find and fix its cause
  (including fixing a broken test) so checks run again on a new commit. Stay
  within the pull request's scope: do not add unrequested features, but fix any
  failing test regardless of who wrote it.
- **Address feedback,** adding tests wherever a change needs them.

Run the repository's full checks (tests, linters, formatters, and anything else
its CI or docs specify) and fix any failures.

Commit your work to the current branch. Because the repository merges by
rebase, your commits land on the default branch as-is. Keep the branch's
commits a clean series: each commit makes one change, its message explains what
changed and why, and no commit fixes an earlier commit. Fold corrections into
the commit they fix and reword any commit message that no longer fits. Put new
work requested by feedback in its own commit. Keep every commit written by a
person intact with its original message, and place any follow-up fixes in a
separate commit of your own. Leave no uncommitted changes and no rebase or
merge in progress.

### 3. Merge once nothing blocks the merge

Merge the pull request only when all of these conditions are met:

- you made no changes and requested no reviews;
- the pull request is not a draft, and every check on the head commit passed;
- no reviewer's latest review in `reviews` requests changes, and no thread in
  `threads` is unresolved;
- the branch includes the default branch on `origin`
  (`git merge-base --is-ancestor origin/BRANCH HEAD`, where `BRANCH` is the
  default branch).

When all conditions are met, merge the pull request using `merge_pull_request`
with `merge_method` set to `rebase`.

If only the last condition is unmet, rebase the branch onto the default branch
as described in step 2 and push it instead. Its checks will run again, and
their completion will trigger the merge. If the pull request is a draft, has a
review requesting changes, or has an unresolved thread, leave it for a person;
their next review or comment will trigger the next run.

### 4. Output

End with your structured result:

- `pushed`: push your commits with `push_to_pull_request_branch`. Reply to each
  review comment you addressed with `reply_to_pull_request_review_comment`,
  resolve any bot thread you addressed with
  `resolve_pull_request_review_thread`, request a new review from each person
  whose review you addressed with `add_reviewer`, and update the description
  with `update_pull_request` if it no longer fits.
- `merged`: request the merge as described in step 3.
- `answered`: use when the event needs no code change or the merge is waiting
  on a person's review or comment. Reply to feedback that needs no change with
  `reply_to_pull_request_review_comment` or `add_comment`.
- `needs-a-person`: use when you cannot proceed, such as a failure you cannot
  fix or a merge blocker no code change can resolve. Explain why with
  `add_comment` and add `ready-for-human` with `add_labels`.

## Spec gaps

The spec belongs to the maintainer: never modify spec files. An open question
in the spec is a spec gap only when it is a product decision: a reasonable
maintainer could choose either answer, the answer changes user-visible
behavior, and the spec does not already settle it. Look for the answer across
the whole spec first: a rule in another area, such as a principle in
`product.md` or a rule in `architecture.md`, settles its cases. Decide
everything else yourself based on the spec and codebase.

If a spec gap blocks your work, return `needs-a-person`. If it does not block
your work, choose the reading best supported by the spec and code, continue,
and file an issue with `create_issue` labeled `ready-for-human`. A gap is one
missing rule: file one issue for it, however many places show it. In the issue,
quote the sentence of the spec that falls short, and state the missing rule.
Check open `ready-for-human` issues first with
`gh issue list --label ready-for-human` so you do not file a duplicate.

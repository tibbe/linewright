# Your task

Answer the event below on the pull request, and take the pull request on toward its merge. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

- Spec: the tracked files under `docs/specs/`, and `GLOSSARY.md`
- Branch: the one checked out, the head of the pull request below.
{{facts}}

### The event

{{event}}

### The pull request, with its checks and its conversation so far

{{item}}

## Steps

### 1. Read the event

The event is one of these:

- **Its checks completed.** With the conclusion `failure`, the failed checks are the event's `failed_checks`, each with the excerpt of its job's log. The full log of one that has a `job`: `gh run view --job JOB --log`, with the check's `job` as JOB. A check without one shows what it reports at its `url`. With `success`, every check passed.
- **A review or a comment.** Read the feedback, the conversation it is part of, the ticket and the parts of the spec the feedback touches. Address every comment from a person; a comment from another bot at your judgment, and you may answer that it needs no change.
- **A conflict.** The branch no longer merges cleanly with its base.

The pull request above is as it is now, which may be past the event: answer it as it is now. Where the event's commit is no longer the pull request's head, its checks no longer count.

### 2. Make the changes the pull request needs

Where checks failed, the feedback asks for a change or the branch conflicts with its base, change the branch:

- **First, bring the branch up to date.** The repository merges pull requests by rebase, so rebase the branch onto the default branch on `origin`. Where the rebase stops on conflicts, resolve them keeping both sides' intent, and finish with `GIT_EDITOR=true git rebase --continue`, resolving any later commit it stops on the same way. Don't abort it.
- **Fix failed checks.** Find each failure's cause: read what the check reports, and reproduce it where you can. A failure you can't reproduce, or that also fails on the default branch, still has a cause to find: the checks run again only on a commit. Fix the cause, in the test if the test is wrong. Keep to the pull request's work: a fix adds nothing the ticket doesn't ask for, but a failing test is the pull request's to fix, whoever wrote it.
- **Make the changes the feedback asks for,** with tests where a change needs them.

Then run the repository's full checks (tests, linters, formatters, whatever its CI or docs say it runs) and fix what fails.

Commit your work to the current branch. The repository merges pull requests by rebase: the pull request's commits land on the default branch as they are, so leave the commits the branch adds to it a coherent series: each makes one change, its message says what the change is and why, and none corrects another. Fold a correction into the commit it corrects, and reword a commit whose message no longer fits it. A change that corrects no commit, such as one the feedback asks for that the pull request didn't make yet, is a commit of its own. Keep each commit a person wrote a commit of its own, with its message: make a correction to one a commit of your own. Leave no uncommitted changes and no rebase or merge in progress.

### 3. Merge it once nothing blocks the merge

Merge the pull request only where all of these hold:

- you changed nothing, and asked no one for a review;
- it is not a draft, and every check on the head passed;
- no reviewer's latest review in its `reviews` requests changes, and none of its `threads` is unresolved;
- the branch holds the default branch on `origin` (`git merge-base --is-ancestor origin/BRANCH HEAD`, with the default branch as BRANCH).

Then merge it with `merge_pull_request`, with `merge_method` `rebase`.

Where only the last doesn't hold, bring the branch up to date as step 2 says, and push it instead: its checks run again, and their completion brings the merge. Where it is a draft, a review requests changes or a thread is unresolved, leave it to a person: their next review or comment brings the merge.

### 4. Output

End with your result.

- `pushed`: push your commits with `push_to_pull_request_branch`. Answer each review comment you addressed with `reply_to_pull_request_review_comment`, resolve a bot's thread you addressed with `resolve_pull_request_review_thread`, ask each person whose review you addressed for a review again with `add_reviewer`, and rewrite the description with `update_pull_request` where it no longer fits.
- `merged`: you asked for the merge as step 3 says.
- `answered`: the event needs no change, or the merge waits for a person's review or comment. Answer feedback that needs no change with `reply_to_pull_request_review_comment` or `add_comment`.
- `needs-a-person`: you can't take the pull request on, such as a failure you can't fix, or a merge blocked by something no change of yours can fix. Say why with `add_comment`, and add `ready-for-human` with `add_labels`.

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the work needs a person. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and file it with `create_issue`, labeled `ready-for-human`. Don't list a gap that an open issue labeled `ready-for-human` already asks: look with `gh issue list --label ready-for-human`.

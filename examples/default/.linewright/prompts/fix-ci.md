# Your task

Make the failing checks below pass on the pull request. You must not write to GitHub or push: Linewright pushes your commits and posts what your result says.

- Spec: the tracked files matching `docs/**/*.md`
- Branch: the one checked out, the head of the pull request below.
{{facts}}

### Failing CI

List the checks that fail on the pull request's head with `gh pr checks`. The full log of one: `gh run view --job JOB --log`.

### The pull request

{{item}}

## Steps

**First, bring the branch up to date.** Where the merge method is merge or rebase, rebase it onto the default branch on `origin`. Where the rebase stops on conflicts, resolve them keeping both sides' intent, and finish with `GIT_EDITOR=true git rebase --continue`, resolving any later commit it stops on the same way. Where the merge method is squash, merge the default branch on `origin` into it. Where the merge stops on conflicts, resolve them keeping both sides' intent, and finish with `git commit`. Don't abort either.

### 1. Find the cause

Read what each check reports, and its full log where that doesn't show the cause. Reproduce the failure where you can: run the check's command, or the repository's full checks (tests, linters, formatters, whatever its CI or docs say it runs).

A failure you can't reproduce, or that also fails on the default branch, still has a cause to find: the checks run again only on a commit. Find it in the code the failing test runs. Where the log doesn't show enough, run the test as the check does: with its logs, under load, many copies at once.

### 2. Fix it

Fix the cause, in the test if the test is wrong. Keep to the pull request's work: a fix adds nothing the ticket doesn't ask for, but a failing test is the pull request's to fix, whoever wrote it. Then run the repository's full checks and fix what fails.

### 3. Commit

Commit your work to the current branch. Where the merge method is merge or rebase, the pull request's commits land on the default branch as they are, so leave the commits the branch adds to it a coherent series: each makes one change, its message says what the change is and why, and none corrects another. Fold a correction into the commit it corrects, and reword a commit whose message no longer fits it. A change that corrects no commit, such as one the feedback asks for that the pull request didn't make yet, is a commit of its own. Keep the branch's base where it is. Keep each commit a person wrote a commit of its own, with its message: make a correction to one a commit of your own. Where the merge method is squash, the pull request is squashed into one commit when it merges, so add your commits on top of the branch and rewrite none of the commits it held when you started, other than an unfinished commit. Leave no uncommitted changes and no rebase or merge in progress.

### 4. Output

End with your result.

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the work is the question of a `blocked` result. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and list it in `issues`, labeled `ready-for-human`.

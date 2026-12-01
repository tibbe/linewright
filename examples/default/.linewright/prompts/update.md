# Your task

Bring the pull request's branch below up to date with the default branch. You must not write to GitHub or push: Linewright pushes your commits and posts what your result says.

- Spec: the tracked files matching `docs/**/*.md`
- Branch: the one checked out, the head of the pull request below.
{{facts}}

Bringing the branch up to date with the default branch on `origin` stops on conflicts. Where the merge method is merge or rebase, rebase the branch onto it, and finish with `GIT_EDITOR=true git rebase --continue`, resolving any later commit it stops on the same way. Where the merge method is squash, merge it into the branch, and finish with `git commit`.

### The pull request

{{item}}

## Steps

### 1. Resolve the conflicts

Resolve them keeping both sides' intent.

### 2. Run the checks

Run the repository's full checks (tests, linters, formatters, whatever its CI or docs say it runs) and fix what the update broke.

### 3. Finish the update

Finish it as your task says; don't abort it.

### 4. Output

End with your result.

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the work is the question of a `blocked` result. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and list it in `issues`, labeled `ready-for-human`.

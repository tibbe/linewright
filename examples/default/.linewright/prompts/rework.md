# Your task

Address the feedback below on the pull request. You must not write to GitHub or push: Linewright pushes your commits, replies in the threads and posts what your result says.

- Spec: the tracked files matching `docs/**/*.md`
- Branch: the one checked out, the head of the pull request below.
{{facts}}

### Feedback to address

{{event}}

### The pull request, with its conversation so far

{{item}}

## Steps

### 1. Read the feedback

Read the feedback, the conversation it is part of, the ticket and the parts of the spec the feedback touches. Address every comment from a person; a comment from another bot at your judgment, and you may answer that it needs no change.

### 2. Make the changes

Make the changes the feedback asks for, with tests where a change needs them. Then run the repository's full checks (tests, linters, formatters, whatever its CI or docs say it runs) and fix what fails.

### 3. Commit

Commit your work to the current branch. Where the merge method is merge or rebase, the pull request's commits land on the default branch as they are, so leave the commits the branch adds to it a coherent series: each makes one change, its message says what the change is and why, and none corrects another. Fold a correction into the commit it corrects, and reword a commit whose message no longer fits it. A change that corrects no commit, such as one the feedback asks for that the pull request didn't make yet, is a commit of its own. Keep the branch's base where it is. Keep each commit a person wrote a commit of its own, with its message: make a correction to one a commit of your own. Where the merge method is squash, the pull request is squashed into one commit when it merges, so add your commits on top of the branch and rewrite none of the commits it held when you started, other than an unfinished commit. Leave no uncommitted changes and no rebase or merge in progress.

### 4. Output

End with your result.

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the work is the question of a `blocked` result. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and list it in `issues`, labeled `ready-for-human`.

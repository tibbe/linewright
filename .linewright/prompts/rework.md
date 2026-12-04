# Your task

Address the feedback below on the pull request. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

- Spec: the tracked files under `docs/specs/`, and `GLOSSARY.md`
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

Commit your work to the current branch. The repository merges pull requests by rebase: the pull request's commits land on the default branch as they are, so leave the commits the branch adds to it a coherent series: each makes one change, its message says what the change is and why, and none corrects another. Fold a correction into the commit it corrects, and reword a commit whose message no longer fits it. A change that corrects no commit, such as one the feedback asks for that the pull request didn't make yet, is a commit of its own. Keep the branch's base where it is. Keep each commit a person wrote a commit of its own, with its message: make a correction to one a commit of your own. Leave no uncommitted changes and no rebase or merge in progress.

### 4. Output

End with your result.

- `done`: push your commits with `push_to_pull_request_branch`, answer each review comment you addressed with `reply_to_pull_request_review_comment`, resolve a bot's thread you addressed with `resolve_pull_request_review_thread`, rewrite the description with `update_pull_request` where it no longer fits, and ask each person whose review you addressed for a review again with `add_reviewer`.
- `blocked` or `gave-up`: say why with `add_comment`, and add `ready-for-human` with `add_labels`.

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Look for the answer across the whole spec first: a rule in another area, such as a principle in `product.md` or a rule in `architecture.md`, settles its cases. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the work is the question of a `blocked` result. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and file it with `create_issue`, labeled `ready-for-human`. A gap is one missing rule: file one issue for it, however many places its lack shows in. In the issue, quote the sentence of the spec that falls short, and name the rule that is missing. Don't list a gap that an open issue labeled `ready-for-human` already asks: look with `gh issue list --label ready-for-human`.

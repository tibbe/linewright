# Your task

Bring the pull request's branch below up to date with the default branch. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

- Spec: the tracked files under `docs/specs/`, and `GLOSSARY.md`
- Branch: the one checked out, the head of the pull request below.
{{facts}}

Bringing the branch up to date with the default branch on `origin` stops on conflicts. The repository merges pull requests by rebase, so rebase the branch onto it, and finish with `GIT_EDITOR=true git rebase --continue`, resolving any later commit it stops on the same way.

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

- `done`: push your commits with `push_to_pull_request_branch`, and post what the update changed with `add_comment`.
- `blocked` or `gave-up`: say why with `add_comment`, and add `ready-for-human` with `add_labels`.

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Look for the answer across the whole spec first: a rule in another area, such as a principle in `product.md` or a rule in `architecture.md`, settles its cases. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the work is the question of a `blocked` result. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and file it with `create_issue`, labeled `ready-for-human`. A gap is one missing rule: file one issue for it, however many places its lack shows in. In the issue, quote the sentence of the spec that falls short, and name the rule that is missing. Don't list a gap that an open issue labeled `ready-for-human` already asks: look with `gh issue list --label ready-for-human`.

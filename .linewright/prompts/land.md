# Your task

Land the pull request below: merge it, or bring its branch up to date first. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

{{facts}}

{{item}}

{{event}}

## Steps

1. Read the pull request's checks from its `checks` above, and whether its branch is behind its base. The log of a failed check that has a `job`: `gh run view --job JOB --log`, with the check's `job` as JOB. A check without one shows what it reports at its `url`.
2. Where a check failed: say which, and what its log shows, with `add_comment`, add `ready-for-human` with `add_labels`, and answer `needs-a-person`.
3. Where the branch is behind its base: the repository merges by rebase, so rebase the branch onto the default branch on `origin`. Where the rebase stops on a conflict, abort it, say so with `add_comment`, add `ready-for-human` with `add_labels`, and answer `needs-a-person`. Otherwise push with `push_to_pull_request_branch`, and answer `updated`.
4. Otherwise: merge it with `merge_pull_request`, with `merge_method` `rebase`, and answer `merged`. Where the merge is skipped for a reason that no update fixes, such as an unresolved review thread, say what it needs with `add_comment`, add `ready-for-human` with `add_labels`, and answer `needs-a-person`.

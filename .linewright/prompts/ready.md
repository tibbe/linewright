# Your task

The checks of the pull request below have finished. Decide whether it is ready for review. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

{{facts}}

{{item}}

## Steps

1. Read the pull request's checks from its `checks` above. The log of a failed check that has a `job`: `gh run view --job JOB --log`, with the check's `job` as JOB. A check without one shows what it reports at its `url`.
2. Where every check passed: mark it ready for review with `mark_pull_request_as_ready_for_review`, where it is a draft, and answer `ready`.
3. Where a check failed: say which, and what its log shows, with `add_comment`, add `ready-for-human` with `add_labels`, and answer `needs-a-person`.

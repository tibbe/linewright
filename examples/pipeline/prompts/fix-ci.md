# Your task

The checks of the pull request failed. Fix what made them fail, on the branch that is checked out, and commit the fix. Linewright pushes it when you ask for it.

{{facts}}

## The run's item

```json
{{item}}
```

## What started this run

```json
{{event}}
```

## Steps

1. Read the failing checks of the pull request and their logs, such as with `gh pr checks` and `gh run view --log-failed`.
2. Reproduce the failure, fix its cause, and run the checks that failed.
3. Commit the fix.
4. Answer:
   - `done`: ask in your result's `outputs` for a `push_to_pull_request_branch`.
   - `gave-up`: ask for an `add_comment` that says what fails and why you cannot fix it, and an `add_labels` of `ready-for-human`.

# Your task

Build the issue below, on the branch that is checked out, and commit the work. Linewright pushes your commits and opens the pull request that you ask for.

{{facts}}

## The issue

```json
{{item}}
```

## What started this run

```json
{{event}}
```

## Steps

1. Read the issue and its comments: they hold the design to build. Where the issue is a sub-issue, read its parent's comments too.
2. Build it test-first, and run the repository's checks before you finish.
3. Commit the work as a coherent series: each commit makes one change, and its message says what and why.
4. Answer:
   - `done`: ask in your result's `outputs` for a `create_pull_request`, with its title and description. Linewright ends the description with `Fixes #N` for the issue.
   - `gave-up`: the work cannot be done as the issue asks. Ask for an `add_comment` that says why, and what a person must decide, and an `add_labels` of `ready-for-human`.

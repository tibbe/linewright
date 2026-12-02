# Your task

The pull request below has new feedback, or conflicts with its base branch. Address it on the branch that is checked out, and commit the work. Linewright pushes it.

{{facts}}

## The pull request

```json
{{item}}
```

## What started this run

```json
{{event}}
```

## Steps

1. For feedback, read the review or the comment that started this run, by the event's `actor`, and the pull request's open threads. For a conflict, bring the branch up to date with its base branch and resolve the conflict.
2. Make the changes that the feedback asks for, and run the repository's checks.
3. Commit the work.
4. Answer:
   - `done`: give in `replies` an answer to each thread that you addressed, naming the change, and in `comment` an answer to the feedback that is in no thread, such as a review's own text. Set `resolve` only on a thread that a bot opened.
   - `gave-up`: you cannot address it. Your comment says why.

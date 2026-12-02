# Your task

Triage the issue below: establish the facts, so that the people who decide don't have to do the research. Leave the issue open and the repository's files as they are.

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

1. Read the issue and its comments, then the code and the documentation that it touches.
2. For a bug, try to reproduce it. Say what you ran and what it did.
3. Look for an open or closed issue that it duplicates, and for a fix that already landed. Point to them; don't close anything.
4. Decide what the issue needs next, and ask in `outputs` for an `add_comment`, for a `remove_labels` of the label that started this run, `needs-triage` or `needs-info`, and for an `add_labels`:
   - `ready`: it is clear what to build. Your comment is the brief that the design starts from: the problem, the facts you found and what done looks like. Add the label `ready-for-agent`.
   - `needs-info`: a fact that only a person knows is missing. Ask for it in your comment, mentioning the people who can answer, usually the reporter. Add the label `needs-info`.
   - `needs-a-person`: a maintainer must decide, such as whether the change is wanted. Your comment gives the facts and your recommendation. Add the label `ready-for-human`.

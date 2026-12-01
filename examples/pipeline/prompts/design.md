# Your task

Design the issue below: choose the structure of the code before any of it is written, and cut the work where one session cannot build it well. You must not change the repository's files.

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

1. Read the issue and its comments, and the code and the documentation that it touches.
2. Find how the code is structured where the change goes. Where that structure makes the problem likely, choose one that removes the kind of problem, not only this instance.
3. Write the design in your comment: the parts that change, what each is responsible for, and the interfaces between them.
4. Decide:
   - `build`: one session can build it. The implement stage starts from your comment.
   - `cut`: it is too big for one session. Give the pieces in `issues`, in the order to build them, each with `parent` set to `item`, the label `ready-for-agent`, `blocked_by` for the pieces it builds on, and a body that says what to build and links back to this issue. Your comment lists them and says why they are cut that way.
   - `nothing-to-build`: the code already does what the issue asks, or no design can do it. Your comment says why.

# Your task

The pull request below changed the spec and was merged. Design the work that brings the code in step with it, and cut it into issues. You must not change the repository's files.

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

1. Read the pull request's diff of the spec, such as with `gh pr diff`, and the code that it touches.
2. Find what the code does not yet do as the spec now says. Where the code already does it all, answer `nothing-to-build`, and say why in your comment, an `add_comment` in your result's `outputs`.
3. Design the change: the parts that change, what each is responsible for, and the interfaces between them.
4. Cut the work into issues that one session each can build well, in the order to build them. Ask for a `create_issue` of each in your result's `outputs`, with a `temporary_id`, `blocked_by` the `temporary_id`s of the issues it builds on, and a body that holds its part of the design and links to the pull request.
5. Answer `cut`, with the issues and an `add_comment` that gives the design and the issues in order, with why they are cut that way.

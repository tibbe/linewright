# Your task

Implement the ticket below on its branch. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

- Spec: the tracked files under `docs/specs/`, and `GLOSSARY.md`
- Branch: the one checked out. Where it contains earlier runs' work on the ticket, its comments say what they tried: build on that work, or, if it is not worth keeping, reset the branch to the default branch on `origin` and start again. The fixed point for review is the default branch on `origin`.
{{facts}}

{{item}}

Where the ticket has a `parent`, that issue's comments contain its design: read them with `gh issue view`.

Where the ticket, or its parent, is a spec change, its body links the pull request that changed the spec. Find that pull request's merge in `git log` on the default branch, and read the spec files it changed with `git show`: they are among the parts of the spec your work touches.

## Steps

### 1. Implement the ticket

Call the Skill tool with `implement` and work as it says.

### 2. Output

End with your result.

- Every outcome: take off `ready-for-agent` with `remove_labels`.
- `done`: open the pull request with `create_pull_request`, with its title and description per the `pr` skill. Set an `output_id` on it and reference that ID in the `depends-on` of `remove_labels`, so that the label stays where the pull request could not be opened.
- `blocked` or `gave-up`: say why with `add_comment`, and add `ready-for-human` with `add_labels`.
- File each spec gap with `create_issue`, labeled `ready-for-human`. Don't list a gap that an open issue labeled `ready-for-human` already asks: look with `gh issue list --label ready-for-human`.

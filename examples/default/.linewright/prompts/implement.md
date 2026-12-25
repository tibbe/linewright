Implement the ticket below on the checked-out branch by calling the Skill tool
with `implement`. Do not push or write to GitHub directly—request all GitHub
mutations through `outputs` in your result.

- Spec: `docs/specs/` and `GLOSSARY.md` (read-only; never edit spec files).
- Branch: the checked-out branch. If an earlier run left commits on it, check
  the ticket's comments for what was tried and either build on that work or
  reset to the default branch on `origin`. Review against the default branch on
  `origin`.
{{facts}}

## Ticket

{{item}}

- If the ticket has a `parent`, read the parent issue's comments for the design.
- If the ticket or its parent came from a spec change, its body links the spec
  PR—inspect that PR's merge commit on the default branch to see which spec
  files changed.

## Outputs

- **Every outcome:** remove `ready-for-agent`.
- **`done`:** open the pull request (`create_pull_request`) formatted per the
  `pr` skill. Set an `output_id` on `create_pull_request` and list it in
  `depends-on` on `remove_labels` so `ready-for-agent` stays if opening the PR
  fails.
- **`blocked` or `gave-up`:** comment explaining why and add `ready-for-human`.
- **Non-blocking spec gaps:** file one `ready-for-human` issue per missing rule
  (check `gh issue list --label ready-for-human` first to avoid duplicates).

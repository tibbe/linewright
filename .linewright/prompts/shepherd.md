Handle the pull request event below and move the PR toward merging. Do not push
or write to GitHub directly—request all GitHub mutations and pushes through
`outputs` in your result.

- Spec: `docs/specs/` and `GLOSSARY.md` (read-only; never edit spec files).
- Branch: the PR's head branch is checked out.
{{facts}}

## Event

{{event}}

## Pull request

{{item}}

## Policies

- **Act on current state.** The PR payload may be newer than the event; ignore
  check results from stale commits.
- **Reviews and comments.** Address all feedback from humans. Use judgment on
  bot comments and reply if no change is needed.
- **Updating the branch.** When fixing failed checks, addressing feedback, or
  resolving conflicts:
  - Rebase onto the default branch on `origin` first.
  - Fix every failing check—even flaky ones or failures also present on the
    default branch—while staying within the PR's scope.
  - Run the repository's full checks before finishing.
  - Keep commits clean for a rebase merge (fold fixes into your earlier commits
    rather than adding fixup commits, put new review-requested work in its own
    commit, and never amend or reword commits authored by a human).
- **Merging.** Merge (`merge_method: "rebase"`) only when you made no changes,
  requested no reviews, the PR is not a draft, all checks on `HEAD` passed, no
  reviewer's latest review requests changes, and no review thread is unresolved.
  Otherwise leave it for the next event.

## Outcomes

- `pushed`: push the updated branch, reply to addressed review comments, resolve
  addressed bot threads, re-request review from each human whose review you
  addressed, and update the PR description if needed.
- `merged`: merge the PR.
- `answered`: no code changes needed (e.g., replying to feedback that requires
  no changes, or waiting on human review/unresolved human threads).
- `needs-a-person`: blocked on something code changes cannot fix (an unfixable
  failure, an external blocker, or a blocking spec gap). Comment explaining why
  and add the `ready-for-human` label.

## Spec gaps

A spec gap is an unsettled product decision in the spec where reasonable
maintainers could disagree and the choice changes user-visible behavior (check
principles and rules across the whole spec first; implementation details are
yours to decide).

- If a spec gap blocks this PR, return `needs-a-person`.
- Otherwise, pick the reading best supported by the spec and codebase, continue,
  and file one `ready-for-human` issue quoting the spec and stating the missing
  rule (check `gh issue list --label ready-for-human` first to avoid
  duplicates).

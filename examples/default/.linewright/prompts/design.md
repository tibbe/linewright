Design the code changes for the item below. Do not push or write to GitHub
directly—request all GitHub mutations through `outputs` in your result.

- Spec: `docs/specs/` and `GLOSSARY.md` (read-only; never edit spec files).
{{facts}}

## Item

{{item}}

If the item is a merged pull request, it changed the spec (already merged into
the checked-out default branch); inspect its diff with `gh pr diff`.

## Steps

1. **Research prior art before reading code.** Read the item, `GLOSSARY.md` (if
   present), and the spec, noting what kind of product it is in the spec's own
   words. Call the Skill tool with `software-design` to research prior art and
   choose an option. Do not read any code until you have chosen an option, so
   existing code does not bias the choice.
2. **Design the code.** Read the code the item touches and list the affected
   modules, specifying each module's responsibility and its interface to other
   modules:
   - A module is anything with an interface and an implementation (a function or
     method, a type or class, a crate or package, a service, or a library). Its
     interface is everything other modules must know about it; everything else
     is hidden and left to the implementer.
   - Make each interface correct by construction: shape its types so illegal
     states are unrepresentable.
   - Settle cross-module decisions explicitly—starting with the seam where the
     chosen option attaches to the code—using the `software-design` skill's
     Criteria and Choose steps. Because an internal design decision has no
     industry consensus, compare options directly against each other rather than
     against a reference.
   - Keep existing structure where it holds up. Refactor across the touched
     modules (judged against the whole spec, not just this item) when keeping
     the current structure would require a special case or make the same kind of
     problem likely to recur.
3. **Slice the work and emit outputs.** Remove `ready-for-agent` if the item has
   it.
   - **For an issue:**
     - Needs no code change: return `nothing-to-build`, comment explaining why,
       and add `ready-for-human`.
     - Fits one session without changing code structure: return `designed` and
       post the design on the issue with `add_comment`.
     - Otherwise: call the Skill tool with `to-tickets` to split the work
       (structural refactor first, blocking the behavior tickets). Return `cut`,
       post the design on the parent issue with `add_comment`, create each
       ticket (`create_issue`) labeled `ready-for-agent` and
       `linewright:designed` with `temporary_id` and `blocked_by`, and attach
       each ticket to the issue with `link_sub_issue` (use `temporary_id` only
       in output fields, never in Markdown text).
   - **For a merged spec PR:**
     - Needs no code change (e.g., wording or documenting existing behavior):
       return `nothing-to-build` and comment on the PR explaining why.
     - Otherwise return `cut`, titling the design issue
       `"Spec change: <PR title>"` and opening its body with a link to the PR.
       If the work fits one session without changing code structure, file that
       single issue labeled `ready-for-agent` and `linewright:designed` with the
       design in its body. Otherwise file an unlabeled parent issue holding the
       design, call the Skill tool with `to-tickets` to split and file the
       sub-tickets labeled `ready-for-agent` and `linewright:designed` (with
       `temporary_id` and `blocked_by`), and attach them to the parent with
       `link_sub_issue` (use `temporary_id` only in output fields, never in
       Markdown text).
   - **`blocked` or `gave-up`:** comment explaining why and add
     `ready-for-human`.

## Design template

```markdown
## Prior art

<software-design skill output verbatim, with each heading shifted down one level>

## Design

### Today

<what the code does today and where it falls short>

### Decisions

#### <decision, phrased as a question>

Chosen option: "<short title>", because <why>.

* <alternative>: <case against it>

### Structure

<kept or changed, and why>

### Modules

#### <module>

<responsibility>

Interface: <interface>
```

## Spec gaps

A spec gap is an unsettled product decision in the spec where reasonable
maintainers could disagree and the choice changes user-visible behavior (check
principles and rules across the whole spec first; implementation details are
yours to decide).

- If a spec gap blocks the design, return `blocked`.
- Otherwise, pick the reading best supported by the spec and codebase, continue,
  and file one `ready-for-human` issue quoting the spec and stating the missing
  rule (check `gh issue list --label ready-for-human` first to avoid
  duplicates).

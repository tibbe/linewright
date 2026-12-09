# Your task

Design the code for the item below. You must not write to GitHub or push. Ask for each write in your result's `outputs`, from those your result schema offers: Linewright makes them once you end.

- Spec: the tracked files under `docs/specs/`, and `GLOSSARY.md`
{{facts}}

{{item}}

Where the item is a merged pull request, it changed the spec: read its diff with `gh pr diff`. The repository is checked out at the default branch, with the change merged.

## Steps

### 1. Research prior art and choose an option

Read the item, `GLOSSARY.md` if present, and the spec. Where the spec introduces the product, note what kind of product it is, in the spec's words. Then call the Skill tool with `software-design`, and find how the problem has been solved before and choose an option from it, as it says. Read none of the code until the option is chosen, so that the code as it is doesn't shape the choice.

### 2. Design the code

Read the code the item touches.

A design names the modules the change touches. For each, it says what the module is responsible for and its interface to the other modules. A module is anything with an interface and an implementation: a method or function, a class, a package, a service or a library the code uses. Its interface is everything the other modules must know of it. Everything else the module hides, and the implementer decides it.

Make each interface correct by construction:

- **Make illegal states unrepresentable**: shape its types so that only valid
  combinations of data can be constructed.

Some decisions affect more than one module, and must be made before work on the modules can begin. Those are the design's. The first is the seam, where the option attaches to the code. Choose each by the software-design skill's Criteria and Choose steps, with the ways it could go as its options. A decision of the design has no consensus, so compare its options with each other rather than with a reference, and take the one that wins.

Keep the code's structure where it holds up. Change it where the change would add a special case to it, or where the structure makes the problem likely, so that the same kind of problem would come back.

A changed structure covers the modules the change touches, judged against the whole spec rather than the item alone.

### 3. Cut the work

Build an issue as it is, in one session, when it fits one and doesn't change the code's structure: answer `designed`, and post your design on the issue with `add_comment`: the issue's implementer reads it there.

Otherwise, call the Skill tool with `to-tickets` and cut the work into tickets to your design: the structure change is the first ticket, and the behavior change comes after it, blocked by it. Answer `cut`, and file each ticket with `create_issue`: give it a `temporary_id`, a ticket it is blocked by is in its `blocked_by`, by `temporary_id`, and its labels are `ready-for-agent` and `linewright:designed`. Make each ticket a sub-issue of the issue with a `link_sub_issue` whose `sub_issue_number` is the ticket's `temporary_id`.

Post your design on the issue with `add_comment`: the implementer of each ticket reads it there.

A merged pull request is no issue to build, so answer `cut` for it where it needs code. Where the spec change needs none, such as a change of wording or a statement of what the code already does, answer `nothing-to-build`. Where its work fits one session and doesn't change the code's structure, file one issue, with those labels and with the design in its body. Otherwise, file first an issue that holds the design, with no label, and make each ticket its sub-issue with a `link_sub_issue`: `parent_issue_number` is that issue's `temporary_id`, and `sub_issue_number` the ticket's. Either way, title the issue that holds the design "Spec change: TITLE", where TITLE is the pull request's title, and open its body with a link to the pull request.

### 4. Output

Take off `ready-for-agent` with `remove_labels`, where the item has it. With `nothing-to-build`, `blocked` or `gave-up`, say why with `add_comment`. With `blocked` or `gave-up`, also add `ready-for-human` with `add_labels`; on an issue, also with `nothing-to-build`.

End with your result. The design, in this template:

```markdown
## Prior art

<the software-design skill's output, as it gave it, each of its headings one level down>

## Design

### Today

<what the code does today and where it falls short>

### Decisions

#### <the decision, as a question>

Chosen option: "<a short title for the way taken>", because <why>.

* <another way it could go>: <the case against it>

### Structure

<kept or changed, and why>

### Modules

#### <the module>

<what it is responsible for>

Interface: <its interface>
```

## Spec gaps

The spec is the maintainer's: change no file of it. A question the spec leaves open is a spec gap only when it is a product decision: a reasonable maintainer could want either answer, the answer changes what a user sees, and the spec's wording doesn't already settle it. Look for the answer across the whole spec first: a rule in another area, such as a principle in `product.md` or a rule in `architecture.md`, settles its cases. Anything else is yours to decide, as the spec and the code support best.

A gap that blocks the design is the question of a `blocked` result. For a gap that doesn't, choose the reading the spec and the code support best, carry on, and file it with `create_issue`, labeled `ready-for-human`. A gap is one missing rule: file one issue for it, however many places its lack shows in. In the issue, quote the sentence of the spec that falls short, and name the rule that is missing. Don't list a gap that an open issue labeled `ready-for-human` already asks: look with `gh issue list --label ready-for-human`.

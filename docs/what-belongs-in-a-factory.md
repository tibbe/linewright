# What belongs in a software factory

The principles below describe the target direction for Linewright as models grow
more capable. They separate permanent factory structure from temporary
workarounds for today's models. Linewright still uses practical workarounds
where current models fall short, and these principles clarify which parts of the
design are foundational and which parts should stay easy to remove later.

## People supply intent and local conventions

Model capability alone cannot determine the product a project's maintainers want
to build or the user trade-offs they accept.

- **Product decisions.** People decide the software's behavior and user
  trade-offs. Agents carry out the engineering work and surface genuine product
  ambiguities instead of silently making product calls.
- **Project specifics, not general craft.** Standing instructions to agents
  state choices specific to the project, such as domain rules and local
  conventions, while leaving general engineering craft to the agent.

## Hard boundaries outside the model

Prompts guide an agent's judgment; they do not enforce guarantees. Even with
trusted inputs, a capable agent can misjudge scope or rationalize a shortcut
toward its goal. Untrusted inputs add the risk of active misdirection. Safety
and policy invariants therefore belong in deterministic code outside the model.

- **Deterministic boundaries.** Deterministic code outside the agent enforces
  security, authority and resource invariants, such as intake authorization,
  permitted external side effects, and time or spend budgets.
- **Agent autonomy.** Inside those boundaries, each stage assigns the agent a
  broad goal and lets it choose its own steps and recover from failures, rather
  than encoding step-by-step procedures or failure branches in the workflow.
  Hard external boundaries make broad autonomy safe.

## Continuous context, split for independent judgment

Strong models do not need the factory to segment or summarize their context.

- **Continuity by default.** One piece of work keeps one continuous
  conversation so the agent retains its earlier design choices and failed
  attempts.
- **Independent judgment.** An author session tends to rationalize its own
  choices regardless of model capability. Verification, code review and scoring
  benefit from a separate worker with a fresh context that judges the artifact
  instead of defending its own earlier work.

## System oversight and measurement

When most changes land with little or no human review, human attention moves
from reading every diff to overseeing and tuning the factory.

- **Audit records.** The factory records inputs, transcripts, external side
  effects, costs and outcomes so maintainers and operators can inspect every
  run after the fact.
- **Benchmarks on real work.** Replaying captured work lets maintainers measure
  changes to models, harnesses, prompts and workflows on quality and
  cost—including testing when a temporary workaround no longer helps and can be
  deleted.

## Senior-engineer test

Test any proposed rule or piece of structure with one question: *would you
impose this constraint on a trusted senior engineer?* You still require human
sign-off on product decisions, least privilege, automated checks, independent
review, a spend budget and an audit trail. You do not restrict a senior
engineer to narrow tools or script their steps in advance.

# Software factory design axes

Software factories occupy a shared design space, and different systems choose
different points in it. Its orthogonal axes explain how systems differ and
which combinations are coherent. This document maps those axes across
comparable factories and records the choices and trade-offs Linewright makes.

## Criteria for an axis

Each axis below describes a choice in product behavior or system boundaries
that meets two criteria:

1. **A real trade-off.** Capable systems choose different options, and every
   option carries a real architectural or operational cost.
2. **Orthogonality.** A factory can change its position on one axis without a
   single choice on another axis forcing that decision.

## Design axes

### 1. Human coordination surface

Where people and agents coordinate work.

- **Tracker-native.** The existing issue and code tracker acts as the shared
  state machine. People work with agents in the same place they work with
  teammates, though every interaction and state must fit the tracker's model.
- **Factory-owned UI.** The factory provides its own interface and task state
  alongside the repository. The factory can tailor the interaction model (such
  as live conversational steering or tasks spanning repositories), at the cost
  of a second place people must monitor and keep in sync.

| System | Tracker-native | Factory-owned UI |
| --- | --- | --- |
| **Linewright** | GitHub | |
| **OpenFabriq** | GitHub | |
| **`gh-aw`** | GitHub | |
| **Archon** | | Work-item store with its own UI and chat surfaces |
| **Symphony** | Linear or GitHub | |
| **Warp Factories** | | Web inbox and foreman chat (with tracker triggers) |
| **Open SWE** | | Web UI and Slack threads/cards (with tracker triggers) |

### 2. Run lifecycle across external waits

A *run* is one execution of a factory workflow. This axis covers whether a run
exits or pauses when waiting on something outside the factory, such as CI or
human input.

- **Event-driven runs that exit.** Each run handles one event and exits,
  leaving no suspended workflow instance while waiting. Restarts and upgrades
  have no paused runs to migrate or orphan, though one task spans multiple runs
  and cross-run loops need explicit limits.
- **Paused or long-lived runs.** One run owns the task across pauses and wakes
  on new events. A single run records the whole story, while the factory must
  route wake-ups and manage paused state across restarts and upgrades.

| System | Event-driven runs that exit | Paused or long-lived runs |
| --- | --- | --- |
| **Linewright** | One run per event; loops stay within a run | |
| **OpenFabriq** | One run per event; review rounds loop within a run | |
| **`gh-aw`** | One GitHub Actions run per trigger | |
| **Archon** | Software-factory pack stages finish on asks or waits | Static DAG engine also supports durable `wait:` nodes |
| **Symphony** | Exits when handing off for human review | Blocks inside the merging run while CI runs |
| **Warp Factories** | | Pauses at blueprint gates and resumes on follow-up events |
| **Open SWE** | | Persistent thread woken by events and schedules |

### 3. Session memory across events

Whether an agent handling a follow-up event starts with a clean context or
retains its earlier session on that work.

- **Fresh context per event.** Each event starts a new session with no stored
  history from earlier runs. No cross-run session storage is needed, at the
  cost of forgetting why earlier approaches were chosen or rejected.
- **Continuous context across events.** Follow-up runs retain the earlier
  session's history on that work. The agent remembers its prior reasoning, at
  the cost of carrying larger context across long waits.

| System | Fresh context per event | Continuous context across events |
| --- | --- | --- |
| **Linewright** | | Forks each worker's latest session on the issue or pull request |
| **OpenFabriq** | All follow-up events and reviewer rounds | |
| **`gh-aw`** | Default across triggers | Experimental `engine.durable` session restore |
| **Archon** | Default across runs | Opt-in `context: same` forks the node's latest session |
| **Symphony** | Fresh thread per run (keeps written notes in a tracker comment) | |
| **Warp Factories** | | Continues each worker's conversation across revisions on the work item |
| **Open SWE** | | Continues the owning coding and reviewer threads across revisions |

### 4. Workspace across pauses

Whether local workspace state survives while work waits on external events.

- **Clean checkout per run.** Each run starts from a fresh checkout of the
  remote branch and discards it when finished. Disk usage stays bounded and
  matches remote state, though stopping early loses unpushed edits and
  follow-ups rebuild branch changes.
- **Preserved workspace across pauses.** Uncommitted files and local state
  carry over across pauses. Follow-ups resume where the filesystem left off, at
  the cost of workspace storage and reconciling local state with external
  pushes.

| System | Clean checkout per run | Preserved workspace across pauses |
| --- | --- | --- |
| **Linewright** | Clone copied from a warm setup environment | |
| **OpenFabriq** | Detached git worktree deleted after the run | |
| **`gh-aw`** | Fresh GitHub Actions checkout per job | |
| **Archon** | Default across event-triggered runs | Retains git worktree across durable waits or checkout handoffs |
| **Symphony** | | Keeps per-issue directory on disk until the ticket closes |
| **Warp Factories** | | Restores a saved git-diff patch onto a fresh container, or reuses worktrees |
| **Open SWE** | | Keeps a dedicated cloud sandbox per coding thread |

### 5. Execution boundary

Whether runs share the operator's host environment or execute inside per-run
compute and network isolation.

- **Shared host environment.** Runs execute as processes in the operator's host
  environment, separated by working directories and environment filtering.
  Self-hosting stays fast and simple, while concurrent runs share the host
  kernel and network.
- **Isolated per-run sandbox.** Each run executes in its own isolated compute
  and network boundary. Untrusted code is contained per run, at the cost of
  sandboxing overhead and restricted access to host capabilities.

| System | Shared host environment | Isolated per-run sandbox |
| --- | --- | --- |
| **Linewright** | Host or single shared container | |
| **OpenFabriq** | | Local OS sandbox with an outbound domain allow-list |
| **`gh-aw`** | | Ephemeral GitHub Actions VM with an egress firewall |
| **Archon** | Default host processes | Optional Docker container per run |
| **Symphony** | Host or shared SSH workers | |
| **Warp Factories** | Optional self-hosted direct runners | Per-run cloud containers or pods with network policies |
| **Open SWE** | | Dedicated cloud sandbox per thread |

### 6. External writes

Whether the agent writes to the repository and tracker directly while working,
or requests writes for the factory to apply after the step ends.

- **Declarative post-step outputs.** The agent returns typed write requests at
  the end of its step, and the factory validates policy and applies them
  atomically. Failed steps leave no partial noise, though every allowed action
  must be modeled as an output and an agent cannot write and observe external
  reactions within one step.
- **Interactive writes during the session.** The agent pushes code and calls
  tracker APIs live while working. New operations need no factory output schema
  and the agent can inspect results immediately, at the cost of partial side
  effects escaping before the run finishes.

| System | Declarative post-step outputs | Interactive writes during the session |
| --- | --- | --- |
| **Linewright** | Typed `can` outputs applied by Linewright | |
| **OpenFabriq** | Typed `can` proposals staged locally and applied after checks | |
| **`gh-aw`** | Typed `safe-outputs` applied after a threat-detection job | |
| **Archon** | Workflow `returns` for item state and questions | Typed forge plugins and node commands |
| **Symphony** | | Workspace `git`/`gh` plus host-forwarded tracker API tools |
| **Warp Factories** | | Direct `git push` plus server-hosted GitHub MCP tools |
| **Open SWE** | | `git` and `gh` mediated live by a host credential proxy |

### 7. External reads

Whether the agent reads only external state captured at step start, or queries
external systems on demand.

- **Pre-captured snapshot.** The factory supplies pre-fetched context at start
  and blocks live queries. Runs stay hermetic and reproducible offline, though
  the agent cannot look up anything outside the snapshot.
- **Live external queries.** The agent queries repositories and trackers on
  demand during execution. Open-ended investigation works naturally, at the
  cost of depending on live external state that changes over time.

| System | Pre-captured snapshot | Live external queries |
| --- | --- | --- |
| **Linewright** | Benchmark trials block `gh` against the task's repository | Live runs allow read-only `gh` alongside pre-captured snapshots |
| **OpenFabriq** | Pre-fetched item and check context | |
| **`gh-aw`** | | Live GitHub queries filtered by tool allow-lists and comment integrity |
| **Archon** | Admission-frozen inputs when nodes carry no forge access | Live queries via scripts and forge plugins |
| **Symphony** | | Initial issue snapshot plus live tracker queries |
| **Warp Factories** | Benchmark tasks freeze prompts, pin commit SHAs and support repository substitutions | Live runs pair trigger payloads with live MCP queries |
| **Open SWE** | | Live GitHub and tracker polls on wake-up |

### 8. Landing authority

Whether the factory merges qualifying changes on its own once automated checks
pass, or stops for a person to approve or merge.

- **Autonomous merge behind checks.** Once required automated checks pass, the
  factory merges without human intervention. Routine changes ship unattended,
  placing higher weight on automated verification.
- **Human approval or merge required.** Agents prepare and maintain the pull
  request while a person approves or merges it. A person absorbs final product
  and security risk, while human review caps throughput.

| System | Autonomous merge behind checks | Human approval or merge required |
| --- | --- | --- |
| **Linewright** | Gated `merge_pull_request` pinned to the checked commit | When `merge_pull_request` is omitted or handed off |
| **OpenFabriq** | Optional gated `merge_pull_request` after pre-push checks | Default when `merge_pull_request` is omitted |
| **`gh-aw`** | | Always required on the default branch |
| **Archon** | SHA-pinned forge `pr.merge` step | Optional approval asks before merge |
| **Symphony** | Agent merges once ticket enters `Merging` and CI passes | Person moves ticket into `Merging` |
| **Warp Factories** | | Default ("Never merge a PR"); optional merge-queue admission |
| **Open SWE** | | Reviewers approve on a Slack card before backend merge |

### 9. Workflow storage

Where the factory's workflow configuration is stored and versioned.

- **In the repository.** Workflow definitions live in git beside the code and
  change through pull requests. Workflow changes are versioned with the
  project, at the cost of potential skew when an older deployed server reads
  the default branch.
- **In the service or deployment.** Workflow definitions live in the factory
  service or host configuration rather than project branches. Updates avoid
  branch skew, at the cost of separating workflow history from repository
  commits.

| System | In the repository | In the service or deployment |
| --- | --- | --- |
| **Linewright** | `.linewright/` on the default branch | |
| **OpenFabriq** | `openfabriq/` in git, pinned via `openfabriq apply` | |
| **`gh-aw`** | `.github/workflows/*.md` compiled to `.lock.yml` | |
| **Archon** | `.archon/workflows/` DAGs and pack policy files | Deployment-owned trigger bindings |
| **Symphony** | `WORKFLOW.md` in git, hot-reloaded | |
| **Warp Factories** | Repository-backed `factory.yaml` | Cloud-hosted `factory.yaml` |
| **Open SWE** | `.robin/` review and routing settings | Service code and database automations |

### 10. Improvement loop

How changes to the factory are evaluated or learned over time.

- **Manual edits only.** Maintainers update the factory configuration directly
  without built-in evaluation tooling. Setup costs nothing, while changes ship
  without controlled before-and-after measurements.
- **Offline benchmark replay.** The factory replays captured tasks across
  candidate configurations with automated scoring before rollout. Changes are
  tested empirically, at the cost of task-isolation rules and evaluation
  compute.
- **Online production scoring and failure mining.** The factory continuously
  scores or tracks failures across live runs, grouping recurring failures into
  proposed configuration changes or persistent memory. Regressions and
  recurring pitfalls surface from live traffic automatically, at the risk of
  instruction bloat or unreviewed drift when updates bypass pull requests.

| System | Manual edits only | Offline benchmark replay | Online production scoring and failure mining |
| --- | --- | --- | --- |
| **Linewright** | | Benchmarks on captured runs | |
| **OpenFabriq** | When `learning` is disabled | | Tracks live check and review failures and proposes rule changes once a cause recurs |
| **`gh-aw`** | Default | | Optional agent-written `repo-memory` branches |
| **Archon** | Direct configuration edits | | |
| **Symphony** | Direct `WORKFLOW.md` edits | | |
| **Warp Factories** | | Benchmark suites and scorers | Sampled production scorers trigger self-improvement runs past a failure threshold |
| **Open SWE** | Direct configuration edits | | |

## Coherent bundles and clashing combinations

Although a factory can vary each axis on its own, certain choices pull
neighbors along with them. Three bundles recur across comparable systems, and
Linewright occupies a deliberate fourth point between the first and third:

- **Stateless event rules.** `gh-aw` and OpenFabriq combine tracker-native
  coordination, short runs per event, clean checkouts, fresh contexts and
  declarative outputs. Nothing long-lived can corrupt or orphan, at the cost of
  forgetting context across rounds.
- **Stateful workflow graph.** Archon pairs a work-item store with explicit
  DAGs and typed transitions. The graph carries state and procedure across
  steps without relying on one long conversation, at the cost of having to
  foresee failure paths in the workflow definition.
- **Persistent owner.** Warp Factories and Open SWE combine a factory UI, one
  long-lived thread, preserved workspace state, interactive tools and human
  merge approval. Workflow definitions stay thin because the live thread and
  workspace hold state, at the cost of heavier lifecycle machinery and keeping
  a person in the merge path.
- **Linewright's bundle (event-driven runs with carried context).** Linewright
  keeps the tracker-native coordination, short event-driven runs, clean
  checkouts and declarative outputs of stateless event rules, while adding
  continuous per-worker context (via session forking) and offline benchmark
  replay. Carrying context across short runs removes cross-round amnesia
  without paused runs or persistent sandboxes, and declarative `can` outputs
  with commit-tied checks allow autonomous merging without a human merge gate.

Four combinations show what goes wrong when incompatible choices meet:

1. **Paused runs plus external event triggers for the same lifecycle.** If a
   run pauses mid-workflow waiting for CI while reviews or conflicts start
   separate event-driven runs, events arriving during a pause collide with or
   cancel the waiting run, while events arriving after the run exits go
   unhandled.
2. **Procedural stage graphs plus continuous context.** Step-by-step stage
   graphs exist to carry state across stateless sessions, whereas continuous
   context lets one broad stage remember what it tried. Combining both encodes
   procedure twice and restricts the agent without adding safety.
3. **Autonomous merge plus unmediated interactive writes.** Interactive write
   tools work coherently when a person reviews and merges the pull request, and
   autonomous merging works coherently when allowed writes and commit-tied
   merge checks are enforced outside the agent. Combining autonomous merging
   with unmediated session credentials lets a misdirected turn land unverified
   changes directly onto the default branch.
4. **Offline benchmark replay plus live reads or shared in-place threads.** If
   a replayed step queries live repository state, it sees how the task later
   turned out; if live follow-up runs append in place to one shared session,
   earlier run boundaries no longer have an untouched snapshot to branch
   trials from. Offline replay therefore pulls toward blocking live reads in
   trials and forking sessions per run.

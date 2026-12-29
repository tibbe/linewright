# Software factory design axes

Maps the orthogonal choices in software factory design—each carrying a real
architectural or operational trade-off—across comparable systems, and records
Linewright's position.

## Design axes

### 1. Human coordination surface

- **Tracker-native:** The issue/code tracker is the shared state machine. People
  work where they already collaborate, but every interaction must fit the
  tracker's model.
- **Factory-owned UI:** Dedicated UI and task state beside the repository.
  Allows richer steering and cross-repo tasks, at the cost of a second surface
  to monitor and sync.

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

- **Event-driven runs that exit:** Each run handles one event and exits. No
  paused state to migrate across restarts, though one task spans multiple runs
  and cross-run loops need explicit limits.
- **Paused or long-lived runs:** One run owns the task across waits and wakes on
  events. One run tells the whole story, at the cost of routing wake-ups and
  migrating paused state.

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

- **Fresh context per event:** Each event starts a clean session. No cross-run
  session storage, at the cost of forgetting earlier reasoning.
- **Continuous context across events:** Follow-up runs retain earlier session
  history on that work, at the cost of carrying larger context across waits.

| System | Fresh context per event | Continuous context across events |
| --- | --- | --- |
| **Linewright** | | Forks each worker's latest session on the issue or PR |
| **OpenFabriq** | All follow-up events and reviewer rounds | |
| **`gh-aw`** | Default across triggers | Experimental `engine.durable` session restore |
| **Archon** | Default across runs | Opt-in `context: same` forks the node's latest session |
| **Symphony** | Fresh thread per run (written notes in a tracker comment) | |
| **Warp Factories** | | Continues each worker's conversation across revisions |
| **Open SWE** | | Continues owning coding and reviewer threads across revisions |

### 4. Workspace across pauses

- **Clean checkout per run:** Fresh checkout per run, discarded afterward.
  Bounded disk usage and clean remote alignment, though follow-ups rebuild
  branch changes.
- **Preserved workspace across pauses:** Local files survive pauses. Follow-ups
  resume immediately, at the cost of disk usage and reconciling external pushes.

| System | Clean checkout per run | Preserved workspace across pauses |
| --- | --- | --- |
| **Linewright** | Clone copied from a warm setup environment | |
| **OpenFabriq** | Detached git worktree deleted after the run | |
| **`gh-aw`** | Fresh GitHub Actions checkout per job | |
| **Archon** | Default across event-triggered runs | Retains git worktree across durable waits or checkout handoffs |
| **Symphony** | | Keeps per-issue directory on disk until the ticket closes |
| **Warp Factories** | | Restores a saved git-diff patch onto a fresh container, or reuses worktrees |
| **Open SWE** | | Dedicated cloud sandbox per coding thread |

### 5. Execution boundary

- **Shared host environment:** Runs execute as host processes separated by
  working directories and env filtering. Fast and simple to self-host, while
  concurrent runs share kernel and network.
- **Isolated per-run sandbox:** Dedicated compute and network boundary per run.
  Contains untrusted code, at the cost of sandbox overhead.

| System | Shared host environment | Isolated per-run sandbox |
| --- | --- | --- |
| **Linewright** | Host or single shared container | |
| **OpenFabriq** | | Local OS sandbox with outbound domain allow-list |
| **`gh-aw`** | | Ephemeral GitHub Actions VM with egress firewall |
| **Archon** | Default host processes | Optional Docker container per run |
| **Symphony** | Host or shared SSH workers | |
| **Warp Factories** | Optional self-hosted direct runners | Per-run cloud containers or pods with network policies |
| **Open SWE** | | Dedicated cloud sandbox per thread |

### 6. External writes

- **Declarative post-step outputs:** The agent returns typed write requests at
  step end; the factory enforces policy and applies them. Failed steps leave no
  partial noise, but every action must be modeled and cannot be observed
  mid-step.
- **Interactive writes during the session:** The agent pushes and calls tracker
  APIs live. No output schema needed and immediate feedback, at the cost of
  partial side effects escaping mid-run.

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

- **Pre-captured snapshot:** Factory supplies frozen context and blocks live
  queries. Hermetic and reproducible, but the agent cannot look beyond the
  snapshot.
- **Live external queries:** Agent queries repos and trackers on demand. Good
  for open-ended investigation, at the cost of depending on mutable live state.

| System | Pre-captured snapshot | Live external queries |
| --- | --- | --- |
| **Linewright** | Benchmark trials block `gh` against the task's repo | Live runs allow read-only `gh` alongside snapshots |
| **OpenFabriq** | Pre-fetched item and check context | |
| **`gh-aw`** | | Live GitHub queries filtered by tool allow-lists and comment integrity |
| **Archon** | Admission-frozen inputs when nodes carry no forge access | Live queries via scripts and forge plugins |
| **Symphony** | | Initial issue snapshot plus live tracker queries |
| **Warp Factories** | Benchmark tasks freeze prompts, pin SHAs, and support repo substitutions | Live runs pair trigger payloads with live MCP queries |
| **Open SWE** | | Live GitHub and tracker polls on wake-up |

### 8. Landing authority

- **Autonomous merge behind checks:** Merges automatically once required checks
  pass. Unattended throughput, placing higher weight on automated verification.
- **Human approval or merge required:** Agents maintain the PR while a person
  approves or merges. Human absorbs final risk, capping throughput.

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

- **In the repository:** Versioned in git beside the code and changed via PRs,
  at the risk of skew when an older server reads the default branch.
- **In the service or deployment:** Owned by the service/host config. Avoids
  branch skew, at the cost of separating workflow history from code commits.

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

- **Manual edits only:** Direct config edits; zero setup, no controlled
  measurement.
- **Offline benchmark replay:** Replay captured tasks across candidate configs
  with automated scoring before rollout, at the cost of isolation and eval
  compute.
- **Online production scoring and failure mining:** Score live runs and propose
  config/memory updates from recurring failures, risking instruction bloat or
  unreviewed drift.

| System | Manual edits only | Offline benchmark replay | Online production scoring and failure mining |
| --- | --- | --- | --- |
| **Linewright** | | Benchmarks on captured runs | |
| **OpenFabriq** | When `learning` is disabled | | Tracks live check/review failures and proposes rule changes |
| **`gh-aw`** | Default | | Optional agent-written `repo-memory` branches |
| **Archon** | Direct configuration edits | | |
| **Symphony** | Direct `WORKFLOW.md` edits | | |
| **Warp Factories** | | Benchmark suites and scorers | Sampled production scorers trigger self-improvement runs |
| **Open SWE** | Direct configuration edits | | |

## Coherent bundles and clashing combinations

Three bundles recur across comparable systems, with Linewright occupying a
fourth point between the first and third:

- **Stateless event rules (`gh-aw`, OpenFabriq):** Tracker-native, short runs
  per event, clean checkouts, fresh contexts, declarative outputs. Nothing
  long-lived can orphan, at the cost of cross-round amnesia.
- **Stateful workflow graph (Archon):** Work-item store with explicit DAGs and
  typed transitions. The graph carries state across steps, requiring failure
  paths to be foreseen in the workflow.
- **Persistent owner (Warp Factories, Open SWE):** Factory UI, long-lived
  thread, preserved workspace, interactive writes, human merge gate. Thin
  workflows, heavier lifecycle machinery, human in the merge path.
- **Event-driven runs with carried context (Linewright):** Tracker-native, short
  event-driven runs, clean checkouts, and declarative outputs, plus continuous
  per-worker context (via session forking) and offline benchmarks. Avoids both
  cross-round amnesia and paused-run machinery, while commit-tied declarative
  merges allow autonomous landing.

Incompatible combinations to avoid:

1. **Paused runs + external event triggers on the same lifecycle:** Events
   during a pause collide with the waiting run; events after exit go unhandled.
2. **Procedural stage graphs + continuous context:** Encodes procedure twice and
   constrains the agent without adding safety.
3. **Autonomous merge + unmediated interactive writes:** Lets a misdirected turn
   land unverified changes onto the default branch.
4. **Offline benchmark replay + live reads or in-place threads:** Live reads
   leak outcomes; mutating a shared thread destroys clean snapshots to fork
   trials from.

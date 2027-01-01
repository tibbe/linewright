# Transcript

![Transcript](../visuals/transcript.png)

A run's transcripts ([Transcripts](../runs.md#transcripts)), with each
transcript grouped under its session heading:

- **Session heading.** Rendered in `font-semibold` with `mt-4 mb-1` (`mt-0` on
  the first session). It reads "Session N, started TIME" (where N is the session
  number and TIME is when it started, such as "5 minutes ago", or "Session N"
  when the start time is unknown), with the session's elapsed work duration at
  the right edge in `secondary-text` and `font-normal`. When Linewright does not
  know when the session ended (such as after an interrupting restart), the
  duration runs up to the session's last entry. When Linewright has no work
  duration for the session (such as when its record lacks timestamps), no
  duration is shown.
- **Session settings.** One expandable row below the session heading in
  `text-sm` and `secondary-text` (`mb-1`), omitted when the session has no
  recorded settings yet. It reads "Worker WORKER, model MODEL, effort EFFORT",
  or "Model MODEL, effort EFFORT" for a session without a worker (such as a
  trial scorer). When the model has no effort setting, it omits ", effort
  EFFORT". Clicking the line expands a detail block, just like an entry, listing
  one "SETTING: SOURCE" line per session setting
  ([Session settings](../operation.md#session-settings)) followed by
  `maintenance`. SOURCE indicates where the setting came from
  ([Persisted records](../runs.md#ending)): "the worker's", "the repository's",
  "the operator's" or "Linewright's own".
- **Entries.** Rendered in `font-mono` and `text-sm`. Each entry uses the same
  three-column row layout as a [command entry](command-entry.md) (`w-6` chevron
  column in `secondary-text`, wrapping entry text, and optional right-aligned
  duration with `pl-4` in `secondary-text` and `font-normal`), with `rounded-sm`
  and `bg-base-content/10` on hover.
- **Chevrons.** Expandable entries (and the session settings line) show a
  `size-4` chevron: `chevron-right` while collapsed and `chevron-down` while
  expanded. Non-expandable entries leave the chevron column empty.
- **Inline status and failed accounts.** Entries render `running` (`in flight`)
  and `interrupted` (`cancelled`) as an inline status: the status icon
  ([Status](../design_system.md#status)) at `size-[1em]` in the status color,
  followed by the word, `gap-1` apart. A failed ended account (such as a failed
  tool call, clone failure or failed maintenance command) renders as a `failed`
  [status badge](status-badge.md).
- **Alignment.** Each line of an entry's text and its expanded detail block
  (`ml-6`) starts at the same horizontal offset.
- **Expanded detail block.** Expanding an entry opens a `bg-base-200` block with
  `rounded-box` corners and `px-3 py-2` padding, such as a tool call's input and
  result or a prompt's full text. Long lines wrap, and blocks taller than
  `max-h-[30rem]` stop at that height and scroll internally.
- **Agent messages.** Agent messages render in full as non-expandable entries,
  preserving line breaks, with no duration.
- **Tool calls.** The tool name renders in bold (`TOOL`), followed by
  `(ARGUMENT) → ACCOUNT`. When a tool call started a sub-agent with at least one
  entry, a plain daisyUI `badge` (`badge-sm` with `ml-2`) follows `ACCOUNT`
  reading "1 entry" or "N entries".
- **Sub-agent entries.** A sub-agent's entries have a `border-s-2` line in
  `base-content/10` down their start edge, matching a daisyUI `divider`.
- **Thought entries.** Both the entry line and the expanded thinking text of a
  "thought" entry use `secondary-text`.
- **Active turn line.** "Working for DURATION" renders in `secondary-text` after
  a daisyUI `loading` indicator (`loading-dots`, `loading-xs`).
- **Maintenance command.** Renders as a [command entry](command-entry.md) with
  label `"Maintenance"`.

Behavior:

- **Views.** A transcript never shows text sent to the agent outside its
  prompts. A verbose transcript shows full entries
  ([Transcripts](../runs.md#transcripts)) and starts with each session's
  settings expanded.
- **Prompts.** Each stage prompt and follow-up appears as an entry.
- **Durations.** Every running entry shows its elapsed duration, ticking up live
  while running and stopping if its session ends first
  ([Transcripts](../runs.md#transcripts)). A tool call's account does not repeat
  the duration. Lines that include a duration in their text, such as "Thought
  for 4s", also display that duration at the right edge.
- **Turn progress.** When a followed session's turn continues with no entry
  currently running, its last line reads "Working for DURATION", ticking up as
  the turn continues. No such line appears between turns. While the session
  waits on the usage limit (during or between turns), the line instead reads
  "Waiting for the usage limit until TIME" (where TIME is the reset time, such
  as 14:30), or "Waiting for the usage limit" when no reset time is known.
- **Folding.** Clicking an expandable entry reveals what its summary line omits:
  full input, result and sub-agent work for a tool call; the error for the
  clone; command output for the maintenance command; full text for a stage
  prompt or follow-up; and thinking text for a "thought" entry. A "thought"
  entry without thinking text does not expand. Failed entries start expanded.
  Sub-agent work starts folded into the tool-call line that started the
  sub-agent, alongside the badge counting its entries.

Entry summary lines:

| Entry | Line |
| --- | --- |
| a "thought" entry | "Thought for DURATION" |
| a "thought" entry that was cut short | "Thought for DURATION, interrupted" |
| a "worked for" entry | "Worked for DURATION" |
| a "worked for" entry whose session ended first | "Worked for DURATION, interrupted" |
| a wait for the usage limit | "Waited DURATION for the usage limit" |
| a session start that continues an earlier session | "Continued from run ID" |
| a session start that is fresh for a recorded reason | "Started fresh: REASON" |
| the clone | "Clone → done", or "Clone → failed" |
| the maintenance command | "Maintenance: COMMAND → STATUS" |
| a stage's prompt | "STAGE: LINE" |
| a prompt that no stage sent, such as a scorer's prompt | "Prompt: LINE" |
| a follow-up | "LINE" |
| a tool call | "TOOL(ARGUMENT) → ACCOUNT" |

- **Line placeholders.** DURATION is how long the entry took, such as "4s". An
  entry without a recorded time ([Transcripts](../runs.md#transcripts)) omits
  DURATION and its preceding "for" or comma, producing "Thought", "Thought,
  interrupted" and "Waited for the usage limit". STAGE is the stage name with an
  uppercase first letter, such as "Implement". LINE is the first line of the
  prompt or follow-up. COMMAND is the maintenance command on one line
  ([Transcripts](../runs.md#transcripts)), and STATUS is how it ended: "exit
  CODE", "signal SIGNAL", "timed out" or "cancelled". TOOL, ARGUMENT and ACCOUNT
  are the call's tool, argument and account
  ([Transcripts](../runs.md#transcripts)). ID is the ID of the continued
  session's run, and REASON is the recorded reason
  ([Session continuation](../runs.md#session-continuation)).
- **Expanded tool calls.** Inside `my-1`, each section of an expanded tool call
  places its label ("Input: ", "Result: ", "Content: " or "Details: ") above its
  `mt-0.5 mb-1.5` expanded detail block.

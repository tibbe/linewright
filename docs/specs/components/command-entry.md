# Command entry

![Command entry](../visuals/command-entry.png)

An expandable command line rendered in `font-mono` and `text-sm`, showing a
command, its status, its duration and its output:

- **Summary row.** A three-column row (`w-6` chevron column, wrapping command
  text, optional right-aligned duration) with `rounded-sm` corners and
  `bg-base-content/10` on hover:
  - Chevron: `size-4` in `secondary-text`, showing `chevron-right` while
    collapsed and `chevron-down` while expanded, or empty when the entry has no
    output to expand.
  - Text: `"LABEL: COMMAND → ACCOUNT"`, where `LABEL` is the caller-supplied
    prefix (such as `"Maintenance"` or `"setup"`), `COMMAND` is the single-line
    command ([Transcripts](../runs.md#transcripts)), and `ACCOUNT` is how the
    command is running or ended: `running` as an inline `in flight` status,
    `interrupted` as an inline `cancelled` status, a failed status as a `failed`
    [status badge](status-badge.md), or plain text on success.
  - Duration (optional): at the right edge with `pl-4` in `secondary-text` and
    `font-normal`, ticking up live while running.
- **Expanded output.** Clicking an expandable row opens a `ml-6` block
  (`my-1 bg-base-200 rounded-box px-3 py-2 max-h-[30rem] overflow-auto`,
  wrapping long lines) containing the command's output. Failed commands start
  expanded.

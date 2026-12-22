# Components

Custom components shared across two or more screens, built from daisyUI
components and tokens ([Design system](design_system.md)). Each slot accepts
text or another component specified by the caller.

## Card

A daisyUI `card` in `bg-base-200` with `shadow-xs`:

- Content: the card's child elements and their layout.

## Card with icon

A [card](#card) containing a daisyUI `card-body` with a `card-title` above the
body content. The `card-title` shows a leading icon followed by the title:

- Icon: `size-5`.
- Title: the card's title.
- Body: the content below the title.

## Heading

A [card](#card) identifying a single record, such as a run. Its `card-body`
places two top-aligned regions side by side, `gap-4` apart, wrapping when they
do not fit on one line:

- **Title block.** Fills the width left by the buttons and stacks two rows,
  `gap-1` apart:
  - Top row: the `card-title` (leading icon followed by title) and the state
    side by side, vertically centered and `gap-3` apart, wrapping on overflow.
  - Subtitle row: the optional supporting line.
- **Buttons.** Arranged side by side, `gap-2` apart.

Slots:

- Icon: the record's icon at `size-5`.
- Title: the record's name.
- State (optional): a [status badge](#status-badge) for the record's state.
- Line (optional): supporting text in `secondary-text`.
- Buttons (optional): the screen's [buttons](#button).

## Button

A small daisyUI `btn` (`btn-sm`) showing an optional leading icon followed by a
label:

- Icon (optional): the button's icon.
- Label: the button's label.

## Row button

A daisyUI `btn` (`btn-ghost` `btn-xs`) with all the slots of a
[button](#button) plus an accessible target name:

- Name: screen-reader text read after the label, such as "opus-high" in "Edit
  opus-high".

## Avatar

A daisyUI `avatar` containing a `size-8` `rounded-full` circle for a person:

- Picture (optional): the person's picture. When absent, the circle is a daisyUI
  `avatar-placeholder` in `bg-neutral` displaying a fallback letter.

## Item name

A single-line item reference showing the item's title and number side by side,
`gap-1` apart and baseline-aligned:

- Title (optional): the item's title, shown once Linewright has read the item,
  as a daisyUI `link` (`link-hover`) to its [Item](board.md#item) screen,
  truncated to fit.
- Number: the item's number in `secondary-text` and `font-normal`, never
  shrinking (`shrink-0`), as a daisyUI `link` (`link-hover`) to the item on
  GitHub.

## Item name in text

An inline item reference inside a run of text: the item's title, a space and
the item's number, styled and linked like an [item name](#item-name) and
wrapping between words alongside the surrounding text.

## Status badge

A daisyUI `badge` (`badge-sm`) displaying a state mapped to a visual status,
using the class listed below and showing a leading icon followed by a label:

- Icon: the status icon ([Status](design_system.md#status)).
- Label: the state's name alone, with no reason or detail.

| Status    | Class                                 |
| --------- | ------------------------------------- |
| done      | `badge-success`                       |
| failed    | `badge-error`                         |
| waiting   | `badge-warning`                       |
| in flight | `badge-info`                          |
| paused    | `badge-outline`, in `base-content/60` |
| cancelled | `badge-neutral`                       |

## Status text

An inline status indicator showing an icon and text side by side, `gap-1` apart:

- Icon: the status icon ([Status](design_system.md#status)) at `size-[1em]` in
  the status color.
- Text: the caller-supplied text, such as a state name.

## Notice

A daisyUI `alert` in the color of its status, such as `alert-error` for failed.
Statuses without a daisyUI `alert` color, such as paused or cancelled, use a
plain `alert`. It contains an icon, message text and an optional link in order:

- Icon: the status icon ([Status](design_system.md#status)).
- Text: the notice message.
- Link (optional): a daisyUI `link`.

## Facts

A key-value list rendered as a `grid` of `text-sm` rows, `gap-3` apart. Each row
places its label at the start and its value at the end, separated by at least
`gap-6` (`flex justify-between gap-6`):

- Label: the fact's label in `secondary-text`.
- Value: text or a caller-specified component, such as
  [status text](#status-text). Each line of a multi-line value sits in its own
  end-aligned box.

## Stats

A summary strip of key metrics rendered as a daisyUI `stats` that is also a
[card](#card). Each metric is a daisyUI `stat` stacking a label, value and
optional description:

- Label: the fact's label as `stat-title`.
- Value: the fact's value as `stat-value`, in `text-xl` and `font-semibold`.
- Description (optional): supporting text as `stat-desc`, in `text-sm`.

## Table

A data table inside a [card](#card) with `pt-4`, stacking up to four sections
`gap-4` apart:

- **Top.** A `px-4` row with the `card-title` (leading icon and table name) at
  the start and action buttons (`gap-2` apart) at the end, vertically centered
  and wrapping on overflow. Omitted when the table neither displays its name nor
  has header buttons.
- **Filters.** The table's [filters](#filters), with `px-4`.
- **Table body.** A daisyUI `table` inside an `overflow-x-auto` wrapper.
- **Pagination.** Shown below the table while it has more than 25 rows.

Slots:

- Icon (optional): `size-5`.
- Name: the table's name, such as "Runs", and whether the top row displays it.
  When hidden visually, screen readers still read it as the card's name.
- Buttons (optional): header [buttons](#button).
- Filters (optional): table [filters](#filters).
- Columns: each column's header, cell content and alignment (left or right).
- Rows: the records represented by the rows, in display order.
- Footer row (optional): a full-width row spanning every column at the end of
  the table body.
- Row screen (optional): the detail screen for a row's record, when it has one.
- Row buttons (optional): trailing action buttons for each row.

Behavior:

- **Horizontal scrolling.** As the table scrolls horizontally, the card's top
  row and filters stay stationary.
- **Row header column.** The first column identifies each row, has a column
  header, and renders its cells as bold `th` elements.
- **Single-line titles.** Titles inside table cells stay on one line.
- **Empty state.** When the table has no rows, a `px-4 pb-4` paragraph replaces
  the `table` element and reads "No" followed by the plural row noun, such as
  "No tasks".
- **Row actions.** Row buttons sit at the end of the row as
  [row buttons](#row-button) whose `Name` is the row's name. Only buttons and
  links inside a row respond to clicks.
- **Row detail link.** When a row's record has its own screen, a "View" link
  styled as a [row button](#row-button) appears at the end of the row with the
  row's name, such as "View run 1234".
- **Pagination.** Tables with more than 25 rows display 25 rows per page:
  - **Controls.** Below the table, a `px-4 py-3` row (`flex flex-wrap
    items-center justify-between gap-2`) places the visible range and total at
    the left in `text-sm` and `secondary-text`, such as "Showing 26–50 of 248
    runs", and a daisyUI `join` of `join-item btn btn-sm` items at the right:
    "Previous", page numbers (with `btn-active` on the current page) and "Next".
    Visible page numbers are the first page, the last page and the two pages on
    either side of the current page, with a disabled `join-item btn btn-sm
    btn-disabled` reading "…" replacing any skipped numbers. "Previous" is a
    disabled button on the first page, and "Next" is a disabled button on the
    last page.
  - **URL state.** A screen's link encodes the table's current page alongside
    its filters ([Filters](#filters)). Changing any filter resets the table to
    the first page.
  - **Live updates.** As rows are added or removed, the reader stays on the
    current page; if that page no longer exists, the table shows the last page.

## Filters

A filter bar placed above the content it narrows, composed of small daisyUI
`input` and `select` controls side by side, vertically centered and `gap-2`
apart, wrapping on overflow. Text `input` and `select` controls display their
label inside the field using a daisyUI `label`; a search `input` fills the
remaining width of the row (`grow`), shows a leading `magnifying-glass` icon at
`opacity-60`, and uses its label as its `placeholder` and accessible name. For
each filter, the caller specifies:

- Label: the attribute being filtered.
- Kind: a text `input`, a search `input`, or a `select` list.
- Matching rule: which records the filter keeps.

Behavior:

- **Applying.** Choosing from a `select` applies immediately; typing in an
  `input` applies when the reader presses Enter.
- **Unset state.** An unset filter narrows nothing. An unset `select` reads
  "All" followed by the plural noun it lists, such as "All stages", and an unset
  `input` is empty.
- **Counts.** Filtered-out records are omitted from both the screen and its
  counts, except for counts that the screen defines as covering everything
  regardless of filters.
- **URL state.** A screen's link encodes its active filters, so reopening or
  following the link restores them. A link from another screen carries only the
  filters specified by that link.
- **Live updates.** Live updates never alter active filters.
- **Expanded state.** Changing a filter preserves the open or closed state of
  elements the reader has expanded or collapsed.

## Dialog

A daisyUI `modal` on a `<dialog>` element opened via `showModal()`, with no
`modal-backdrop`. It overlays the entire page, including the shell
([Shell](shell.md)).

- **Dismissal.** Clicking outside a dialog does nothing. Pressing Escape closes
  the dialog, just like its dismissal button.

## Form dialog

A [dialog](#dialog) for creating or editing a record, optionally widened to
`max-w-3xl` on its `modal-box` for multi-column forms. It contains a `fieldset`
with a `fieldset-legend` title, one or more fields, and a `modal-action` bar
with "Cancel" (a dismissal [button](#button) with icon `x-mark`) followed by the
submit [button](#button) (`btn-primary`). Each field stacks (`grid gap-1.5`) its
`label`, a full-width daisyUI `input`, `select` or `textarea` control (unless
the caller specifies a narrower width), its `validator-hint` and any
optional-field label:

- Title: the dialog's `fieldset-legend`.
- Fields: the dialog's form controls.
- Submit button: the primary action [button](#button).

Behavior:

- **Submission.** Clicking the submit button closes the dialog once Linewright
  creates the record or saves the change.
- **Required and optional fields.** A field is required whenever Linewright
  cannot create the record or save the change without it; all other fields are
  optional. Optional fields show "Optional" below the control as a `label`. An
  empty or whitespace-only required field shows the message "Required."
- **Client validation.** Each field uses a daisyUI `validator` with native
  browser checks such as `required` or `pattern`.
- **Refusals.** When Linewright rejects a submission, the dialog stays open and
  preserves what the reader typed or selected. Each rejected field shows the
  reason below it as its `validator-hint` and is marked `aria-invalid`. A
  refusal not tied to a single field shows its reason above the buttons as a
  daisyUI `alert` (`alert-error` with `mt-2`).

## Edit dialog

A [form dialog](#form-dialog) opened by "Edit" to modify an existing record:

- Title: "Edit" followed by the target record kind, such as "Edit task".
- Fields: every editable field of the record, pre-filled with its current value.
- Submit button: "Save", with icon `check`.

Behavior:

- **Missing record.** If the record no longer exists, the dialog shows "No such"
  followed by the record kind and ID, such as "No such task 7", above the
  buttons.

## Confirmation

A [dialog](#dialog) asking the reader to confirm an action before it proceeds:

- Question: states the action's target and consequence.
- Dismiss button: the dismissal button's label.
- Confirm button: the confirm button's label, matching the label of the button
  that opened the confirmation.

Inside `modal-action`, the dismissal [button](#button) comes first, followed by
the confirm [button](#button) (`btn-error`) using the icon of the button that
opened the confirmation.

Behavior:

- **Outcome.** Confirming performs the action; turning it down leaves everything
  unchanged.

## Success message

A daisyUI `alert` (`alert-success`) reporting what the reader created, updated
or removed. It stays visible until the reader leaves the screen:

- Text: the message text.

## Card page

A standalone screen without the shell, rendered inside a centered [card](#card):

- **Page container.** Centers the card on the page with
  `flex min-h-screen items-center justify-center p-4`.
- **Card.** Uses `w-full max-w-100 p-12` and stacks, from top to bottom:
  - Heading: centered in `text-3xl` and `font-bold`, with `mb-2` below it.
  - Repository name: centered in `secondary-text`, with `mb-6` below it.
  - Body: the remaining screen content.

## Command entry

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
    command ([Transcripts](runs.md#transcripts)), and `ACCOUNT` is how the
    command is running or ended: `running` as an inline `in flight` status,
    `interrupted` as an inline `cancelled` status, a failed status as a `failed`
    [status badge](#status-badge), or plain text on success.
  - Duration (optional): at the right edge with `pl-4` in `secondary-text` and
    `font-normal`, ticking up live while running.
- **Expanded output.** Clicking an expandable row opens a `ml-6` block
  (`my-1 bg-base-200 rounded-box px-3 py-2 max-h-[30rem] overflow-auto`,
  wrapping long lines) containing the command's output. Failed commands start
  expanded.

## Transcript

A run's transcripts ([Transcripts](runs.md#transcripts)), with each transcript
grouped under its session heading:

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
  EFFORT".
  Clicking the line expands a detail block, just like an entry, listing one
  "SETTING: SOURCE" line per session setting
  ([Session settings](operation.md#session-settings)) followed by `maintenance`.
  SOURCE indicates where the setting came from
  ([Persisted records](runs.md#ending)): "the worker's", "the repository's",
  "the operator's" or "Linewright's own".
- **Entries.** Rendered in `font-mono` and `text-sm`. Each entry uses the same
  three-column row layout as a [command entry](#command-entry) (`w-6` chevron
  column in `secondary-text`, wrapping entry text, and optional right-aligned
  duration with `pl-4` in `secondary-text` and `font-normal`), with `rounded-sm`
  and `bg-base-content/10` on hover.
- **Chevrons.** Expandable entries (and the session settings line) show a
  `size-4` chevron: `chevron-right` while collapsed and `chevron-down` while
  expanded. Non-expandable entries leave the chevron column empty.
- **Inline status and failed accounts.** Entries render `running` (`in flight`)
  and `interrupted` (`cancelled`) as an inline status: the status icon
  ([Status](design_system.md#status)) at `size-[1em]` in the status color,
  followed by the word, `gap-1` apart. A failed ended account (such as a failed
  tool call, clone failure or failed maintenance command) renders as a `failed`
  [status badge](#status-badge).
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
- **Maintenance command.** Renders as a [command entry](#command-entry) with
  label `"Maintenance"`.

Behavior:

- **Views.** A transcript never shows text sent to the agent outside its
  prompts. A verbose transcript shows full entries
  ([Transcripts](runs.md#transcripts)) and starts with each session's settings
  expanded.
- **Prompts.** Each stage prompt and follow-up appears as an entry.
- **Durations.** Every running entry shows its elapsed duration, ticking up live
  while running and stopping if its session ends first
  ([Transcripts](runs.md#transcripts)). A tool call's account does not repeat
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
  entry without a recorded time ([Transcripts](runs.md#transcripts)) omits
  DURATION and its preceding "for" or comma, producing "Thought", "Thought,
  interrupted" and "Waited for the usage limit". STAGE is the stage name with an
  uppercase first letter, such as "Implement". LINE is the first line of the
  prompt or follow-up. COMMAND is the maintenance command on one line
  ([Transcripts](runs.md#transcripts)), and STATUS is how it ended: "exit CODE",
  "signal SIGNAL", "timed out" or "cancelled". TOOL, ARGUMENT and ACCOUNT are
  the call's tool, argument and account ([Transcripts](runs.md#transcripts)). ID
  is the ID of the continued session's run, and REASON is the recorded reason
  ([Session continuation](runs.md#session-continuation)).
- **Expanded tool calls.** Inside `my-1`, each section of an expanded tool call
  places its label ("Input: ", "Result: ", "Content: " or "Details: ") above its
  `mt-0.5 mb-1.5` expanded detail block.

## Inline code

Inline code in a line of text (written in backticks in the spec, such as a
command name), styled in `font-mono` at `text-[0.9em]` on `bg-base-content/10`,
with `rounded-sm` corners and `px-1` padding.

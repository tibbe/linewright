# Components

These are Linewright's own components that more than one screen uses. The
components are made of daisyUI's components and tokens
([Design system](design_system.md)). A slot holds text, or another component
that the use names.

## Card

A daisyUI `card` in `bg-base-200`, with `shadow-xs`:

- Content: what the card holds, and the layout of the content.

## Card with icon

A [card](#card) whose content is a daisyUI `card-body`. The `card-body` holds
the `card-title`, then the body. The `card-title` holds the icon, then the
title:

- Icon: `size-5`.
- Title: the card's title.
- Body: what the card holds under the card's title.

## Heading

A [card](#card) that names one thing, such as a run. The card's content is a
daisyUI `card-body`. The `card-body` holds two parts side by side, `gap-4`
apart, and aligns the two parts at their tops. The `card-body` wraps where the
two parts do not fit:

- **The name.** The name takes the width that the buttons leave. The name
  holds two parts, one under the other, `gap-1` apart:
  - A row that holds the `card-title` and the state side by side, centred on
    one another, `gap-3` apart. The row wraps where the `card-title` and the
    state do not fit. The `card-title` holds the icon, then the title.
  - The line.
- **The buttons.** Side by side, `gap-2` apart.

Each use gives these slots:

- Icon: the thing's icon, `size-5`.
- Title: the thing's name.
- State (optional): a [status badge](#status-badge) of the thing's state.
- Line (optional): in `secondary-text`.
- Buttons (optional): the screen's [buttons](#button).

## Button

A small daisyUI `btn`, `btn-sm`, that holds the icon, then the label:

- Icon (optional): the button's icon.
- Label: the button's label.

## Row button

A daisyUI `btn`, `btn-ghost` `btn-xs`, that holds the slots of a
[button](#button), and one more slot:

- Name: what a screen reader reads after the label, such as "opus-high" in
  "Edit opus-high".

## Avatar

A person's avatar: a daisyUI `avatar` that holds a circle, `size-8` and
`rounded-full`:

- Picture (optional): the person's picture. Without a picture, the circle is a
  daisyUI `avatar-placeholder` in `bg-neutral`. The placeholder holds a letter
  in place of the picture.

## Item name

An item, on one line: the item's title, then the item's number, side by side,
`gap-1` apart, and aligned on the baselines of the title and the number:

- Title (optional): the item's title, where Linewright has read the item. The
  title is a daisyUI `link`, `link-hover`, to the item's
  [Item](board.md#item).
- Number: the item's number, in `secondary-text` and `font-normal`. The number
  is a daisyUI `link`, `link-hover`, to the item on GitHub.

## Item name in text

An item as words in a run of text: the item's title, then a space, then the
item's number. The title and the number wrap between words with the text
around the title and the number. The title and the number are as in an
[item name](#item-name).

## Status badge

A status, with the name of a state that shows as the status: a daisyUI
`badge`, `badge-sm`, in the class that the table below gives the status. The
badge holds the icon, then the label:

- Icon: the status's icon ([Status](design_system.md#status)).
- Label: the state's name, with no reason or detail.

| Status    | Class                                 |
| --------- | ------------------------------------- |
| done      | `badge-success`                       |
| failed    | `badge-error`                         |
| waiting   | `badge-warning`                       |
| in flight | `badge-info`                          |
| paused    | `badge-outline`, in `base-content/60` |
| cancelled | `badge-neutral`                       |

## Status text

A status, in a line of text: the icon, then the text, side by side, `gap-1`
apart:

- Icon: the status's icon ([Status](design_system.md#status)), `size-[1em]`,
  in the status's colour.
- Text: the words that the use gives, such as the name of a state.

## Notice

A daisyUI `alert` in the colour of the notice's status, such as `alert-error`
for failed. A status that has no daisyUI `alert` colour, such as paused or
cancelled, gets the plain `alert`. The notice holds the icon, the text, then
the link:

- Icon: the icon of the notice's status ([Status](design_system.md#status)).
- Text: what the notice says.
- Link (optional): a daisyUI `link`.

## Facts

Facts about a thing: a `grid` of rows, `gap-3` apart, in `text-sm`. Each row
is a fact. The row holds the fact's label at the row's start and the fact's
value at the row's end, at least `gap-6` apart
(`flex justify-between gap-6`):

- Label: the fact's label, in `secondary-text`.
- Value: text, or a component that the use names, such as a
  [status text](#status-text). Each line of the value is a box of its own,
  aligned at the end.

## Stats

Facts about a thing: a daisyUI `stats` that is also a [card](#card). Each
fact is a daisyUI `stat`. The `stat` holds the label, the value, then the
description:

- Label: the fact's label, as the `stat-title`.
- Value: the fact's value, as the `stat-value`, in `text-xl` and
  `font-semibold`.
- Description (optional): what the use gives, as the `stat-desc`, in
  `text-sm`.

## Table

A table in a [card](#card) that has `pt-4`. The card holds these parts, one
under the other, `gap-4` apart:

- **Top.** A row, with `px-4`. The row holds the name at the row's start and
  the buttons at the row's end, centred on one another. The row wraps where the
  name and the buttons do not fit. The name is the card's `card-title`: the
  icon, then the name. The buttons are side by side, `gap-2` apart. A table
  whose top shows no name and has no buttons has no top.
- **Filters.** The table's [filters](#filters), with `px-4`.
- **The table.** A daisyUI `table`, in a wrapper with `overflow-x-auto`, as
  daisyUI's table is.
- **Pages.** Under the table, while the table has more than 25 rows.

Each use gives these slots:

- Icon (optional): `size-5`.
- Name: the table's name, such as "Runs", and whether the top shows the name.
  Where the top does not show the name, a screen reader reads the name as the
  card's name.
- Buttons (optional): each button a [button](#button).
- Filters (optional).
- Columns: each column with the column's head, what the column holds, and
  whether the column aligns left or right.
- Rows: what each row stands for, in the order of the rows.
- A row's screen (optional): for a row that stands for a thing with a screen
  of its own, that screen.
- A row's buttons (optional).

How the table works:

- **Scrolling.** As the table scrolls sideways, the top of the table's card and
  the table's filters stay in place.
- **The column that names each row** is the first column. That column has a
  head. The cells of that column are the rows' headers, each a `th`, in bold.
- **Titles.** A title in a table is on one line.
- **Empty.** When the table has no rows, the card holds a paragraph with
  `px-4 pb-4` in place of the `table`. The paragraph holds "No" and what the
  rows are, in the plural, such as "No tasks".
- **A row's buttons.** A row has the row's buttons at the row's end. Each
  button is a [row button](#row-button) whose name is the row's name. In a row,
  only a button or a link acts on a click.
- **A row's screen.** A row that stands for a thing with a screen of its own
  has "View" at the row's end. "View" is a link to that screen, drawn as a
  [row button](#row-button) whose name is the row's name, such as "View run
  1234".
- **Pages.** A table with more than 25 rows shows the rows 25 at a time.
  - **Under the table.** At the left is which rows show, of how many rows, such
    as "Showing 26–50 of 248 runs", in `secondary-text`. At the right are
    "Previous", the numbers of the pages and "Next", a daisyUI `join` of small
    buttons, `btn-sm`. The numbers are those of the first page, the last page,
    and the two pages on each side of the reader's page. "…" is in place of the
    numbers between those numbers. "Previous" is disabled on the first page,
    and "Next" is disabled on the last page.
  - **Links.** A screen's link carries the page of the screen's table, as the
    link carries the screen's filters ([Filters](#filters)). When the reader
    changes a filter, the table goes back to the first page.
  - **Updates.** When the table gets rows or loses rows, the reader stays on
    the page that the reader is on. A page that no longer exists shows as the
    last page.

## Filters

The filters of what a screen shows, above what the filters narrow. The filters
are a row of small daisyUI `input`s and `select`s, side by side, centred on
one another, `gap-2` apart. The row wraps where the filters do not fit. Each
filter holds the filter's label inside the filter, in a daisyUI `label`. Each
use gives, for each filter:

- Label: what the filter filters on.
- Kind: an `input` to type in, or a `select` to choose from a list.
- What the filter keeps.

How the filters work:

- **Applying.** A filter that the reader chooses from a list applies at once.
  A filter that the reader types in applies when the reader presses Enter.
- **Unset.** An unset filter narrows nothing. An unset list reads "All" and
  what the list lists, such as "All stages". An unset field to type in is
  empty.
- **Narrowing.** What the filters leave out is gone from the screen and from
  the screen's counts. A count that the screen says is of everything still
  counts what the filters leave out, however the screen is filtered.
- **Links.** A screen's link carries the screen's filters. A reader who opens
  the screen again, or who follows the screen's link, gets the same filters. A
  link to the screen from another screen carries the filters that the link
  names, and no other filters.
- **Kept.** An update never changes a filter.
- **Opened and closed.** When the reader changes a filter, what the reader
  opened stays open, and what the reader closed stays closed.

## Dialog

A daisyUI `modal` on a `<dialog>` that `showModal()` opens, with no
`modal-backdrop`. The dialog opens over the whole page, and over the shell too
([Shell](shell.md)).

- **Closing.** A click outside a dialog does nothing. Escape closes the
  dialog, as the button that backs out of the dialog does.

## Form dialog

A [dialog](#dialog) in which the reader makes or changes a thing. The dialog
holds a `fieldset`:

- `fieldset-legend`: the dialog's title.
- Fields: each field an `input`, a `select` or a `textarea` under the field's
  `label`.
- `modal-action`: "Cancel", a [button](#button) with the icon `x-mark`, which
  backs out, then the dialog's button, a [button](#button), `btn-primary`.

How the form dialog works:

- **Done.** When the reader clicks the dialog's button and Linewright makes
  the thing or keeps the change, the dialog closes.
- **Required.** A field is required when Linewright cannot make the thing or
  keep the change without the field. Every other field is optional. An
  optional field shows "Optional" under the field, as a `label`. A required
  field that is empty, or that holds only white space, gets the message
  "Required."
- **A field** is a daisyUI `validator`, with the browser's checks of the
  field's value, such as `required` or a `pattern`.
- **A refusal.** When Linewright refuses, the dialog stays open. Each field
  that Linewright refuses shows the reason under the field, as the field's
  `validator-hint`, and Linewright marks the field `aria-invalid`. A refusal
  that is not of one field shows the refusal's reason above the buttons, as a
  daisyUI `alert` in the `alert-error` style. The fields keep what the reader
  typed or chose.

## Edit dialog

A [form dialog](#form-dialog) in which the reader changes a thing. "Edit"
opens the edit dialog.

- Title: "Edit" and what the dialog changes, such as "Edit task".
- Fields: each field of the thing that the reader can change, with the thing's
  value in the field.
- The dialog's button: "Save", with the icon `check`.

How the edit dialog works:

- **A thing that is gone.** When the thing does not exist, the dialog shows
  "No such", then what the dialog edits and the thing's ID, such as "No such
  task 7", above the buttons.

## Confirmation

A [dialog](#dialog) that asks before an action goes ahead. The confirmation
holds:

- Question: the question names what the action acts on and says what follows.
- The button that turns the action down: the button's label.
- The button that goes ahead: the button's label, which is the label of the
  button that asked.

The confirmation's `modal-action` holds first the button that turns the action
down and backs out, a [button](#button). Then the `modal-action` holds the
button that goes ahead, a [button](#button), `btn-error`, with the icon of the
button that asked.

How the confirmation works:

- **The answer.** The reader confirms the action, and the action goes ahead.
  Or the reader turns the action down, and nothing changes.

## Success message

What the reader made or removed: a daisyUI `alert` in the `alert-success`
style. The message stays until the reader leaves the screen.

- Text: what the message says.

## Card page

A screen without the shell, in a [card](#card) in the middle of the page.

- **The page** has the card in the page's middle:
  `flex min-h-screen items-center justify-center p-4`.
- **The card** has `w-full max-w-100 p-12`. The card holds, from the top:
  - Heading: in `text-3xl` and `font-bold`, centred, with `mb-2` under the
    heading.
  - The repository's name: in `secondary-text`, centred, with `mb-6` under the
    name.
  - Body: the rest of what the screen holds.

## Transcript

A run's transcripts ([Transcripts](runs.md#transcripts)), each transcript
under the heading of the transcript's session.

- **A session's heading** is in `font-semibold`. Each session's heading but the
  first session's has `mt-4` above the heading. The heading says "Session N,
  started TIME", where N is the session's number and TIME is when the session
  started, such as "5 minutes ago". Then, at the heading's right, the heading
  holds how long the session has worked. Linewright may not know when the
  session ended, such as when a restart interrupted the session's run. Then the
  time goes up to the session's last entry.
  The heading shows no time where Linewright does not know how long the
  session has worked, such as when the session's record has no times.
- **A session's settings** are one line under the session's heading, in
  `text-sm`, in `secondary-text`: "Worker WORKER, model MODEL, effort EFFORT",
  with the session's own worker, model and effort. The line opens on click to
  a block, as an entry does. The block holds a line for each session setting
  ([Session settings](operation.md#session-settings)), then a line for
  `maintenance`: "SETTING: SOURCE". SOURCE is where the setting came from
  ([Kept](runs.md#ending)): "the worker's", "the repository's", "the
  operator's" or "Linewright's own".
- **Entries** are in `font-mono` and `text-sm`.
- **Lines.** Each entry's line starts with a column for a chevron. An entry
  that opens shows a chevron in that column. The chevron points right
  (`chevron-right`) while the entry is closed, and down (`chevron-down`) while
  the entry is open. A chevron is `size-4`. In other entries, the column is
  empty. A session's settings open with the same chevron.
- **A status in an entry.** An entry shows `running` and `interrupted` as a
  status ([Transcripts](runs.md#transcripts)). Such a status is the status's
  icon, `size-[1em]`, in the status's colour, then the word, `gap-1` apart.
- **Indents.** The text of an entry starts at the same place on each line of
  the entry. What the entry opens to starts there too.
- **Durations.** An entry's duration is at the right edge of the entry's line,
  in `secondary-text`.
- **Hover.** An entry's line is in `bg-base-content/10` on hover, as an item
  of a daisyUI `menu` is.
- **What an entry opens to** is a block, such as a tool call's input and result
  or the full text of a prompt. The block is in `bg-base-200`, with
  `rounded-box` corners and a padding of `px-3 py-2`. The block's long lines
  wrap. A block taller than `max-h-[30rem]` stops at that height and scrolls on
  its own.
- **A sub-agent's work** has a line down the start of the sub-agent's entries,
  `border-s-2` in `base-content/10`, as a daisyUI `divider` is. The count of
  the sub-agent's entries is a daisyUI `badge`, `badge-sm`, with no colour or
  style class.
- **A "thought" entry**: the entry's line and the thinking that the entry
  opens to are in `secondary-text`.
- **"Working for DURATION"** is in `secondary-text`, after a daisyUI `loading`
  in the `loading-dots` style, `loading-xs`.

How the transcript works:

- **Views.** A transcript never shows what the agent was told other than the
  agent's prompts. A verbose transcript is in full
  ([Transcripts](runs.md#transcripts)), and the verbose transcript shows a
  session's settings open too.
- **Prompts.** Each stage's prompt and each follow-up is an entry.
- **Durations.** Each entry that runs shows how long the entry ran, and the
  time goes up while the entry runs. If the entry's session ends first, the
  time stops when the session ends ([Transcripts](runs.md#transcripts)). The
  entry's account does not repeat the time. A line that has a time in the
  line's text also shows the time at the line's right edge. An example is
  "Thought for 4s".
- **Working.** A followed session's turn can go on while no entry runs. Then
  the session's last line says "Working for DURATION", where DURATION is how
  long the turn has gone on. The time goes up as the turn goes on. Between
  turns, there is no such line. While the session waits for the usage limit,
  in a turn or between turns, the line is instead "Waiting for the usage limit
  until TIME". TIME is the reset time, such as 14:30. With no reset time, the
  line is "Waiting for the usage limit".
- **Folding.** An entry opens on click to what the entry's line leaves out. For
  a tool call, that is the call's full input and result, and the work of the
  call's sub-agent. For the clone, it is the clone's error. For the
  maintenance command, it is the command's output. For the prompt of a stage
  or a follow-up, it is the prompt's full text. For a "thought" entry, it is
  the thinking. A "thought" entry with no thinking text does not open. An entry
  that failed starts open. A sub-agent's work starts folded to the line of the
  call that started the sub-agent, with the count of the sub-agent's entries.

Linewright writes the line of each of these entries:

| Entry | Line |
| --- | --- |
| a "thought" entry | "Thought for DURATION" |
| a "thought" entry that was cut short | "Thought for DURATION, interrupted" |
| a "worked for" entry | "Worked for DURATION" |
| a "worked for" entry whose session ended first | "Worked for DURATION, interrupted" |
| a wait for the usage limit | "Waited DURATION for the usage limit" |
| the clone | "Clone → done", or "Clone → failed" |
| the maintenance command | "Maintenance: COMMAND → STATUS" |
| a stage's prompt | "STAGE: LINE" |
| a prompt that no stage sent, such as a scorer's prompt | "Prompt: LINE" |
| a follow-up | "LINE" |
| a tool call | "TOOL(ARGUMENT) → ACCOUNT" |

- **The parts of a line.** DURATION is how long the entry took, such as "4s".
  A line with no time ([Transcripts](runs.md#transcripts)) leaves out
  DURATION, and the "for" or the comma before DURATION. Examples are
  "Thought", "Thought, interrupted" and "Waited for the usage limit".
  STAGE is the stage's name, with a capital first letter, such as "Implement".
  LINE is the first line of the prompt or the follow-up. COMMAND is the
  maintenance command, as one line ([Transcripts](runs.md#transcripts)).
  STATUS is how the command ended: "exit CODE", "signal SIGNAL", "timed out"
  or "cancelled". TOOL, ARGUMENT and ACCOUNT are the call's tool, argument and
  account ([Transcripts](runs.md#transcripts)).
- **A call in full.** Each part of a call in full is after a label: "Input: ",
  "Result: ", "Content: " or "Details: ".

## Inline code

Code in a line of text, which the spec writes in backticks, such as a
command's name: in `font-mono` at `text-[0.9em]`, on `bg-base-content/10`,
with `rounded-sm` corners and a padding of `px-1`.

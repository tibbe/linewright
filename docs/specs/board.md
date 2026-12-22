# Board

Work across a repository spans many issues and pull requests, each waiting on an
agent, a check or a person. Maintainers need to see where every piece of work
stands and which items need their attention without opening each one on GitHub.
The board gathers all of Linewright's active and recent work onto one screen,
placing each item as a card in the column for its status. For a single item, the
Item screen and `lw explain` show where it stands and what it is waiting for.

For example, when an operator wonders why #42 has not moved in an hour,
`lw explain 42` shows a run on #42 that has been in the `rework` stage for 50
minutes, and `lw logs 42 --follow` reveals that the agent is waiting on a
hanging test.

## User Stories

1. As a maintainer, I want to see all of Linewright's work on one screen, with
   items that need a person separated from the rest, so that I know where to
   act.
2. As a maintainer, I want to filter the board to work I am party to, so that I
   can find my items quickly.
3. As a maintainer, I want to see where my issue or pull request stands and what
   it is waiting for as soon as it changes, so that I do not have to check
   GitHub for updates.
4. As an operator, I want to ask why an issue or pull request is not moving,
   including why Linewright is not working on it at all, so that I can unblock
   it.

## Statuses

Each item in Linewright's work has at most one status, determined by the first
matching row in this table.

| Status         | When                                                                                                   |
| -------------- | ------------------------------------------------------------------------------------------------------ |
| Done           | The item is closed or merged, except as described under "Work on a closed item" below.                 |
| Working        | One of the item's runs is working.                                                                     |
| Needs a person | The item has the `ready-for-human` label, or its last run failed.                                      |
| In review      | The item is an open pull request, or an open pull request closes it.                                   |
| Ready          | An event is waiting to start a run on the item.                                                        |

- **Linewright's work.** An item is part of Linewright's work if a run has held
  it, a run filed it, or an event is waiting to start a run on it
  ([One run at a time](runs.md#one-run-at-a-time)). No other item has a status.
- **Item runs.** For determining status, an item's runs are the runs that have
  held it. An issue's runs also include the runs of each pull request that
  closes it, excluding any run that started while that pull request was closed
  or merged. For example, if pull request #50 closes issue #43, a run started on
  #50 while it was open counts as a run of #43 too, whereas a run started on #50
  after it merged counts only for #50. An item's last run is whichever of its
  runs started most recently.
- **Work on a closed item.** A closed or merged item is not Done while one of
  its runs is working. A failed run does not keep a closed or merged item from
  being Done.
- **Unmatched items.** An item that matches no row has no status and no card.
- **Waiting events.** An event waits to start a run while an open issue blocks
  the item ([Starting events](pipeline.md#starting-events)), while a hold
  applies ([Holds](runs.md#holds)), or while the run is queued
  ([Limits](runs.md#limits)).

### Status detail

Each item with a status also has a status detail summarizing what distinguishes
it within that status, determined by the first matching row below.

- **Multiple working runs.** When an item has more than one working run, its
  Working detail describes the run that started most recently.
- **Entry timestamp.** In Needs a person, Ready and Done, the detail ends with
  when the item entered that status (or its creation time when the entry time is
  unknown), separated by `" · "` when other text precedes it.

| Status | Detail | When | Card status |
| --- | --- | --- | --- |
| Needs a person | "paused until" followed by the hold's end condition, or "queued", as in Ready | the item's failed run was resumed and is waiting to continue ([Failed runs](runs.md#failed-runs)) | paused or queued |
| | "run failed" | the item's last run failed | failed |
| | "assigned to alice", "assigned to alice and bob", "assigned to alice, bob and carol": the item's assignees other than Linewright, in GitHub's order | the item has assignees other than Linewright | waiting for a person |
| | the timestamp alone | otherwise | waiting for a person |
| Ready | "blocked by #12" | an open issue blocks the item | |
| | "paused until" followed by the hold's end condition ([Holds](runs.md#holds)), such as "paused until the environment is built" | a hold prevents the item's run from starting | paused or queued |
| | "queued" | working runs are at `max-runs`, preventing the item's run from starting | paused or queued |
| | the timestamp alone | otherwise | |
| Working | the working run's stage ([Run lifecycle](runs.md#run-lifecycle)) and how long it has been at that stage, such as "implement · 12m" | always | in flight |
| In review | the item's pull request (when the item is an issue rather than the pull request itself), followed by `" · "` and the first matching merge blocker from the table below when present | always; a pull request opened by someone else renders as "#42 by alice" | the card status of the matching merge blocker |
| Done | "closed in #42", referencing the pull request whose merge closed the issue | an issue closed by a merged pull request | |
| | "closed as completed", "closed as not planned" or "closed as a duplicate" per GitHub's close reason, or "closed" when the reason is unknown | an issue closed any other way | |
| | "merged" | a merged pull request | |
| | "closed without merging" | an unmerged closed pull request | |

Merge blockers for a pull request in In review, checked in order:

| Merge blocker | When | Card status |
| --- | --- | --- |
| "paused until" followed by the hold's end condition, or "queued", as in Ready | a run is waiting to start on the pull request, as in Ready | paused or queued |
| "checks failed" | a check failed | failed |
| "checks running" | a check has not finished | in flight |
| "conflicts" | the pull request cannot merge cleanly | failed |
| "behind main", where "main" is the default branch name | the pull request is behind the default branch | |
| "draft" | the pull request is a draft | |
| "changes requested" | GitHub's review decision is changes requested | waiting for a person |
| "review required" | GitHub requires a review (such as from a code owner) that the pull request has not received | waiting for a person |
| "approved" | GitHub's review decision is approved | |
| nothing | otherwise | |

## `lw explain`

`explain N` summarizes everything Linewright tracks for item #N and points to
`runs` and `logs` for further detail.

- **Included facts.** For issue or pull request #N, `explain` reports:
  - related items: #N's parent issue and sub-issues, the issues a pull request
    closes, and the pull requests that close an issue;
  - #N's status ([Statuses](#statuses)) and when `serve` last read #N;
  - each condition Linewright is waiting on before acting on #N next, with
    its end condition, such as "the claude usage limit, until 14:30
    UTC", "the drain, until `serve` restarts" or "the environment, until it is
    built" ([Holds](runs.md#holds));
  - in-flight runs on #N, each with its current stage
    ([Run lifecycle](runs.md#run-lifecycle));
  - any resumable failed run on #N ([Failed runs](runs.md#failed-runs));
  - the three most recent past runs on #N, formatted as in `runs N`.
- **Listed runs.** `explain` lists only runs that have held #N directly
  ([`lw runs`](runs.md#lw-runs)), excluding runs on pull requests that close #N.
- **Items without a status.** `serve` reads #N from GitHub, and `explain`
  reports that the item has no status. When #N also lacks the required label
  ([Labels](repository.md#labels)), `explain` notes that no run starts on it
  without that label.
- **Output lines.** `explain` prints one `LABEL: VALUE` line for each applicable
  field below, in order:

  | LABEL | VALUE |
  | --- | --- |
  | "#N", in bold on a terminal | #N's title |
  | "status" | the status name, followed by " — " and #N's status detail ([Status detail](#status-detail)) when present, such as "Working — implement · 12m". For an item without a status, "none: Linewright leaves it alone", or, when it lacks the required label, "none: Linewright leaves it alone, and no run starts on it without the label `LABEL`" |
  | "last read" | when `serve` last read #N |
  | "waiting for" | one line per condition Linewright is waiting on, formatted as under "Waiting lines" below |
  | "repository file Linewright cannot use" | one line per invalid file as "FILE: PROBLEM", with FILE in code font ([Linewright's files](repository.md#linewrights-files)) |
  | "parent issue" | the parent issue as "#N" |
  | "sub-issues" | the sub-issues as "#A, #B", followed by " (N of M closed)" |
  | "pull requests" | the pull requests that close #N, as "#A, #B" |
  | "closes" | the issues that #N closes, as "#A, #B" |
  | "filed by" | "run ID" |
  | "run in flight" | one line per in-flight run, formatted as in `lw runs` ([`lw runs`](runs.md#lw-runs)) |
  | "failed run" | "ID, which `lw resume ID` resumes" |
  | "past run" | one line per past run, formatted as in `lw runs`, followed by "left out: N earlier runs; show them with lw runs N" when `explain` truncates the list |

  Timestamps follow the format in [Output](operation.md#output).
- **Waiting lines.** Each "waiting for" line uses the first matching row below,
  with TIME formatted as above:

  | Condition | Line |
  | --- | --- |
  | a run holding #N | "run ID, until it ends" |
  | one open issue blocking #N | "#A, until it is closed" |
  | multiple open issues blocking #N | "#A and #B, until they are closed", or "#A, #B and #C, until they are closed" |
  | the drain | "the drain, until `serve` restarts" |
  | a harness's usage limit, with a reset time | "the HARNESS usage limit, until TIME" |
  | a harness's usage limit, with no reset time | "the HARNESS usage limit, until no session waits for it" |
  | the daily cost limit | "the daily cost limit, until TIME", where TIME is when the next day begins |
  | the environment | "the environment, until it is built" |
  | the repository's files | "the repository's files, until the default branch has files that Linewright can use" |
  | working runs at `max-runs` | "a place among the working runs, until fewer than `max-runs` runs work" |
- **JSON status.** In JSON output, an item's status is its kebab-case name, such
  as `needs-a-person`, or `null` when it has no status.

## Screens

| Screen | Reached from | Purpose |
| --- | --- | --- |
| Board | Primary navigation ([Shell](shell.md)) or opening the UI | See where each item stands and which items need a person |
| Item | Clicking an item's title on Board, Item, Runs, Run or Task; on Item, clicking the parent number under "Parent" or a row in a related-items table | See one item's status, wait conditions, related items and runs |

### Board

- **Address.** `/`.
- **Layout.** The filter bar above a five-column board. Lanes span horizontally
  across all five columns, stacked vertically with one lane per piece of work.
  Each card sits in its lane under the column for its item's status
  ([Statuses](#statuses)). As the page scrolls, the column headers stick to the
  top with the current lane's header pinned beneath them.
- **Filters.** A [filters](components.md#filters) bar containing one filter,
  Person ([Filtering by person](#filtering-by-person)).
- **Columns.** One column per status ([Statuses](#statuses)), titled with the
  status name in this order: Needs a person, Ready, Working, In review, Done.
  The columns share the board's width equally, each at least `200px` wide, and
  all five fit beside the navigation rail from `1440px` wide.
- **Column headers.** A row in `bg-base-100`, `h-8` tall, showing each column's
  name in `font-semibold`.
- **No column cap.** The board never truncates a column.
- **Title count.** The page's `<title>` prefixes the total count of cards in
  Needs a person across the entire board, regardless of active filters, in
  parentheses: "(N) Board · Linewright".
- **Items with cards.** Every item with a status ([Statuses](#statuses)) has a
  card, except an issue whose sub-issues have cards; that issue serves as the
  header of its sub-issues' lane instead ([Lanes](#lanes)).
- **One card per piece of work.** Issues are the primary cards. A pull request
  appears on the card of each card-bearing issue it closes. A pull request gets
  a card of its own only if it closes no issue with a card, or if one of its
  runs started while it was closed or merged.
- **Card order.** Within each lane and column, cards appear in ascending
  item-number order.

#### Lanes

- **Structure.** When an issue has sub-issues with cards, those sub-issues form
  the lane's cards, and the lane header shows the parent issue's title and
  number followed by "— N/M sub-issues closed" (where N of the issue's M
  sub-issues are closed). Otherwise, the lane contains one card for the item,
  and the lane header shows that item's title and number.
- **Appearance.** Each lane stands apart from the surrounding screen, and its
  cards stand apart from the lane. A lane uses the background color and shadow
  of a [card](components.md#card), with `px-2` horizontal padding and `pb-2`
  bottom padding. Columns inside a lane are `gap-2` apart, as are cards within a
  column.
- **Lane header.** The lane's top row, in `bg-base-200`, at least `h-10` tall
  with `pt-2` above its text. It renders as a single `font-semibold` line in
  which only the title truncates to fit, containing these elements `gap-1`
  apart:
  - Icon: the item's icon ([Icons](design_system.md#icons)) at `size-[1em]`.
  - Title: the item's title as a daisyUI `link`, `link-hover`, to its
    [Item](#item) screen, truncated to fit.
  - Number: the item's number in `secondary-text` and `font-normal`, as a
    daisyUI `link`, `link-hover`, to the item on GitHub.
  - Trailing text: the remainder of the header.
- **Finished lanes.** A lane is finished once all of its cards are in Done and,
  for a parent-issue lane, that parent issue is closed. A finished lane
  collapses to its header alone and appends `"— finished TIME"` to its header's
  trailing text, where `TIME` is when its last card entered Done or its parent
  issue closed. On a parent-issue lane, `"— finished TIME"` follows `"— N/M
  sub-issues closed"` separated by a space. Clicking a finished lane expands it.
  All finished lanes sit together beneath a daisyUI `divider` inside a single
  collapsible fold (daisyUI `collapse`, `collapse-arrow`) that appears only when
  at least one finished lane exists:
  - Fold title (`collapse-title`, `font-semibold`): `"1 finished lane"` or `"N
    finished lanes"`.
  - Fold body (`collapse-content`, `p-0`): each finished lane as a daisyUI
    `collapse`, `collapse-arrow` (`mt-2`), with the lane header as its
    `collapse-title` (`ps-0 pb-0`) and the lane's cards as its
    `collapse-content` (`p-0`).

  A finished lane leaves the board once its finish time falls before the start
  of the Done window (`done-window`).
- **Lane order.** Unfinished lanes appear first, ordered by most recent change,
  followed by finished lanes, ordered by most recently finished. Lanes with
  identical timestamps appear in item-number order.
- **Last change.** A lane's last change is the latest GitHub activity on any of
  its cards or on a pull request closing one of them, or the latest Linewright
  change to a run of any card's item ([Statuses](#statuses)). An in-flight run
  counts as a change at the current time.

#### Cards

Each card shows its item's title and number, followed by at most one detail
line. The line adds information not already conveyed by the column: what
distinguishes the item within its column, what a person needs to act on, or how
long the item has waited there. If there is nothing to add, the card shows only
the title and number.

- **Appearance.** A daisyUI `card`, `card-sm`, in `bg-base-100`, with
  `shadow-xs` and no border, containing:
  - `card-title`: a single line containing:
    - Icon: the item's icon ([Icons](design_system.md#icons)) at `size-[1em]`.
    - Title: the item's title as a daisyUI `link`, `link-hover`, to its
      [Item](#item) screen, truncated to fit.
    - Number: the item's number, `gap-1` after the title, in `secondary-text`
      and `font-normal`, as a daisyUI `link`, `link-hover`, to the item on
      GitHub. Always visible.
  - Line: the `card-body` text, `gap-1` below `card-title`, in `secondary-text`.
    Any item referenced in the line renders as its number in a daisyUI `link`,
    `link-hover`, to GitHub; a pull request is preceded by Octicons'
    `git-pull-request` at `size-[1em]`, `gap-1` before its number.
- **Line content.** The card's line renders the item's status detail
  ([Status detail](#status-detail)).
- **Card status.** When a card's status detail carries a card status, the card
  renders it using the corresponding design-system
  [status](design_system.md#status). From most pressing to least pressing, card
  statuses map as follows: failed as failed, waiting for a person as waiting, in
  flight as in flight, and paused or queued as paused. A card with a card status
  has a `3px` leading edge in that status's color and places the status's icon
  at `size-[1em]` in `base-content`, `gap-1` before the line.
- **Done styling.** Cards in Done render at `opacity-60`.
- **Completion status in Done.** An item in Done shows as done if it merged or a
  merged pull request closed it, and as cancelled if it closed otherwise,
  placing that status's icon at `size-[1em]` in `base-content`, `gap-1` before
  the line.

#### Filtering by person

The board provides a single filter ([Filters](components.md#filters)), Person,
which narrows the board to cards matching the chosen person. A card matches
anyone who is party to the card's item, to a pull request on that item, or (for
a sub-issue) to its parent issue. A person is party to an item if they opened
it, are assigned to it or review it.

- **Original opener.** An issue filed by a run counts as opened by whoever
  opened that run's item, traced back until reaching an account other than
  Linewright's. An issue filed by a run without an item remains attributed to
  Linewright.
- **Linewright excluded.** Linewright itself is never party to any item.
- **Reviewers.** A person counts as reviewing a pull request while a review is
  requested from them by name, and once they have submitted a review on it.
- **Visible lanes.** A lane appears while at least one of its cards matches.
- **Lane headers.** A lane header always displays the closed and total sub-issue
  counts for the entire lane, regardless of filtering.
- **Available logins.** Person is a `select` with no text input. It lists the
  GitHub logins of everyone matched by at least one card on the unfiltered
  board, plus the currently selected login.

### Item

- **Address.** `/items/N`.
- **Layout.** #N's heading at the top, followed by Facts, Waiting for, Related
  items and Runs.
- **Heading.** A [heading](components.md#heading):
  - Icon: #N's icon ([Icons](design_system.md#icons)).
  - Title: #N as an [item name in text](components.md#item-name-in-text), whose
    title links to this screen.
  - Line: when `serve` last read #N, such as "as of 2 minutes ago".
- **Facts.** A [stats](components.md#stats) card containing one stat for each
  entry in the facts table below whose Shown condition is met, in table order.
  When multiple rows for a fact match #N, the first matching row applies.
- **Waiting for.** A [table](components.md#table) of the conditions Linewright
  is waiting on before acting on #N next ([Holds](runs.md#holds)), shown only
  while at least one condition applies:
  - Icon: `pause-circle`.
  - Name: "Waiting for".
  - Columns: "Waiting for" and "Until", both left-aligned, populated from the
    first matching row in the waits table below.
  - Rows: one row per active condition in the order of the waits table below,
    with open blocking issues ordered by ascending number.
- **Related items.** One [table](components.md#table) for each entry in the
  related-items table below, shown only when it has at least one row:
  - Icon, name and rows: from the related-items table below.
  - Columns: three left-aligned columns:
    - First column (with the header specified in the related-items table): the
      item as an [item name](components.md#item-name).
    - "Status": the value of the "Status" stat on that item's Item screen.
    - "Detail": the description of the "Status" stat on that item's Item screen.
  - Row screen: that item's Item screen.
- **Runs.** A [table](components.md#table) of the ten most recent runs that have
  held #N:
  - Icon: `command-line`.
  - Name: "Runs".
  - Columns and rows: those of the runs list on [Runs](runs.md#runs-1), omitting
    the Item column.
  - Footer row: when earlier runs exist, a full-width footer row reading "left
    out: 1 earlier run; " (or "left out: N earlier runs; "), followed by a
    daisyUI `link` reading "show them all" pointing to [Runs](runs.md#runs-1)
    filtered to #N.
- **Card derivation.** On this screen, an item without a board card of its own
  (such as a pull request shown on the card of an issue it closes) uses the card
  it would have on its own.

Facts:

| Label | Value | Description | Shown |
| --- | --- | --- | --- |
| "Status" | #N's status ([Statuses](#statuses)) as a [status text](components.md#status-text) using the card status from #N's card ([Cards](#cards)), or the status alone when the card has no card status | the card's line | for an item with a status that does not head a lane |
| | #N's status, or "Left alone" for an issue without a status | "no required label" when #N lacks the required label ([Labels](repository.md#labels)); "finished" followed by when the lane finished (such as "finished 2 days ago") when #N's lane is finished; joined by " · " when both apply | for an issue that heads a lane |
| | "Left alone" | "no required label" | for an item without a status that lacks the required label |
| | "Left alone" | | for an item without a status |
| "Sub-issues" | "C of T closed", where C is the count of closed sub-issues and T is the total sub-issue count of #N, such as "3 of 5 closed" | | while #N has at least one sub-issue |
| "Parent" | the parent issue's icon ([Icons](design_system.md#icons)) at `size-[1em]`, followed `gap-1` later by "#" and the parent issue's number (such as "#1741") as a daisyUI `link`, `link-hover`, to the parent issue's Item screen | | while #N has a parent issue |
| "Filed by" | "Run" followed by the filing run's ID (such as "Run 1234") as a daisyUI `link`, `link-hover`, to its [Run](runs.md#run) screen | | while a run filed #N |

Waits, where TIME is when the condition ends and each hold's end condition
comes from the "Ends when" column of [Holds](runs.md#holds):

| Condition | Waiting for | Until |
| --- | --- | --- |
| a run holding #N | "Run" followed by the run's ID (such as "Run 1234") as a daisyUI `link`, `link-hover`, to its [Run](runs.md#run) screen | "the run ends" |
| an open issue blocking #N | the blocking issue as an [item name](components.md#item-name) | "the issue is closed" |
| the drain | "The drain" | the end of the drain |
| a harness's usage limit, with a reset time | "The HARNESS usage limit" | TIME |
| a harness's usage limit, with no reset time | "The HARNESS usage limit" | the end of the usage limit |
| the daily cost limit | "The daily cost limit" | TIME |
| the environment | "The environment" | the end of the environment |
| the repository's files | "The repository's files" | the end of the files |
| working runs at `max-runs` | "A place among the working runs" | "fewer than `max-runs` runs work" |

Related items:

| Table | Icon | Name | First column header | Rows |
| --- | --- | --- | --- | --- |
| Sub-issues | Octicons' `issue-opened` | "Sub-issues" | "Sub-issue" | #N's sub-issues, in GitHub's order |
| Pull requests | Octicons' `git-pull-request` | "Pull requests" | "Pull request" | open or merged pull requests that close #N, in number order |
| Closes | Octicons' `issue-opened` | "Closes" | "Issue" | issues that #N closes, in number order |

## Out of scope

- A board layout for narrow screens.
- An inbox-style home screen of items waiting for a person.
- A dedicated status for a lane as a whole; each card in a lane carries its own
  status.

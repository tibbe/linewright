# Board

Work on a repository is spread over many issues and pull requests, and each
waits on something different: an agent, a check, a person. A maintainer needs
to see where each piece of work stands, and which of it waits for them,
without opening each item on GitHub. The board shows the items that
Linewright works on, on one screen, as cards in the columns of their statuses.
The Item screen and `lw explain` say where one item stands and why.

For example, the operator wonders why #42 has not moved in an hour.
`lw explain 42` shows a run on it that has been at its `rework` stage for 50
minutes,
and `lw logs 42 --follow` shows the agent waiting on a test that hangs.

## User Stories

1. As a maintainer, I want to see all of Linewright's work on one screen,
   with what needs a person apart from the rest, so that I know where to
   act.
2. As a maintainer, I want to narrow the board to the work I am party to, so
   that I find mine quickly.
3. As a maintainer, I want to see where my issue or pull request stands and
   what it waits for, as soon as it changes, so that I do not wait on GitHub
   for news.
4. As an operator, I want to ask why an issue or pull request is not moving,
   including why Linewright is not working on it at all, so that I can unblock
   it.

## Statuses

An item of Linewright's work has at most one status: the first row of this
table that fits the item.

| Status         | When                                                                                 |
| -------------- | ------------------------------------------------------------------------------------ |
| Done           | The item is closed or merged, except as under "Work on a closed item" below.         |
| Working        | One of its runs is working.                                                          |
| Needs a person | The item has the `ready-for-human` label, or its last run failed.                    |
| In review      | The item is an open pull request, an open pull request closes it, or one of its runs is waiting. |
| Ready          | An event waits to start a run on the item.                                           |

- **Linewright's work.** An item is Linewright's work if a run has held it,
  if a run filed it, or if an event waits to start a run on it
  ([One run at a time](runs.md#one-run-at-a-time)). No other item has a
  status.
- **Its runs.** For an item's status, its runs are the runs that have held
  it. An issue's runs are also the runs of each pull request that closes it.
  A run that started while that pull request was closed or merged is not one
  of them. For example, pull request #50 closes issue #43. A run that started
  on #50 while #50 was open is a run of #43 too. A run that started on #50
  after #50 merged is a run of #50 alone. An item's last run is the one of
  its runs that started last.
- **Work on a closed item.** A closed or merged item is not Done while one of
  its runs is working. One of its runs that failed does not keep it from Done.
- **No status.** An item that fits no row has no status and no card.
- **An event that waits.** An event waits to start a run while an open issue
  blocks the item ([What starts a run](pipeline.md#what-starts-a-run)),
  while a hold applies ([Holds](runs.md#holds)), and while the run is queued
  ([Limits](runs.md#limits)).

## `lw explain`

`explain N` brings together what Linewright knows about #N, and points to
`runs` and `logs` for the detail.

- **What it shows.** For issue or pull request #N:
  - the items that it relates to: its parent issue and its sub-issues, the
    issues that a pull request closes, and the pull requests that close an
    issue;
  - its status ([Statuses](#statuses)), and when `serve` last read it;
  - each thing Linewright waits for before it acts on #N next, naming what
    ends the wait, such as "the usage limit, until 14:30 UTC", "the drain,
    until `serve` restarts" or "the environment, until it is built"
    ([Holds](runs.md#holds));
  - its runs in flight, each with the stage that it is at;
  - a failed run on it that can be resumed
    ([A failed run](runs.md#a-failed-run));
  - its latest three past runs, as `runs N` lists them.
- **The runs that it lists.** Only the runs that have held #N
  ([`lw runs`](runs.md#lw-runs)). It lists no run of a pull request that
  closes #N.
- **An item without a status.** `serve` reads #N from GitHub. `explain` says
  that the item has no status. For an item that lacks the required label
  ([Labels](repository.md#labels)), it also says that no run starts on the
  item without that label.
- **Its lines.** `explain` writes a line for each part below that #N has, in
  this order, as "LABEL: VALUE":

  | LABEL | VALUE |
  | --- | --- |
  | "#N", in bold on a terminal | #N's title |
  | "status" | the status's name, then " — " and the line of its card where the card has one, such as "Working — implement · 12m". For an item without a status, "none: Linewright leaves it alone", or, for one that lacks the required label, "none: Linewright leaves it alone, and no run starts on it without the label `LABEL`" |
  | "last read" | the time when `serve` last read #N |
  | "waiting for" | a thing that Linewright waits for, one line for each, as the table below says |
  | "repository file Linewright cannot use" | a file and its error, as "FILE: PROBLEM", FILE in code font, one line for each ([Linewright's files](repository.md#linewrights-files)) |
  | "parent issue" | the parent issue, as "#N" |
  | "sub-issues" | the sub-issues, as "#A, #B", then " (N of M closed)" |
  | "pull requests" | the pull requests that close #N, as "#A, #B" |
  | "closes" | the issues that #N closes, as "#A, #B" |
  | "filed by" | "run ID" |
  | "run in flight" | the run, as `lw runs` writes it ([`lw runs`](runs.md#lw-runs)), one line for each |
  | "failed run" | "ID, which `lw resume ID` resumes" |
  | "past run" | a past run, as `lw runs` writes it, one line for each, then the line "left out: N earlier runs; show them with lw runs N" where it cut the list |

  A time is as [Output](operation.md#output) writes it.
- **What it waits for.** A line of "waiting for" is the first row of this table
  that fits the thing, where TIME is a time as above:

  | The thing | The line |
  | --- | --- |
  | a run that holds #N | "run ID, until it ends or comes to a wait" |
  | one open issue that blocks it | "#A, until it is closed" |
  | more than one | "#A and #B, until they are closed", or "#A, #B and #C, until they are closed" |
  | the drain | "the drain, until `serve` restarts" |
  | the usage limit, with a reset time | "the usage limit, until TIME" |
  | the usage limit, with no reset time | "the usage limit, until no session waits for it" |
  | the environment | "the environment, until it is built" |
  | the files | "the repository's files, until the default branch has files that Linewright can use" |
  | a place among the working runs | "a place among the working runs, until fewer than `max-runs` runs work" |
- **Status in JSON.** An item's status is its name in kebab-case, such as
  `needs-a-person`, and null for an item without one.

## Screens

| Screen | Reached from                                                    | Purpose                                                                             |
| ------ | --------------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| Board  | the navigation ([Shell](shell.md)), and opening the UI | see where each item stands, and which need a person                        |
| Item   | an item's title on Board, Item, Runs, Run or Task; on Item, the number in "Parent" and a row of a table of related items | see where one item stands, what the item waits for, the items that the item relates to, and the runs on the item |

### Board

- **Address.** `/`.
- **Layout.** The filters, then the board. The board is five columns side by
  side. Lanes cross them, one under another, a lane per piece of work. Each card
  is in its lane and in the column of its item's status
  ([Statuses](#statuses)). As the reader scrolls, the column heads stay
  at the top, with the head of the lane they are in under them.
- **Filters.** [Filters](components.md#filters) that hold one filter, Person
  ([Filtering by person](#filtering-by-person)).
- **Columns.** One column for each status ([Statuses](#statuses)), with the
  status's name, in this order: Needs a person, Ready, Working, In review,
  Done. The columns share the board's width, each at least 200px, and all
  five fit beside the navigation rail from 1440px wide.
- **The column heads** are a row in `bg-base-100`, `h-8` tall, that holds each
  column's name, in `font-semibold`.
- **No cap.** A column is never cut.
- **Needing a person.** The screen's title carries the count of cards in Needs a
  person on the whole board, however it is filtered.
- **What has a card.** Each item that has a status ([Statuses](#statuses)).
  An issue whose sub-issues have cards has no card of its own: it is the
  head of their lane ([Lanes](#lanes)).
- **One card per piece of work.** The card is the issue. A pull request
  shows on the card of each issue that it closes and that has a card. A pull
  request has its own card if it closes no issue with a card. It also has
  its own card if one of its runs started while it was closed or merged.
- **Order in a column.** Ascending by number, within each lane.

#### Lanes

- **A lane.** Where an issue has sub-issues with cards, the lane's head shows
  the issue's title and number, then "— N/M sub-issues closed", where N of its M
  sub-issues are closed. Its cards are those sub-issues. Otherwise, the head
  shows the item's title and number, and the item is its one card.
- **Its look.** A lane stands apart from the screen around it, and each of
  its cards stands apart from the lane. A lane is in the colour and shadow of a
  [card](components.md#card), with `px-2` at its sides and `pb-2` at its foot.
  In a lane, the columns are `gap-2` apart, and so are the cards in a column.
- **A lane's head** is its top row, in `bg-base-200`, at least `h-10` tall, with
  `pt-2` above its text. It is one line in `font-semibold`, of which only the
  title is cut to fit. It holds, `gap-1` apart:
  - Icon: the item's icon ([Icons](design_system.md#icons)), `size-[1em]`.
  - Title: the item's title, a daisyUI `link`, `link-hover`, to the item's
    [Item](#item), cut to fit.
  - Number: the item's number, in `secondary-text` and `font-normal`, a daisyUI
    `link`, `link-hover`, to the item on GitHub.
  - The rest of the head.
- **Finished lanes.** A lane is finished once its cards are all in Done and,
  where its head is an issue with sub-issues, that issue is closed. It shows
  as its head alone, with when it finished: when the last of its cards
  entered Done or its head's issue was closed. It opens on click. The finished
  lanes sit together under one fold that says how many there are, opens
  on click and shows only while there is one. The finished lanes are under a
  daisyUI `divider`. Their fold, and each finished lane, is a daisyUI
  `collapse`, `collapse-arrow`.
  A finished lane leaves the board when it finished before the start of the
  Done window (`done-window`).
- **Order of lanes.** The unfinished lanes come first, latest changed first,
  then the finished lanes, latest finished first. Lanes changed at the same
  time are in number order.
- **A lane's last change.** The latest thing that happened on GitHub to any
  of its cards or to a pull request that closes one, or in Linewright to a
  run of one of its cards' items ([Statuses](#statuses)). Such a run in
  flight counts as a change at the current time.

#### Cards

A card is the item's title and number and, under them, at most one line that
says what its column does not: what sets the item apart from the rest of its
column, what a person acts on, or since when it has sat. A card with nothing to
add is its title and number alone.

- **Its look.** A card is a daisyUI `card`, `card-sm`, in `bg-base-100`, with
  `shadow-xs` and no border. It holds:
  - `card-title`: one line that holds:
    - Icon: the item's icon ([Icons](design_system.md#icons)), `size-[1em]`.
    - Title: the item's title, a daisyUI `link`, `link-hover`, to the item's
      [Item](#item), cut to fit.
    - Number: the item's number, `gap-1` after the title, in `secondary-text`
      and `font-normal`, a daisyUI `link`, `link-hover`, to the item on
      GitHub. It always shows.
  - Line: the text of its `card-body`, `gap-1` under its `card-title`, in
    `secondary-text`. An item that it names is its number, a daisyUI `link`,
    `link-hover`, to the item on GitHub. A pull request has Octicons'
    `git-pull-request`, `size-[1em]`, `gap-1` before its number.
- **The first that holds.** Where more than one row of a column holds, the
  line is the first.
- **More than one working run.** Where more than one of an item's runs is
  working, the line in Working is for the run that started last.
- **Card status.** A card whose line has a card status shows it. Card
  statuses, most pressing first: failed, waiting for a person, in flight,
  paused or queued. Each shows as a status
  ([Status](design_system.md#status)): failed as failed, waiting for a person
  as waiting, in flight as in flight, and paused or queued as paused. A card
  that shows a card status has an edge `3px` wide at its start in its colour,
  and its icon, `size-[1em]`, in `base-content`, `gap-1` before its line.
- **Done.** A card in Done is quieter than the rest, at `opacity-60`.
- **How it ended.** An item in Done shows as done where it merged or a merged
  pull request closed it, and as cancelled where it closed otherwise.
- **When.** In Needs a person, Ready and Done, the line ends with
  when the item entered its column, or when it was created where that is not
  known.

| Column | The line | When | Card status |
| --- | --- | --- | --- |
| Needs a person | "paused until" what ends the hold, or "queued", as in Ready | its failed run was resumed, and waits to go on ([A failed run](runs.md#a-failed-run)) | paused or queued |
| | "run failed" | its last run failed | failed |
| | "assigned to alice", "assigned to alice and bob", "assigned to alice, bob and carol": its assignees other than Linewright, in GitHub's order | it has such assignees | waiting for a person |
| | nothing but the time | otherwise | waiting for a person |
| Ready | "blocked by #12" | an open issue blocks it | |
| | "paused until" what ends the hold ([Holds](runs.md#holds)), such as "paused until the environment is built" | its run would start, but for a hold | paused or queued |
| | "queued" | its run would start, but the working runs are at `max-runs` | paused or queued |
| | nothing but the time | otherwise | |
| Working | the stage that its working run is at and for how long, such as "implement · 12m" | always | in flight |
| In review | its pull request, where the card is not the pull request itself, then what stops it merging, the first of the table below that holds | always; a pull request opened by someone else is "#42 by alice" | that of what stops it merging |
| Done | "closed in #42", the pull request whose merge made it done | an issue a merged pull request made done | |
| | "closed as completed", "closed as not planned" or "closed as a duplicate", GitHub's reason; "closed" where the reason is not known | an issue closed otherwise | |
| | "merged" | a pull request merged | |
| | "closed without merging" | a pull request closed unmerged | |

What stops a pull request merging, in the order the line picks from:

| What stops it merging | When | Card status |
| --- | --- | --- |
| "paused until" what ends the hold, or "queued", as in Ready | a run would start on it, as in Ready | paused or queued |
| "checks failed" | a check failed | failed |
| "checks running" | a check has not finished | in flight |
| "conflicts" | it cannot merge cleanly | failed |
| "behind main", naming the default branch | it is behind the default branch | |
| "draft" | it is a draft | |
| "changes requested" | GitHub's review decision is that changes are requested | waiting for a person |
| "review required" | GitHub requires a review before it merges, such as a code owner's, that it has not had | waiting for a person |
| "approved" | GitHub's review decision is approved | |
| nothing | otherwise | |

#### Filtering by person

The board has one filter ([Filters](components.md#filters)), Person: it
narrows the board to the cards that match a person. A card matches whoever
is party to its item, to a pull request on it or, for a sub-issue, to its
parent issue: a person who opened it, is assigned to it or reviews it.

- **Opening.** An issue that a run filed counts as opened by the person who
  opened that run's item. Linewright follows this back until it reaches an
  account other than its own. An issue that a run without an item filed
  stays Linewright's.
- **Linewright.** Linewright is party to nothing.
- **Reviewing.** A person reviews a pull request while a review is
  requested of them by name, and once they have reviewed it.
- **Lanes.** A lane shows while any of its cards matches.
- **Lane heads.** A lane's head, with its sub-issues closed of total, is the
  whole lane's.
- **The people.** Person is a list of logins: each person some card on the
  whole board matches, however it is filtered, and whoever is chosen. It
  has nothing to type in. It is a `select`.

### Item

- **Address.** `/items/N`.
- **Layout.** The heading of #N at the top, then Facts, then Waiting for, then
  Related items, then Runs.
- **Heading.** A [heading](components.md#heading):
  - Icon: #N's icon ([Icons](design_system.md#icons)).
  - Title: #N, an [item name in text](components.md#item-name-in-text), whose
    title links to this screen.
  - Line: when `serve` last read #N, such as "as of 2 minutes ago".
- **Facts.** [Stats](components.md#stats), one stat for each fact in the facts
  below whose condition in the column Shown holds, in the order of the facts.
  Where more than one row of a fact fits #N, the first row that fits applies.
- **Waiting for.** A [table](components.md#table) of the things that
  Linewright waits for before Linewright acts on #N next
  ([Holds](runs.md#holds)). The table shows while Linewright waits for one or
  more things:
  - Icon: `pause-circle`.
  - Name: "Waiting for".
  - Columns: "Waiting for", then "Until", both aligned left, from the first
    row of the waits below that fits the thing.
  - Rows: one row for each thing, in the order of the waits below. The open
    issues that block #N are in number order.
- **Related items.** One [table](components.md#table) for each row of the
  related items below. Each table shows while the table has one or more rows:
  - Icon, name and rows: from the row of the related items.
  - Columns: three, each aligned left:
    - The first column, with the head from the row of the related items: the
      item, an [item name](components.md#item-name).
    - "Status": the value of the stat "Status" on the Item of the item.
    - "Detail": the description of the stat "Status" on the Item of the item.
  - A row's screen: the Item of the item.
- **Runs.** A [table](components.md#table) of the latest ten runs that have
  held #N:
  - Icon: `command-line`.
  - Name: "Runs".
  - Columns and rows: those of the list of runs on [Runs](runs.md#runs-1),
    without the Item column.
  - A last row, across the table, that says how many earlier runs were left
    out and links to Runs narrowed to #N.
- **The card of #N.** On this screen, an item without a card of the item's
  own, such as a pull request on the card of the issue that the pull request
  closes, has the card that the item would have alone.

The facts:

| Label | Value | Description | Shown |
| --- | --- | --- | --- |
| "Status" | the status of #N ([Statuses](#statuses)), as a [status text](components.md#status-text) of the card status that the card of #N shows ([Cards](#cards)). Where the card shows no card status, the status alone. | the line of the card | for an item with a status that heads no lane |
| | the status of #N. For an issue without a status, "Left alone". | "no required label", where #N does not have the required label ([Labels](repository.md#labels)). When the lane of #N is finished, "finished" and the time when the lane finished, such as "finished 2 days ago". Where the description has both texts, " · " is between "no required label" and "finished". | for an issue that heads a lane |
| | "Left alone" | "no required label" | for an item that has no status and does not have the required label |
| | "Left alone" | | for an item that has no status |
| "Sub-issues" | "C of T closed", where C is the number of closed sub-issues of #N, and T is the number of all the sub-issues of #N, such as "3 of 5 closed" | | while #N has one or more sub-issues |
| "Parent" | the icon of the parent issue of #N ([Icons](design_system.md#icons)), `size-[1em]`. Then, `gap-1` after the icon, "#" and the number of the parent issue, such as "#1741". The number is a daisyUI `link`, `link-hover`, to the Item of the parent issue. | | while #N has a parent issue |
| "Filed by" | "Run" and the ID of the run that filed #N, such as "Run 1234", a daisyUI `link`, `link-hover`, to the [Run](runs.md#run) of the run | | while a run filed #N |

The waits, where TIME is the time when the wait ends, and the end of a hold
is the text in the column "Ends when" of [Holds](runs.md#holds) for the hold:

| The thing | Waiting for | Until |
| --- | --- | --- |
| a run that holds #N | "Run" and the ID of the run, such as "Run 1234", a daisyUI `link`, `link-hover`, to the [Run](runs.md#run) of the run | "the run ends or comes to a wait" |
| an open issue that blocks #N | the issue, an [item name](components.md#item-name) | "the issue is closed" |
| the drain | "The drain" | the end of the drain |
| the usage limit, with a reset time | "The usage limit" | TIME |
| the usage limit, with no reset time | "The usage limit" | the end of the usage limit |
| the environment | "The environment" | the end of the environment |
| the files | "The repository's files" | the end of the files |
| a place among the working runs | "A place among the working runs" | "fewer than `max-runs` runs work" |

The related items:

| Table | Icon | Name | Head of the first column | Rows |
| --- | --- | --- | --- | --- |
| Sub-issues | Octicons' `issue-opened` | "Sub-issues" | "Sub-issue" | #N's sub-issues, in GitHub's order |
| Pull requests | Octicons' `git-pull-request` | "Pull requests" | "Pull request" | the open or merged pull requests that close #N, in number order |
| Closes | Octicons' `issue-opened` | "Closes" | "Issue" | the issues that #N closes, in number order |

## Out of scope

- A layout of the board for narrow screens.
- A home screen of the items that wait for a person, in the manner of an
  inbox.
- A status of a lane's own: its cards carry theirs.

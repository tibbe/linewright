# Dashboard

Running an unattended software factory across many issues, pull requests and
benchmarks makes it easy to lose track of where agent token cost goes. The
dashboard tracks agent costs over time across all sessions so maintainers and
operators can spot cost spikes and see which parts of the pipeline drive cost.

For example, when a maintainer notices costs jumped this week, they open
Dashboard and see that the `implement` band grew sharply on Tuesday while
`design` and `Benchmarks` stayed flat, showing which stage to inspect next.

## User Stories

1. As a maintainer, I want to see how agent costs break down by stage over time
   across all sessions, so that I can spot cost spikes and see where costs go.
2. As an operator, I want to view costs over the last 7, 30 or 90 days, so that
   I can compare recent spikes against longer-term trends.

## Cost by stage

Cost by stage accounts for the token cost of every session Linewright runs—both
pipeline runs and benchmarks—over a selected window so that the series sum to
total recorded cost without omitting or double-counting any session.

- **Included sessions.** Every pipeline run and every benchmark trial and scorer
  session contributes its recorded token cost ([Cost](runs.md#cost),
  [Benchmarks](benchmarks.md)).
- **Series assignment.** Every unit of recorded cost belongs to one series:
  - A stage visit in a pipeline run belongs to its outermost enclosing group in
    the run's pipeline, or to the agent stage itself when no group encloses it.
    Each stage visit keeps the stage name recorded when the run ran, even if the
    repository's pipeline later renames or removes that stage.
  - Every benchmark trial session and benchmark scorer session belongs to
    `"Benchmarks"`.
- **Windows and bucketing.** Three rolling windows are available, measured in
  UTC calendar days ending with the current UTC day (inclusive):

  | Window | Value | Length | Bucket size |
  | --- | --- | --- | --- |
  | Last 7 days (default) | `7d` | 7 UTC calendar days | 1 UTC calendar day |
  | Last 30 days | `30d` | 30 UTC calendar days | 1 UTC calendar day |
  | Last 90 days | `90d` | 90 UTC calendar days | 1 ISO week (Monday–Sunday, UTC) |

  - The first and last buckets of `Last 90 days` cover only the days that fall
    within the 90-day window.
  - Each stage visit's cost (in a pipeline run) or session's cost (in a
    benchmark) falls into the bucket containing the time it started.
  - Every series has a value of `$0.00` in buckets where it has no cost.
- **Missing costs.** An ended stage visit or ended benchmark session whose cost
  is absent ([Cost](runs.md#cost)) contributes `$0.00` to its bucket and
  increments the window's count of records without a cost, rather than making
  the bucket or window total absent. An in-flight stage visit or session with no
  recorded cost yet contributes `$0.00` without incrementing that count.
- **Series limit and ordering.** Series with zero total cost in the window are
  omitted. At most 7 named series appear individually, plus `"Other"` when more
  than 7 series have cost:
  - Whenever `"Benchmarks"` has cost in the window, it occupies one of the 7
    named slots.
  - Pipeline stages with cost fill the remaining named slots, ranked from
    highest to lowest total cost in the window, with ties broken alphabetically
    by name.
  - Any remaining pipeline stages with cost combine into `"Other"`.
  - Stack order runs from bottom to top: named series ordered from highest total
    cost in the window at the bottom to lowest at the top (ties broken
    alphabetically by name), with `"Other"` on top when present.
- **Total cost.** The window's total cost is the sum of every series across
  every bucket in the window, formatted in US dollars to the cent (such as
  `"$42.18"`).
- **Window parameter.** On [Dashboard](#dashboard-1), the URL encodes the active
  window using its value (`7d`, `30d` or `90d`), and an unrecognized value in
  the URL falls back to `Last 7 days`. Over MCP
  ([MCP server](access.md#mcp-server)), `get_dashboard` accepts an optional
  `window` argument (`7d`, `30d` or `90d`, defaulting to `7d`).

## Screens

| Screen | Reached from | Purpose |
| --- | --- | --- |
| Dashboard | Primary navigation ([Shell](shell.md)) | See agent costs by stage over time |

### Dashboard

- **Address.** `/dashboard`.
- **Layout.** A single full-width Cost by stage card filling the screen in both
  the `compact` and `expanded` window size classes.
- **Cost by stage card.** A [card](components.md#card) stacking three sections
  vertically, `gap-4` apart:
  - **Header.** A `card-body pb-0` row (`flex flex-col gap-2 lg:flex-row
    lg:items-center`) placing the title block on the left (`grow`) and the
    window selector on the right:
    - Title block: `card-title` showing the `banknotes` icon (`size-5`) followed
      by `"Cost by stage"`. Below the title, the window's total cost displays in
      `text-xl font-semibold tabular-nums`. When one or more ended records in
      the window lack a cost, a `text-sm` `secondary-text` line below the total
      reads `"N without a cost"` (such as `"3 without a cost"`).
    - Window selector: a daisyUI `join` of `btn-sm` buttons labeled `"7d"`,
      `"30d"` and `"90d"`, with accessible names `"Last 7 days"`,
      `"Last 30 days"` and `"Last 90 days"`. The active window's button uses
      `btn-active`. Choosing a window updates the URL and chart in place.
  - **Legend.** Shown below the header with `px-6`: a wrapping horizontal row
    (`flex flex-wrap gap-x-4 gap-y-2 text-sm`) listing each visible series in
    stack order (bottom to top). Each item displays a daisyUI `status` dot in
    the series's color followed by the series name. Hovering a legend item
    highlights that series's band and dims the other bands (`opacity-25`) until
    the pointer leaves.
  - **Plot.** Spans the card's width (`px-6 pb-6`) in 480:200 proportions:
    - **Axes and grid lines.** Horizontal grid lines in `base-content/10`
      (matching a daisyUI `divider`) at evenly spaced round dollar intervals
      from `$0` to a ceiling at or above the largest bucket total. When every
      bucket total is `$0.00`, the vertical scale runs from `$0` to `$1`. A
      bottom axis line renders in `base-content/60`.
    - **Ticks.** Dollar labels along the left edge at each horizontal grid line,
      and date labels along the bottom axis (`"Oct 9"` for a day or for the
      first day of a weekly bucket, thinned when needed so adjacent labels do
      not overlap), in `text-xs`, `secondary-text` and `tabular-nums`.
    - **Stacked bands.** Each series renders as a cumulative filled area using
      its series color at `opacity-20` with a solid `stroke-2` top edge in its
      series color, stacked from bottom to top in stack order.
    - **Series colors.** Named series take colors in stack order (bottom to top)
      from the palette below; `"Other"` always uses `base-content/40`.

      | Position | Token |
      | --- | --- |
      | 1 | `primary` |
      | 2 | `secondary` |
      | 3 | `amber-500` |
      | 4 | `rose-500` |
      | 5 | `sky-500` |
      | 6 | `violet-500` |
      | 7 | `emerald-500` |

    - **Tooltip.** Hovering a time bucket displays a vertical crosshair line in
      `base-content/30` and a floating `bg-base-100` `rounded-box` `shadow-md`
      `p-3` `text-xs` popover stacking a header row and a series list, `gap-2`
      apart:
      - Header row: a `flex justify-between gap-4` row with the bucket's date at
        the start and its total cost at the end in `font-semibold tabular-nums`.
        A single-day bucket (including a one-day edge bucket of `Last 90 days`)
        formats its date as `"Oct 9"`. A multi-day bucket formats its range as
        `"Oct 9–15"` within one month or `"Sep 29–Oct 5"` across months. Any
        date whose year differs from the current UTC year appends its year (such
        as `"Dec 29, 2025–Jan 4, 2026"`).
      - Series list: a `grid gap-1` list with one row per series that has
        non-zero cost in that bucket, ordered from highest cost in that bucket
        to lowest (ties broken alphabetically by name). Each row is a `flex
        items-center gap-2` row containing, from start to end: the series's
        `status` color dot, the series name (`grow`), the dollar cost in
        `tabular-nums`, and the share of the bucket total in `secondary-text`
        `tabular-nums` rounded to the nearest whole percent (such as `"42%"`).
    - **Empty state.** When no sessions in the window have recorded cost, the
      card omits the legend, axes, grid lines and ticks, and displays `"No cost
      data"` in `secondary-text` at the center of the plot area.

## Out of scope

- Custom date ranges beyond `Last 7 days`, `Last 30 days` and `Last 90 days`.
- Filtering the dashboard by item, worker, model or outcome.
- Drilling into nested stages inside a group from the dashboard chart.
- Exporting dashboard data.

# Shell

- **Layout.** Every screen except Sign in, Consent and Authorization error
  ([Screens](access.md#screens)) renders inside the shell. The shell is a
  daisyUI `drawer`, with primary navigation in the drawer side and the active
  screen in the drawer content:
  - **Expanded.** In the expanded window size class
    ([Layout](design_system.md#layout)), the navigation sits beside the content
    on the left (`lg:drawer-open`) as either the sidebar or the rail.
  - **Compact.** In the compact window size class, the navigation is hidden
    until the reader opens it, when it overlays the content as the sidebar.
- **Navigation.** A `bg-base-200` flex column (`flex-col gap-2`) containing,
  from top to bottom:
  - Repository: a daisyUI `link` (`link-hover`) to the repository on GitHub in
    `font-semibold` (`flex items-center gap-2`), showing a daisyUI `avatar`
    (`size-5`, `rounded-full`) of the GitHub account that owns the repository
    followed by the repository's name (truncated to fit).
  - Links: a full-width daisyUI `menu` (`w-full`), using daisyUI's default
    padding, with links to [Board](board.md#board-1),
    [Dashboard](dashboard.md#dashboard-1), [Runs](runs.md#runs-1),
    [Benchmarks](benchmarks.md#benchmarks-2), [Server](operation.md#server) and
    [People](access.md#people-1). Each link shows its icon from the table below
    followed by its label.
  - Footer: pinned to the bottom of the column (`mt-auto`), the account menu
    followed (`mt-2 mb-4 ms-3`) by the button that expands and collapses the
    navigation.

  | Link       | Icon           |
  | ---------- | -------------- |
  | Board      | `view-columns` |
  | Dashboard  | `home`         |
  | Runs       | `command-line` |
  | Benchmarks | `beaker`       |
  | Server     | `server`       |
  | People     | `users`        |

  - **Sidebar.** `w-64`, with `px-2` horizontal padding and `pt-10` top padding.
    The repository sits `mx-5` from the sides, with `gap-2` below it.
  - **Rail.** `w-14`, with `pt-10` top padding and no horizontal padding beyond
    the `menu`'s own padding. The repository sits `mx-5` from the sides. The
    rail shows only the repository's avatar, the link icons and the account's
    avatar, omitting their names. Each name appears in a daisyUI `tooltip`
    (`tooltip-right`) to the right of its avatar or icon.
  - **Expanding and collapsing.** In the expanded window size class, a daisyUI
    `btn` (`btn-ghost` `btn-circle`) expands the rail to the sidebar and
    collapses the sidebar to the rail. Its icon is `chevron-double-right` on the
    rail and a mirrored `chevron-double-right` on the sidebar, with a
    `tooltip-right` reading "Expand navigation" on the rail and "Collapse
    navigation" on the sidebar.
  - **Persistence.** The browser remembers whether the reader last chose the
    sidebar or the rail across every page and visit for one year from the last
    choice. Pages render the chosen state from first paint, defaulting to the
    sidebar until the reader chooses.
- **Account.** A daisyUI `dropdown` (`dropdown-top`) whose button is a daisyUI
  `btn` (`btn-ghost`) containing:
  - Avatar: the reader's [avatar](components.md#avatar).
  - Name: the reader's name in `font-semibold`.
  - Role: the reader's role below the name, in `text-xs` and `secondary-text`.

  Opening the dropdown reveals a daisyUI `menu` where each entry shows its icon
  followed by its label:
  - "Authorizations", with icon `key`, which opens
    [Authorizations](access.md#authorizations).
  - "Sign out", with icon `arrow-right-start-on-rectangle`.
- **Content.** A `bg-base-100` panel with `p-4` padding, or `p-10` in the
  expanded window size class. In the expanded window size class, it also has
  `mt-2` above it, a `border-base-300` border along its top and start edges, and
  `rounded-ss-4xl` with CSS `corner-start-start-shape: squircle` on its
  top-start corner. The panel stacks these regions `gap-6` apart, from top to
  bottom:
  1. Top row (`flex items-center gap-2`): the navigation button (in the compact
     window size class only), followed by the repository's name.
  2. Notices (`flex flex-col gap-2`), while any are active.
  3. Lost `serve`, while disconnected.
  4. Breadcrumbs, when the screen has them, with the screen's buttons aligned to
     the right (`ml-auto`, `gap-2` apart and wrapping on overflow).
  5. Heading card, when the screen has one. On a screen without breadcrumbs, the
     screen's buttons appear on the right side of its
     [heading](components.md#heading).
  6. Feedback slot, for a screen's
     [success message](components.md#success-message) or action refusal alert
     when present.
  7. Screen content (`flex flex-col gap-6`), filling the rest of the panel.
- **Navigation button.** The button that opens the navigation is a daisyUI `btn`
  (`btn-ghost` `btn-square` `drawer-button`) with the `bars-3` icon, shown only
  in the compact window size class.
- **Repository name.** Shown at the top of the content panel in `text-xl`,
  `font-light` and `secondary-text`, inside a row at least as tall as a small
  button (`min-h-8`).
- **Breadcrumbs.** A daisyUI `breadcrumbs` showing the screen's location in the
  UI, such as "Benchmarks › Design cuts › Benchmark run" on Benchmark run. The
  last breadcrumb is the page's `h1`, and the breadcrumb row is at least as tall
  as a small button (`min-h-8`).
  - **Hierarchy.** The first breadcrumb is the screen's area, using its
    navigation label, followed by a breadcrumb for each parent entity in that
    area that the screen belongs to, ending with the screen itself. A screen for
    a standalone entity that belongs to no parent, such as Run, has no
    breadcrumbs.
  - **Links.** The first breadcrumb links to the area's navigation screen, and
    each subsequent breadcrumb except the last links to its own screen.
  - **Labels.** The last breadcrumb shows the screen's name, such as "Benchmark
    run". On a navigation screen that lists records, the last breadcrumb reads
    "All" followed by what the screen lists, such as "All runs", or "All items"
    on Board. On Dashboard, the last breadcrumb reads "Overview", and on Server
    it reads "Status". Intermediate breadcrumbs show the heading name of their
    screen, such as "Design cuts".
  - **Not found.** [Not found](#not-found) has no breadcrumbs.
- **Screen buttons.** The action buttons defined by the active screen, such as
  "Cancel" on Benchmark run, in the order the screen defines them.
- **Lost `serve`.** When a screen loses its connection to `serve`, it keeps its
  last rendered content, reconnects automatically, and displays "Lost `serve` 5
  minutes ago; reconnecting." with the timestamp formatted as a past time
  ([Times](design_system.md#times)). The message renders as a daisyUI `alert`
  (`alert-warning`) with a leading `signal-slash` icon.
- **Notices.** Every screen shows an active [notice](components.md#notice)
  across the top of the page for each hold on Linewright's work (such as a usage
  limit) and each server-level error not shown on an item, for as long as it
  lasts. Each notice uses the status and text listed below and ends with a link
  labeled "details" pointing to [Server](operation.md#server). Notices appear in
  table order: holds first, ranked by hold precedence ([Holds](runs.md#holds)),
  followed by errors.

| Hold or problem | Text | Shows as ([Status](design_system.md#status)) |
| --- | --- | --- |
| a drain under way | "drain: under way since TIME", followed by "; deadline TIME" when a deadline is set | paused |
| a harness's usage limit in force (one notice per held harness) | "HARNESS usage limit: in force until TIME", or "HARNESS usage limit: in force" when no reset time is known | paused |
| the daily cost limit in force | "cost today: $SPENT of $LIMIT; no run starts until TIME", as in [`lw status`](operation.md#lw-status) | paused |
| a setup command with no environment yet, while it builds | "environment: none yet, building since TIME" | in flight |
| a setup command with no environment yet, otherwise | "environment: none yet" | paused |
| a repository file that Linewright cannot use | "repository file Linewright cannot use: FILE: PROBLEM", with FILE in [inline code](components.md#inline-code) | failed |
| a webhook delivery refused since the last one accepted | "webhook delivery refused: TIME, none accepted since" | failed |
| a poll that failed since the last one that succeeded | "polls failed: 1 at TIME" for one, or "polls failed: N since TIME" for more | failed |
| a setup command with a failed latest build | "environment: the latest build failed TIME" | failed |

## Not found

Not found is the screen shown when an address matches no screen, or references
an item, run, benchmark, task or benchmark run that does not exist.

- **Text.** "Not found" as the page's `h1`, in `text-xl` and `font-semibold`.

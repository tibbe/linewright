# Shell

- **Layout.** Every screen but Sign in, Consent and Authorization error
  ([Screens](access.md#screens)) shows in the shell. The shell is a daisyUI
  `drawer`, with the navigation as the side of the `drawer` and the content as
  the content of the `drawer`.
  - **Expanded.** In the expanded window size class
    ([Layout](design_system.md#layout)), the navigation is beside the content,
    to the left of the content (`lg:drawer-open`). There the navigation is the
    sidebar or the rail.
  - **Compact.** In the compact window size class, the navigation shows only
    when the reader opens the navigation. Then the navigation is the sidebar,
    over the content.
- **Navigation.** The navigation is a column in `bg-base-200`. The column
  holds, from the top:
  - Repository: the avatar of the GitHub account that owns the repository, then
    the repository's name. The avatar is the size of the links' icons. The
    avatar and the name both link to the repository on GitHub.
  - Links: a daisyUI `menu`, with daisyUI's padding, of links to
    [Board](board.md#board-1), [Runs](runs.md#runs-1),
    [Benchmarks](benchmarks.md#benchmarks-2), [Server](operation.md#server)
    and [People](access.md#people-1). Each link is the link's icon, from the
    table below, then the link's name.
  - At the foot of the column: the account, then the button that expands and
    collapses the navigation.

  | Link        | Icon           |
  | ----------- | -------------- |
  | Board       | `view-columns` |
  | Runs        | `command-line` |
  | Benchmarks  | `beaker`       |
  | Server      | `server`       |
  | People      | `users`        |

  - **The sidebar** is `w-64`. The sidebar has a padding of `px-2`, and `pt-10`
    at the top of the sidebar. The repository is `mx-5` from the sides of the
    sidebar, with `gap-2` under the repository.
  - **The rail** is `w-14`. The padding of the rail is the padding of the
    `menu` alone, with `pt-10` at the top of the rail. The repository is `mx-5`
    from the sides of the rail. The rail shows the repository's avatar, the
    links' icons and the account's avatar, without the names of the repository,
    the links and the account. The name of each is in a daisyUI `tooltip`,
    `tooltip-right`, to the right of the avatar or the icon.
  - **Expanding and collapsing.** In the expanded window size class, a daisyUI
    `btn`, `btn-ghost` `btn-circle`, expands the rail to the sidebar, and
    collapses the sidebar to the rail. The icon of the button is
    `chevron-double-right` on the rail, and `chevron-double-right` mirrored on
    the sidebar. The name of the button is in a `tooltip-right`: "Expand
    navigation" on the rail, and "Collapse navigation" on the sidebar.
  - **Remembered.** The browser remembers whether the reader last chose the
    sidebar or the rail, on every page and across visits. The browser
    remembers the choice for a year from the reader's last choice. A page shows
    the reader's choice from the first paint of the page. Until the reader
    chooses, the navigation is the sidebar.
- **The account.** The account is a daisyUI `dropdown`, `dropdown-top`. The
  button of the `dropdown` is a daisyUI `btn`, `btn-ghost`, that holds:
  - Avatar: the reader's [avatar](components.md#avatar).
  - Name: the reader's name, in `font-semibold`.
  - Role: the reader's role, under the name, in `text-xs`, in `secondary-text`.

  The `dropdown` opens a daisyUI `menu`. Each entry of the `menu` is the
  entry's icon, then the entry's label:
  - "Authorizations", with the icon `key`. This entry opens
    [Authorizations](access.md#authorizations).
  - "Sign out", with the icon `arrow-right-start-on-rectangle`.
- **The content.** The content is a panel in `bg-base-100`, with a padding of
  `p-4`, or `p-10` in the expanded window size class. In the expanded window
  size class, the panel has `mt-2` above the panel and a `border-base-300`
  border along the top and the start of the panel. The top start corner of the
  panel has `rounded-ss-4xl`, in the shape that CSS's
  `corner-start-start-shape: squircle` gives the corner. The panel holds, from
  the top:
  1. The top row: in the compact window size class, the button that opens the
     navigation, then the repository's name.
  2. The notices, while there are any notices.
  3. The breadcrumbs, where the screen has any breadcrumbs, with the screen's
     buttons at the right of the breadcrumbs.
  4. The screen, which fills the rest of the content. A screen without
     breadcrumbs has the screen's buttons at the right of the screen's heading
     ([Heading](components.md#heading)).
- **Opening the navigation.** The button that opens the navigation is a daisyUI
  `btn`, `btn-ghost` `btn-square` `drawer-button`, with the icon `bars-3`. The
  button shows only in the compact window size class.
- **The repository's name** at the top of the content is in `text-xl` and
  `font-light`, in `secondary-text`. The row of the name is at least as tall as
  a small button, `min-h-8`.
- **Breadcrumbs.** The breadcrumbs are a daisyUI `breadcrumbs` that shows where
  the screen is in the UI, such as "Benchmarks › Design cuts › Benchmark run"
  on Benchmark run. The last crumb is the page's `h1`. The row of the
  breadcrumbs is at least as tall as a small button, `min-h-8`.
  - **The crumbs.** The first crumb is the screen's area, by the area's name in
    the navigation. Then comes a crumb for each thing in that area that the
    screen belongs to. The last crumb is the screen itself. A screen of one
    thing that belongs to no other thing, such as Run, has no breadcrumbs.
  - **Links.** The first crumb links to the area's screen in the navigation.
    Each other crumb but the last links to the screen of that crumb.
  - **Names.** The last crumb shows the screen's name, such as "Benchmark
    run". On a screen of the navigation that lists things, the last crumb is
    "All" and what the screen lists, such as "All runs", or "All items" on
    Board. On Server, the last crumb is "Status". Each crumb between the first
    and the last shows the name in the heading of the crumb's screen, such as
    "Design cuts".
  - **No such thing.** [No such thing](#no-such-thing) has no crumbs.
- **The screen's buttons.** The screen's buttons are the buttons that each
  screen gives for itself, such as "Cancel" on Benchmark run, in the order that
  the screen gives the buttons.
- **Lost `serve`.** A screen that loses `serve` keeps what the screen last
  showed, and shows "Lost `serve` 5 minutes ago; reconnecting.", with the time
  as a past time ([Times](design_system.md#times)). The screen reconnects on
  its own. The message is a daisyUI `alert`, `alert-warning`, with the icon
  `signal-slash` first.
- **Notices.** Every screen shows each hold on Linewright's work, such as a
  usage limit, while the hold lasts. Every screen also shows each problem that
  no item shows, while the problem lasts. Each hold or problem is a
  [notice](components.md#notice) across the top of the page, in the status of
  the table below. The notice has a link to the screen that tells more. The
  notices are in the order of the table: the holds first, in the rank of the
  holds ([Holds](runs.md#holds)), then the problems.

| Hold or problem                                          | Links to                                    | Shows as ([Status](design_system.md#status)) |
| -------------------------------------------------------- | ------------------------------------------- | -------------------------------------------- |
| a drain under way                                        | [Server](operation.md#server)               | paused                                       |
| a usage limit in force                                   | [Server](operation.md#server)               | paused                                       |
| a setup command with no environment yet, while it builds | [Server](operation.md#server)               | in flight                                    |
| a setup command with no environment yet, otherwise       | [Server](operation.md#server)               | paused                                       |
| a file of the repository's that Linewright cannot use    | [Server](operation.md#server)               | failed                                       |
| a webhook delivery refused since the last one accepted   | [Server](operation.md#server)               | failed                                       |
| a poll that failed since the last that succeeded         | [Server](operation.md#server)               | failed                                       |
| a setup command with a failed latest build               | [Server](operation.md#server)               | failed                                       |

## No such thing

No such thing is the screen that an address opens when nothing is at the
address. Nothing is at an address that names no screen, or that names an item,
run, benchmark, task or benchmark run that does not exist.

- **Text.** "Not found", as the page's `h1`, in `text-xl` and `font-semibold`.

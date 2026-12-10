# Design system

The web UI follows [daisyUI](https://daisyui.com/components/) on
[Tailwind CSS](https://tailwindcss.com/docs), using two custom themes. Its
design tokens are the daisyUI and Tailwind classes.

## Color

- **Light and dark themes.** The web UI uses the light theme by default, or the
  dark theme when the reader prefers dark mode. Each theme starts from daisyUI's
  built-in theme of the same name and replaces the variables listed below.

| Variable | Light | Dark |
| --- | --- | --- |
| `--color-base-100` | `oklch(96% 0.008 68)` | `oklch(0.2046 0.007 257.8)` |
| `--color-base-200` | `oklch(97% 0.008 68)` | `oklch(0.2286 0.007 257.8)` |
| `--color-base-300` | `oklch(98% 0.008 68)` | `oklch(0.2486 0.007 257.8)` |
| `--color-base-content` | `oklch(21% 0.006 285.885)` | `oklch(97.807% 0.029 256.847)` |
| `--color-primary` | `oklch(46% 0.228 260.92)` | `oklch(46% 0.228 260.92)` |
| `--color-primary-content` | `oklch(93% 0.034 272.788)` | `oklch(96% 0.018 272.314)` |
| `--color-secondary` | `oklch(68% 0.163 184.32)` | `oklch(68% 0.163 184.32)` |
| `--color-secondary-content` | `oklch(98% 0.014 180.72)` | `oklch(94% 0.028 342.258)` |
| `--color-accent` | `oklch(0.3627 0.1049 260.92)` | `oklch(0.3627 0.1049 260.92)` |
| `--color-accent-content` | `oklch(0.7318 0.1049 260.92)` | `oklch(0.7318 0.1049 260.92)` |
| `--color-neutral` | `oklch(14% 0.052 265.87)` | `oklch(43% 0.046 261.32)` |
| `--color-neutral-content` | `oklch(92% 0.004 286.32)` | `oklch(92% 0.004 286.32)` |
| `--color-info` | `oklch(83% 0.094 211.43)` | `oklch(29% 0.066 243.157)` |
| `--color-info-content` | `oklch(29% 0.066 243.157)` | `oklch(83% 0.094 211.43)` |
| `--color-success` | `oklch(82% 0.092 163.21)` | `oklch(37% 0.077 168.94)` |
| `--color-success-content` | `oklch(37% 0.077 168.94)` | `oklch(82% 0.092 163.21)` |
| `--color-warning` | `oklch(83% 0.092 76.54)` | `oklch(41% 0.112 45.904)` |
| `--color-warning-content` | `oklch(41% 0.112 45.904)` | `oklch(83% 0.092 76.54)` |
| `--color-error` | `oklch(82% 0.112 24.87)` | `oklch(27% 0.105 12.094)` |
| `--color-error-content` | `oklch(27% 0.105 12.094)` | `oklch(82% 0.112 24.87)` |
| `--radius-selector` | `0.5rem` | `0.5rem` |
| `--radius-field` | `0.25rem` | `0.25rem` |
| `--radius-box` | `0.5rem` | `0.5rem` |
| `--size-selector` | `0.25rem` | `0.25rem` |
| `--size-field` | `0.25rem` | `0.25rem` |
| `--border` | `0.5px` | `0.5px` |
| `--depth` | `1` | `1` |
| `--noise` | `0` | `0` |

## Additional design tokens

Linewright defines additional tokens alongside the daisyUI and Tailwind classes,
and the spec references each one by its ID:

- `secondary-text`: text in `text-base-content/60`.

## Layout

- **Window size classes.** The UI uses two window size classes: `compact` below
  Tailwind's `lg` breakpoint, and `expanded` from `lg` upward.
- **Spacing.** Top-level elements on a screen are `gap-6` apart.
- **Scrolling.** Content wider than the screen scrolls horizontally on its own
  without scrolling the screen itself.
- **Hover and focus.** An element shows the same state and overlays on keyboard
  focus as on pointer hover. Any overlay shown on hover or focus floats above
  the screen in a daisyUI `tooltip` (`tooltip-top` by default, flipping to
  `tooltip-bottom` when there is no room above, unless an element specifies
  another side) until the pointer leaves the element, focus moves away, or the
  reader presses Escape. Truncated text displays in full on hover and focus.

## Icons

- **Icon set.** The UI uses [Heroicons](https://heroicons.com) 2 in its 20 solid
  ("mini") style, except for issue and pull request icons, which come from
  GitHub's [Octicons](https://primer.style/octicons).
- **Item icons.** An issue uses Octicons' `issue-opened`, and a pull request
  uses `git-pull-request`.
- **Alignment.** Inline icons are centered vertically within their line of text.
- **Built-in component icons.** When a daisyUI component renders its own icon,
  such as the arrow of a `select`, it keeps that icon.
- **Sizes.** Icons inside daisyUI components use the sizes from daisyUI's
  component examples:

| Component | Icon size      |
| --------- | -------------- |
| `alert`   | `size-6`       |
| `badge`   | `size-[1em]`   |
| `btn`     | `size-[1.2em]` |
| `input`   | `size-[1em]`   |
| `menu`    | `size-5`       |

## Status

- **Statuses.** Each visual status pairs an icon with a color, as listed below.
  Each area specifies how its states map to these statuses, and each UI element
  specifies whether it displays the status icon, the status color, or both.

| Status    | Icon           | Color             |
| --------- | -------------- | ----------------- |
| done      | `check-circle` | `success`         |
| failed    | `x-circle`     | `error`           |
| waiting   | `hand-raised`  | `warning`         |
| in flight | `arrow-path`   | `info`            |
| paused    | `pause-circle` | `base-content/60` |
| cancelled | `no-symbol`    | `neutral`         |

## Screens

- **Pages.** Every screen other than a [dialog](components.md#dialog) is a page
  at the address specified in its section, and links to that page point to its
  address.
- **Titles.** A page's `<title>` (shown on the browser tab) is the name in the
  screen's heading followed by " · Linewright", such as "Benchmark run 14 ·
  Linewright". For a primary navigation screen, it uses the screen's navigation
  label. For a screen rendered without the shell, it uses the screen's name from
  its area's screen table, such as "Sign in · Linewright".
- **Live updates.** Screens update in place as their content changes, without
  requiring the reader to reopen the screen. Any element the reader has expanded
  or collapsed keeps its open or closed state across live updates until the
  reader opens the screen again.

## Words

- **Declarative copy.** Screens state what is true rather than instructing the
  reader what to do. Procedural guidance belongs in the user guide.
- **Active voice.** Sentences on screen use the active voice and name who or
  what acts, such as "This signs them out and ends their authorizations."
- **Button labels.** Action buttons use a verb label, or "New" when creating a
  record. When the screen does not display the target record, the label includes
  the target noun, such as "Add task" on a screen that shows no tasks.

## Figures

- **Absent figures.** An absent figure, such as a mean with nothing to count,
  displays as "–".

## Times

- **Past times.** Past times are relative, written in words rounded down to
  whole minutes, hours or days (such as "5 minutes ago"), and update live as
  time passes. Times under a minute read "just now". Times past 30 days show the
  date, such as "on Sep 12", adding the year when it differs from the current
  year, such as "on Sep 12, 2025". Hovering over a past time reveals the
  absolute timestamp in the reader's time zone.
- **Future times.** Future times display as absolute timestamps in the reader's
  time zone.
- **Durations.** Durations use narrow units showing at most the two largest
  non-zero units, such as "45s", "1m 43s", "3h 2m" or "1d 5m". Durations under a
  second read "0s". For a run in flight, its duration updates live as time
  passes.
- **Ongoing states.** Where a screen shows how long something else has lasted,
  it displays when that state began as a past time.

## Buttons

- **Icons.** Every button with a verb label displays a leading icon representing
  its action. The buttons below always use the icon listed in the table.

| Button                                    | Icon            |
| ----------------------------------------- | --------------- |
| "Add THING"                               | `plus`          |
| "Edit"                                    | `pencil-square` |
| "Save"                                    | `check`         |
| "Remove"                                  | `trash`         |
| "Cancel" that stops work                  | `stop-circle`   |
| Dialog dismissal button, such as "Cancel" | `x-mark`        |

## Actions

- **Confirmation before destructive actions.** Any action that stops work or
  removes data Linewright cannot restore asks first in a
  [confirmation](components.md#confirmation).
- **Editing.** Every editable record has an "Edit" button that opens an
  [edit dialog](components.md#edit-dialog). If the record has its own screen,
  "Edit" is a [button](components.md#button) placed with the screen's buttons
  ([Shell](shell.md)). Otherwise, "Edit" is a
  [row button](components.md#row-button) at the end of the record's row.
- **Creation feedback.** When a dialog creates a record that is not shown on the
  current screen, the screen displays a
  [success message](components.md#success-message) in the shell's feedback slot
  ([Shell](shell.md)) naming and linking to the created record.
- **Removal feedback.** When the reader removes the record shown on the current
  screen, the parent container's screen opens and displays a
  [success message](components.md#success-message) in the shell's feedback slot
  ([Shell](shell.md)) naming the removed record.

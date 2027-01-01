# Table

![Table](../visuals/table.png)

A data table inside a [card](card.md) with `pt-4`, stacking up to four sections
`gap-4` apart:

- **Top.** A `px-4` row with the `card-title` (leading icon and table name) at
  the start and action buttons (`gap-2` apart) at the end, vertically centered
  and wrapping on overflow. Omitted when the table neither displays its name nor
  has header buttons.
- **Filters.** The table's [filters](filters.md), with `px-4`.
- **Table body.** A daisyUI `table` inside an `overflow-x-auto` wrapper.
- **Pagination.** Shown below the table while it has more than 25 rows.

Slots:

- Icon (optional): `size-5`.
- Name: the table's name, such as "Runs", and whether the top row displays it.
  When hidden visually, screen readers still read it as the card's name.
- Buttons (optional): header [buttons](button.md).
- Filters (optional): table [filters](filters.md).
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
  [row buttons](row-button.md) whose `Name` is the row's name. Only buttons and
  links inside a row respond to clicks.
- **Row detail link.** When a row's record has its own screen, a "View" link
  styled as a [row button](row-button.md) appears at the end of the row with the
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
    its filters ([Filters](filters.md)). Changing any filter resets the table to
    the first page.
  - **Live updates.** As rows are added or removed, the reader stays on the
    current page; if that page no longer exists, the table shows the last page.

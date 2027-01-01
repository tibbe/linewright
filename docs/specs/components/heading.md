# Heading

![Heading](../visuals/heading.png)

A [card](card.md) identifying a single record, such as a run. Its `card-body`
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
- State (optional): a [status badge](status-badge.md) for the record's state.
- Line (optional): supporting text in `secondary-text`.
- Buttons (optional): the screen's [buttons](button.md).

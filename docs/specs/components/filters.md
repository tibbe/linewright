# Filters

![Filters](../visuals/filters.png)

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

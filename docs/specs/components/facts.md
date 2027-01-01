# Facts

![Facts](../visuals/facts.png)

A key-value list rendered as a `grid` of `text-sm` rows, `gap-3` apart. Each row
places its label at the start and its value at the end, separated by at least
`gap-6` (`flex justify-between gap-6`):

- Label: the fact's label in `secondary-text`.
- Value: text or a caller-specified component, such as
  [status text](status-text.md). Each line of a multi-line value sits in its own
  end-aligned box.

# Confirmation

![Confirmation](../visuals/confirmation.png)

A [dialog](dialog.md) asking the reader to confirm an action before it proceeds:

- Question: states the action's target and consequence.
- Dismiss button: the dismissal button's label.
- Confirm button: the confirm button's label, matching the label of the button
  that opened the confirmation.

Inside `modal-action`, the dismissal [button](button.md) comes first, followed
by the confirm [button](button.md) (`btn-error`) using the icon of the button
that opened the confirmation.

Behavior:

- **Outcome.** Confirming performs the action; turning it down leaves everything
  unchanged.

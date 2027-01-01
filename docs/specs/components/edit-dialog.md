# Edit dialog

![Edit dialog](../visuals/edit-dialog.png)

A [form dialog](form-dialog.md) opened by "Edit" to modify an existing record:

- Title: "Edit" followed by the target record kind, such as "Edit task".
- Fields: every editable field of the record, pre-filled with its current value.
- Submit button: "Save", with icon `check`.

Behavior:

- **Missing record.** If the record no longer exists, the dialog shows "No such"
  followed by the record kind and ID, such as "No such task 7", above the
  buttons.

# Form dialog

![Form dialog](../visuals/form-dialog.png)

A [dialog](dialog.md) for creating or editing a record, optionally widened to
`max-w-3xl` on its `modal-box` for multi-column forms. It contains a `fieldset`
with a `fieldset-legend` title, one or more fields, and a `modal-action` bar
with "Cancel" (a dismissal [button](button.md) with icon `x-mark`) followed by
the submit [button](button.md) (`btn-primary`). Each field stacks
(`grid gap-1.5`) its `label`, a full-width daisyUI `input`, `select` or
`textarea` control (unless the caller specifies a narrower width), its
`validator-hint` and any optional-field label:

- Title: the dialog's `fieldset-legend`.
- Fields: the dialog's form controls.
- Submit button: the primary action [button](button.md).

Behavior:

- **Submission.** Clicking the submit button closes the dialog once Linewright
  creates the record or saves the change.
- **Required and optional fields.** A field is required whenever Linewright
  cannot create the record or save the change without it; all other fields are
  optional. Optional fields show "Optional" below the control as a `label`. An
  empty or whitespace-only required field shows the message "Required."
- **Client validation.** Each field uses a daisyUI `validator` with native
  browser checks such as `required` or `pattern`.
- **Refusals.** When Linewright rejects a submission, the dialog stays open and
  preserves what the reader typed or selected. Each rejected field shows the
  reason below it as its `validator-hint` and is marked `aria-invalid`. A
  refusal not tied to a single field shows its reason above the buttons as a
  daisyUI `alert` (`alert-error` with `mt-2`).

# Status badge

![Status badge](../visuals/status-badge.png)

A daisyUI `badge` (`badge-sm`) displaying a state mapped to a visual status,
using the class listed below and showing a leading icon followed by a label:

- Icon: the status icon ([Status](../design_system.md#status)).
- Label: the state's name alone, with no reason or detail.

| Status    | Class                                 |
| --------- | ------------------------------------- |
| done      | `badge-success`                       |
| failed    | `badge-error`                         |
| waiting   | `badge-warning`                       |
| in flight | `badge-info`                          |
| paused    | `badge-outline`, in `base-content/60` |
| cancelled | `badge-neutral`                       |

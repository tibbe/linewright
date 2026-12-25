Close every open issue that has sub-issues when all of its sub-issues are closed. Do not write to GitHub directly—request closures through `outputs` in your result.

{{facts}}

Use `gh` to find open issues with sub-issues. For each one whose sub-issues are all closed, emit `close_issue` with a `body` noting that all sub-issues are closed and listing them.

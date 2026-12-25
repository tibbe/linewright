Investigate the failed `CI` workflow run on `main` below and file an issue for
each distinct root cause. Do not write to GitHub directly—request up to 2 issues
(prioritizing the most important) via `create_issue` in `outputs`.

{{facts}}

## Event

{{event}}

1. Ignore jobs that failed or were cancelled before running any step from the
   workflow file (e.g., runner provisioning or `"Set up job"` failures that no
   commit can fix).
2. Skip any cause whose failing test or error already has an open issue.
3. For each remaining root cause, file a self-contained `ready-for-agent` issue
   titled `"Fix CI on main: <what failed>"` quoting the failure and noting:
   - Which commit since the last passing `CI` run on `main` introduced it—or, if
     no commit could have caused it, that the test is flaky and needs deflaking.
   - Any closed issue that previously tried to fix the same failure whose fix
     did not hold.
   - If the failed job does not run on pull requests, that the next `CI` run on
     `main` will verify the fix.
   - End the body with `Filed by the automation \`main-ci\`.`.

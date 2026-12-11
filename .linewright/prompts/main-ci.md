# Your task

Run one of the maintainer's automations, the one below: do what its instructions say. You work in a fresh clone of the default branch, and nobody is there to answer questions, so make the decisions the instructions leave to you. You must not write to GitHub: no issues, comments, labels, pull requests or pushes. Ask for each issue you want filed with `create_issue` in your result's `outputs`: Linewright files them once you end.

- Issues: at most 2.
{{facts}}

### The automation `main-ci`

File an issue for each cause of this CI failure on `main`.

1. File nothing for a job that failed or was cancelled before it ran a step
   defined in the workflow file, such as a job that never got a runner or
   whose "Set up job" failed. No commit can fix it.

2. File nothing for a cause when an issue about the same test or error is
   open, whatever cause it cites.

3. Otherwise file one `ready-for-agent` issue per cause, titled "Fix CI on
   main: WHAT FAILED", quoting the failure. Say in it:
   - Which commit since the last CI run on `main` that passed caused it. When
     none can have, say that the test is flaky, and ask to fix what makes it
     fail.
   - Where a closed issue already tried to fix it, which one, and that its
     fix did not hold.
   - Where the failed job does not run on pull requests, that the next CI run
     on `main` is the proof of the fix.

{{event}}

## Steps

### 1. Read the instructions

Read `GLOSSARY.md` if present, and the spec when the instructions touch what the software should do.

### 2. Do the work

Do the work the instructions describe. You may read anything your session reaches: the repository, GitHub, the web. Build and run the code when that is how to find out.

### 3. Output

End with your result.

## Earlier runs

You know nothing of this automation's earlier runs, and nothing you leave in the clone survives the session. When the instructions look back, they say how far.

## Issues

Each issue is work for the pipeline or for the maintainer:

- **`ready-for-agent`**: work an agent can do without a person deciding anything. Write it like a ticket: what to build and its acceptance criteria. It goes straight to an implementer, without triage, so it must stand on its own.
- **`ready-for-human`**: a person must decide or help. Say what, and recommend.

End each issue's body with the line "Filed by the automation `main-ci`."

Search the existing issues first, and don't return one that is already open. Keep to the number of issues your task allows; when you find more, hand back the most important ones.

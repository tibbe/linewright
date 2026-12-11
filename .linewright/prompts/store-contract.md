# Your task

Run one of the maintainer's automations, the one below: do what its instructions say. You work in a fresh clone of the default branch, and nobody is there to answer questions, so make the decisions the instructions leave to you. You must not write to GitHub: no issues, comments, labels, pull requests or pushes. Ask for each issue you want filed with `create_issue` in your result's `outputs`: Linewright files them once you end.

- Issues: at most 5.
{{facts}}

### The automation `store-contract`

Check whether the local store and GitHub still agree on the store's contract
tests, and file an issue for each contract they no longer agree on.

1. Run the contract tests against the sandbox repository
   `tibbe/linewright-contract`:

   ```sh
   LINEWRIGHT_CONTRACT_REPO=tibbe/linewright-contract \
     cargo test --locked --test contract
   ```

2. When the tests cannot reach the sandbox repository, file one
   `ready-for-human` issue saying why, and nothing else.

3. Run each test that failed once more on its own, and file nothing for it
   when any of these applies:
   - It passes: it failed on GitHub's side, such as a rate limit.
   - An issue about it is open, whatever cause it cites.

4. Otherwise file one `ready-for-agent` issue per test, titled "Make the
   local store agree with GitHub on CONTRACT", where CONTRACT says what the
   test checks. Quote its failure, and say to find which side changed: when
   GitHub did, change the test to match it, then the stores to pass it;
   otherwise fix the store that fails.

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

End each issue's body with the line "Filed by the automation `store-contract`."

Search the existing issues first, and don't return one that is already open. Keep to the number of issues your task allows; when you find more, hand back the most important ones.

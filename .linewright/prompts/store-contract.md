Run the store contract tests against GitHub and file an issue for each contract
where the local store and GitHub diverge. Do not write to GitHub
directly—request up to 5 issues (prioritizing the most important) via
`create_issue` in `outputs`.

{{facts}}

1. Run the contract suite against the sandbox repository:

   ```sh
   LINEWRIGHT_CONTRACT_REPO=tibbe/linewright-contract \
     cargo test --locked --test contract
   ```

2. If the tests cannot reach `tibbe/linewright-contract`, file a single
   `ready-for-human` issue explaining why and stop.
3. Re-run each failing test individually. Skip it if it passes on retry
   (transient GitHub error or rate limit) or if an open issue already covers
   that test.
4. For each remaining failure, file a self-contained `ready-for-agent` issue
   titled `"Make the local store agree with GitHub on <contract>"` quoting the
   failure and asking to find which side changed (if GitHub changed, update the
   contract test to match and then update both stores; otherwise fix the failing
   store).

End every issue body with `Filed by the automation \`store-contract\`.`.

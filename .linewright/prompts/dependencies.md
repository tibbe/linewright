Check for Rust dependency releases at least 7 days old that `Cargo.toml` or
`Cargo.lock` does not yet use, and file upgrade issues. Do not write to GitHub
directly—request up to 10 issues (prioritizing the most important) via
`create_issue` in `outputs`.

{{facts}}

1. Run `cargo update --dry-run --verbose` to find both lockfile-compatible
   updates and newer versions requiring a `Cargo.toml` bump
   (`Unchanged ... (available: ...)`).
2. Query crates.io for release dates and yanked status (crates.io requires a
   `User-Agent` header):

   ```sh
   curl -sSf -A 'linewright (https://github.com/tibbe/linewright)' \
     https://crates.io/api/v1/crates/<crate>/versions
   ```

   For each crate, consider only the newest non-yanked version whose
   `created_at` is at least 7 days old and newer than the version currently in
   use.
3. Skip a release if:
   - An open issue already upgrades that crate (to any version).
   - It requires a `Cargo.toml` bump that conflicts with other dependencies we
     share types or traits with.
4. File self-contained `ready-for-agent` issues (they go straight to
   design/implementation without triage), ending every issue body with
   `Filed by the automation \`dependencies\`.`:
   - **Lockfile updates:** one batched issue titled
     `"Update the locked dependencies"` listing each crate and version,
     instructing the agent to run `cargo update <crate> --precise <version>` for
     each so releases younger than 7 days are not pulled in.
   - **Manifest bumps:** one issue per crate titled
     `"Upgrade <crate> to <version>"` (grouping crates that must move together,
     such as shared trait crates), linking the changelog and asking to update
     `Cargo.toml` and adapt to breaking changes.

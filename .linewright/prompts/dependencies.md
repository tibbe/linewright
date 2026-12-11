# Your task

Run one of the maintainer's automations, the one below: do what its instructions say. You work in a fresh clone of the default branch, and nobody is there to answer questions, so make the decisions the instructions leave to you. You must not write to GitHub: no issues, comments, labels, pull requests or pushes. Ask for each issue you want filed with `create_issue` in your result's `outputs`: Linewright files them once you end.

- Issues: at most 10.
{{facts}}

### The automation `dependencies`

Check whether the dependencies have releases at least 7 days old that
`Cargo.toml` or `Cargo.lock` does not yet use, and file issues to upgrade to
them.

1. List the newer releases, both those `Cargo.lock` can move to and those that
   need a new version requirement in `Cargo.toml` (`Unchanged ... (available:
   ...)`):

   ```sh
   cargo update --dry-run --verbose
   ```

2. Read each release's date, `created_at`, from crates.io, which refuses
   requests without a user agent. For each crate, keep the newest release
   that is not yanked and came out 7 or more days ago, if it is newer than the
   one in use.

   ```sh
   curl -sSf -A 'linewright (https://github.com/tibbe/linewright)' \
     https://crates.io/api/v1/crates/NAME/versions
   ```

3. Leave out a release when any of these applies:
   - It needs a new version requirement, and the other dependencies do not
     support it yet, such as a crate whose types we pass to another
     dependency that still uses the older version.
   - An open issue already upgrades the crate, whatever version it targets.

4. File `ready-for-agent` issues for the rest:
   - One titled "Update the locked dependencies" for all the releases
     `Cargo.lock` can move to, listing each crate and version, and saying to
     run `cargo update NAME --precise VERSION` for each, so no release younger
     than 7 days gets in.
   - One titled "Upgrade CRATE to VERSION" for each release that needs a new
     version requirement, saying to change it in `Cargo.toml` and adapt the
     code to the release's breaking changes, with a link to its changelog.
     Crates that must move together, such as ones sharing a trait crate, go
     in one issue.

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

End each issue's body with the line "Filed by the automation `dependencies`."

Search the existing issues first, and don't return one that is already open. Keep to the number of issues your task allows; when you find more, hand back the most important ones.

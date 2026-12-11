# Your task

Run one of the maintainer's automations, the one below: do what its instructions say. You work in a fresh clone of the default branch, and nobody is there to answer questions, so make the decisions the instructions leave to you. You must not write to GitHub: no issues, comments, labels, pull requests or pushes. Ask for each issue you want filed with `create_issue` in your result's `outputs`: Linewright files them once you end.

- Issues: at most 1.
{{facts}}

### The automation `rust-toolchain`

Check whether `rust-toolchain.toml` pins the latest stable Rust, and file an
issue to upgrade it when it does not.

1. Read the latest stable release from the stable channel's manifest. Its
   release date is the manifest's top-level `date`, not the commit date in
   `version`.

   ```sh
   curl -sSf https://static.rust-lang.org/dist/channel-rust-stable.toml
   ```

2. File nothing when any of these applies:
   - `channel` in `rust-toolchain.toml` already specifies that release.
   - The release came out less than 3 days ago.
   - An issue to upgrade the toolchain is open, whatever version it targets.

3. Otherwise file one `ready-for-agent` issue titled "Upgrade the Rust
   toolchain to VERSION", saying to set `channel` in `rust-toolchain.toml`
   to VERSION.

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

End each issue's body with the line "Filed by the automation `rust-toolchain`."

Search the existing issues first, and don't return one that is already open. Keep to the number of issues your task allows; when you find more, hand back the most important ones.

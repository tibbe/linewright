Check whether `rust-toolchain.toml` pins the latest stable Rust release, and
file an upgrade issue if not. Do not write to GitHub directly—request the issue
via `create_issue` in `outputs`.

{{facts}}

1. Fetch the stable channel manifest and check the release version and top-level
   `date` (the release date, not the commit date inside `version`):

   ```sh
   curl -sSf https://static.rust-lang.org/dist/channel-rust-stable.toml
   ```

2. Do nothing if `channel` in `rust-toolchain.toml` already matches that
   version, the release is less than 3 days old, or an open issue already
   upgrades the Rust toolchain (to any version).
3. Otherwise file a self-contained `ready-for-agent` issue titled
   `"Upgrade the Rust toolchain to <version>"` asking to update `channel` in
   `rust-toolchain.toml`, ending the body with
   `Filed by the automation \`rust-toolchain\`.`.

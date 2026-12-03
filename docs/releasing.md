# Releasing

A release is a `vX.Y.Z` tag on `main`. Pushing it runs
`.github/workflows/release.yml`, which publishes the release.

1. Review, with a human, what changed in the user-facing documentation and
   `examples/` since the last release: they merge without approval, so this is
   where a human reads them.

   ```sh
   git diff "$(git describe --tags --abbrev=0 origin/main)" origin/main -- \
     README.md docs/user-guide.md docs/running.md docs/how-it-works.md \
     docs/pipeline-syntax.md docs/settings.md examples/
   ```

   Fix what is wrong or unclear in a pull request, and merge it.
2. If `version` in `Cargo.toml` is not the one to release, change it in a pull
   request, with `Cargo.lock` updated by `cargo check`, and merge it.
3. Tag the merge commit and push the tag (only admins can):

   ```sh
   git tag -a v0.2.0 -m v0.2.0 && git push origin v0.2.0
   ```

The workflow refuses a tag that is not `v` followed by the version in
`Cargo.toml`. If it fails, re-run it; if the fix needs a commit, release that
as the next patch version.

## A release that removes stored data

A release keeps what earlier releases stored, but where it changes what a
stored thing is, it removes the records that the change leaves without meaning
(`docs/specs/architecture.md`). Such a release is a major one: it raises the
major version, or the minor version before 1.0. Its release notes say what it
removes, and that the operator drains `serve` before upgrading, so that no run
is in flight.

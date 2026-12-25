Check whether the Dockerfiles pin the latest Claude Code and `gh` CLI versions,
and file an upgrade issue for each outdated pin. Do not write to GitHub
directly—request issues via `create_issue` in `outputs`.

{{facts}}

1. Compare `CLAUDE_CODE_VERSION` in `deploy/Dockerfile` against the highest
   `Version` (stripping the `-1` Debian revision) in the `stable` apt channel
   (which already holds releases back ~1 week):

   ```sh
   curl -sSf https://downloads.claude.ai/claude-code/apt/stable/dists/stable/main/binary-amd64/Packages
   ```

2. Compare `GH_VERSION` in `Dockerfile` against `tag_name` (stripping `v`) and
   `published_at` from:

   ```sh
   curl -sSf https://api.github.com/repos/cli/cli/releases/latest
   ```

3. Skip a tool if its pin is already current, `gh`'s latest release is less than
   3 days old, or an open issue already upgrades that tool (to any version).
4. Otherwise file one self-contained `ready-for-agent` issue titled
   `"Upgrade Claude Code to <version>"` or `"Upgrade gh to <version>"`, ending
   the body with `Filed by the automation \`image-tools\`.`:
   - Ask to update the version pin (and any accompanying checksum) in the
     relevant Dockerfile.
   - Inspect and link the upstream changes between the pinned and target
     versions (`CHANGELOG.md` in `https://github.com/anthropics/claude-code` or
     `gh` release notes), call out anything Linewright may notice (Claude Code:
     flags, `stream-json` output, transcripts, settings/skill loading; `gh`:
     commands used in prompts and skills), and ask to adapt accordingly.

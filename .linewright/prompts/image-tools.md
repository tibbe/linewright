# Your task

Run one of the maintainer's automations, the one below: do what its instructions say. You work in a fresh clone of the default branch, and nobody is there to answer questions, so make the decisions the instructions leave to you. You must not write to GitHub: no issues, comments, labels, pull requests or pushes. Ask for each issue you want filed with `create_issue` in your result's `outputs`: Linewright files them once you end.

- Issues: at most 2.
{{facts}}

### The automation `image-tools`

Check whether the Dockerfiles pin the newest Claude Code and gh, and file an
issue to upgrade each one they do not.

1. Read the pins: `CLAUDE_CODE_VERSION` in `deploy/Dockerfile`, and
   `GH_VERSION` in the `Dockerfile`.

2. Read the newest Claude Code from its `stable` apt channel, the highest
   `Version` in the index, without the Debian revision (`-1`). The channel
   already holds releases back about a week, so take its newest as it is.

   ```sh
   curl -sSf https://downloads.claude.ai/claude-code/apt/stable/dists/stable/main/binary-amd64/Packages
   ```

3. Read the newest gh release, its `tag_name` without the `v` and its
   `published_at`:

   ```sh
   curl -sSf https://api.github.com/repos/cli/cli/releases/latest
   ```

4. File nothing for a tool when any of these applies:
   - Its pin is already set to the newest version.
   - For gh, the release came out less than 3 days ago.
   - An issue to upgrade the tool is open, whatever version it targets.

5. Otherwise file one `ready-for-agent` issue per tool, titled "Upgrade Claude
   Code to VERSION" or "Upgrade gh to VERSION", saying to set its pin (in
   `deploy/Dockerfile` for Claude Code, in the `Dockerfile` for gh) to VERSION,
   along with any checksum pinned with it. Read the
   changes between the pinned version and VERSION, in Claude Code's
   `CHANGELOG.md` (https://github.com/anthropics/claude-code) or gh's release
   notes, and link them. List the ones Linewright could notice, and say to
   adapt to them:
   - For Claude Code: its flags, its stream-json output, its transcripts and
     how it loads settings and skills.
   - For gh: commands the agents' briefs and skills use.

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

End each issue's body with the line "Filed by the automation `image-tools`."

Search the existing issues first, and don't return one that is already open. Keep to the number of issues your task allows; when you find more, hand back the most important ones.

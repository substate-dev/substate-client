# Install the Substate client

Run this in a Git checkout. It installs the latest release in `~/.local/bin`.

```sh
curl -fsSL https://substate.dev/install | sh
```

[Review the installer](install.sh) first. It checks the archive's checksum
and signature. On Linux the signature needs OpenSSL 3, and the installer
warns if that is missing. Add `~/.local/bin` to your `PATH` if needed.

It runs on macOS and Linux. On Windows, try it in WSL, with the checkout in
WSL's own files. Under `/mnt/c` Linux isn't told when a file changes, so
Substate would miss edits.

In a terminal, it asks whether to track the repository you are in. A yes also
starts a session there, on this computer only. Press Enter to install only, and
later run `substate track`, then `substate start`. Then
[sign in from your worktree](https://substate.dev/docs/onboarding#sign-in-from-a-worktree)
if you want other computers or the dashboard.

| To | Do this |
| --- | --- |
| Install the agent skill too | Add `-s -- --skills` after `sh` |
| Sign in straight away | Add `-s -- --login` after `sh` |
| Pin a release | Set `SUBSTATE_VERSION` on `sh` |
| Change the directory | Set `SUBSTATE_INSTALL_DIR` on `sh` |

## Agent skills

The skill tells coding agents when to read, set and watch. Install
it once per user, and again after an upgrade:

```sh
substate skills install
```

It writes `skills/substate-before-coding/SKILL.md` in two places:

- **`~/.agents`,** which most tools read: Antigravity, Codex, Copilot CLI,
  Cursor, Gemini CLI, Goose, Grok Build, OpenClaw, opencode, pi, Windsurf and
  Zed say so in their documentation.
- **`CLAUDE_CONFIG_DIR`, or `~/.claude`,** for Claude Code, if it is there.

For a tool that reads neither, copy the file to its own folder of skills.

It replaces the skill's former name, `substate`. A skill you edited stays in
place and the command reports it. `substate skills uninstall` removes the skill.

Agents often skip a skill nothing points them to. Add this line to
`~/.claude/CLAUDE.md` for Claude Code, `~/.codex/AGENTS.md` for Codex or
`~/.config/opencode/AGENTS.md` for opencode, which reads Claude Code's file if
it has none:

```text
Several agents work at once in my Git repositories, coordinated with Substate. Follow the substate-before-coding skill before you start coding in one.
```

`substate track` offers it once, where these files don't mention Substate.

## Upgrade or roll back

Substate updates itself, unless Homebrew or Nix installed it. An update:

- installs only a newer release that carries our signature
- waits until no `substate run` job is running
- keeps the version before as `substate.previous`
- restarts signed-in daemons, whose listeners reconnect
- leaves a local-only daemon running, since its sessions live in its memory
- brings an installed skill up to date, unless you edited it

The service tells signed-in computers of the newest release at most once a day,
or at once if a fix is urgent. `substate start` also looks on GitHub, at most
once a day, on local-only installs too.

`substate update --auto off` stops this on your computer and `--auto on`
starts it again. `--auto` alone says which it is.

To update by hand, with the same `SUBSTATE_HOME` you installed with:

```sh
substate update
substate daemon restart
```

- The update prints the path to roll back to.
- If a job is running, the release is stored as `substate.next` instead.
- Set `SUBSTATE_INSTALL_DIR` to update a copy in another folder.
- Update a Homebrew or Nix copy with that tool.

Signed-in listeners reconnect to the same sessions. Start local-only sessions
again. If a signed-in daemon crashes, its listener starts it again, once. After
`substate daemon stop` the listener exits and prints the command to listen again.

**Installed before 23 December 2026?** Version numbers restarted at 0.1.0 that
day, so an older client with a higher number, such as 0.8.0, says it is up to
date. The service no longer serves clients that have `substate wait` instead
of `substate watch`. Replace it once:

1. Run `substate daemon stop` and move the `substate` executable aside.
2. Run the installer again.
3. Start your listeners again with `substate watch`.

To roll back:

1. Run `substate update --auto off`, so the release doesn't come back.
2. Run `substate daemon stop`.
3. Put `substate.previous`, or the path the update printed, back as `substate`.

## Manual downloads

Choose a [release archive](https://github.com/substate-dev/substate-client/releases/latest)
for your machine. Check with `uname -sm`.

| Platform | `uname -sm` | Archive suffix |
| --- | --- | --- |
| macOS on Apple Silicon | `Darwin arm64` | `-darwin-arm64.tar.gz` |
| Linux x86-64 | `Linux x86_64` | `-linux-x86_64.tar.gz` |

The archive holds the CLI, its daemon and the Rust sources, under
Apache-2.0. `THIRD-PARTY.txt` lists dependency licences. Keep the
`.tar.gz.sha256` file beside the archive, check it, then install the CLI:

```sh
shasum -a 256 -c substate-client-*.tar.gz.sha256
tar -xzf substate-client-*.tar.gz
install -m 755 substate/bin/substate ~/.local/bin/substate
```

On Linux, use `sha256sum -c` for the first line.

## Remove the client

1. In each worktree, run `substate end`, then
   `substate daemon stop`.
2. [Revoke the device](https://substate.dev/docs/onboarding#disconnect-a-computer)
   on the dashboard. Deleting the executable leaves the computer signed in.
3. Run `substate skills uninstall` if you installed the skill.
4. Delete `~/.local/bin/substate` and any `substate.next` or
   `substate.previous`. Your credentials and checkpoints stay in
   `~/.substate` until you remove them.

## Product analytics

- **The client** reports hosted `login`, `start` and `end`, and whether each
  succeeded, with an ID that names no account, machine or repository. Without
  an account, it reports each day a computer starts a session, at most once and
  with a random ID. The first start says so and sends nothing.
- **The service** counts a new account and the first time it reaches each step
  of setup, under the same ID.

To turn off the client's reports, set `export SUBSTATE_ANALYTICS=0` or
`DO_NOT_TRACK` in the shell that runs Substate or your agent. That doesn't turn
off the service's counts. The [privacy page](https://substate.dev/privacy)
covers the website.

# promptpad

**Enter adds a line. Ctrl+S sends.**

promptpad is a terminal prompt editor for Claude Code, Codex, Gemini CLI and other CLI agents. You write the whole prompt with lists, templates and undo, check exactly what the agent will receive, then send it into the right project. The agent can run right inside promptpad: its replies and tool calls stream in, and you write follow-ups in the same editor. It's a single Rust binary with nothing else to install.

Website: **https://snyype.github.io/promptpad** · [Changelog](https://snyype.github.io/promptpad/changelog.html)

## Install

macOS and Linux:

```sh
curl -fsSL https://snyype.github.io/promptpad/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://snyype.github.io/promptpad/install.ps1 | iex
```

The installer picks the build for your OS and CPU, checks its SHA-256 checksum, installs `promptpad` (plus the short name `pp`) to `~/.promptpad/bin` (set `PP_INSTALL_DIR` to change that) and adds it to your PATH.

From source: `cargo install --git https://github.com/snyype/promptpad`

Update any time with `promptpad update`. It installs the latest release and prints a link to what changed.

## Use

```
promptpad                       open the editor (your last draft comes back)
promptpad notes.md              start from a file
promptpad --agent codex         pick an agent up front
promptpad --project my-app      start in a saved project
promptpad projects [add [folder] [name]]
promptpad agents | templates | where
promptpad update [--check]
promptpad changelog
```

| Key | Does |
|---|---|
| Enter | new line (list items continue automatically) |
| Ctrl+S | review and send |
| Ctrl+B / Ctrl+L / Ctrl+X | bullet / numbered / checkbox on and off |
| Tab / Shift+Tab | nest / un-nest a list item |
| Alt+↑ / Alt+↓ | move a line |
| Ctrl+Z / Ctrl+Y | undo / redo |
| Ctrl+Shift+Backspace | clear everything (undo with Ctrl+Z); also Ctrl+Shift+Delete or Ctrl+N |
| Ctrl+P / Ctrl+T / Ctrl+G / Ctrl+R | projects / templates / agents / history |
| Ctrl+O | settings: agent, mode, access, template, project |
| F1 | all keys |
| Ctrl+Q | quit (the draft is saved) |

Every command also works with the short name `pp`.

### Running agents inside promptpad

In the default mode, **inside promptpad**, the agent runs in the background and promptpad shows its replies as they arrive, with each tool call on one line (`✓ Read src/main.rs`, `$ cargo test`). Follow-ups go in the editor at the bottom: Enter adds a line, Ctrl+S sends, and the conversation continues. Esc stops the agent; Ctrl+T opens the same conversation in the agent's own interface.

What the agent may do is set per send: **read only**, **can edit files** (default) or **full access**. Change it in settings (Ctrl+O), with `a` on the send screen, or with Ctrl+O during a chat. If something gets blocked, raise the access and press Ctrl+S on an empty box to retry.

Claude Code and Codex show tool calls and keep the conversation; other agents with a headless command show their plain output. The other modes, **interactive** (the agent's own interface) and **headless** (one answer, printed), are still there: press `m` on the send screen.

Templates, agents, projects, history and your draft live in `~/.promptpad`. Templates are plain Markdown files: `{{prompt}}` marks where your text goes, and `{{project}}`, `{{cwd}}` and `{{date}}` are filled in for you.

## Benchmarks

Against promptpad's original Node.js version on a Windows 11 laptop (8 GB RAM), median of 30 runs:

| | promptpad (Rust) | Node.js version |
|---|---|---|
| `promptpad --version` | 21.4 ms | 287.7 ms |
| `promptpad agents` | 71.5 ms | 237.9 ms |
| Idle memory, editor open | 6.7 MB | 34.1 MB |
| Size on disk | 1.5 MB | 62.2 MB (Node runtime) |

Reproduce with `bench/bench.ps1`. The raw numbers are in `bench/results-windows.json`.

## Development

```
cargo test
cargo run
```

The website lives in `docs/` and GitHub Pages serves it straight from the `main` branch (Settings → Pages → Deploy from a branch → `main` / `/docs`).

**Releasing:**
1. Bump `version` in `Cargo.toml`.
2. Add a `## [x.y.z] - YYYY-MM-DD` section to `CHANGELOG.md`.
3. Commit, then run `git tag vX.Y.Z && git push origin main vX.Y.Z`.

`.github/workflows/release.yml` builds Windows (x86_64, ARM64), macOS (Intel, Apple silicon) and Linux (x86_64, ARM64, static musl) binaries. It publishes them with checksums to a GitHub Release, and the release notes come from the changelog.

Building on Windows with the `x86_64-pc-windows-gnu` toolchain: `parking_lot_core` is pinned to 0.9.10, because newer versions link through `windows-link`, which on that toolchain needs a full MinGW `dlltool` and assembler. The MSVC toolchain, which the release builds use, doesn't care.

## License

MIT

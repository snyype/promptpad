# promptpad

**Enter adds a line. Ctrl+S sends.**

promptpad is a terminal prompt editor for Claude Code, Codex, Grok, Gemini CLI and other CLI agents. You write the whole prompt with lists, promptlates and undo, check exactly what the agent will receive, then send it into the right project. The agent can run right inside promptpad: its replies and tool calls stream in, and you write follow-ups in the same editor. It's a single Rust binary with nothing else to install.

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

The installer picks the build for your OS and CPU, checks its SHA-256 checksum, installs `promptpad` (plus the short name `pp`) to `~/.promptpad/bin` (set `PP_INSTALL_DIR` to change that) and adds it to your PATH. On Windows it also turns off Windows Terminal's "you are about to paste multiple lines" warning, which otherwise interrupts every paste into promptpad, unless you've already set that option. It backs up the settings file first. Set `PP_NO_TERMINAL_SETUP=1` to skip this.

From source: `cargo install --git https://github.com/snyype/promptpad`

Update any time with `promptpad update`. It installs the latest release and prints a link to what changed.

## Use

```
promptpad                       open the editor (your last draft comes back)
promptpad notes.md              start from a file
promptpad --agent codex         pick an agent up front
promptpad --project my-app      start in a saved project
promptpad projects [add [folder] [name]]
promptpad sessions                pick a past session and prompt
promptpad --resume              reopen a chat you had inside promptpad
promptpad agents | promptlates | where
promptpad update [--check]
promptpad changelog
```

| Key | Does |
|---|---|
| Enter | new line (list items continue automatically) |
| Ctrl+S | review and send |
| Ctrl+B / Ctrl+L / Ctrl+X | bullet / numbered / checkbox on and off |
| Tab / Backspace after the marker | nest / un-nest a list item |
| Shift+Tab | access mode: full access, can edit files, asks first |
| Alt+↑ / Alt+↓ | move a line |
| Ctrl+Z / Ctrl+Y | undo / redo |
| Ctrl+Shift+Backspace | clear everything (undo with Ctrl+Z); also Ctrl+Shift+Delete or Ctrl+N |
| Ctrl+P | projects, with Stacks, Threads and Skills tabs (Tab switches) |
| Ctrl+T / Ctrl+G / Ctrl+R | promptlates / agents / sessions |
| `/` | commands: promptpad's own and the agent's |
| Ctrl+O | settings: agent, mode, access, promptlate, project; Tab shows the agent's MCP servers |
| F1 | all keys |
| Ctrl+Q | quit (the draft is saved) |

Every command also works with the short name `pp`.

### Running agents inside promptpad

In the default mode, **inside promptpad**, the agent runs in the background and promptpad shows its replies as they arrive, with each tool call on one line and an icon for what it does. Ctrl+↑ picks a tool call and Enter opens it, to see the command, the edit as a diff, or what came back. Subagents show under the call that started them, and in a wide window a panel on the right lists the ones running and what each is doing (F2 hides it). Follow-ups go in the editor at the bottom: Enter adds a line, Ctrl+S sends, and the conversation continues. Esc stops the agent; Ctrl+T opens the same conversation in the agent's own interface.

Each project keeps a **task list**. In a chat, F4 (or a click on "2/5 tasks done" in the header) opens it on the right. Add tasks with `a` or `/tasks [ ] Add a login page` (several lines add several). Click a task and "Now let's work on this task: …" goes into the message box, with a note asking Claude to end its reply with `[✓] Add a login page` when it's finished. promptpad ticks the task off when that line arrives. Space ticks one by hand; `e` edits, `d` removes, `c` clears finished ones. Tasks are kept in `~/.promptpad/tasks.json`.

What the agent may do is set per send: **full access** (default), **can edit files**, or **asks first**, where the agent asks you before each edit or command. Shift+Tab switches between them, in the editor and in a chat, and the borders turn red, magenta or cyan to match. Codex and Grok can't stop to ask inside promptpad, so for them "asks first" means they only read. You can also change it in settings (Ctrl+O) or with `a` on the send screen. If something gets blocked, raise the access and press Ctrl+S on an empty box to retry.

When Claude needs your approval for a command or an edit, or a skill asks you to choose, the message box turns into a picker: ↑/↓ and Enter, Space to tick several, or type your own answer. Read only refuses without asking; questions always reach you.

Scroll the conversation with the mouse wheel, PgUp/PgDn, or ↑/↓ and Home/End when the message box is empty. In a chat, hold Shift to select text with the mouse.

Claude Code and Codex show tool calls and keep the conversation; other agents with a headless command show their plain output. The other modes, **interactive** (the agent's own interface) and **headless** (one answer, printed), are still there: press `m` on the send screen.

### Slash commands

Type `/` at the start of an empty prompt for a menu of commands, each marked with who runs it: `✦ promptpad` (`/sessions`, `/resume`, `/subagents`, `/projects`, `/promptlates`, `/settings`, and in a chat `/clear`, `/tasks`, `/access`, `/exit`), `● Claude Code` for Claude's built-in, plugin and custom commands, and `★` for skills. Codex prompts (`~/.codex/prompts`) show as `/prompts:name`, and promptpad fills them in for you. An agent's command is sent as a command, without your promptlate around it. A `/skill` or `/command` in your prompt is highlighted, with a card under it saying "used: /name" and whether it's a skill or a command.

### Promptlates, stacks and sessions

**Promptlates** are promptpad's templates: plain Markdown files where `{{prompt}}` marks where your text goes, and `{{project}}`, `{{stack}}`, `{{cwd}}` and `{{date}}` are filled in for you. Built in: think-first, plan-only, bug-hunt, review, and api, ui and microservice for stacks.

**Stacks** are groups of apps in their own folders that work together, like a web UI, a couple of APIs and some microservices. Make one in Ctrl+P, Stacks tab: name it, add its folders and give each a role (UI, API, microservice). Pick a stack and the agent can work in all of its folders, and every prompt starts by telling it what each app is and how they talk to each other: worked out from the roles, or written by you. Every conversation is kept as a thread under its project or stack. Picking a project or stack in Ctrl+P opens its latest thread, h lists its threads, the Threads tab lists them all, and /threads in a chat switches between them.

**Sessions.** Every prompt you send is saved as a Markdown file in `~/.promptpad/sessions/session-YYYY-MM-DD`, one folder per promptpad run. `promptpad sessions` or Ctrl+R lists them: load any prompt back, or continue a session.

**Resuming a chat.** Closed promptpad in the middle of a chat with an agent? `promptpad --resume` (or `-r`, or `/resume` in the editor) lists your recent chats inside promptpad, newest first. Pick one and the conversation shows again; your next message carries it on, and the agent remembers everything before it. For Claude Code the earlier messages and tool calls are shown; for Codex the agent remembers them but promptpad can't show them. The list is kept in `~/.promptpad/chats.json`.

Promptlates, agents, projects, sessions and your draft live in `~/.promptpad`.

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

# Changelog

All notable changes to promptpad are listed here, newest first. Versions follow [Semantic Versioning](https://semver.org).

## [1.1.0] - 2026-12-20

### Added
- **Agents run inside promptpad.** The new default mode keeps you in promptpad: Claude Code's and Codex's replies stream in, each tool call shows as one line (`✓ Read src/main.rs`, `$ cargo test`), and you write follow-ups in the same editor, where Enter still only adds a line. Follow-ups continue the same conversation.
- Choose what an agent running inside promptpad may do: **read only**, **can edit files** or **full access**. When something is blocked, promptpad says so; raise the access with Ctrl+O and press Ctrl+S on an empty box to retry.
- During a chat, Esc stops the agent, PgUp/PgDn scroll, and Ctrl+T opens the same conversation in the agent's own interface.
- **Settings screen** (Ctrl+O): agent, mode, access, template and project in one place, saved as you change them.
- **`promptpad` command.** promptpad now installs as `promptpad` as well as the short name `pp`, and `promptpad update` keeps both up to date. Existing installs get the new name the first time 1.1 opens.

### Changed
- promptpad calls itself promptpad everywhere: screens, help, messages and the website.
- If you were using interactive mode in 1.0, 1.1 switches you to the new inside-promptpad mode once. Interactive and headless are still available with `m` on the send screen or in settings.
- Help (F1) is no longer also on Ctrl+O, which now opens settings.

### Fixed
- `promptpad update` no longer fails with a 403 error on networks that have used up GitHub's API limit.

## [1.0.0] - 2026-12-20

The first public release.

### Writing
- Enter adds a new line and never sends. Ctrl+S (or Alt+Enter) opens a review screen; Enter there launches the agent.
- Bullet, numbered and checkbox lists continue on Enter. Enter on an empty item ends the list, Tab and Shift+Tab nest items, and Backspace after a marker removes it.
- Ctrl+B, Ctrl+L and Ctrl+X toggle a bullet, a number or a checkbox on the current line.
- Ctrl+Shift+Backspace clears everything (also Ctrl+Shift+Delete or Ctrl+N). Ctrl+Z brings it back.
- Pasted text goes in exactly as pasted: its line breaks never continue lists or trigger anything.
- The draft is saved as you type and restored the next time you run `pp`.

### Sending
- The review screen shows the exact text the agent receives, the agent, the template and the project folder. Switch agent with ←/→, template with `t`, project with `p` and mode with `m`.
- Interactive mode opens the agent in your terminal with the prompt; headless mode runs it once (`claude -p`, `codex exec`, `gemini -p`) and prints the answer.
- Every send is saved to history (Ctrl+R), where you can load it back into the editor.

### Templates
- Starts with `think-first`, `plan-only`, `bug-hunt` and `review`, which ask the agent to think first, use the right skills and tools, and check its work.
- Create, edit, copy, delete or insert templates from Ctrl+T, or save the current prompt as a template.
- Templates are Markdown files in `~/.promptpad/templates`. `{{prompt}}`, `{{project}}`, `{{cwd}}` and `{{date}}` are filled in when you send.

### Agents
- Add Claude Code (subscription or API key), OpenAI Codex, Gemini CLI or any custom command from Ctrl+G.
- Give an agent its own login to keep several Claude or Codex accounts side by side.
- Install and log in to agents from the same screen.

### Projects
- Save folders as projects with a built-in folder browser (Ctrl+P). Agents start inside the selected project.
- pp starts in the project that contains the folder you run it from.

### Installing and updating
- One-line installers for Windows, macOS and Linux that verify the download's SHA-256 checksum and install to `~/.promptpad/bin`.
- `pp update` installs the latest release for your system and links to its changelog. `pp update --check` only checks.

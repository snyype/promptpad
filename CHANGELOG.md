# Changelog

All notable changes to promptpad are listed here, newest first. Versions follow [Semantic Versioning](https://semver.org).

## [2.0.0] - 2026-12-22

### Changed
- Shift+Tab now switches what the agent may do, in the editor and in a chat: full access, can edit files, or asks first. It used to un-nest a list item; Backspace right after the list marker still does that.
- "Read only" is now "asks first": Claude asks you before each edit or command instead of having them refused. Codex and Grok can't stop to ask inside promptpad, so for them it still means they only read. Your saved choice carries over.
- The editor and chat borders show the access mode: red for full access, magenta for can edit files, cyan for asks first. The mode is also named at the bottom left.

### Added
- Grok support. promptpad finds the Grok CLI in ~/.grok/bin even when it isn't on PATH, adds it to your agents once, and runs it inside promptpad with its replies, tool calls and file diffs, follow-ups in the same conversation, and the three access modes. Grok's skills show up as slash commands.
- /mcp, and an MCP servers tab in Settings (Tab switches to it): the current agent's MCP servers and whether they connect, as the agent itself reports them. r checks again.
- The editor header is clickable: click the agent to open Agents, the promptlate to open Promptlates, and the project or stack to open Projects.
- The header shows how many threads the project, stack or folder you're in has, before the task count. Click it to see those threads and reopen one.
- In the editor you can click to move the cursor, drag to copy text, and scroll with the mouse wheel.

### Fixed
- Codex's slash commands now show up in the editor and chat. promptpad lists the skills from your Codex plugins (such as /visualize), from ~/.codex/skills and from the project's .codex/skills and .agents/skills, alongside your ~/.codex/prompts. Picking a skill asks Codex to use it.
- /review with Codex runs Codex's own code review of your uncommitted changes. Add what to check after it (/review the login code) for a custom review. /init asks Codex to write an AGENTS.md for the repository.

## [1.10.2] - 2026-12-22

### Fixed
- In cmd and PowerShell windows the task count no longer runs into its check box ("☑0 tasks"). The header now reads "0 tasks" or "1/3 tasks done", and shows a check only once every task is done ("✓ 3/3 tasks done"). Task lists in the F4 panel and in replies use ✓ for done and ○ for to do, which every console draws one cell wide.

### Changed
- The Windows installer turns off Windows Terminal's "you are about to paste multiple lines" warning, so pasting into promptpad doesn't stop to ask. A paste in promptpad is only text and never sends anything. The installer leaves the option alone if you've already set it, keeps a backup of the settings file, and skips this when `PP_NO_TERMINAL_SETUP=1` is set. The change applies to every Windows Terminal tab; turn the warning back on in Terminal Settings > Interaction.

## [1.10.1] - 2026-12-21

### Fixed
- Diffs Claude writes in a reply (a ```diff or ```patch code block) now show removed lines on a red band and added lines on a green band, like file changes, instead of as plain text.

## [1.10.0] - 2026-12-21

### Added
- A usage bar shows how much of your Claude plan's 5-hour and weekly limits you've used, with when each resets. It sits at the bottom of the editor and in the chat footer, updates with every Claude reply, and can be turned off in Settings (Ctrl+O).
- Settings has an "Each start" choice. By default every promptpad start begins with no promptlate and full access; pick "keep last choices" to start where you left off.
- Every conversation inside promptpad is now kept as a thread, filed under the project, stack or folder it ran in. Picking a project or stack in Ctrl+P opens its latest thread (u picks it for a new prompt instead), h lists its threads with their last messages, and a new Threads tab lists every thread with its title, when it was last updated and the project or stack it belongs to. In a chat, /threads switches to another thread of the same project or stack, or starts a new one. In the editor, /threads lists the threads of the project or stack you're in. promptpad keeps its own copy of each conversation, so you can read it again even with agents that don't remember past chats. The Projects and Stacks tabs show how many threads each has.

### Changed
- Stacks now hold several folders. A stack is a group of apps that work together, such as a UI, APIs and microservices, each in its own folder with a role. Picking one lets the agent work in all of the folders, and every prompt starts by telling the agent what each app is and how they connect (web calls the API, the APIs call each other, and so on). You can write the connections yourself with c. Your existing stacks are moved over: each project's stacks become one stack with those folders.
- Edits in a chat show as a real diff: removed lines on a red band, added lines on a green band, and 3 unchanged lines in gray above and below each change; the rest of an unchanged stretch is folded. Every added or removed line shows. File changes now start open and stand on their own line, so you see the diff without clicking; other tool calls (shell commands, searches, reads) stay collapsed and grouped.
- The / command list in the editor opens at the bottom, above the key hints, instead of over your text. promptpad's own commands, like /sessions, /threads or /tasks [ ] text, run when you press Enter, even with the list closed. They never go to the agent, and Ctrl+S isn't needed.
- New installs start with no promptlate and full access.
- promptpad starts with no stack each time, and the Stacks tab has a "No stack" row to go back to none.

## [1.9.3] - 2026-12-21

### Fixed
- Copying a code block from a reply with the mouse gives back just the code. The `┌ sql` and `└` lines and the `│ ` down the left side are left out, and a long line that was wrapped on screen comes back as one line, so a query or command pastes and runs as it was written. Copied reply text also loses the two-space indent, and a drag over the transcript no longer picks up the panel beside it.

### Changed
- Your messages stand out in a chat: each sits on a shaded band across the transcript, with the `›` in bold cyan, so it is easy to find what you asked among the replies. Copying one leaves out the `›`.

## [1.9.2] - 2026-12-21

### Fixed
- `/tasks` works in a chat again. 1.9.0 registered it as a main-editor command, so in a chat `/tasks [ ] Add a login page` was sent to Claude as a message instead of adding a task, and `/tasks` was missing from the chat's `/` menu. In the main editor it was listed but did nothing; it is now only offered in a chat, where the task list lives.

### Changed
- The task count is always in the header, on the right: "☑ 0 tasks" before the first task, then "☑ 2/5 tasks done". In a chat it can be clicked to open the task list, so the list is easy to find before it has anything in it. In a narrow window the count is the first thing left out, so the rest of the header stays.

## [1.9.1] - 2026-12-21

### Fixed
- `pp update` works again on 64-bit Linux. The 1.9.0 release was published without its x86_64 Linux build, so updating there stopped with "download failed: curl: (22) … error: 404". 1.9.1 includes that build again.

## [1.9.0] - 2026-12-21

### Added
- **Tasks for each project.** Every project (or folder) keeps its own task list. In a chat, press F4 or click "☑ 2/5 tasks done" in the header to open it on the right, beside the conversation. Add tasks with `a` in the panel or with `/tasks [ ] Add a login page` in the message box; several lines add several tasks.
- **Click a task to work on it.** "Now let's work on this task: …" goes into the message box, with a note asking Claude to end its reply with `[✓] Add a login page` when the task is finished. When that line arrives, promptpad ticks the task off and the count in the header goes up. You can also tick a task yourself with Space or by clicking its box. `e` edits a task, `d` removes it, and `c` clears the finished ones.
- The main screen shows the selected project's task count in the header.
- Task lists in replies (`- [x] done`, `[ ] to do`) show as ☑ and ☐.

## [1.8.0] - 2026-12-21

### Added
- **Watch a background shell.** Click a shell Claude runs in the background, click "1 shell running (click)" in the header, or press F3. Its output fills the screen and updates as it is written. Scroll with the wheel or PgUp, press End to follow again, use ←/→ to switch between shells, and press Esc to go back to the chat.
- promptpad keeps the raw output of the latest chat run, with the time of each line, in `~/.promptpad/last-run.log`. If a chat ever seems stuck, that file shows what Claude was doing.

### Changed
- **Claude picks up messages you send while it works.** Ctrl+S while Claude is busy now hands the message straight to Claude instead of holding it until the run ends. Claude reads it at its next chance, even partway through its reply, or while it waits on a background shell or subagent. The message shows as "sent, Claude reads it next", then moves into the conversation at the point Claude read it. If Claude can't take it right then, it is sent as soon as the run ends, as before.

## [1.7.0] - 2026-12-21

### Added
- **promptpad keeps itself up to date.** Each time you open it, promptpad checks for a new release in the background without slowing anything down. If there is one, it downloads it, checks it and installs it, and the header shows "↑ updated to x.y.z · restart promptpad to apply". The new version runs the next time you start promptpad. If promptpad was built from source with cargo, or the update can't be installed, the header says "promptpad x.y.z is out · run pp update" instead. Set `PP_NO_AUTO_UPDATE=1` to turn the check off.
- **Queue messages while Claude works.** Write a follow-up and press Ctrl+S while Claude is still busy. It shows at the bottom of the chat as queued and is sent as soon as Claude finishes. Several queued messages go together as one. Pressing Esc to stop Claude puts your queued messages back in the message box instead of sending them.
- **Select text in the chat to copy it.** Drag with the mouse to highlight text, and it is copied to your clipboard when you let go. A click without dragging still opens and closes tool calls. Copying goes through the terminal and through `wl-copy`, `xclip`, `xsel`, `pbcopy` or `clip`, whichever your system has. Shift+drag still uses your terminal's own selection.
- **Replies read like formatted text.** `**bold**` shows as bold, and `inline code` sits on a dark chip without its backticks. Lists get bullets, with long items wrapping under their text. Headings, `> quotes`, `---` rules and code blocks (with their language) are drawn too. A lone backtick, as in a half-written `` `GET /api ``, stays as you'd expect instead of turning the rest of the line into code.

### Fixed
- On Windows, `pp update` no longer leaves a broken binary if it is interrupted halfway through.

## [1.6.0] - 2026-12-21

### Added
- **Click a tool call to open or close it.** Clicking works on single calls, on groups and on the calls inside an open group. Shift+drag still selects text.

### Changed
- Tool calls in a row now fold into one line, such as "▸ 5 tool calls  ❯ 2 commands · ≡ 1 read · ✎ 1 edit", instead of one line per command. It shows how long they took, or how many are running, failed or blocked. While Claude works, the call running now shows under it. Open the group with a click, or with Ctrl+↑ and Enter, to see each call.
- Skills Claude uses on its own (★ Skill name) always stay on their own line, so you can see them without opening a group.

## [1.5.0] - 2026-12-21

### Added
- Tables in replies are now drawn as real tables inside promptpad, with box lines, a bold header row and columns lined up, instead of raw `| a | b |` text. Right and centered columns follow the table's `:--`/`--:` markers, `**bold**` and `` `code` `` in cells are styled, and a table wider than the window wraps its cells to fit.

## [1.4.2] - 2026-12-21

### Added
- Shell commands Claude runs in the background now show in the chat header as "1 shell running" until they finish. Once Claude's reply is done, the status says what it's still waiting on, such as "waiting on 1 shell".

### Fixed
- "Tool permission request failed: AbortError: Stream closed" no longer appears when a background subagent or shell asks for approval after Claude's reply has finished.

## [1.4.1] - 2026-12-21

### Fixed
- `/clear` in a chat now clears the screen too, not only the agent's memory. The old conversation is still in `promptpad --resume`.
- With full access, Claude no longer stops to ask permission for commands or file writes. promptpad starts it with `--dangerously-skip-permissions`, in chats and in launches to the terminal. Questions from Claude or a skill still show up for you to answer.

## [1.4.0] - 2026-12-21

### Added
- **`promptpad --resume`** (also `-r`, or `/resume` inside promptpad) reopens a chat you had inside promptpad, even after closing it. Pick one from your recent chats, newest first: the earlier conversation is shown, and your next message continues it. Nothing is sent until you write.

### Fixed
- Resizing the window no longer leaves badly wrapped or garbled text: rows are cut to the new width instead of wrapping, the screen is cleared and redrawn once the resize settles, and emoji and CJK characters are measured at their real width.

## [1.3.0] - 2026-12-21

### Added
- **Approvals inside promptpad.** When Claude needs permission for a command or an edit, the message box turns into a picker instead of the request being refused: **Yes**, **Yes, and don't ask again** for commands like it (when Claude suggests a rule), or **No**, with a note telling Claude what to do instead.
- **Questions from skills.** When a skill or Claude asks you to choose (AskUserQuestion), pick with ↑/↓ and Enter, tick several with Space when allowed, move between questions with ←/→, or type your own answer under "Other". Your answers show in the chat.
- **Skills and commands stand out in your prompt.** A `/skill` or `/command` you type is highlighted, and a card under the prompt (and under your message in the chat) says "used: /name" with a **skill** or **command** badge.
- **Scroll the whole conversation.** The mouse wheel scrolls the chat, ↑/↓ scroll when the message box is empty, and Home/End (or Ctrl+Home/End at any time) jump to the top or bottom. Hold Shift to select text with the mouse in a chat.

### Changed
- With "can edit files" access, commands that need approval now ask you instead of being blocked. Read only still refuses on its own; questions always reach you.
- The slash menu and `/subagents` show Claude Code's own descriptions, and Claude's command list loads in about half a second without using the model.

## [1.2.0] - 2026-12-21

### Added
- **Stacks.** Split a project into the parts that live in their own folders, like an API, a UI and a service. Add them in the new Stacks tab of Ctrl+P, and give each one a promptlate. Picking a stack starts the agent in its folder and switches to its promptlate, and `p` on the send screen steps through projects and stacks.
- **Skills tab** in Ctrl+P: every `SKILL.md`, `skills.md` or `SKILLS.md` in the project. Enter adds a line asking the agent to use it.
- **Sessions.** Every prompt you send, chat follow-ups included, is saved as a Markdown file in `~/.promptpad/sessions/session-YYYY-MM-DD` (one folder per promptpad run). `promptpad sessions` or Ctrl+R lists them: load any prompt back into the editor, or continue a session. Prompts from before 1.2 are under "Older history".
- **Slash commands.** Type `/` at the start of an empty prompt for a menu, each command marked with who runs it: `✦ promptpad` (`/sessions`, `/subagents`, `/projects`, `/promptlates`, `/settings`, and in a chat `/clear`, `/access`, `/exit`), `● Claude Code` for Claude's built-in, plugin and custom commands, and `★` for skills. Codex prompts show as `/prompts:name` and promptpad fills them in. An agent's command is sent without your promptlate around it.
- **`/subagents`** lists the subagents the agent can use and adds a line asking for one.
- **Tool calls you can open.** Each tool call is one line with an icon for what it does. Ctrl+↑ picks one and Enter opens it, showing the full command, the edit as a diff, or what came back.
- **Subagents panel.** In a wide window, a panel on the right lists the subagents that are running, what each is doing and for how long, without covering the message box. F2 hides it. A subagent's own tool calls show under the call that started it.
- New promptlates `api`, `ui` and `microservice`, and a `{{stack}}` variable.

### Changed
- Templates are now called **promptlates** everywhere. Your `~/.promptpad/templates` folder moves to `~/.promptpad/promptlates` the first time 1.2 opens, and `promptpad templates` and `--template` still work.
- Ctrl+R opens sessions instead of the history list.

### Fixed
- A subagent started in the background no longer shows as finished while it is still working, and nothing is left showing as running after the agent ends.
- "done" no longer appears twice after a turn that started background subagents.
- On macOS and Linux, stopping an agent with Esc now also stops the commands it started.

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

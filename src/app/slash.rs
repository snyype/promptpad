//! Slash commands. Typing "/" at the start of an empty box opens a menu with
//! promptpad's own commands and the agent's: Claude Code's custom commands
//! (.claude/commands) and skills (.claude/skills), from the project and from
//! the user's Claude folder.

use super::*;
use crate::session::{self, Flavor};
use std::fs;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Src {
    /// promptpad runs it itself.
    Ours,
    /// The agent runs it (Claude Code expands its own commands and skills).
    Agent(String),
    Skill(String),
    /// A prompt file promptpad fills in and sends, for agents that don't
    /// expand commands when run in the background (Codex prompts).
    Expand(String, PathBuf),
    /// A Codex skill and its SKILL.md: sent as a request to use it, since Codex in
    /// the background has no slash commands.
    FileSkill(String, PathBuf),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cmd {
    pub name: String,
    pub desc: String,
    pub src: Src,
}

impl Cmd {
    pub fn ours(&self) -> bool { self.src == Src::Ours }
    /// The icon and the name of whoever runs the command.
    fn badge(&self) -> String {
        match &self.src {
            Src::Ours => cyan("✦ promptpad"),
            Src::Agent(a) | Src::Expand(a, _) => yellow(&format!("● {a}")),
            Src::Skill(a) | Src::FileSkill(a, _) => green(&format!("★ {a} skill")),
        }
    }
}

/// promptpad's commands in the main editor.
pub(super) const MAIN: &[(&str, &str)] = &[
    ("sessions", "past sessions and their prompts"),
    ("threads", "this project's or stack's threads; pick one to reopen"),
    ("mcp", "the agent's MCP servers and whether they connect"),
    ("resume", "reopen any chat you had inside promptpad"),
    ("subagents", "pick a subagent for the agent to use"),
    ("projects", "projects, stacks, threads and skills"),
    ("promptlates", "pick, write or edit promptlates"),
    ("agents", "set up and log in to agents"),
    ("settings", "agent, mode, access, promptlate"),
    ("help", "every key and feature"),
    ("quit", "leave promptpad (your draft is kept)"),
];

/// promptpad's commands during a chat.
pub(super) const CHAT: &[(&str, &str)] = &[
    ("clear", "clear the screen and start a fresh conversation"),
    ("threads", "switch to another thread here, or start a new one"),
    ("mcp", "the agent's MCP servers and whether they connect"),
    ("tasks", "this project's tasks (F4); /tasks [ ] Add a login page adds one"),
    ("subagents", "pick a subagent for the agent to use"),
    ("access", "what the agent may do: ask, edits or full (Shift+Tab)"),
    ("help", "list these commands"),
    ("exit", "back to the editor"),
];

pub(super) fn ours(list: &[(&str, &str)]) -> Vec<Cmd> {
    list.iter().map(|(n, d)| Cmd { name: n.to_string(), desc: d.to_string(), src: Src::Ours }).collect()
}

/// The agent's own slash commands, for agents that have them.
pub(super) fn agent_commands(agent: &Agent, dir: &Path) -> Vec<Cmd> {
    let label = agent.label.clone();
    let mut out = vec![];
    match session::flavor(agent) {
        Flavor::Claude => {
            // The project comes first, so its commands win over the user's.
            for root in [dir.join(".claude"), claude_home(agent)] {
                commands_in(&root.join("commands"), "", &mut out, 0, &|_| Src::Agent(label.clone()));
                skills_in(&root.join("skills"), &mut out, &label);
            }
            // Then everything else Claude says it takes: built-in, plugin and skill commands.
            if let Some(cat) = cached(agent, dir).map(|c| c.1) {
                for name in &cat.commands {
                    if name.starts_with("__") || HIDDEN.contains(&name.as_str()) || cat.terminal.contains(name) { continue; }
                    if out.iter().any(|c| c.name.eq_ignore_ascii_case(name)) { continue; }
                    let src = if cat.skills.contains(name) { Src::Skill(label.clone()) } else { Src::Agent(label.clone()) };
                    let theirs = cat.descs.get(name).or_else(|| name.split_once(':').and_then(|(_, n)| cat.descs.get(n))).filter(|d| !d.is_empty());
                    let desc = theirs.cloned().unwrap_or_else(|| describe(name, cat.skills.contains(name)));
                    out.push(Cmd { name: name.clone(), desc, src });
                }
            }
        }
        Flavor::Codex => {
            // Codex calls these /prompts:name in its own interface.
            let home = match &agent.profile {
                Some(p) => agents::profile_dir(p),
                None => std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| store::home_dir().join(".codex")),
            };
            commands_in(&home.join("prompts"), "prompts:", &mut out, 2, &|p| Src::Expand(label.clone(), p.to_path_buf()));
            // Codex's own commands that work outside its interface.
            out.push(Cmd { name: "review".into(), desc: "Codex reviews your uncommitted changes; /review <what to check> gives it your own instructions".into(), src: Src::Agent(label.clone()) });
            out.push(Cmd { name: "init".into(), desc: "Codex writes an AGENTS.md guide for this repository".into(), src: Src::Agent(label.clone()) });
            // Skills: the project's first, then yours, then those from plugins.
            let mut roots = vec![dir.join(".codex").join("skills"), dir.join(".agents").join("skills"), home.join("skills"), store::home_dir().join(".agents").join("skills")];
            roots.extend(codex_plugin_skill_dirs(&home));
            for r in roots { file_skills_in(&r, &mut out, &label); }
        }
        Flavor::Grok => {
            let home = store::home_dir().join(".grok");
            for r in [dir.join(".grok").join("skills"), dir.join(".agents").join("skills"), home.join("skills"), home.join("managed-skills"), home.join("bundled").join("skills"), store::home_dir().join(".agents").join("skills")] {
                file_skills_in(&r, &mut out, &label);
            }
        }
        Flavor::Plain => {}
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| seen.insert(c.name.to_lowercase()));
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// commands/review.md is /review; commands/team/check.md is /team:check.
fn commands_in(d: &Path, prefix: &str, out: &mut Vec<Cmd>, depth: usize, src: &dyn Fn(&Path) -> Src) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if p.is_dir() {
            if depth < 2 { commands_in(&p, &format!("{prefix}{stem}:"), out, depth + 1, src); }
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")) {
            let text = fs::read_to_string(&p).unwrap_or_default();
            let (_, desc) = skills::parse(&text, &p);
            out.push(Cmd { name: format!("{prefix}{stem}"), desc, src: src(&p) });
        }
    }
}

/// The skills folders of Codex's installed plugins: plugins/cache/<source>/<plugin>/<version>/skills,
/// newest version only.
fn codex_plugin_skill_dirs(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(sources) = fs::read_dir(home.join("plugins").join("cache")) else { return out };
    for src in sources.flatten() {
        let Ok(plugins) = fs::read_dir(src.path()) else { continue };
        for p in plugins.flatten() {
            let Ok(versions) = fs::read_dir(p.path()) else { continue };
            let mut vs: Vec<PathBuf> = versions.flatten().map(|v| v.path()).filter(|v| v.join("skills").is_dir()).collect();
            vs.sort_by_key(|v| version_key(&v.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
            if let Some(v) = vs.pop() { out.push(v.join("skills")); }
        }
    }
    out
}

/// "1.10.2-beta" sorts after "1.9.0": numbers compared as numbers.
fn version_key(v: &str) -> Vec<u64> { v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap_or(0)).collect() }

fn file_skills_in(d: &Path, out: &mut Vec<Cmd>, agent: &str) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let file = e.path().join("SKILL.md");
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let (name, desc) = skills::parse(&text, &file);
        out.push(Cmd { name, desc, src: Src::FileSkill(agent.into(), file) });
    }
}

fn skills_in(d: &Path, out: &mut Vec<Cmd>, agent: &str) {
    let Ok(rd) = fs::read_dir(d) else { return };
    for e in rd.flatten() {
        let file = e.path().join("SKILL.md");
        let Ok(text) = fs::read_to_string(&file) else { continue };
        let (name, desc) = skills::parse(&text, &file);
        out.push(Cmd { name, desc, src: Src::Skill(agent.into()) });
    }
}

/// The command word being typed, when the box holds only "/word".
pub(super) fn typed(ed: &Editor) -> Option<String> {
    if ed.lines.len() != 1 { return None; }
    let l: String = ed.lines[0].iter().collect();
    let w = l.strip_prefix('/')?;
    if w.contains(char::is_whitespace) || w.contains('/') { return None; }
    Some(w.to_lowercase())
}

/// Commands that start with what was typed, then ones that contain it.
pub(super) fn matching<'a>(all: &'a [Cmd], q: &str) -> Vec<&'a Cmd> {
    let mut v: Vec<&Cmd> = all.iter().filter(|c| c.name.to_lowercase().starts_with(q)).collect();
    v.extend(all.iter().filter(|c| !c.name.to_lowercase().starts_with(q) && c.name.to_lowercase().contains(q)));
    v
}

/// "/name args" split into the command and the rest.
pub(super) fn split(text: &str) -> Option<(String, String)> {
    let t = text.trim();
    let rest = t.strip_prefix('/')?;
    let (name, args) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    if name.is_empty() || name.contains('/') { return None; }
    Some((name.to_lowercase(), args.trim().to_string()))
}

/// The text as one of promptpad's own commands from `list`, with its args.
pub(super) fn own(list: &[(&str, &str)], text: &str) -> Option<(String, String)> {
    split(text).filter(|(n, _)| list.iter().any(|(x, _)| x == n))
}

const SHOW: usize = 7;

/// The menu's state for one box.
#[derive(Default)]
pub(super) struct Menu {
    pub sel: usize,
    dismissed: Option<String>,
    cmds: Vec<Cmd>,
    loaded_for: String,
}

pub(super) enum Pick { None, Run(Cmd), Insert }

impl Menu {
    /// Reload the agent's commands when the menu opens for a new agent or folder.
    pub fn load(&mut self, key: String, f: impl FnOnce() -> Vec<Cmd>) {
        if self.loaded_for != key {
            self.cmds = f();
            self.loaded_for = key;
            // So the editor can make /names stand out as they are typed.
            crate::style::set_commands(self.cmds.iter().filter(|c| !c.ours()).map(|c| c.name.clone()).collect());
        }
    }
    pub fn cmds(&self) -> &[Cmd] { &self.cmds }
    /// Forget the agent's commands, so the next "/" reads them again.
    pub fn refresh(&mut self) { self.loaded_for.clear(); }

    fn shown<'a>(&'a self, ed: &Editor) -> Option<Vec<&'a Cmd>> {
        let q = typed(ed)?;
        if self.dismissed.as_deref() == Some(q.as_str()) { return None; }
        let m = matching(&self.cmds, &q);
        (!m.is_empty()).then_some(m)
    }

    /// Handle a key while the menu is open. Returns None when the key isn't the menu's.
    pub fn key(&mut self, ed: &mut Editor, k: &Key) -> Option<Pick> {
        let m: Vec<Cmd> = self.shown(ed)?.into_iter().cloned().collect();
        let n = m.len();
        self.sel = self.sel.min(n - 1);
        match k.k {
            K::Up if !k.ctrl && !k.alt => { self.sel = (self.sel + n - 1) % n; Some(Pick::None) }
            K::Down if !k.ctrl && !k.alt => { self.sel = (self.sel + 1) % n; Some(Pick::None) }
            K::Esc => { self.dismissed = typed(ed); Some(Pick::None) }
            K::Enter | K::Tab if !k.ctrl && !k.alt => {
                let c = m[self.sel].clone();
                self.sel = 0;
                if c.ours() && k.k == K::Enter {
                    ed.set_text("");
                    Some(Pick::Run(c))
                } else {
                    ed.set_text(&format!("/{} ", c.name));
                    ed.end();
                    Some(Pick::Insert)
                }
            }
            _ => { self.sel = 0; None }
        }
    }

    /// The menu rows, or nothing when it's closed.
    pub fn rows(&self, ed: &Editor, w: usize) -> Vec<String> {
        let Some(m) = self.shown(ed) else { return vec![] };
        let sel = self.sel.min(m.len() - 1);
        let start = sel.saturating_sub(SHOW - 1);
        let name_w = m.iter().map(|c| c.name.chars().count()).max().unwrap_or(4).min(28) + 2;
        let badge_w = m.iter().map(|c| vlen(&c.badge())).max().unwrap_or(0).min(24) + 1;
        let mut out = vec![gray(&format!("  ┌ commands {}", "─".repeat(w.saturating_sub(14).min(60))))];
        for (i, c) in m.iter().enumerate().skip(start).take(SHOW) {
            let on = i == sel;
            let name = fit(&format!("/{}", c.name), name_w + 1);
            let badge = fit(&c.badge(), badge_w);
            let room = w.saturating_sub(name_w + badge_w + 8);
            let desc: String = c.desc.chars().take(room).collect();
            out.push(format!("  {} {} {badge} {}", if on { cyan("›") } else { gray("│") }, if on { bold(&cyan(&name)) } else { name }, gray(&desc)));
        }
        let more = m.len().saturating_sub(start + SHOW);
        let tip = "↑/↓ choose · Enter or Tab picks · Esc hides";
        out.push(gray(&format!("  └ {}{tip}", if more > 0 { format!("{more} more · ") } else { String::new() })));
        out
    }
}

/// Draw the menu over the screen, just above `at` (the row of the box).
pub(super) fn overlay(rows: &mut [String], menu: Vec<String>, at: usize) {
    if menu.is_empty() { return; }
    let start = at.saturating_sub(menu.len()).max(2);
    for (i, l) in menu.into_iter().enumerate() {
        if let Some(r) = rows.get_mut(start + i) { *r = l; }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_commands_and_skills() {
        let d = std::env::temp_dir().join(format!("pp-slash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join(".claude/commands/team")).unwrap();
        fs::create_dir_all(d.join(".claude/skills/deploy")).unwrap();
        fs::write(d.join(".claude/commands/review.md"), "---\ndescription: Review the diff\n---\nReview $ARGUMENTS").unwrap();
        fs::write(d.join(".claude/commands/team/check.md"), "Run the team checks.").unwrap();
        fs::write(d.join(".claude/skills/deploy/SKILL.md"), "---\nname: deploy\ndescription: Ship it\n---\nSteps").unwrap();
        let mut out = vec![];
        commands_in(&d.join(".claude/commands"), "", &mut out, 0, &|_| Src::Agent("Claude Code".into()));
        skills_in(&d.join(".claude/skills"), &mut out, "Claude Code");
        out.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<&str> = out.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["deploy", "review", "team:check"]);
        assert_eq!(out[1].desc, "Review the diff");
        assert_eq!(out[2].desc, "Run the team checks.");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn describes_claude_commands() {
        assert_eq!(describe("compact", false), "summarize the conversation so far to free up context");
        assert_eq!(describe("anthropic-skills:pdf", true), "skill from the anthropic-skills plugin");
        assert_eq!(describe("something-new", false), "Claude Code command");
    }

    #[test]
    fn cards_for_used_commands() {
        let cmds = vec![
            Cmd { name: "dataviz".into(), desc: String::new(), src: Src::Skill("Claude Code".into()) },
            Cmd { name: "review".into(), desc: String::new(), src: Src::Agent("Claude Code".into()) },
            Cmd { name: "sessions".into(), desc: String::new(), src: Src::Ours },
        ];
        crate::style::set_commands(cmds.iter().map(|c| c.name.clone()).collect());
        let used = used_in("chart it with /dataviz then /review it, /dataviz again, /sessions", &cmds);
        assert_eq!(used.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["dataviz", "review"], "once each, not promptpad's own");
        let rows: Vec<String> = cards(&used, 80).iter().map(|l| crate::style::strip(l)).collect();
        assert_eq!(rows.len(), 3, "side by side: {rows:?}");
        assert!(rows[0].contains(" skill ─╮") && rows[0].contains(" command ─╮"), "{rows:?}");
        assert!(rows[1].contains("│ used: /dataviz") && rows[1].contains("│ used: /review"));
        let w0: Vec<usize> = rows.iter().map(|l| l.chars().count()).collect();
        assert!(w0.iter().all(|&n| n == w0[0]), "the box lines up: {w0:?}");
        assert_eq!(cards(&used, 30).len(), 6, "a narrow screen stacks them");
        crate::style::set_commands(vec![]);
    }

    #[test]
    fn fills_prompt_files() {
        assert_eq!(fill("Review $ARGUMENTS carefully.", "src/a.rs"), "Review src/a.rs carefully.");
        assert_eq!(fill("Compare $1 with $2.", "old new"), "Compare old with new.");
        assert_eq!(fill("Write tests.", "for login"), "Write tests.\n\nfor login", "unused args go at the end");
        assert_eq!(strip_front_matter("---\ndescription: x\n---\nBody"), "Body");
    }

    #[test]
    fn codex_skills_from_plugins_and_folders() {
        let home = std::env::temp_dir().join(format!("pp-codex-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let skill = |dir: PathBuf, name: &str| { fs::create_dir_all(&dir).unwrap(); fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: does {name}\n---\nbody")).unwrap(); };
        skill(home.join("plugins/cache/src/pets/0.1.9/skills/pets"), "old-pets");
        skill(home.join("plugins/cache/src/pets/0.1.10/skills/pets"), "pets");
        skill(home.join("skills/mine"), "mine");
        let dirs = codex_plugin_skill_dirs(&home);
        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].ends_with(Path::new("0.1.10").join("skills")), "the newest version wins: {dirs:?}");
        let mut out = vec![];
        for d in dirs.iter().chain(std::iter::once(&home.join("skills"))) { file_skills_in(d, &mut out, "Codex"); }
        let names: Vec<&str> = out.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["pets", "mine"]);
        assert!(out[0].badge().contains("Codex skill"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_skill_and_init_prompts() {
        let codex = crate::agents::create("codex", "codex", crate::agents::NewAgent::default());
        let dir = std::env::temp_dir().join(format!("pp-codex-proj-{}", std::process::id()));
        let sk = dir.join(".agents/skills/visualize");
        fs::create_dir_all(&sk).unwrap();
        fs::write(sk.join("SKILL.md"), "---\nname: visualize\ndescription: charts\n---\n").unwrap();
        let p = prepare(&codex, &dir, "/visualize sales by month").unwrap();
        assert!(p.starts_with("$visualize sales by month\n\nUse the visualize skill for this."), "{p}");
        assert!(p.contains("SKILL.md"));
        let init = prepare(&codex, &dir, "/init").unwrap();
        assert!(init.contains("AGENTS.md"), "{init}");
        assert_eq!(prepare(&codex, &dir, "/review").as_deref(), Some("/review"), "review goes to Codex's review mode");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn real_codex_commands() {
        let codex = crate::agents::create("codex", "codex", crate::agents::NewAgent::default());
        for c in agent_commands(&codex, Path::new(".")) { println!("CMD /{} | {}", c.name, c.desc.chars().take(70).collect::<String>()); }
    }

    #[test]
    fn typing_and_matching() {
        let mut ed = Editor::new("/rev");
        assert_eq!(typed(&ed).as_deref(), Some("rev"));
        ed.set_text("/review src");
        assert_eq!(typed(&ed), None, "args typed: the menu closes");
        ed.set_text("/usr/bin is a path");
        assert_eq!(split("/review src/app.rs"), Some(("review".into(), "src/app.rs".into())));
        assert_eq!(split("/usr/bin/x"), None);
        assert_eq!(split("hello"), None);
        let all = ours(CHAT);
        let m: Vec<&str> = matching(&all, "e").iter().map(|c| c.name.as_str()).collect();
        assert_eq!(m, ["exit", "clear", "threads", "subagents", "access", "help"], "prefix matches first");
        let mut menu = Menu::default();
        menu.load("k".into(), || { let mut v = ours(CHAT); v.push(Cmd { name: "review".into(), desc: "Review".into(), src: Src::Agent("Claude Code".into()) }); v });
        let ed = Editor::new("/r");
        let rows = menu.rows(&ed, 100).join("\n");
        assert!(rows.contains("✦ promptpad") && rows.contains("● Claude Code"), "{rows}");
    }

    #[test]
    fn tasks_is_a_chat_command() {
        // /tasks is run by the chat; anywhere else it would go to the agent as a message.
        assert_eq!(own(CHAT, "/tasks [ ] Add a login page"), Some(("tasks".into(), "[ ] Add a login page".into())));
        assert_eq!(own(CHAT, "/tasks"), Some(("tasks".into(), String::new())));
        assert!(ours(CHAT).iter().any(|c| c.name == "tasks"), "shown in the chat's / menu");
        assert!(own(MAIN, "/tasks").is_none(), "the main editor has no task list to open");
    }
}

/// Claude Code's own folder for this agent: its profile folder when it has its own login.
pub(super) fn claude_home(agent: &Agent) -> PathBuf {
    match &agent.profile {
        Some(p) => agents::profile_dir(p),
        None => store::home_dir().join(".claude"),
    }
}

/// What to send for a slash command typed for the agent. None: the text is
/// not one of the agent's commands, so it goes through the promptlate as usual.
/// Some: send this as written (Claude Code expands it), or the filled-in
/// prompt file for agents that don't expand commands themselves.
/// What Codex's /init asks for, sent as a prompt since Codex in the background has no /init.
const CODEX_INIT: &str = "Look through this repository and write a file named AGENTS.md at its root: a short guide for AI agents and new contributors. Cover how the project is laid out, how to build, run and test it, the code style and naming it uses, and anything a newcomer would trip over. Keep it to what is true of this repository, and keep it brief.";

pub(super) fn prepare(agent: &Agent, dir: &Path, text: &str) -> Option<String> {
    let (name, args) = split(text)?;
    let cmd = agent_commands(agent, dir).into_iter().find(|c| c.name.to_lowercase() == name)?;
    match cmd.src {
        Src::Expand(_, file) => {
            let raw = fs::read_to_string(file).ok()?;
            Some(fill(strip_front_matter(&raw), &args))
        }
        // $name is how Codex itself calls a skill; the path makes sure the agent can read it.
        Src::FileSkill(_, file) => {
            let ask = format!("Use the {} skill for this. Its instructions are in {}.", cmd.name, file.display());
            Some(match (session::flavor(agent), args.is_empty()) {
                (Flavor::Codex, true) => format!("${}\n\n{ask}", cmd.name),
                (Flavor::Codex, false) => format!("${} {args}\n\n{ask}", cmd.name),
                (_, true) => ask,
                (_, false) => format!("{args}\n\n{ask}"),
            })
        }
        Src::Agent(_) if session::flavor(agent) == Flavor::Codex && cmd.name == "init" => Some(format!("{CODEX_INIT}{}", if args.is_empty() { String::new() } else { format!("\n\n{args}") })),
        _ => Some(text.trim().to_string()),
    }
}

fn strip_front_matter(s: &str) -> &str {
    let s = s.strip_prefix('\u{feff}').unwrap_or(s);
    if let Some(rest) = s.strip_prefix("---\n").or_else(|| s.strip_prefix("---\r\n")) {
        if let Some(end) = rest.find("\n---") {
            return rest[end + 4..].trim_start_matches(['\r', '\n']);
        }
    }
    s
}

/// $ARGUMENTS gets everything typed after the command, $1..$9 each word.
/// Arguments that nothing uses are added at the end.
fn fill(body: &str, args: &str) -> String {
    let words: Vec<&str> = args.split_whitespace().collect();
    let mut out = body.replace("$ARGUMENTS", args);
    let mut used = out != body;
    for i in (1..=9).rev() {
        let key = format!("${i}");
        if out.contains(&key) { used = true; out = out.replace(&key, words.get(i - 1).copied().unwrap_or("")); }
    }
    let mut out = out.trim_end().to_string();
    if !used && !args.is_empty() { out.push_str(&format!("\n\n{args}")); }
    out
}

/// A subagent the agent can hand work to.
pub(super) struct Sub { pub name: String, pub desc: String, pub file: Option<PathBuf> }

pub(super) fn subagents(agent: &Agent, dir: &Path) -> Vec<Sub> {
    if session::flavor(agent) != Flavor::Claude { return vec![]; }
    let mut out = vec![];
    for root in [dir.join(".claude"), claude_home(agent)] {
        let Ok(rd) = fs::read_dir(root.join("agents")) else { continue };
        let mut found: Vec<Sub> = rd.flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("md")))
            .filter_map(|p| {
                let text = fs::read_to_string(&p).ok()?;
                let (name, desc) = skills::parse(&text, &p);
                let name = if name.is_empty() { p.file_stem()?.to_string_lossy().into_owned() } else { name };
                Some(Sub { name, desc, file: Some(p) })
            }).collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        out.extend(found);
    }
    let builtin = |n: &str| match n {
        "general-purpose" => "built in: research and multi-step work in its own context",
        "Explore" => "built in: fast, read-only search through the code",
        "Plan" => "built in: designs an implementation plan",
        "claude" => "built in: a full Claude Code agent",
        "statusline-setup" => "built in: sets up the Claude Code status line",
        "web-fetch" => "built in: reads web pages",
        _ => "",
    };
    let names: Vec<String> = match cached(agent, dir) {
        Some((_, cat)) if !cat.agents.is_empty() => cat.agents,
        _ => ["general-purpose", "Explore", "Plan"].iter().map(|s| s.to_string()).collect(),
    };
    for n in names {
        let theirs = cached(agent, dir).and_then(|(_, c)| c.agent_descs.get(&n).cloned()).filter(|d| !d.is_empty());
        let d = builtin(&n);
        let desc = theirs.unwrap_or_else(|| if d.is_empty() { "from a plugin or your settings".into() } else { d.into() });
        out.push(Sub { desc, name: n, file: None });
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|s| seen.insert(s.name.to_lowercase()));
    out
}

impl App {
    /// The /subagents screen. Returns the line to add to the prompt.
    pub(super) fn pick_subagent(&mut self, agent: &Agent, dir: &Path) -> io::Result<Option<String>> {
        let subs = subagents(agent, dir);
        if subs.is_empty() {
            self.show_message("Subagents", &format!("{} has no subagents promptpad knows about. Claude Code does: its own, and any in .claude/agents.", agent.label))?;
            return Ok(None);
        }
        let mut st = LS::default();
        let items = subs.iter().map(|s| Item::new(s.name.clone(), s.desc.clone())).collect();
        let previews = subs.iter().map(|s| s.file.as_ref().and_then(|f| fs::read_to_string(f).ok()).unwrap_or_else(|| s.desc.clone())).collect();
        let spec = ListSpec {
            title: "Subagents".into(),
            subtitle: Some(format!("{} can hand work to these. Pick one and promptpad adds a line asking for it; while it runs, its tool calls show under it. Add your own as .md files in .claude/agents.", agent.label)),
            items, previews: Some(previews), preview_title: "subagent",
            hints: &[("Enter", "use this subagent"), ("Esc", "back")],
            empty: "",
        };
        Ok(match self.list(&spec, &mut st)? {
            LE::Select(i) => Some(format!("Use the {} subagent to ", subs[i].name)),
            _ => None,
        })
    }
}

// ---- Claude Code's own command list ------------------------------------------------

/// Commands promptpad shows as its own instead (or that make no sense here).
const HIDDEN: &[&str] = &["clear", "exit", "quit"];

/// What the common built-in commands do. Claude only sends their names.
fn describe(name: &str, skill: bool) -> String {
    let known = match name {
        "compact" => "summarize the conversation so far to free up context",
        "context" => "show what is using the context window",
        "cost" | "usage" => "show token usage and cost",
        "init" => "write a CLAUDE.md that describes this project",
        "review" | "code-review" => "review the current changes for bugs",
        "security-review" => "security review of the pending changes",
        "simplify" => "clean up the changed code",
        "model" => "switch the model",
        "effort" => "set how hard the model thinks",
        "fast" => "toggle fast mode",
        "agents" | "list-agents" => "list or manage subagents",
        "mcp" => "MCP servers and their status",
        "config" => "Claude Code settings",
        "memory" => "edit Claude's memory files",
        "doctor" => "check the Claude Code install",
        "goal" => "set a goal for the session",
        "loop" => "repeat a prompt on an interval",
        "schedule" => "schedule an agent to run later",
        "recap" => "summarize the session",
        "insights" => "insights about how you use Claude Code",
        "rename" => "rename the session",
        "output-style" => "change how replies are written",
        "debug" => "help debugging a problem",
        "verify" => "check that the work actually works",
        "batch" => "run a prompt over many items",
        "advisor" => "ask an advisor model for a second opinion",
        "ultrareview" => "deep multi-agent review in the cloud",
        "reload-skills" => "load skills again",
        "reload-plugins" => "load plugins again",
        "import" => "import settings or memory",
        _ => "",
    };
    if !known.is_empty() { return known.into(); }
    match (name.split_once(':'), skill) {
        (Some((plugin, _)), true) => format!("skill from the {plugin} plugin"),
        (Some((plugin, _)), false) => format!("command from the {plugin} plugin"),
        (None, true) => "skill".into(),
        (None, false) => "Claude Code command".into(),
    }
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
struct CacheFile { folders: std::collections::HashMap<String, (u64, session::Catalog)> }

fn cache_path(agent: &Agent) -> PathBuf { store::paths().root.join("cache").join(format!("commands-{}.json", slug(&agent.id))) }

fn folder_key(dir: &Path) -> String {
    let s = dir.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}

fn read_cache(agent: &Agent) -> CacheFile {
    fs::read_to_string(cache_path(agent)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// The catalog saved for this agent and folder, with when it was saved (ms).
pub(super) fn cached(agent: &Agent, dir: &Path) -> Option<(u64, session::Catalog)> {
    read_cache(agent).folders.remove(&folder_key(dir))
}

pub(super) fn save_catalog(agent: &Agent, dir: &Path, cat: &session::Catalog) {
    let mut f = read_cache(agent);
    // The handshake brings descriptions, the startup line the skill and terminal lists: keep both.
    let mut merged = f.folders.get(&folder_key(dir)).map(|(_, c)| c.clone()).unwrap_or_default();
    let before = merged.clone();
    merged.merge(cat);
    if f.folders.contains_key(&folder_key(dir)) && merged == before { return; }
    f.folders.insert(folder_key(dir), (store::now_ms(), merged));
    let p = cache_path(agent);
    if let Some(d) = p.parent() { let _ = fs::create_dir_all(d); }
    if let Ok(s) = serde_json::to_string(&f) { let _ = fs::write(p, s); }
}

/// Changes whenever the cache file is written, so menus know to reload.
pub(super) fn cache_stamp(agent: &Agent) -> u128 {
    fs::metadata(cache_path(agent)).and_then(|m| m.modified()).ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis()).unwrap_or(0)
}

/// Fetch Claude's list in the background when it's missing or over an hour old.
pub(super) fn refresh_in_background(agent: &Agent, dir: &Path) {
    use std::sync::Mutex;
    static BUSY: Mutex<Vec<String>> = Mutex::new(Vec::new());
    if session::flavor(agent) != Flavor::Claude || !dir.is_dir() { return; }
    if cached(agent, dir).is_some_and(|(t, _)| store::now_ms().saturating_sub(t) < 3_600_000) { return; }
    let key = format!("{}|{}", agent.id, folder_key(dir));
    {
        let Ok(mut busy) = BUSY.lock() else { return };
        if busy.contains(&key) { return; }
        busy.push(key.clone());
    }
    let (agent, dir) = (agent.clone(), dir.to_path_buf());
    std::thread::spawn(move || {
        if let Some(cat) = session::fetch_catalog(&agent, &dir) { save_catalog(&agent, &dir, &cat); }
        if let Ok(mut busy) = BUSY.lock() { busy.retain(|k| *k != key); }
    });
}

/// The agent's commands and skills a prompt mentions, in order, once each.
pub(super) fn used_in<'a>(text: &str, cmds: &'a [Cmd]) -> Vec<&'a Cmd> {
    let mut out: Vec<&Cmd> = vec![];
    for (a, z) in crate::style::command_spans(text) {
        let name = text[a + 1..z].to_lowercase();
        if let Some(c) = cmds.iter().find(|c| !c.ours() && c.name.to_lowercase() == name) {
            if !out.iter().any(|x| std::ptr::eq(*x, c)) { out.push(c); }
        }
    }
    out
}

/// Cards for the commands and skills a prompt uses: "used: /name" in a thin
/// box, with "skill" or "command" on the top-right of the border. Side by side,
/// wrapping onto more rows when they don't fit.
pub(super) fn cards(used: &[&Cmd], w: usize) -> Vec<String> {
    let mut rows: Vec<[String; 3]> = vec![];
    let mut line: [String; 3] = Default::default();
    let mut line_w = 0;
    for c in used {
        let (badge, paint): (&str, fn(&str) -> String) = match c.src { Src::Skill(_) | Src::FileSkill(..) => ("skill", green), _ => ("command", yellow) };
        let name: String = format!("/{}", c.name).chars().take(34).collect();
        let inner = ("used: ".len() + name.chars().count() + 2).max(badge.len() + 6);
        let cw = inner + 2;
        if line_w > 0 && line_w + 1 + cw > w {
            rows.push(std::mem::take(&mut line));
            line_w = 0;
        }
        let gap = if line_w > 0 { " " } else { "" };
        let top = format!("{gap}{}{}{}", gray(&format!("╭{} ", "─".repeat(inner - badge.len() - 3))), paint(badge), gray(" ─╮"));
        let pad = inner - 2 - "used: ".len() - name.chars().count();
        let mid = format!("{gap}{} {}{}{} {}", gray("│"), gray("used: "), bold(&cyan(&name)), " ".repeat(pad), gray("│"));
        let bot = format!("{gap}{}", gray(&format!("╰{}╯", "─".repeat(inner))));
        line[0].push_str(&top);
        line[1].push_str(&mid);
        line[2].push_str(&bot);
        line_w += gap.len() + cw;
    }
    if line_w > 0 { rows.push(line); }
    rows.into_iter().flatten().collect()
}

//! Running an agent inside pp. The agent runs in the background with
//! machine-readable output; each line it prints becomes an [`Ev`] that the
//! chat screen draws. Follow-ups continue the same conversation by passing
//! the session id back (`claude --resume`, `codex exec resume`).

use crate::agents;
use crate::store::Agent;
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

// ---- access levels --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Access { Ask, Edits, Full }

impl Access {
    pub fn parse(s: &str) -> Access {
        // "read-only" is what earlier versions saved for the mode that is now "ask".
        match s { "ask" | "read-only" => Access::Ask, "full" => Access::Full, _ => Access::Edits }
    }
    pub fn as_str(self) -> &'static str {
        match self { Access::Ask => "ask", Access::Edits => "edits", Access::Full => "full" }
    }
    pub fn label(self) -> &'static str {
        match self { Access::Ask => "asks first", Access::Edits => "can edit files", Access::Full => "full access" }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            Access::Ask => "asks you before it edits a file or runs a command",
            Access::Edits => "edits files without asking; asks before running commands",
            Access::Full => "edits files and runs any command without asking",
        }
    }
    pub fn next(self) -> Access {
        // Shift+Tab's order: full access, can edit files, asks first.
        match self { Access::Full => Access::Edits, Access::Edits => Access::Ask, Access::Ask => Access::Full }
    }
    /// The colour of promptpad's borders in this mode: red, magenta or cyan (see style::edge).
    pub fn edge(self) -> u8 { match self { Access::Full => 1, Access::Edits => 2, Access::Ask => 3 } }
    pub fn of_edge(code: u8) -> Option<Access> { [Access::Full, Access::Edits, Access::Ask].into_iter().find(|a| a.edge() == code) }
}

// ---- which output format an agent speaks ------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Flavor { Claude, Codex, Grok, Plain }

pub fn flavor(a: &Agent) -> Flavor {
    match a.kind.as_str() {
        "claude" | "claude-api" => Flavor::Claude,
        "codex" => Flavor::Codex,
        "grok" => Flavor::Grok,
        _ => Flavor::Plain,
    }
}

/// Whether the agent can run inside pp at all, and if not, why.
pub fn unsupported(a: &Agent) -> Option<String> {
    (flavor(a) == Flavor::Plain && a.headless_args.is_empty())
        .then(|| format!("{} has no headless command, so it can't run inside promptpad. Add one in Ctrl+G, or use interactive mode.", a.label))
}

/// Whether follow-ups continue the same conversation.
pub fn keeps_session(a: &Agent) -> bool { flavor(a) != Flavor::Plain }

/// The command that opens this session in the agent's own interface.
pub fn takeover_args(a: &Agent, session: &str) -> Option<Vec<String>> {
    match flavor(a) {
        Flavor::Claude => Some(vec!["--resume".into(), session.into()]),
        Flavor::Codex => Some(vec!["resume".into(), session.into()]),
        Flavor::Grok => Some(vec!["--resume".into(), session.into()]),
        Flavor::Plain => None,
    }
}

/// Flags the user added to the agent's headless command (say `--model opus`),
/// minus the parts pp sets itself.
fn extra_flags(a: &Agent, own: &[&str]) -> Vec<String> {
    a.headless_args.iter().filter(|x| !own.contains(&x.as_str()) && !x.contains("{prompt")).cloned().collect()
}

/// Program arguments, and the text to write to its stdin (if any).
pub fn build_args(a: &Agent, prompt: &str, access: Access, session: Option<&str>) -> (Vec<String>, Option<String>) {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match flavor(a) {
        Flavor::Claude => {
            let mode = match access { Access::Ask => "default", Access::Edits => "acceptEdits", Access::Full => "bypassPermissions" };
            // Messages go both ways on stdin and stdout, so Claude can ask promptpad for
            // approval and ask the user its questions instead of refusing.
            let mut v = s(&["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages",
                "--replay-user-messages", "--permission-prompt-tool", "stdio", "--permission-mode", mode]);
            // Full access: Claude skips every permission check, as the user chose in promptpad.
            if access == Access::Full && !v.iter().any(|x| x == "--dangerously-skip-permissions") { v.push("--dangerously-skip-permissions".into()); }
            v.extend(extra_flags(a, &["-p", "--print"]));
            if let Some(id) = session { v.extend(s(&["--resume", id])); }
            let hello = serde_json::json!({ "type": "control_request", "request_id": "init", "request": { "subtype": "initialize", "hooks": null } });
            (v, Some(format!("{hello}\n{}", user_message(prompt))))
        }
        Flavor::Codex => {
            let sandbox = match access { Access::Ask => "read-only", Access::Edits => "workspace-write", Access::Full => "danger-full-access" };
            let mut v = s(&["exec", "--json", "--skip-git-repo-check", "--sandbox", sandbox]);
            v.extend(extra_flags(a, &["exec"]));
            // /review runs Codex's own review: of the uncommitted changes, or with your instructions.
            let t = prompt.trim();
            let review = (t == "/review" || t.starts_with("/review ")).then(|| t["/review".len()..].trim().to_string());
            match (session, review) {
                (None, Some(what)) => {
                    v.push("review".into());
                    v.push(if what.is_empty() { "--uncommitted".into() } else { what });
                }
                (Some(id), review) => {
                    v.extend(s(&["resume", id]));
                    v.push(match review { Some(w) if w.is_empty() => "Review the uncommitted changes in this repository.".into(), Some(w) => format!("Review this: {w}"), None => prompt.to_string() });
                }
                (None, None) => v.push(prompt.to_string()),
            }
            (v, None)
        }
        Flavor::Grok => {
            // Grok can't ask in a headless run: what it may do is decided up front.
            // Full access approves everything; can edit files allows edits and writes
            // (harmless commands still run); asks first lets it only read.
            let mut v = vec![format!("--single={prompt}"), "--output-format".into(), "stream-json".into()];
            match access {
                Access::Full => v.push("--always-approve".into()),
                Access::Edits => v.extend(s(&["--allow", "Edit", "--allow", "Write"])),
                // Spelled out: a resumed Grok session remembers what an earlier turn allowed.
                Access::Ask => v.extend(s(&["--deny", "Edit", "--deny", "Write"])),
            }
            v.extend(extra_flags(a, &["-p", "--single"]));
            if let Some(id) = session { v.extend(s(&["--resume", id])); }
            (v, None)
        }
        Flavor::Plain => (a.headless_args.iter().map(|x| x.replace("{prompt}", prompt)).collect(), None),
    }
}

// ---- events ----------------------------------------------------------------------

#[derive(Debug, PartialEq, Clone)]
pub enum Ev {
    /// Claude plan usage, from a rate_limit_event.
    Usage(crate::usage::Usage),
    /// The conversation id to resume with.
    Session(String),
    /// The commands, skills and subagents the agent says it has.
    Catalog(Catalog),
    /// Claude is waiting for an answer.
    Ask(Ask),
    /// A piece of reply text arriving live.
    Delta(String),
    /// A finished block of reply text (replaces the live text, if any).
    Text(String),
    Thinking,
    /// A tool call started: a one-line label, and what it was given.
    /// `parent` is the subagent call this one runs inside, if any.
    Tool { id: String, label: String, kind: Kind, input: String, parent: Option<String> },
    /// What a running subagent is doing now.
    Progress { id: String, note: String },
    /// The subagent call `id` keeps working in the background after its call returns.
    Background { id: String },
    /// A background subagent finished.
    TaskDone { id: String, ok: bool, note: String, output: String },
    /// A tool call finished: a short note and its full output.
    ToolDone { id: String, ok: bool, note: String, output: String },
    Denied { id: String, note: String },
    /// Claude read a message sent while it worked (its echo of the message).
    Picked(String),
    /// The turn ended.
    Done { ok: bool, note: Option<String>, cost: Option<f64> },
    /// A line from an agent without structured output.
    Line(String),
    Stderr(String),
    /// The agent's output ended.
    Eof,
}

/// What Claude Code lists when it starts: every slash command it takes, the
/// ones that only work in its own interface, its subagents and skills.
#[derive(Debug, PartialEq, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Catalog {
    pub commands: Vec<String>,
    pub terminal: Vec<String>,
    pub agents: Vec<String>,
    pub skills: Vec<String>,
    /// Descriptions, from the handshake: commands and subagents.
    #[serde(default)]
    pub descs: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub agent_descs: std::collections::BTreeMap<String, String>,
}

impl Catalog {
    /// Fold in a newer catalog: lists it has replace ours, descriptions add up.
    pub fn merge(&mut self, n: &Catalog) {
        if !n.commands.is_empty() { self.commands = n.commands.clone(); }
        if !n.terminal.is_empty() { self.terminal = n.terminal.clone(); }
        if !n.agents.is_empty() { self.agents = n.agents.clone(); }
        if !n.skills.is_empty() { self.skills = n.skills.clone(); }
        self.descs.extend(n.descs.clone());
        self.agent_descs.extend(n.agent_descs.clone());
    }
}

/// The handshake reply: every command and subagent, with descriptions.
fn catalog_of_handshake(r: &Value) -> Catalog {
    let mut c = Catalog::default();
    for x in r["commands"].as_array().into_iter().flatten() {
        let name = str_of(x, "name");
        if name.is_empty() { continue; }
        c.commands.push(name.into());
        let d = if str_of(x, "menuDescription").is_empty() { str_of(x, "description") } else { str_of(x, "menuDescription") };
        c.descs.insert(name.into(), first_line(d, 200));
        // Plugin and synced entries are skills; built-ins are commands.
        if !x["builtin"].as_bool().unwrap_or(false) && (name.contains(':') || str_of(x, "source") == "synced") { c.skills.push(name.into()); }
    }
    for x in r["agents"].as_array().into_iter().flatten() {
        let name = str_of(x, "name");
        if name.is_empty() { continue; }
        c.agents.push(name.into());
        c.agent_descs.insert(name.into(), first_line(str_of(x, "description"), 200));
    }
    c
}

fn catalog_of(init: &Value) -> Catalog {
    let list = |k: &str| init[k].as_array().map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
    Catalog { commands: list("slash_commands"), terminal: list("terminal_slash_commands"), agents: list("agents"), skills: list("skills"), ..Default::default() }
}

/// Ask Claude Code for its catalog: the handshake answers it at once, with no
/// message and no model call, and the session isn't saved.
pub fn fetch_catalog(a: &Agent, cwd: &Path) -> Option<Catalog> {
    if flavor(a) != Flavor::Claude { return None; }
    let args = ["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--permission-prompt-tool", "stdio"].iter().map(|s| s.to_string()).collect();
    let (prog, args) = agents::resolve(&a.command, args).ok()?;
    let mut c = Command::new(prog);
    c.args(args).current_dir(cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    agents::apply_env(a, &mut c).ok()?;
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); } // no console window
    let mut child = c.spawn().ok()?;
    // Kept open until the reply arrives: closing stdin early ends the run.
    let mut stdin = child.stdin.take()?;
    let _ = stdin.write_all(b"{\"type\":\"control_request\",\"request_id\":\"init\",\"request\":{\"subtype\":\"initialize\",\"hooks\":null}}\n");
    let out = child.stdout.take()?;
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if line.contains("\"control_response\"") {
                if let Ok(j) = serde_json::from_str::<Value>(&line) { let _ = tx.send(catalog_of_handshake(&j["response"]["response"])); }
                return;
            }
        }
    });
    let got = rx.recv_timeout(Duration::from_secs(30)).ok();
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    got.filter(|c| !c.commands.is_empty())
}

/// Claude asking promptpad: approval for a tool call, or the user's answer to
/// its questions (AskUserQuestion).
#[derive(Debug, PartialEq, Clone)]
pub struct Ask {
    pub request_id: String,
    pub tool: String,
    pub input: Value,
    /// Claude's own words for what the call does.
    pub desc: String,
    /// Rules that would stop it asking again (for "don't ask again").
    pub suggestions: Value,
    pub tool_use_id: String,
}

impl Ask {
    pub fn is_question(&self) -> bool { self.tool == "AskUserQuestion" }
    /// "Bash(npm test *)" for each rule a "don't ask again" would add.
    pub fn rules(&self) -> Vec<String> {
        self.suggestions.as_array().into_iter().flatten()
            .filter(|s| str_of(s, "type") == "addRules" && str_of(s, "behavior") == "allow")
            .flat_map(|s| s["rules"].as_array().cloned().unwrap_or_default())
            .map(|r| { let c = str_of(&r, "ruleContent"); if c.is_empty() { str_of(&r, "toolName").to_string() } else { format!("{}({c})", str_of(&r, "toolName")) } })
            .collect()
    }
}

/// What a tool does, for its icon.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Kind { Read, Edit, Shell, Search, Web, Agent, Skill, Todo, Ask, Other }

impl Kind {
    pub fn of(name: &str) -> Kind {
        match name {
            "Read" | "LS" => Kind::Read,
            "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => Kind::Edit,
            "Bash" | "PowerShell" | "shell" | "BashOutput" | "KillShell" => Kind::Shell,
            "Glob" | "Grep" => Kind::Search,
            "WebFetch" | "WebSearch" => Kind::Web,
            "Task" | "Agent" => Kind::Agent,
            "Skill" => Kind::Skill,
            "TodoWrite" => Kind::Todo,
            "AskUserQuestion" => Kind::Ask,
            _ => Kind::Other,
        }
    }
    /// One column wide in every terminal font we know of.
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Read => "≡", Kind::Edit => "✎", Kind::Shell => "❯", Kind::Search => "⌕",
            Kind::Web => "◍", Kind::Agent => "◆", Kind::Skill => "★", Kind::Todo => "☰", Kind::Ask => "?", Kind::Other => "◇",
        }
    }
}

/// Keep stored tool text to a size worth showing.
pub fn clip(s: &str, max_lines: usize) -> String {
    let s = s.trim_end();
    let n = s.lines().count();
    let mut out: String = s.lines().take(max_lines).map(|l| if l.chars().count() > 400 { format!("{}…", l.chars().take(399).collect::<String>()) } else { l.to_string() }).collect::<Vec<_>>().join("\n");
    if n > max_lines { out.push_str(&format!("\n… {} more lines", n - max_lines)); }
    out
}

/// A line diff of an edit: "- " for removed lines, "+ " for added ones and
/// "  " for unchanged ones. Every changed line shows, with 3 unchanged lines above
/// and below it; the rest of an unchanged run is folded. Very large edits fall back to all old lines, then all new ones.
pub fn line_diff(old: &str, new: &str) -> Vec<String> {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    if a.len() * b.len() > 250_000 {
        return a.iter().map(|l| format!("- {l}")).chain(b.iter().map(|l| format!("+ {l}"))).collect();
    }
    // Longest common subsequence, from the end.
    let (n, m) = (a.len(), b.len());
    let mut t = vec![0u32; (n + 1) * (m + 1)];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i * (m + 1) + j] = if a[i] == b[j] { t[(i + 1) * (m + 1) + j + 1] + 1 } else { t[(i + 1) * (m + 1) + j].max(t[i * (m + 1) + j + 1]) };
        }
    }
    let (mut i, mut j, mut v) = (0, 0, Vec::new());
    while i < n || j < m {
        if i < n && j < m && a[i] == b[j] { v.push(format!("  {}", a[i])); i += 1; j += 1; }
        else if i < n && (j == m || t[(i + 1) * (m + 1) + j] >= t[i * (m + 1) + j + 1]) { v.push(format!("- {}", a[i])); i += 1; }
        else { v.push(format!("+ {}", b[j])); j += 1; }
    }
    // Fold long unchanged runs.
    const CTX: usize = 3;
    let mut out = Vec::new();
    let mut k = 0;
    while k < v.len() {
        if !v[k].starts_with("  ") { out.push(v[k].clone()); k += 1; continue; }
        let end = (k..v.len()).find(|&x| !v[x].starts_with("  ")).unwrap_or(v.len());
        let (head, tail) = (if k == 0 { 0 } else { CTX }, if end == v.len() { 0 } else { CTX });
        if end - k > head + tail + 1 {
            out.extend(v[k..k + head].iter().cloned());
            out.push(format!("  ⋯ {} unchanged lines", end - k - head - tail));
            out.extend(v[end - tail..end].iter().cloned());
        } else {
            out.extend(v[k..end].iter().cloned());
        }
        k = end;
    }
    out
}

/// The full input of a tool call, readable: the command, the edit as -/+ lines, and so on.
pub fn tool_input(name: &str, input: &Value) -> String {
    let s = |k: &str| str_of(input, k).to_string();
    let diff = |old: &str, new: &str| line_diff(old, new).join("\n");
    let body = match name {
        "Bash" | "PowerShell" | "shell" => s("command"),
        "Read" => {
            let mut t = s("file_path");
            if let Some(o) = input.get("offset").and_then(Value::as_u64) { t.push_str(&format!("  from line {o}")); }
            if let Some(l) = input.get("limit").and_then(Value::as_u64) { t.push_str(&format!(", {l} lines")); }
            t
        }
        "Edit" => format!("{}\n{}", s("file_path"), diff(str_of(input, "old_string"), str_of(input, "new_string"))),
        "MultiEdit" => {
            let edits = input["edits"].as_array().map(|a| a.iter().map(|e| diff(str_of(e, "old_string"), str_of(e, "new_string"))).collect::<Vec<_>>().join("\n  ⋯\n")).unwrap_or_default();
            format!("{}\n{edits}", s("file_path"))
        }
        "Write" => format!("{}\n{}", s("file_path"), str_of(input, "content").lines().map(|l| format!("+ {l}")).collect::<Vec<_>>().join("\n")),
        "Grep" | "Glob" => {
            let mut t = s("pattern");
            for k in ["path", "glob", "type"] { if !str_of(input, k).is_empty() { t.push_str(&format!("\n{k}: {}", str_of(input, k))); } }
            t
        }
        "WebFetch" => format!("{}\n{}", s("url"), s("prompt")),
        "WebSearch" => s("query"),
        "Task" | "Agent" => format!("{}\n{}", s("description"), s("prompt")),
        "AskUserQuestion" => input["questions"].as_array().map(|a| a.iter().map(|q| {
            let opts = q["options"].as_array().map(|o| o.iter().map(|x| format!("  - {}", str_of(x, "label"))).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            format!("{}\n{opts}", str_of(q, "question"))
        }).collect::<Vec<_>>().join("\n")).unwrap_or_default(),
        "TodoWrite" => input["todos"].as_array().map(|a| a.iter().map(|t| {
            let mark = match str_of(t, "status") { "completed" => "[x]", "in_progress" => "[~]", _ => "[ ]" };
            format!("{mark} {}", str_of(t, "content"))
        }).collect::<Vec<_>>().join("\n")).unwrap_or_default(),
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    };
    clip(body.trim(), 60)
}

fn first_line(s: &str, max: usize) -> String {
    let l = s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if l.chars().count() > max { format!("{}…", l.chars().take(max - 1).collect::<String>()) } else { l.to_string() }
}

fn str_of<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

/// "Read src/app.rs", "$ cargo test", "Search: fn main"
pub fn tool_label(name: &str, input: &Value) -> String {
    let f = |k: &str| first_line(str_of(input, k), 90);
    match name {
        "Bash" | "PowerShell" | "shell" => format!("$ {}", f("command")),
        "Read" | "Write" | "Edit" | "MultiEdit" | "NotebookEdit" => {
            let p = str_of(input, "file_path");
            let p = if p.is_empty() { str_of(input, "notebook_path") } else { p };
            format!("{name} {}", short_file(p))
        }
        "Glob" => format!("Find files {}", f("pattern")),
        "Grep" => format!("Search {}", f("pattern")),
        "WebFetch" => format!("Fetch {}", f("url")),
        "WebSearch" => format!("Web search {}", f("query")),
        "Task" | "Agent" => match str_of(input, "subagent_type") {
            "" => format!("Subagent: {}", f("description")),
            t => format!("Subagent {t}: {}", f("description")),
        },
        "TodoWrite" => "Update the task list".into(),
        "AskUserQuestion" => {
            let qs = input["questions"].as_array().map(|a| a.iter().map(|q| { let h = str_of(q, "header"); if h.is_empty() { first_line(str_of(q, "question"), 40) } else { h.to_string() } }).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            format!("Asked you: {qs}")
        }
        "Skill" => format!("Skill {}", f("skill")),
        _ => {
            let arg = input.as_object().and_then(|o| o.values().find_map(Value::as_str)).map(|s| first_line(s, 60)).unwrap_or_default();
            format!("{name} {arg}").trim_end().to_string()
        }
    }
}

/// A path shown relative to the working folder when it's inside it.
fn short_file(p: &str) -> String {
    let cwd = std::env::current_dir().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
    let (lp, lc) = if cfg!(windows) { (p.to_lowercase(), cwd.to_lowercase()) } else { (p.to_string(), cwd.clone()) };
    if !lc.is_empty() && lp.starts_with(&lc) && p.len() > cwd.len() {
        return p[cwd.len()..].trim_start_matches(['\\', '/']).to_string();
    }
    p.to_string()
}

/// tool_result content is either a string or a list of {type:"text", text}.
fn result_text(c: &Value) -> String {
    match c {
        Value::String(s) => s.clone(),
        Value::Array(a) => a.iter().filter_map(|x| x.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n"),
        _ => String::new(),
    }
}

pub fn parse_claude(line: &str) -> Vec<Ev> {
    let Ok(j) = serde_json::from_str::<Value>(line) else { return vec![] };
    let mut out = vec![];
    // Messages from inside a subagent name the call that started it.
    let parent = j.get("parent_tool_use_id").and_then(Value::as_str).filter(|s| !s.is_empty()).map(String::from);
    match str_of(&j, "type") {
        "system" if str_of(&j, "subtype") == "init" => {
            let id = str_of(&j, "session_id");
            if !id.is_empty() { out.push(Ev::Session(id.into())); }
            let cat = catalog_of(&j);
            if !cat.commands.is_empty() { out.push(Ev::Catalog(cat)); }
        }
        "system" if str_of(&j, "subtype") == "task_started" && j["is_backgrounded"].as_bool() == Some(true) => {
            let id = str_of(&j, "tool_use_id");
            if !id.is_empty() { out.push(Ev::Background { id: id.into() }); }
        }
        "system" if str_of(&j, "subtype") == "task_notification" => {
            let id = str_of(&j, "tool_use_id");
            let status = str_of(&j, "status");
            let summary = str_of(&j, "summary");
            if !id.is_empty() {
                let ok = status == "completed";
                let note = if ok { "done".to_string() } else { status.replace('_', " ") };
                out.push(Ev::TaskDone { id: id.into(), ok, note, output: clip(summary, 40) });
            }
        }
        "system" if str_of(&j, "subtype") == "task_progress" => {
            let (id, note) = (str_of(&j, "tool_use_id"), str_of(&j, "description"));
            if !id.is_empty() && !note.is_empty() { out.push(Ev::Progress { id: id.into(), note: first_line(note, 80) }); }
        }
        "rate_limit_event" => {
            if let Some(u) = crate::usage::Usage::from_info(&j["rate_limit_info"]) { out.push(Ev::Usage(u)); }
        }
        "control_request" if str_of(&j["request"], "subtype") == "can_use_tool" => {
            let r = &j["request"];
            out.push(Ev::Ask(Ask {
                request_id: str_of(&j, "request_id").into(),
                tool: str_of(r, "tool_name").into(),
                input: r["input"].clone(),
                desc: str_of(r, "description").into(),
                suggestions: r["permission_suggestions"].clone(),
                tool_use_id: str_of(r, "tool_use_id").into(),
            }));
        }
        "control_response" if str_of(&j["response"], "request_id") == "init" => {
            let cat = catalog_of_handshake(&j["response"]["response"]);
            if !cat.commands.is_empty() { out.push(Ev::Catalog(cat)); }
        }
        "stream_event" if parent.is_some() => {}
        "stream_event" => {
            let e = &j["event"];
            match str_of(e, "type") {
                "content_block_start" if str_of(&e["content_block"], "type") == "thinking" => out.push(Ev::Thinking),
                "content_block_delta" if str_of(&e["delta"], "type") == "text_delta" => out.push(Ev::Delta(str_of(&e["delta"], "text").into())),
                _ => {}
            }
        }
        "assistant" => {
            for c in j["message"]["content"].as_array().into_iter().flatten() {
                match str_of(c, "type") {
                    // A subagent's own words come back as its tool result.
                    "text" if parent.is_none() => out.push(Ev::Text(str_of(c, "text").into())),
                    "tool_use" => {
                        let name = str_of(c, "name");
                        out.push(Ev::Tool { id: str_of(c, "id").into(), label: tool_label(name, &c["input"]), kind: Kind::of(name), input: tool_input(name, &c["input"]), parent: parent.clone() });
                    }
                    _ => {}
                }
            }
        }
        // The echo of a message from stdin, sent back as Claude reads it (--replay-user-messages).
        "user" if j.get("isReplay").and_then(Value::as_bool) == Some(true) => {
            let c = &j["message"]["content"];
            let text = c.as_str().map(String::from).unwrap_or_else(|| {
                c.as_array().into_iter().flatten().filter(|b| str_of(b, "type") == "text").map(|b| str_of(b, "text")).collect::<Vec<_>>().join("\n")
            });
            if !text.is_empty() { out.push(Ev::Picked(text)); }
        }
        "user" => {
            for c in j["message"]["content"].as_array().into_iter().flatten() {
                if str_of(c, "type") != "tool_result" { continue; }
                let id = str_of(c, "tool_use_id").to_string();
                let text = result_text(&c["content"]);
                let err = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                if err && (text.contains("requested permissions") || text.starts_with("Blocked by promptpad")) {
                    out.push(Ev::Denied { id, note: first_line(&text, 120) });
                } else if err {
                    out.push(Ev::ToolDone { id, ok: false, note: first_line(&text, 120), output: clip(&text, 40) });
                } else {
                    // A background shell returns at once and reports later in a task notification.
                    if text.starts_with("Command running in background") { out.push(Ev::Background { id: id.clone() }); }
                    let n = text.lines().count();
                    out.push(Ev::ToolDone { id, ok: true, note: if n > 1 { format!("{n} lines") } else { first_line(&text, 80) }, output: clip(&text, 40) });
                }
            }
        }
        "result" => {
            let ok = !j.get("is_error").and_then(Value::as_bool).unwrap_or(false) && str_of(&j, "subtype") == "success";
            let note = (!ok).then(|| {
                let r = str_of(&j, "result");
                if r.is_empty() { str_of(&j, "subtype").replace('_', " ") } else { first_line(r, 160) }
            });
            out.push(Ev::Done { ok, note, cost: j.get("total_cost_usd").and_then(Value::as_f64) });
        }
        _ => {}
    }
    out
}

/// Codex `exec --json`. Handles the current item/turn events and the older
/// {"msg": {...}} format.
pub fn parse_codex(line: &str) -> Vec<Ev> {
    let Ok(j) = serde_json::from_str::<Value>(line) else { return vec![] };
    let mut out = vec![];
    if let Some(m) = j.get("msg") {
        let id = str_of(m, "call_id").to_string();
        match str_of(m, "type") {
            "session_configured" => out.push(Ev::Session(str_of(m, "session_id").into())),
            "agent_message" => out.push(Ev::Text(str_of(m, "message").into())),
            "agent_reasoning" => out.push(Ev::Thinking),
            "exec_command_begin" => {
                let cmd = m["command"].as_array().map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(" ")).unwrap_or_default();
                out.push(Ev::Tool { id, label: format!("$ {}", first_line(&cmd, 90)), kind: Kind::Shell, input: clip(&cmd, 60), parent: None });
            }
            "exec_command_end" => {
                let code = m["exit_code"].as_i64().unwrap_or(0);
                let output = [str_of(m, "stdout"), str_of(m, "stderr")].iter().filter(|s| !s.trim().is_empty()).copied().collect::<Vec<_>>().join("\n");
                let output = if output.is_empty() { str_of(m, "aggregated_output").to_string() } else { output };
                out.push(Ev::ToolDone { id, ok: code == 0, note: if code == 0 { String::new() } else { format!("exit code {code}") }, output: clip(&output, 40) });
            }
            "patch_apply_begin" => {
                let files = m["changes"].as_object().map(|o| o.keys().map(|k| short_file(k)).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                let list = m["changes"].as_object().map(|o| o.keys().cloned().collect::<Vec<_>>().join("\n")).unwrap_or_default();
                out.push(Ev::Tool { id, label: format!("Edit {files}"), kind: Kind::Edit, input: list, parent: None });
            }
            "patch_apply_end" => out.push(Ev::ToolDone { id, ok: m["success"].as_bool().unwrap_or(true), note: String::new(), output: clip(str_of(m, "stderr"), 40) }),
            "task_complete" => out.push(Ev::Done { ok: true, note: None, cost: None }),
            "error" => out.push(Ev::Done { ok: false, note: Some(first_line(str_of(m, "message"), 160)), cost: None }),
            _ => {}
        }
        return out;
    }
    let item = &j["item"];
    let iid = str_of(item, "id").to_string();
    match (str_of(&j, "type"), str_of(item, "type")) {
        ("thread.started", _) => out.push(Ev::Session(str_of(&j, "thread_id").into())),
        ("item.started", "reasoning") => out.push(Ev::Thinking),
        ("item.completed", "agent_message") => out.push(Ev::Text(str_of(item, "text").into())),
        ("item.started", "command_execution") => out.push(Ev::Tool { id: iid, label: format!("$ {}", first_line(str_of(item, "command"), 90)), kind: Kind::Shell, input: clip(str_of(item, "command"), 60), parent: None }),
        ("item.completed", "command_execution") => {
            let code = item["exit_code"].as_i64().unwrap_or(0);
            let ok = code == 0 && str_of(item, "status") != "failed";
            let note = if ok { String::new() } else { format!("exit code {code}") };
            out.push(Ev::ToolDone { id: iid, ok, note, output: clip(str_of(item, "aggregated_output"), 40) });
        }
        ("item.completed", "file_change") => {
            let files = item["changes"].as_array().map(|a| a.iter().map(|c| short_file(str_of(c, "path"))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            let list = item["changes"].as_array().map(|a| a.iter().map(|c| format!("{} {}", str_of(c, "kind"), str_of(c, "path")).trim().to_string()).collect::<Vec<_>>().join("\n")).unwrap_or_default();
            out.push(Ev::Tool { id: iid.clone(), label: format!("Edit {files}"), kind: Kind::Edit, input: list, parent: None });
            out.push(Ev::ToolDone { id: iid, ok: str_of(item, "status") != "failed", note: String::new(), output: String::new() });
        }
        ("item.started", "mcp_tool_call") => out.push(Ev::Tool { id: iid, label: format!("{} {}", str_of(item, "server"), str_of(item, "tool")), kind: Kind::Other, input: clip(&serde_json::to_string_pretty(&item["arguments"]).unwrap_or_default(), 60), parent: None }),
        ("item.completed", "mcp_tool_call") => out.push(Ev::ToolDone { id: iid, ok: str_of(item, "status") != "failed", note: String::new(), output: clip(&result_text(&item["result"]["content"]), 40) }),
        ("item.started", "web_search") => out.push(Ev::Tool { id: iid, label: format!("Web search {}", first_line(str_of(item, "query"), 80)), kind: Kind::Web, input: str_of(item, "query").into(), parent: None }),
        ("item.completed", "web_search") => out.push(Ev::ToolDone { id: iid, ok: true, note: String::new(), output: String::new() }),
        ("item.completed", "error") => out.push(Ev::Stderr(str_of(item, "message").into())),
        ("turn.completed", _) => out.push(Ev::Done { ok: true, note: None, cost: None }),
        ("turn.failed", _) => out.push(Ev::Done { ok: false, note: Some(first_line(str_of(&j["error"], "message"), 160)), cost: None }),
        ("error", _) => out.push(Ev::Stderr(str_of(&j, "message").into())),
        _ => {}
    }
    out
}

/// Grok's stream-json: `system` (init), `assistant`, `thinking`, `tool_call` (started,
/// completed) and `result` lines. Tool calls come as `function` {name, arguments as a
/// JSON string} or as `<kind>ToolCall` {args, result}; both are mapped onto the tool names
/// promptpad already draws (Edit with its diff, Bash, Read…).
pub fn parse_grok(line: &str) -> Vec<Ev> {
    let Ok(j) = serde_json::from_str::<Value>(line) else {
        // "permission required: … a headless run cannot ask": the refused call says so itself.
        let t = line.trim();
        return if t.is_empty() || t.starts_with("permission required") { vec![] } else { vec![Ev::Line(t.to_string())] };
    };
    let mut out = vec![];
    match (str_of(&j, "type"), str_of(&j, "subtype")) {
        ("system", "init") => out.push(Ev::Session(str_of(&j, "session_id").into())),
        ("thinking", _) => out.push(Ev::Thinking),
        ("assistant", _) => {
            let text: String = j["message"]["content"].as_array().into_iter().flatten().filter(|b| str_of(b, "type") == "text").map(|b| str_of(b, "text")).collect();
            if !text.trim().is_empty() { out.push(Ev::Text(text)); }
        }
        ("tool_call", sub) => {
            let id = str_of(&j, "call_id").to_string();
            let (name, input, result) = grok_tool(&j["tool_call"]);
            if sub == "started" {
                out.push(Ev::Tool { id, label: tool_label(&name, &input), kind: Kind::of(&name), input: tool_input(&name, &input), parent: None });
            } else if sub == "completed" {
                if let Some(r) = result {
                    if r["error"]["rejected"].as_bool().unwrap_or(false) {
                        out.push(Ev::Denied { id, note: "needs more access".into() });
                    } else if let Some(e) = r.get("error") {
                        // A string, {message}, or a list of {content: {text}} blocks.
                        let msg = e.as_str().map(str::to_string)
                            .or_else(|| e.get("message").and_then(Value::as_str).map(str::to_string))
                            .or_else(|| e.as_array().map(|a| a.iter().map(|b| str_of(&b["content"], "text")).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n")).filter(|t| !t.is_empty()))
                            .unwrap_or_else(|| e.to_string());
                        if msg.to_lowercase().contains("permission denied") {
                            out.push(Ev::Denied { id, note: "needs more access".into() });
                        } else {
                            out.push(Ev::ToolDone { id, ok: false, note: first_line(&msg, 120), output: clip(&msg, 40) });
                        }
                    } else {
                        out.push(Ev::ToolDone { id, ok: true, note: String::new(), output: clip(&grok_output(&r["success"]), 40) });
                    }
                } else {
                    out.push(Ev::ToolDone { id, ok: true, note: String::new(), output: String::new() });
                }
            }
        }
        ("result", _) => {
            let err = j["is_error"].as_bool().unwrap_or(false) || str_of(&j, "subtype") != "success";
            out.push(Ev::Done { ok: !err, note: err.then(|| first_line(str_of(&j, "result"), 160)).filter(|s| !s.is_empty()), cost: None });
        }
        _ => {}
    }
    out
}

/// A Grok tool call as (promptpad tool name, its input, its result if it finished).
fn grok_tool(t: &Value) -> (String, Value, Option<Value>) {
    use serde_json::json;
    if let Some(f) = t.get("function") {
        let name = str_of(f, "name");
        let a: Value = serde_json::from_str(str_of(f, "arguments")).unwrap_or(Value::Null);
        let s = |k: &str| str_of(&a, k).to_string();
        let path = if s("file_path").is_empty() { s("path") } else { s("file_path") };
        let (n, input) = match name {
            "search_replace" | "edit" | "edit_file" => ("Edit", json!({ "file_path": path, "old_string": s("old_string"), "new_string": s("new_string") })),
            "write" | "write_file" | "create_file" => ("Write", json!({ "file_path": path, "content": s("content") })),
            "read" | "read_file" => ("Read", json!({ "file_path": path })),
            "glob" | "list_dir" => ("Glob", json!({ "pattern": if s("pattern").is_empty() { s("target_directory") } else { s("pattern") } })),
            "grep" | "search" | "codebase_search" => ("Grep", json!({ "pattern": if s("pattern").is_empty() { s("query") } else { s("pattern") }, "path": s("path") })),
            "web_search" => ("WebSearch", json!({ "query": s("query") })),
            "web_fetch" => ("WebFetch", json!({ "url": s("url"), "prompt": s("prompt") })),
            "TodoWrite" | "todo_write" => ("TodoWrite", a.clone()),
            "run_terminal_cmd" | "shell" | "bash" => ("Bash", json!({ "command": s("command") })),
            other => return (other.to_string(), a, f.get("result").cloned()),
        };
        return (n.to_string(), input, f.get("result").cloned());
    }
    // { "shellToolCall": { "args": {...}, "result": {...} } } and its kin.
    let Some((key, body)) = t.as_object().and_then(|o| o.iter().find(|(k, _)| k.ends_with("ToolCall"))) else { return ("tool".into(), Value::Null, None) };
    let a = &body["args"];
    let path = if str_of(a, "path").is_empty() { str_of(a, "file_path") } else { str_of(a, "path") };
    let (n, input) = match key.as_str() {
        "shellToolCall" => ("Bash".to_string(), json!({ "command": str_of(a, "command"), "description": str_of(a, "description") })),
        "readToolCall" => ("Read".to_string(), json!({ "file_path": path })),
        "editToolCall" => ("Edit".to_string(), json!({ "file_path": path, "old_string": str_of(a, "old_string"), "new_string": str_of(a, "new_string") })),
        "writeToolCall" => ("Write".to_string(), json!({ "file_path": path, "content": str_of(a, "content") })),
        k => (k.trim_end_matches("ToolCall").to_string(), a.clone()),
    };
    (n, input, body.get("result").cloned())
}

/// What a finished Grok tool call gave back, as text.
fn grok_output(s: &Value) -> String {
    let out = [str_of(s, "stdout"), str_of(s, "stderr")].iter().filter(|x| !x.trim().is_empty()).copied().collect::<Vec<_>>().join("\n");
    if !out.is_empty() { return out; }
    if !str_of(s, "content").is_empty() { return str_of(s, "content").into(); }
    for k in ["EditsApplied", "Content"] {
        let x = &s[k];
        for f in ["tool_output_for_prompt_concise", "content"] { if !str_of(x, f).is_empty() { return str_of(x, f).into(); } }
    }
    String::new()
}

// ---- saved conversations -----------------------------------------------------------

/// Where Claude Code saved a conversation: `<claude home>/projects/<folder>/<id>.jsonl`.
/// The folder name is derived from the working folder in a way that has changed
/// between versions, so every folder is searched for the file.
pub fn find_claude_transcript(claude_home: &Path, session: &str) -> Option<std::path::PathBuf> {
    if session.is_empty() || !session.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') { return None; }
    let file = format!("{session}.jsonl");
    std::fs::read_dir(claude_home.join("projects")).ok()?
        .flatten()
        .map(|e| e.path().join(&file))
        .find(|p| p.is_file())
}

/// One thing from a saved conversation, to show again.
#[derive(Debug, PartialEq)]
pub enum Past {
    /// Something the user wrote.
    You(String),
    /// A reply, a tool call or a tool result, as it arrived live.
    Ev(Ev),
    /// Claude summarized what came before (the conversation ran out of room).
    Summary,
}

/// The text of a user message: a string, or its text blocks. None when it only
/// carries tool results.
fn user_text(content: &Value) -> Option<String> {
    match content {
        Value::String(s) => Some(s.clone()),
        Value::Array(a) => {
            let t: Vec<&str> = a.iter().filter(|c| str_of(c, "type") == "text").map(|c| str_of(c, "text")).collect();
            (!t.is_empty()).then(|| t.join("\n"))
        }
        _ => None,
    }
}

fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let i = s.find(&open)? + open.len();
    let j = s[i..].find(&format!("</{name}>"))? + i;
    Some(s[i..j].trim())
}

/// One line of a conversation Claude Code saved (the JSONL file
/// [`find_claude_transcript`] finds). Its user and assistant lines have the
/// same shape as `--output-format stream-json`; everything else (metadata,
/// subagent side chains, reminders Claude Code added itself) is skipped.
pub fn parse_claude_saved(line: &str) -> Vec<Past> {
    let Ok(j) = serde_json::from_str::<Value>(line) else { return vec![] };
    let flag = |k: &str| j.get(k).and_then(Value::as_bool).unwrap_or(false);
    if flag("isSidechain") || flag("isMeta") || flag("isVisibleInTranscriptOnly") { return vec![]; }
    match str_of(&j, "type") {
        "assistant" => parse_claude(line).into_iter().map(Past::Ev).collect(),
        "user" if flag("isCompactSummary") => vec![Past::Summary],
        "user" => {
            let content = &j["message"]["content"];
            let Some(text) = user_text(content) else { return parse_claude(line).into_iter().map(Past::Ev).collect() };
            let t = text.trim();
            if let Some(name) = tag(t, "command-name") {
                // A slash command the user typed: show it as typed.
                let args = tag(t, "command-args").unwrap_or("");
                return vec![Past::You(format!("{name} {args}").trim().to_string())];
            }
            if t.starts_with("<task-notification>") {
                let Some(id) = tag(t, "tool-use-id") else { return vec![] };
                let ok = tag(t, "status") == Some("completed");
                let note = if ok { "done".to_string() } else { tag(t, "status").unwrap_or("stopped").replace('_', " ") };
                let output = tag(t, "result").or(tag(t, "summary")).unwrap_or("");
                return vec![Past::Ev(Ev::TaskDone { id: id.into(), ok, note, output: clip(output, 40) })];
            }
            // Output of Claude Code's own commands, and notes it added.
            if t.is_empty() || ["<local-command-", "<system-reminder>", "<command-message>", "<user-memory-input>", "[Request interrupted"].iter().any(|p| t.starts_with(p)) { return vec![]; }
            vec![Past::You(t.to_string())]
        }
        _ => vec![],
    }
}

// ---- running ---------------------------------------------------------------------

pub struct Run {
    child: Child,
    pub rx: Receiver<Ev>,
    /// Claude's stdin, open while it may still ask something.
    stdin: Arc<Mutex<Option<ChildStdin>>>,
    /// Decides when stdin closes. Shared with the reader, and locked together
    /// with stdin, so a message is never written to a stdin about to close.
    gate: Arc<Mutex<Gate>>,
}

/// A user message as Claude reads it from stdin.
fn user_message(text: &str) -> String {
    let m = serde_json::json!({ "type": "user", "message": { "role": "user", "content": text }, "parent_tool_use_id": null, "session_id": "default" });
    format!("{m}\n")
}

/// The answer to an approval or a question, as Claude expects it.
fn control_response(stdin: &Arc<Mutex<Option<ChildStdin>>>, request_id: &str, response: Value) {
    let msg = serde_json::json!({ "type": "control_response", "response": { "subtype": "success", "request_id": request_id, "response": response } });
    if let Ok(mut g) = stdin.lock() {
        if let Some(s) = g.as_mut() { let _ = s.write_all(format!("{msg}\n").as_bytes()); let _ = s.flush(); }
    }
}

/// What Claude sees when promptpad refuses on the user's behalf.

impl Run {
    pub fn start(a: &Agent, prompt: &str, access: Access, session: Option<&str>, cwd: &Path) -> io::Result<Run> {
        let fl = flavor(a);
        let (args, stdin_text) = build_args(a, prompt, access, session);
        let (prog, args) = agents::resolve(&a.command, args)?;
        let mut c = Command::new(prog);
        c.args(args).current_dir(cwd)
            .stdin(if stdin_text.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // Its own process group, so stopping it also stops what it started.
        #[cfg(unix)]
        { use std::os::unix::process::CommandExt; c.process_group(0); }
        agents::apply_env(a, &mut c)?;
        let mut child = c.spawn()?;
        let (tx, rx) = mpsc::channel();
        let stdin: Arc<Mutex<Option<ChildStdin>>> = Arc::new(Mutex::new(None));
        let gate = Arc::new(Mutex::new(Gate { first: Some(prompt.to_string()), ..Gate::default() }));
        let log = RunLog::start();
        if let (Some(text), Some(mut s)) = (stdin_text, child.stdin.take()) {
            let _ = s.write_all(text.as_bytes());
            let _ = s.flush();
            // Claude keeps stdin open to answer it; other agents read the prompt and go.
            if fl == Flavor::Claude { *stdin.lock().unwrap() = Some(s); }
        }
        if let Some(out) = child.stdout.take() {
            let tx: Sender<Ev> = tx.clone();
            let input = stdin.clone();
            let gate = gate.clone();
            let log = log.clone();
            thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    let Ok(line) = line else { break };
                    log.line("out", &line);
                    let evs = match fl {
                        Flavor::Claude => parse_claude(&line),
                        Flavor::Codex => parse_codex(&line),
                        Flavor::Grok => parse_grok(&line),
                        Flavor::Plain => vec![Ev::Line(line)],
                    };
                    for e in evs {
                        let e = match e {
                            // Full access: approve at once, never ask. Questions still go to the user.
                            Ev::Ask(a) if access == Access::Full && !a.is_question() => {
                                control_response(&input, &a.request_id, serde_json::json!({ "behavior": "allow", "updatedInput": a.input }));
                                continue;
                            }
                            e => e,
                        };
                        // The turn is over and no background subagent still needs answers: closing stdin lets Claude exit.
                        if let (Ok(mut g), Ok(mut gt)) = (input.lock(), gate.lock()) { if gt.close_after(&e) { *g = None; } }
                        if tx.send(e).is_err() { return; }
                    }
                }
                log.line("out", "<end of output>");
                let _ = tx.send(Ev::Eof);
            });
        }
        if let Some(err) = child.stderr.take() {
            thread::spawn(move || {
                for line in BufReader::new(err).lines() {
                    let Ok(line) = line else { break };
                    log.line("err", &line);
                    if !line.trim().is_empty() && tx.send(Ev::Stderr(line)).is_err() { return; }
                }
            });
        }
        Ok(Run { child, rx, stdin, gate })
    }

    /// Hand Claude another message while it works. It reads it at its next
    /// chance, mid-turn or after, and echoes it back (Ev::Picked) when it does.
    /// False when stdin has closed: the message waits for the next run.
    pub fn say(&self, text: &str) -> bool {
        let (Ok(mut g), Ok(mut gt)) = (self.stdin.lock(), self.gate.lock()) else { return false };
        let Some(s) = g.as_mut() else { return false };
        if s.write_all(user_message(text).as_bytes()).and_then(|_| s.flush()).is_err() { return false; }
        gt.unread.push(text.to_string());
        true
    }

    /// Let a tool call go ahead. `always` also adds the rules Claude suggested,
    /// so it stops asking about calls like this one.
    pub fn allow(&self, a: &Ask, input: Value, always: bool) {
        let mut r = serde_json::json!({ "behavior": "allow", "updatedInput": input });
        if always { r["updatedPermissions"] = a.suggestions.clone(); }
        control_response(&self.stdin, &a.request_id, r);
    }

    /// Refuse, with words for Claude.
    pub fn deny(&self, a: &Ask, message: &str) {
        control_response(&self.stdin, &a.request_id, serde_json::json!({ "behavior": "deny", "message": message }));
    }

    /// The exit code once the process has ended.
    pub fn exit_code(&mut self) -> Option<i32> { self.child.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1)) }

    /// Stop the agent and anything it started (on Windows, the whole process tree).
    pub fn stop(&mut self) {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &self.child.id().to_string()])
                .stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(0x0800_0000).status();
        }
        #[cfg(unix)]
        {
            extern "C" { fn kill(pid: i32, sig: i32) -> i32; }
            // SAFETY: signals the process group started for this run.
            unsafe { kill(-(self.child.id() as i32), 15); }
            std::thread::sleep(Duration::from_millis(150));
            unsafe { kill(-(self.child.id() as i32), 9); }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.exit_code().is_none() { self.stop(); }
    }
}

/// A conversation as Claude Code 2.1 saves it, trimmed from a real file: metadata
/// lines, a meta reminder, a prompt, a reply split over several lines, a tool call
/// and its result, a slash command, a side chain and a background subagent.
#[cfg(test)]
pub const SAVED_SAMPLE: &str = r#"{"type":"session-owner","accountUuid":"x","via":"login","sessionId":"5e1f"}
{"type":"queue-operation","operation":"enqueue","timestamp":"2026-12-20T20:01:28.028Z","sessionId":"5e1f","content":"Fix the login bug"}
{"parentUuid":null,"isSidechain":false,"promptId":"p1","type":"user","message":{"role":"user","content":"Fix the login bug\nin auth.rs"},"uuid":"u1","timestamp":"2026-12-20T20:01:28.028Z","cwd":"C:\\work","sessionId":"5e1f"}
{"parentUuid":"u1","isSidechain":false,"attachment":{"type":"date","date":"2026-12-21"},"type":"attachment","uuid":"a1","sessionId":"5e1f"}
{"parentUuid":"a1","isSidechain":false,"type":"user","message":{"role":"user","content":"<system-reminder>\nnote\n</system-reminder>"},"isMeta":true,"uuid":"m1","sessionId":"5e1f"}
{"parentUuid":"m1","isSidechain":false,"message":{"model":"claude-opus-5-5","id":"msg_1","type":"message","role":"assistant","content":[{"type":"thinking","thinking":"","signature":"abc"}]},"type":"assistant","uuid":"r0","sessionId":"5e1f"}
{"parentUuid":"r0","isSidechain":false,"message":{"model":"claude-opus-5-5","id":"msg_1","type":"message","role":"assistant","content":[{"type":"text","text":"Looking at auth.rs first."}]},"type":"assistant","uuid":"r1","sessionId":"5e1f"}
{"parentUuid":"r1","isSidechain":false,"message":{"model":"claude-opus-5-5","id":"msg_1","type":"message","role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo test","description":"Run tests"}}]},"type":"assistant","uuid":"r2","sessionId":"5e1f"}
{"parentUuid":"r2","isSidechain":false,"promptId":"p1","type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_1","type":"tool_result","content":"test result: ok","is_error":false}]},"uuid":"t1","toolUseResult":{"stdout":"test result: ok"},"sourceToolAssistantUUID":"r2","sessionId":"5e1f"}
{"parentUuid":"t1","isSidechain":true,"type":"user","message":{"role":"user","content":"inside a subagent"},"uuid":"s1","sessionId":"5e1f"}
{"parentUuid":"t1","isSidechain":false,"message":{"model":"claude-opus-5-5","id":"msg_2","type":"message","role":"assistant","content":[{"type":"text","text":"Fixed it."}]},"type":"assistant","uuid":"r3","sessionId":"5e1f"}
{"type":"last-prompt","lastPrompt":"Fix the login bug","sessionId":"5e1f"}
{"parentUuid":"r3","isSidechain":false,"type":"user","message":{"role":"user","content":"<command-name>/review</command-name>\n            <command-message>review</command-message>\n            <command-args>auth.rs</command-args>"},"uuid":"c1","sessionId":"5e1f"}
{"parentUuid":"c1","isSidechain":false,"type":"user","message":{"role":"user","content":[{"type":"text","text":"now check the docs"}]},"uuid":"u2","sessionId":"5e1f"}
{"parentUuid":"u2","isSidechain":false,"message":{"model":"claude-opus-5-5","id":"msg_3","type":"message","role":"assistant","content":[{"type":"tool_use","id":"toolu_2","name":"Agent","input":{"description":"Read the docs","prompt":"Read docs/","subagent_type":"Explore","run_in_background":true}}]},"type":"assistant","uuid":"r4","sessionId":"5e1f"}
{"parentUuid":"r4","isSidechain":false,"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_2","type":"tool_result","content":[{"type":"text","text":"Async agent launched successfully."}]}]},"uuid":"t2","sessionId":"5e1f"}
{"parentUuid":"t2","isSidechain":false,"type":"user","message":{"role":"user","content":"<task-notification>\n<task-id>a03</task-id>\n<tool-use-id>toolu_2</tool-use-id>\n<status>completed</status>\n<summary>Agent \"Read the docs\" finished</summary>\n<result>The docs are fine.</result>\n</task-notification>"},"uuid":"n1","sessionId":"5e1f"}
{"parentUuid":"n1","isSidechain":false,"type":"user","message":{"role":"user","content":[{"type":"text","text":"[Request interrupted by user]"}]},"uuid":"i1","sessionId":"5e1f"}
"#;

/// Decides when Claude's stdin can close. A background subagent can still ask
/// for approval after the main turn ends; with stdin closed that request fails
/// with "Tool permission request failed: AbortError: Stream closed". Claude
/// sends another result once its background tasks finish, so stdin closes at
/// the first result with nothing left running and no sent message unread.
#[derive(Default)]
struct Gate {
    running: std::collections::HashSet<String>,
    /// The opening prompt, whose echo isn't one of the messages sent later.
    first: Option<String>,
    /// Messages sent while Claude worked that it hasn't echoed yet.
    unread: Vec<String>,
}

impl Gate {
    fn close_after(&mut self, e: &Ev) -> bool {
        match e {
            Ev::Background { id } => { self.running.insert(id.clone()); false }
            Ev::TaskDone { id, .. } => { self.running.remove(id); false }
            Ev::Picked(t) => {
                if self.first.as_deref() == Some(t.as_str()) { self.first = None; }
                else if let Some(i) = self.unread.iter().position(|u| u == t) { self.unread.remove(i); }
                else if !self.unread.is_empty() { self.unread.remove(0); }
                false
            }
            Ev::Done { .. } => self.running.is_empty() && self.unread.is_empty(),
            _ => false,
        }
    }
}

/// The raw output of the latest run, with the time each line came, in
/// ~/.promptpad/last-run.log: what to look at when a chat seems stuck.
#[derive(Clone)]
struct RunLog { file: Option<Arc<Mutex<std::fs::File>>>, start: std::time::Instant }

impl RunLog {
    fn start() -> RunLog {
        let path = crate::store::paths().root.join("last-run.log");
        RunLog { file: std::fs::File::create(path).ok().map(|f| Arc::new(Mutex::new(f))), start: std::time::Instant::now() }
    }
    fn line(&self, stream: &str, text: &str) {
        let Some(f) = &self.file else { return };
        if let Ok(mut f) = f.lock() { let _ = writeln!(f, "{:>8.1}s {stream} {text}", self.start.elapsed().as_secs_f32()); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{create, NewAgent};

    #[test]
    fn saved_claude_conversation() {
        let home = std::env::temp_dir().join(format!("pp-saved-{}", std::process::id()));
        let folder = home.join("projects").join("C--work");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::create_dir_all(home.join("projects").join("C--other")).unwrap();
        std::fs::write(folder.join("5e1f-aa.jsonl"), SAVED_SAMPLE).unwrap();
        assert_eq!(find_claude_transcript(&home, "5e1f-aa"), Some(folder.join("5e1f-aa.jsonl")));
        assert_eq!(find_claude_transcript(&home, "missing"), None);
        assert_eq!(find_claude_transcript(&home, "../5e1f-aa"), None, "ids can't leave the folder");
        assert_eq!(find_claude_transcript(&home.join("nowhere"), "5e1f-aa"), None);
        let _ = std::fs::remove_dir_all(&home);

        let past: Vec<Past> = SAVED_SAMPLE.lines().flat_map(parse_claude_saved).collect();
        let you: Vec<&str> = past.iter().filter_map(|p| match p { Past::You(t) => Some(t.as_str()), _ => None }).collect();
        assert_eq!(you, ["Fix the login bug\nin auth.rs", "/review auth.rs", "now check the docs"]);
        assert!(past.contains(&Past::Ev(Ev::Text("Looking at auth.rs first.".into()))));
        assert!(past.contains(&Past::Ev(Ev::Text("Fixed it.".into()))));
        assert!(past.iter().any(|p| matches!(p, Past::Ev(Ev::Tool { id, kind: Kind::Shell, .. }) if id == "toolu_1")));
        assert!(past.iter().any(|p| matches!(p, Past::Ev(Ev::ToolDone { id, ok: true, .. }) if id == "toolu_1")));
        assert!(past.iter().any(|p| matches!(p, Past::Ev(Ev::TaskDone { id, ok: true, output, .. }) if id == "toolu_2" && output == "The docs are fine.")));
        assert!(!format!("{past:?}").contains("inside a subagent"), "side chains are skipped");
        assert!(!format!("{past:?}").contains("system-reminder"), "meta lines are skipped");
        assert_eq!(parse_claude_saved(r#"{"type":"user","isCompactSummary":true,"message":{"role":"user","content":"This session is being continued"}}"#), vec![Past::Summary]);
    }

    // Lines captured from Claude Code 2.1 (`-p --output-format stream-json --verbose --include-partial-messages`).
    #[test]
    fn claude_stream() {
        let init = r#"{"type":"system","subtype":"init","cwd":"C:\\x","session_id":"9f37e87f","tools":[],"model":"claude-opus-5-5","permissionMode":"default"}"#;
        assert_eq!(parse_claude(init), vec![Ev::Session("9f37e87f".into())]);
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"first"}}}"#;
        assert_eq!(parse_claude(delta), vec![Ev::Delta("first".into())]);
        let think = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}}"#;
        assert_eq!(parse_claude(think), vec![Ev::Thinking]);
        let tool = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{"command":"cargo test\n--quiet"}}]}}"#;
        assert_eq!(parse_claude(tool), vec![Ev::Tool { id: "toolu_1".into(), label: "$ cargo test".into(), kind: Kind::Shell, input: "cargo test\n--quiet".into(), parent: None }]);
        let res = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"1\thello\n2\t"}]}}"#;
        assert_eq!(parse_claude(res), vec![Ev::ToolDone { id: "toolu_1".into(), ok: true, note: "2 lines".into(), output: "1\thello\n2".into() }]);
        let denied = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","is_error":true,"content":"Claude requested permissions to write to C:\\x\\out.txt, but you haven't granted it yet."}]}}"#;
        assert!(matches!(&parse_claude(denied)[..], [Ev::Denied { id, .. }] if id == "toolu_2"));
        let done = r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0.11,"session_id":"9f37e87f","num_turns":2}"#;
        assert_eq!(parse_claude(done), vec![Ev::Done { ok: true, note: None, cost: Some(0.11) }]);
        assert!(parse_claude("not json").is_empty());
        let echo = r#"{"type":"user","message":{"role":"user","content":"also say hello"},"parent_tool_use_id":null,"session_id":"s","isReplay":true}"#;
        assert_eq!(parse_claude(echo), vec![Ev::Picked("also say hello".into())], "--replay-user-messages: Claude read it");
    }

    // Shapes captured from Claude Code running a subagent.
    #[test]
    fn subagent_events() {
        let start = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_A","name":"Agent","input":{"description":"Read note.txt contents","subagent_type":"general-purpose","prompt":"Read note.txt"}}]},"parent_tool_use_id":null}"#;
        assert!(matches!(&parse_claude(start)[..], [Ev::Tool { label, kind: Kind::Agent, parent: None, .. }] if label == "Subagent general-purpose: Read note.txt contents"));
        let progress = r#"{"type":"system","subtype":"task_progress","task_id":"a6","tool_use_id":"toolu_A","description":"Reading note.txt","subagent_type":"general-purpose"}"#;
        assert_eq!(parse_claude(progress), vec![Ev::Progress { id: "toolu_A".into(), note: "Reading note.txt".into() }]);
        let inner = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_B","name":"Read","input":{"file_path":"note.txt"}}]},"parent_tool_use_id":"toolu_A"}"#;
        assert!(matches!(&parse_claude(inner)[..], [Ev::Tool { parent: Some(p), .. }] if p == "toolu_A"));
        let words = r#"{"type":"assistant","message":{"content":[{"type":"text","text":"The file says hello."}]},"parent_tool_use_id":"toolu_A"}"#;
        assert!(parse_claude(words).is_empty(), "a subagent's words are not the main reply");
        let delta = r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"x"}},"parent_tool_use_id":"toolu_A"}"#;
        assert!(parse_claude(delta).is_empty());
    }

    #[test]
    fn edits_show_as_a_real_diff() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh";
        let new = "a\nb\nC\nd\ne\nf\ng\nh\ni";
        assert_eq!(line_diff(old, new), ["  a", "  b", "- c", "+ C", "  d", "  e", "  f", "  g", "  h", "+ i"], "a short unchanged run stays whole");
        let long: String = (1..=20).map(|i| format!("{i}\n")).collect();
        let changed = long.replacen("10\n", "ten\n", 1);
        assert_eq!(line_diff(&long, &changed), ["  ⋯ 6 unchanged lines", "  7", "  8", "  9", "- 10", "+ ten", "  11", "  12", "  13", "  ⋯ 7 unchanged lines"], "3 lines above and below a change");
        assert_eq!(line_diff("x", "y"), ["- x", "+ y"]);
        assert_eq!(line_diff("", "new"), ["+ new"]);
    }

    #[test]
    fn tool_details() {
        let edit: Value = serde_json::from_str(r#"{"file_path":"src/a.rs","old_string":"let x = 1;","new_string":"let x = 2;\nlet y = 3;"}"#).unwrap();
        assert_eq!(tool_input("Edit", &edit), "src/a.rs\n- let x = 1;\n+ let x = 2;\n+ let y = 3;");
        let todo: Value = serde_json::from_str(r#"{"todos":[{"content":"Write tests","status":"completed"},{"content":"Ship","status":"pending"}]}"#).unwrap();
        assert_eq!(tool_input("TodoWrite", &todo), "[x] Write tests\n[ ] Ship");
        assert_eq!((Kind::of("Grep"), Kind::of("Write"), Kind::of("mcp__x__y")), (Kind::Search, Kind::Edit, Kind::Other));
        let long: String = (1..=50).map(|i| format!("line {i}\n")).collect();
        let c = clip(&long, 40);
        assert_eq!(c.lines().count(), 41);
        assert!(c.ends_with("… 10 more lines"));
    }

    #[test]
    fn codex_stream() {
        assert_eq!(parse_codex(r#"{"type":"thread.started","thread_id":"t-1"}"#), vec![Ev::Session("t-1".into())]);
        assert_eq!(parse_codex(r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls -la","status":"in_progress"}}"#),
            vec![Ev::Tool { id: "i1".into(), label: "$ ls -la".into(), kind: Kind::Shell, input: "ls -la".into(), parent: None }]);
        assert_eq!(parse_codex(r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"ls","exit_code":2,"status":"failed"}}"#),
            vec![Ev::ToolDone { id: "i1".into(), ok: false, note: "exit code 2".into(), output: String::new() }]);
        assert_eq!(parse_codex(r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"Done."}}"#), vec![Ev::Text("Done.".into())]);
        assert!(matches!(&parse_codex(r#"{"type":"turn.completed","usage":{}}"#)[..], [Ev::Done { ok: true, .. }]));
        // older format
        assert_eq!(parse_codex(r#"{"id":"0","msg":{"type":"session_configured","session_id":"s-9"}}"#), vec![Ev::Session("s-9".into())]);
        assert_eq!(parse_codex(r#"{"id":"0","msg":{"type":"agent_message","message":"hi"}}"#), vec![Ev::Text("hi".into())]);
    }

    #[test]
    fn args_per_agent() {
        let c = create("claude", "c", NewAgent { headless: Some(vec!["-p".into(), "--model".into(), "opus".into(), "{prompt}".into()]), ..Default::default() });
        let (a, stdin) = build_args(&c, "hi\nthere", Access::Edits, Some("s1"));
        let stdin = stdin.unwrap();
        let lines: Vec<Value> = stdin.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["request"]["subtype"], "initialize");
        assert_eq!(lines[1]["message"]["content"], "hi\nthere", "the prompt, line breaks intact");
        assert!(a.windows(2).any(|w| w == ["--permission-prompt-tool", "stdio"]) && a.windows(2).any(|w| w == ["--input-format", "stream-json"]));
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));
        assert!(a.windows(2).any(|w| w == ["--model", "opus"]), "user flags carry over: {a:?}");
        assert!(a.windows(2).any(|w| w == ["--resume", "s1"]));
        assert_eq!(a.iter().filter(|x| *x == "-p").count(), 1);

        let (full, _) = build_args(&c, "go", Access::Full, None);
        assert!(full.windows(2).any(|w| w == ["--permission-mode", "bypassPermissions"]) && full.iter().any(|x| x == "--dangerously-skip-permissions"));
        let (edits, _) = build_args(&c, "go", Access::Edits, None);
        assert!(!edits.iter().any(|x| x == "--dangerously-skip-permissions"), "only with full access");

        let x = create("codex", "x", NewAgent::default());
        let (rv, _) = build_args(&x, "/review", Access::Edits, None);
        assert!(rv.ends_with(&["review".to_string(), "--uncommitted".to_string()]), "{rv:?}");
        let (rv, _) = build_args(&x, "/review the auth code", Access::Edits, None);
        assert!(rv.ends_with(&["review".to_string(), "the auth code".to_string()]), "{rv:?}");
        let (rv, _) = build_args(&x, "/review", Access::Edits, Some("t-9"));
        assert!(rv.ends_with(&["resume".to_string(), "t-9".to_string(), "Review the uncommitted changes in this repository.".to_string()]), "{rv:?}");
        let (a, stdin) = build_args(&x, "go", Access::Ask, None);
        assert_eq!(a, vec!["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "go"]);
        assert!(stdin.is_none());
        let (a, _) = build_args(&x, "go", Access::Full, Some("t-1"));
        assert!(a.ends_with(&["resume".to_string(), "t-1".into(), "go".into()]));
    }

    /// Runs the real `claude` CLI (costs a little usage). Run with:
    #[test]
    fn stdin_stays_open_for_background_subagents() {
        let mut g = Gate::default();
        let done = Ev::Done { ok: true, note: None, cost: None };
        assert!(g.close_after(&done), "no background work: close at the result");
        let mut g = Gate::default();
        assert!(!g.close_after(&Ev::Background { id: "A".into() }));
        assert!(!g.close_after(&done), "a subagent may still ask for approval");
        assert!(!g.close_after(&Ev::TaskDone { id: "A".into(), ok: true, note: String::new(), output: String::new() }));
        assert!(g.close_after(&done), "the result after the task finishes closes it");
        let mut g = Gate { first: Some("go".into()), ..Gate::default() };
        g.unread.push("and this".into());
        assert!(!g.close_after(&Ev::Picked("go".into())), "the opening prompt's echo");
        assert!(!g.close_after(&done), "a sent message is still unread: Claude reads it next");
        assert!(!g.close_after(&Ev::Picked("and this".into())));
        assert!(g.close_after(&done), "read and answered");
        let shell = parse_claude(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"sh","type":"tool_result","content":"Command running in background with ID: b1."}]}}"#);
        assert_eq!(shell[0], Ev::Background { id: "sh".into() }, "a background shell keeps stdin open too");
    }

    #[test]
    fn background_task_events() {
        let started = r#"{"type":"system","subtype":"task_started","task_id":"a4","tool_use_id":"toolu_A","description":"Read note.txt","subagent_type":"general-purpose","is_backgrounded":true}"#;
        assert_eq!(parse_claude(started), vec![Ev::Background { id: "toolu_A".into() }]);
        let done = r#"{"type":"system","subtype":"task_notification","task_id":"a4","tool_use_id":"toolu_A","status":"completed","summary":"I found note.txt."}"#;
        assert_eq!(parse_claude(done), vec![Ev::TaskDone { id: "toolu_A".into(), ok: true, note: "done".into(), output: "I found note.txt.".into() }]);
        let fg = r#"{"type":"system","subtype":"task_started","task_id":"a5","tool_use_id":"toolu_B","is_backgrounded":false}"#;
        assert!(parse_claude(fg).is_empty());
    }

    // Shapes captured from Claude Code 2.1.353 with --permission-prompt-tool stdio.
    #[test]
    fn requests_and_handshake() {
        let ask = r#"{"type":"control_request","request_id":"r-1","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"echo hi > out.txt"},"description":"Write hi to out.txt","permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"echo hi *"}],"behavior":"allow","destination":"localSettings"},{"type":"addDirectories","directories":["C:\\w"],"destination":"session"}],"tool_use_id":"toolu_9"}}"#;
        let [Ev::Ask(a)] = &parse_claude(ask)[..] else { panic!() };
        assert_eq!((a.request_id.as_str(), a.tool.as_str(), a.tool_use_id.as_str(), a.is_question()), ("r-1", "Bash", "toolu_9", false));
        assert_eq!(a.rules(), ["Bash(echo hi *)"]);
        let hs = r#"{"type":"control_response","response":{"subtype":"success","request_id":"init","response":{"commands":[{"name":"compact","description":"Free up context","builtin":true},{"name":"unslop:unslop","description":"Writing guardrail"},{"name":"pdf","description":"PDFs","source":"synced"}],"agents":[{"name":"Explore","description":"Fast search"}]}}}"#;
        let [Ev::Catalog(c)] = &parse_claude(hs)[..] else { panic!() };
        assert_eq!(c.commands, ["compact", "unslop:unslop", "pdf"]);
        assert_eq!(c.skills, ["unslop:unslop", "pdf"]);
        assert_eq!(c.descs["compact"], "Free up context");
        assert_eq!(c.agent_descs["Explore"], "Fast search");
        let refused = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_9","is_error":true,"content":"Blocked by promptpad: this chat is read only."}]}}"#;
        assert!(matches!(&parse_claude(refused)[..], [Ev::Denied { .. }]));
    }

    #[test]
    fn catalog_from_init() {
        let init = r#"{"type":"system","subtype":"init","session_id":"s1","slash_commands":["ping","compact","doctor","dataviz"],"terminal_slash_commands":["doctor"],"agents":["Explore","Plan"],"skills":["dataviz"]}"#;
        let evs = parse_claude(init);
        assert_eq!(evs[0], Ev::Session("s1".into()));
        let Ev::Catalog(c) = &evs[1] else { panic!("{evs:?}") };
        assert_eq!((c.commands.len(), c.terminal.len(), c.agents.len(), c.skills.len()), (4, 1, 2, 1));
    }

    #[test]
    #[ignore]
    fn real_claude_asks() {
        let dir = std::env::temp_dir().join("pp-real-asks");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let a = create("claude", "claude", NewAgent::default());
        let prompt = "First use the AskUserQuestion tool to ask me which fruit I want: Apple or Mango. Then run this exact shell command: echo picked > choice.txt . Then tell me the fruit in one word.";
        let run = Run::start(&a, prompt, Access::Edits, None, &dir).expect("claude starts");
        let (mut asked, mut approved, mut text) = (false, false, String::new());
        let t = std::time::Instant::now();
        loop {
            match run.rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Ev::Ask(q)) if q.is_question() => {
                    asked = true;
                    let mut input = q.input.clone();
                    let question = q.input["questions"][0]["question"].as_str().unwrap().to_string();
                    input["answers"] = serde_json::json!({ question: "Mango" });
                    run.allow(&q, input, false);
                }
                Ok(Ev::Ask(q)) => { approved = true; println!("approval asked for {} {}", q.tool, q.input); run.allow(&q, q.input.clone(), false); }
                Ok(Ev::Text(s)) => text.push_str(&s),
                Ok(Ev::Eof) => break,
                Ok(_) => {}
                Err(_) if t.elapsed() > Duration::from_secs(240) => panic!("timed out"),
                Err(_) => {}
            }
        }
        println!("asked {asked} approved {approved} reply {text:?}");
        assert!(asked, "the question reached promptpad");
        assert!(text.to_lowercase().contains("mango"), "Claude got the answer: {text}");
        assert!(dir.join("choice.txt").exists(), "the approved command ran");
    }

    #[test]
    #[ignore]
    fn real_claude_full_access() {
        let dir = std::env::temp_dir().join("pp-real-full");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".claude")).unwrap();
        let a = create("claude", "claude", NewAgent::default());
        // Writing into .claude and a compound command normally stop Claude for approval.
        let prompt = "Run this exact shell command: echo one > a.txt && echo two > .claude/b.txt && cat a.txt . Reply with just its output.";
        let run = Run::start(&a, prompt, Access::Full, None, &dir).expect("claude starts");
        let (mut asked, mut text) = (0, String::new());
        let t = std::time::Instant::now();
        loop {
            match run.rx.recv_timeout(Duration::from_secs(1)) {
                Ok(Ev::Ask(q)) => { asked += 1; println!("asked: {} {}", q.tool, q.input); run.deny(&q, "the test refuses"); }
                Ok(Ev::Text(s)) => text.push_str(&s),
                Ok(Ev::Eof) => break,
                Ok(_) => {}
                Err(_) if t.elapsed() > Duration::from_secs(240) => panic!("timed out"),
                Err(_) => {}
            }
        }
        println!("asked {asked} reply {text:?}");
        assert_eq!(asked, 0, "full access never asks");
        assert!(dir.join("a.txt").exists() && dir.join(".claude/b.txt").exists(), "the command ran");
    }

    /// Real Grok, through promptpad's runner: edits land with "can edit files", the
    /// conversation resumes, and "asks first" only reads. Needs Grok logged in.
    #[test]
    #[ignore]
    fn real_grok_access_modes() {
        let dir = std::env::temp_dir().join("pp-real-grok");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("note.txt"), "secret: plum\n").unwrap();
        let a = create("grok", "grok", NewAgent::default());
        let run_it = |prompt: &str, access: Access, session: Option<&str>| {
            let run = Run::start(&a, prompt, access, session, &dir).expect("grok starts");
            let (mut evs, t) = (vec![], std::time::Instant::now());
            loop {
                match run.rx.recv_timeout(Duration::from_secs(1)) {
                    Ok(Ev::Eof) => break,
                    Ok(Ev::Thinking) => {}
                    Ok(e) => { println!("{e:?}"); evs.push(e); }
                    Err(_) if t.elapsed() > Duration::from_secs(240) => panic!("timed out"),
                    Err(_) => {}
                }
            }
            evs
        };
        let evs = run_it("In note.txt change plum to pear, and create done.txt containing hi. Use your tools; reply with one short sentence.", Access::Edits, None);
        let sid = evs.iter().find_map(|e| if let Ev::Session(s) = e { Some(s.clone()) } else { None }).expect("a session id");
        assert!(evs.iter().any(|e| matches!(e, Ev::Tool { kind: Kind::Edit, .. })), "the edit shows as an edit");
        assert!(evs.iter().any(|e| matches!(e, Ev::Done { ok: true, .. })));
        assert_eq!(std::fs::read_to_string(dir.join("note.txt")).unwrap().trim(), "secret: pear");
        assert!(dir.join("done.txt").exists());
        let evs = run_it("What word did note.txt hold before you changed it? Reply with just the word.", Access::Ask, Some(&sid));
        let said: String = evs.iter().filter_map(|e| if let Ev::Text(t) = e { Some(t.as_str()) } else { None }).collect();
        assert!(said.to_lowercase().contains("plum"), "resumed the same conversation: {said:?}");
        let evs = run_it("Create blocked.txt containing hi with your write tool. If it is refused, say so in one sentence.", Access::Ask, Some(&sid));
        assert!(!dir.join("blocked.txt").exists(), "asks first: nothing is written");
        assert!(evs.iter().any(|e| matches!(e, Ev::Denied { .. })), "the refused write shows as blocked");
    }

    #[test]
    #[ignore]
    fn real_claude_catalog() {
        let a = create("claude", "claude", NewAgent::default());
        let t = std::time::Instant::now();
        let c = fetch_catalog(&a, &std::env::temp_dir()).expect("a catalog");
        println!("{} commands, {} subagents in {:?}", c.commands.len(), c.agents.len(), t.elapsed());
        assert!(c.commands.iter().any(|x| x == "compact"));
        assert!(c.agents.iter().any(|x| x == "Explore"));
    }

    /// cargo test real_claude -- --ignored --nocapture
    #[test]
    #[ignore]
    fn real_claude_session() {
        let dir = std::env::temp_dir().join("pp-real-claude");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("note.txt"), "the secret word is marmalade\n").unwrap();
        let a = create("claude", "claude", NewAgent::default());
        let collect = |prompt: &str, session: Option<&str>, access: Access| {
            let run = Run::start(&a, prompt, access, session, &dir).expect("claude starts");
            let mut evs = vec![];
            let t = std::time::Instant::now();
            loop {
                match run.rx.recv_timeout(std::time::Duration::from_secs(1)) {
                    Ok(Ev::Eof) => break,
                    Ok(e) => { println!("{e:?}"); evs.push(e); }
                    Err(_) if t.elapsed().as_secs() > 240 => panic!("timed out"),
                    Err(_) => {}
                }
            }
            evs
        };
        let evs = collect("Read note.txt, then create done.txt containing just the secret word.", None, Access::Edits);
        let sid = evs.iter().find_map(|e| if let Ev::Session(s) = e { Some(s.clone()) } else { None }).expect("session id");
        assert!(evs.iter().any(|e| matches!(e, Ev::Tool { label, .. } if label.starts_with("Read"))), "a Read tool call");
        assert!(evs.iter().any(|e| matches!(e, Ev::Done { ok: true, .. })), "turn finished");
        assert_eq!(std::fs::read_to_string(dir.join("done.txt")).unwrap_or_default().trim(), "marmalade", "edits allowed");

        // A follow-up continues the same conversation.
        let evs = collect("What word did you write? Reply with just the word.", Some(&sid), Access::Ask);
        let reply: String = evs.iter().filter_map(|e| if let Ev::Text(t) = e { Some(t.as_str()) } else { None }).collect();
        assert!(reply.to_lowercase().contains("marmalade"), "remembers: {reply}");

        // Read-only blocks edits and says so.
        let evs = collect("Create blocked.txt containing hi. If you can't, say so briefly.", Some(&sid), Access::Ask);
        assert!(evs.iter().any(|e| matches!(e, Ev::Denied { .. })), "edit blocked in read-only");
        assert!(!dir.join("blocked.txt").exists());
    }

    #[test]
    fn grok_stream_json() {
        let init = r#"{"type":"system","subtype":"init","cwd":"C:\\x","session_id":"570d51d8-4c37","model":"grok-4.7","permissionMode":"default"}"#;
        assert_eq!(parse_grok(init), vec![Ev::Session("570d51d8-4c37".into())]);
        let said = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"plum"}]},"session_id":"s"}"#;
        assert_eq!(parse_grok(said), vec![Ev::Text("plum".into())]);
        let edit = r#"{"type":"tool_call","subtype":"started","call_id":"c1","tool_call":{"function":{"name":"search_replace","arguments":"{\"file_path\":\"C:\\\\p\\\\note.txt\",\"old_string\":\"plum\",\"new_string\":\"pear\"}"}}}"#;
        match &parse_grok(edit)[..] {
            [Ev::Tool { id, label, kind, input, .. }] => {
                assert!(id == "c1" && label.starts_with("Edit ") && label.ends_with("note.txt") && *kind == Kind::Edit, "{label}");
                assert!(input.contains("- plum") && input.contains("+ pear"), "a real diff: {input}");
            }
            other => panic!("{other:?}"),
        }
        let refused = r#"{"type":"tool_call","subtype":"completed","call_id":"c1","tool_call":{"function":{"name":"search_replace","arguments":"{}","result":{"error":{"rejected":true}}}}}"#;
        assert_eq!(parse_grok(refused), vec![Ev::Denied { id: "c1".into(), note: "needs more access".into() }]);
        let shell = r#"{"type":"tool_call","subtype":"started","call_id":"c2","tool_call":{"shellToolCall":{"args":{"command":"echo shell-ok","description":"x"}}}}"#;
        assert!(matches!(&parse_grok(shell)[..], [Ev::Tool { label, kind: Kind::Shell, .. }] if label == "$ echo shell-ok"));
        let ran = r#"{"type":"tool_call","subtype":"completed","call_id":"c2","tool_call":{"shellToolCall":{"args":{"command":"echo shell-ok"},"result":{"success":{"command":"echo shell-ok","stdout":"shell-ok\n"}}}}}"#;
        assert_eq!(parse_grok(ran), vec![Ev::ToolDone { id: "c2".into(), ok: true, note: String::new(), output: "shell-ok".into() }]);
        let done = r#"{"type":"result","subtype":"success","is_error":false,"result":"plum","session_id":"s"}"#;
        assert_eq!(parse_grok(done), vec![Ev::Done { ok: true, note: None, cost: None }]);
        assert!(parse_grok("permission required: Edit `x` was not run, as a headless run cannot ask for approval").is_empty());
        let denied = r#"{"type":"tool_call","subtype":"completed","call_id":"c3","tool_call":{"function":{"name":"write","arguments":"{}","result":{"error":[{"content":{"text":"Write permission denied: C:\\p\\blocked.txt"}}]}}}}"#;
        assert_eq!(parse_grok(denied), vec![Ev::Denied { id: "c3".into(), note: "needs more access".into() }]);
        let failed = r#"{"type":"tool_call","subtype":"completed","call_id":"c4","tool_call":{"function":{"name":"read","arguments":"{}","result":{"error":[{"content":{"text":"No such file"}}]}}}}"#;
        assert!(matches!(&parse_grok(failed)[..], [Ev::ToolDone { ok: false, note, .. }] if note == "No such file"));
    }

    #[test]
    fn grok_access_flags() {
        let g = crate::agents::create("grok", "grok", crate::agents::NewAgent::default());
        let (full, stdin) = build_args(&g, "-- hi", Access::Full, None);
        assert_eq!(full[0], "--single=-- hi", "the prompt can't be mistaken for a flag");
        assert!(full.contains(&"--always-approve".to_string()) && stdin.is_none());
        let (edits, _) = build_args(&g, "hi", Access::Edits, Some("s-1"));
        assert!(edits.windows(2).any(|w| w == ["--allow", "Edit"]) && edits.windows(2).any(|w| w == ["--allow", "Write"]));
        assert!(edits.ends_with(&["--resume".to_string(), "s-1".to_string()]));
        let (ask, _) = build_args(&g, "hi", Access::Ask, None);
        assert!(!ask.iter().any(|x| x == "--always-approve" || x == "--allow"), "asks first: Grok only reads");
        assert!(ask.windows(2).any(|w| w == ["--deny", "Edit"]) && ask.windows(2).any(|w| w == ["--deny", "Write"]), "even in a session that allowed edits before");
        assert_eq!(takeover_args(&g, "s-1"), Some(vec!["--resume".into(), "s-1".into()]));
    }

    #[test]
    fn access_round_trip() {
        for a in [Access::Ask, Access::Edits, Access::Full] { assert_eq!(Access::parse(a.as_str()), a); }
        assert_eq!(Access::parse("nonsense"), Access::Edits);
        assert_eq!(Access::Full.next(), Access::Edits);
        assert_eq!(Access::Edits.next(), Access::Ask);
        assert_eq!(Access::Ask.next(), Access::Full);
        assert_eq!(Access::parse("read-only"), Access::Ask, "the old saved name still loads");
    }
}

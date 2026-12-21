//! Everything promptpad keeps on disk lives in ~/.promptpad (or $PROMPTPAD_HOME).
//! The file formats are stable across versions, so data always carries over.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Paths {
    pub root: PathBuf,
    /// Promptlates: the Markdown files a prompt is wrapped in.
    pub templates: PathBuf,
    /// Where promptlates lived before 1.2.
    legacy_templates: PathBuf,
    pub sessions: PathBuf,
    pub profiles: PathBuf,
    pub agents: PathBuf,
    pub config: PathBuf,
    pub draft: PathBuf,
    pub history: PathBuf,
    pub last_prompt: PathBuf,
    pub projects: PathBuf,
    /// Chats run inside promptpad, so `promptpad --resume` can reopen them.
    pub chats: PathBuf,
    /// Stacks: groups of app folders that work together.
    pub stacks: PathBuf,
}

pub fn home_dir() -> PathBuf {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

pub fn paths() -> &'static Paths {
    static P: OnceLock<Paths> = OnceLock::new();
    P.get_or_init(|| {
        let root = std::env::var_os("PROMPTPAD_HOME").map(PathBuf::from).unwrap_or_else(|| home_dir().join(".promptpad"));
        Paths {
            templates: root.join("promptlates"),
            legacy_templates: root.join("templates"),
            sessions: root.join("sessions"),
            profiles: root.join("profiles"),
            agents: root.join("agents.json"),
            config: root.join("config.json"),
            draft: root.join("draft.md"),
            history: root.join("history.jsonl"),
            last_prompt: root.join("last-prompt.md"),
            projects: root.join("projects.json"),
            chats: root.join("chats.json"),
            stacks: root.join("stacks.json"),
            root,
        }
    })
}

// ---- data types ------------------------------------------------------------

fn default_template() -> Option<String> { None }
fn default_mode() -> String { "inside".into() }
fn default_access() -> String { "full".into() }
fn yes() -> bool { true }

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    #[serde(default)]
    pub default_agent: Option<String>,
    /// The active promptlate. Written as "activeTemplate" before 1.2.
    #[serde(default = "default_template", rename = "activePromptlate", alias = "activeTemplate")]
    pub active_template: Option<String>,
    #[serde(default = "default_mode")]
    pub mode: String,
    #[serde(default)]
    pub active_project: Option<String>,
    /// The active stack (a part of the active project), by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_stack: Option<String>,
    /// What an agent running inside promptpad may do: "read-only", "edits" or "full".
    #[serde(default = "default_access")]
    pub access: String,
    /// Each start begins with no promptlate and full access (false: keep the last choices).
    #[serde(default = "yes")]
    pub fresh_start: bool,
    /// Show the Claude usage bar at the bottom of the editor.
    #[serde(default = "yes")]
    pub usage_bar: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config { default_agent: None, active_template: default_template(), mode: default_mode(), active_project: None, active_stack: None, access: default_access(), fresh_start: true, usage_bar: true }
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub headless_args: Vec<String>,
    #[serde(default)]
    pub login_args: Option<Vec<String>>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct AgentsDb {
    #[serde(default)]
    pub agents: Vec<Agent>,
    /// Agent kinds promptpad already added on its own when it found them installed,
    /// so one you delete stays deleted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Before 1.10 a stack was one folder inside a project. Read once to move
    /// them into stacks.json, never written back.
    #[serde(default, skip_serializing)]
    pub stacks: Vec<OldStack>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct OldStack {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// A stack: apps in their own folders that work together, like a UI, an API
/// and some services. An agent started on a stack can work in all of them and
/// is told what each one is and how they connect.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Stack {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub apps: Vec<StackApp>,
    /// How the apps talk to each other, in the user's words. Empty: worked out from their roles.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub links: String,
    /// The promptlate chosen automatically when this stack is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promptlate: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct StackApp {
    pub name: String,
    pub path: String,
    /// "ui", "api", "service" or "other".
    #[serde(default)]
    pub role: String,
}

pub const ROLES: [&str; 4] = ["ui", "api", "service", "other"];

pub fn role_label(r: &str) -> &'static str {
    match r { "ui" => "UI", "api" => "API", "service" => "microservice", _ => "app" }
}

/// A role that fits a folder's name.
pub fn guess_role(name: &str) -> &'static str {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["service", "svc", "worker", "queue"]) { "service" }
    else if has(&["api", "server", "backend", "back-end"]) { "api" }
    else if has(&["ui", "web", "front", "client", "app", "mobile", "site"]) { "ui" }
    else { "other" }
}

impl Stack {
    /// The folder the agent starts in: the folder that holds all the apps, when
    /// that is a real project folder (not a drive or your home folder); else the first app's.
    pub fn dir(&self) -> Option<String> {
        let first = self.apps.first()?;
        if self.apps.len() == 1 { return Some(first.path.clone()); }
        let mut common = PathBuf::from(&first.path);
        for a in &self.apps[1..] {
            while !Path::new(&a.path).starts_with(&common) {
                if !common.pop() { return Some(first.path.clone()); }
            }
        }
        let shallow = common.parent().is_none() || common.components().count() <= 1;
        let home = norm(&common.to_string_lossy()) == norm(&home_dir().to_string_lossy());
        Some(if shallow || home { first.path.clone() } else { common.to_string_lossy().into_owned() })
    }

    /// App folders outside the start folder: the agent is given access to them too.
    pub fn extra_dirs(&self) -> Vec<String> {
        let Some(d) = self.dir() else { return vec![] };
        self.apps.iter().filter(|a| !Path::new(&a.path).starts_with(&d)).map(|a| a.path.clone()).collect()
    }

    fn named(&self, role: &str) -> Vec<String> { self.apps.iter().filter(|a| a.role == role).map(|a| a.name.clone()).collect() }

    /// How the apps connect: the user's words, else worked out from the roles.
    pub fn connections(&self) -> Vec<String> {
        if !self.links.trim().is_empty() { return self.links.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect(); }
        let list = |v: &[String]| match v.len() { 0 => String::new(), 1 => v[0].clone(), n => format!("{} and {}", v[..n - 1].join(", "), v[n - 1]) };
        let (ui, api, svc, other) = (self.named("ui"), self.named("api"), self.named("service"), self.named("other"));
        let mut out = vec![];
        for u in &ui {
            if !api.is_empty() { out.push(format!("{u} (UI) calls {} (API).", list(&api))); }
            else if !svc.is_empty() { out.push(format!("{u} (UI) calls {} (microservice{}).", list(&svc), if svc.len() > 1 { "s" } else { "" })); }
        }
        if api.len() > 1 { out.push(format!("The APIs {} call each other.", list(&api))); }
        if !api.is_empty() && !svc.is_empty() { out.push(format!("{} (API) and {} (microservice{}) call each other.", list(&api), list(&svc), if svc.len() > 1 { "s" } else { "" })); }
        if svc.len() > 1 { out.push(format!("The microservices {} call each other.", list(&svc))); }
        for o in &other { out.push(format!("{o} works alongside the others.")); }
        out
    }

    /// What the agent is told about the stack, before the prompt.
    pub fn prompt(&self) -> String {
        let mut s = format!("You are working on the {} stack: {} apps that work together as one system.\n\nApps:\n", self.name, self.apps.len());
        for a in &self.apps { s.push_str(&format!("- {} ({}): {}\n", a.name, role_label(&a.role), a.path)); }
        let links = self.connections();
        if !links.is_empty() {
            s.push_str("\nHow they connect:\n");
            for l in links { s.push_str(&format!("- {l}\n")); }
        }
        s.push_str("\nTreat the stack as one system. When you change how one app talks to another (an endpoint, a request or response shape, an event, a shared type or setting), update the apps on the other side in the same change so they keep working together. At the end, name the apps you changed.");
        s
    }
}

fn norm(p: &str) -> String { p.trim_end_matches(['/', '\\']).to_lowercase() }

#[derive(Serialize, Deserialize, Default)]
struct ProjectsFile {
    #[serde(default)]
    projects: Vec<Project>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct HistoryEntry {
    #[serde(default)]
    pub ts: u64,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default)]
    pub mode: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub text: String,
}

/// A chat run inside promptpad: enough to reopen it with `promptpad --resume`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChatRecord {
    /// Which of the user's agents ran it, by id.
    pub agent: String,
    /// The agent's own conversation id (what `claude --resume` takes).
    pub session: String,
    /// The folder the agent ran in.
    pub dir: String,
    /// Where it ran, as shown on the chat screen: "project › stack" or a short path.
    #[serde(default)]
    pub place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    /// The first line of the first prompt.
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub created: u64,
    #[serde(default)]
    pub updated: u64,
    /// Messages sent in it.
    #[serde(default)]
    pub messages: usize,
    /// promptpad's own copy of the conversation: threads/<thread>.jsonl. Empty before 1.10.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub thread: String,
}

#[derive(Serialize, Deserialize, Default)]
struct ChatsFile {
    #[serde(default)]
    chats: Vec<ChatRecord>,
}

/// How many chats `promptpad --resume` remembers.
pub const MAX_CHATS: usize = 500;

#[derive(Clone, Debug)]
pub struct Template {
    pub name: String,
    pub description: String,
    pub body: String,
    pub file: PathBuf,
}

// ---- default templates -------------------------------------------------------

const DEFAULT_TEMPLATES: &[(&str, &str, &str)] = &[
    ("think-first", "Think, pick the right skills and tools, plan, then do it and verify",
"Before doing anything, think carefully about this task.

1. Restate the goal in a sentence or two and list any assumptions you are making.
2. Look at the skills, slash commands, MCP tools and subagents available to you. Use the ones that fit this task, and say which ones you picked and why.
3. Explore the relevant code before changing it. Don't guess file names or APIs.
4. Make a short plan, then carry it out step by step.
5. Check your work (run it, test it, or explain how you verified it). Finish with what you did and anything left undone.

## Task

{{prompt}}"),
    ("plan-only", "Research and plan, no code changes until I approve",
"Don't write or change any code yet.

Think hard about the request below. Explore the codebase as much as you need, and check which skills and tools could help. Then give me:

- What you understood the goal to be, plus any open questions
- The files and parts of the system involved
- A step-by-step plan, smallest useful step first
- Risks, edge cases, and how you would test it

Wait for my go-ahead before implementing.

## Request

{{prompt}}"),
    ("bug-hunt", "Reproduce, find the root cause, fix, add a test",
"Fix the bug described below.

1. Think about what could cause it before touching code. List the likely suspects.
2. Check which skills, tools and subagents could help (search, tests, a debugger, a browser) and use them.
3. Reproduce the bug first, or explain why you can't.
4. Find the root cause. Don't patch the symptom.
5. Make the smallest fix that solves it, and add or update a test that would have caught it.
6. Run the tests and tell me what you ran and what passed.

## Bug

{{prompt}}"),
    ("review", "Careful code review: bugs, security, edge cases",
"Review the work described below. Think before you answer, and use any review skills or tools you have.

Look for, in this order:
- Bugs and wrong behaviour
- Security problems
- Missing error handling and edge cases
- Code that is harder to read or maintain than it needs to be

For each finding give the file and line, why it matters, and a concrete fix. Skip style nitpicks.

## What to review

{{prompt}}"),
];

/// Promptlates for working on one stack of a project. Added once, in 1.2.
const STACK_TEMPLATES: &[(&str, &str, &str)] = &[
    ("api", "Backend/API stack: contracts, validation, errors, tests",
"You are working on the {{stack}} stack (the API/backend) of {{project}}, in {{cwd}}.

Think it through first, and use any skills or tools that fit.

1. Find the routes, handlers, models and tests involved before changing anything.
2. Keep the API contract stable. If it has to change, say what changes and who calls it (UI, other services).
3. Validate input, handle errors with clear status codes, and don't leak internals in responses.
4. Mind data access: migrations, transactions, N+1 queries, indexes.
5. Add or update tests for the change, run them, and tell me what passed.

## Task

{{prompt}}"),
    ("ui", "Frontend/UI stack: components, state, accessibility, visual check",
"You are working on the {{stack}} stack (the UI/frontend) of {{project}}, in {{cwd}}.

Think it through first, and use any skills or tools that fit (a browser to look at the result, design or accessibility skills).

1. Find the components, styles, state and API calls involved before changing anything.
2. Follow the existing component patterns and design tokens; don't add a new library without asking.
3. Handle loading, empty and error states, and keep it usable by keyboard and screen reader.
4. Check it works at mobile and desktop widths.
5. Run the app or its tests and describe what you checked.

## Task

{{prompt}}"),
    ("microservice", "One service among many: boundaries, contracts, resilience",
"You are working on the {{stack}} service of {{project}}, in {{cwd}}. It is one service in a larger system.

Think it through first, and use any skills or tools that fit.

1. Work out what this service owns, and which services and queues it talks to, before changing anything.
2. Keep its contracts (HTTP, events, messages) backward compatible, or say exactly what breaks for whom.
3. Plan for failure: timeouts, retries, idempotency, and what happens when a dependency is down.
4. Keep config in the environment, and log enough to debug it in production.
5. Add or update tests (including contract tests if the project has them), run them, and report the result.

## Task

{{prompt}}"),
];

// ---- load / save ---------------------------------------------------------------

/// Read a text file, dropping a UTF-8 byte-order mark (Notepad and
/// PowerShell 5 add one, and serde_json rejects it).
fn read_text(p: &Path) -> Option<String> {
    let s = fs::read_to_string(p).ok()?;
    Some(s.strip_prefix('\u{feff}').map(|x| x.to_string()).unwrap_or(s))
}

fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> Option<T> {
    serde_json::from_str(&read_text(p)?).ok()
}

fn write_json<T: Serialize>(p: &Path, v: &T) {
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let _ = fs::write(p, s + "\n");
    }
}

pub fn ensure() {
    let p = paths();
    let _ = fs::create_dir_all(&p.profiles);
    // Before 1.2, promptlates were called templates and lived in templates/.
    if !p.templates.exists() && p.legacy_templates.is_dir() {
        let _ = fs::rename(&p.legacy_templates, &p.templates);
    }
    if !p.templates.exists() {
        let _ = fs::create_dir_all(&p.templates);
        for (name, desc, body) in DEFAULT_TEMPLATES {
            save_template(name, desc, body);
        }
    }
    // Add the stack promptlates once, without bringing back ones you deleted.
    let marker = p.templates.join(".stack-promptlates");
    if !marker.exists() {
        for (name, desc, body) in STACK_TEMPLATES {
            if !p.templates.join(format!("{name}.md")).exists() { save_template(name, desc, body); }
        }
        let _ = fs::write(&marker, "The api, ui and microservice promptlates were added. Delete any you don't want.\n");
    }
}

pub fn load_config() -> Config {
    let p = &paths().config;
    let mut c: Config = read_json(p).unwrap_or_default();
    // Configs from 1.0 have no "access" key. Move them onto the new default
    // mode (inside pp) once; after that the saved mode is respected.
    if c.mode == "interactive" && read_text(p).is_some_and(|t| !t.contains("\"access\"")) {
        c.mode = default_mode();
    }
    c
}
pub fn save_config(c: &Config) { write_json(&paths().config, c) }

pub fn load_agents() -> Option<AgentsDb> { read_json(&paths().agents) }
pub fn save_agents(db: &AgentsDb) { write_json(&paths().agents, db) }

pub fn load_projects() -> Vec<Project> { read_json::<ProjectsFile>(&paths().projects).map(|f| f.projects).unwrap_or_default() }
pub fn save_projects(list: &[Project]) { write_json(&paths().projects, &ProjectsFile { projects: list.to_vec() }) }

#[derive(Serialize, Deserialize, Default)]
struct StacksFile {
    #[serde(default)]
    stacks: Vec<Stack>,
}

pub fn load_stacks() -> Vec<Stack> {
    if let Some(f) = read_json::<StacksFile>(&paths().stacks) { return f.stacks; }
    // First run after 1.10: a project's old stacks become one stack of apps.
    let moved = migrate_stacks(&load_projects());
    if !moved.is_empty() { save_stacks(&moved); }
    moved
}

pub fn save_stacks(list: &[Stack]) { write_json(&paths().stacks, &StacksFile { stacks: list.to_vec() }) }

/// Each project that had stacks (folders inside it) becomes a stack with those folders as its apps.
pub fn migrate_stacks(projects: &[Project]) -> Vec<Stack> {
    projects.iter().filter(|p| !p.stacks.is_empty()).map(|p| Stack {
        id: p.id.clone(),
        name: p.name.clone(),
        apps: p.stacks.iter().map(|s| StackApp { name: s.name.clone(), path: s.path.clone(), role: guess_role(&s.name).into() }).collect(),
        ..Default::default()
    }).collect()
}

fn parse_template(file: &Path) -> Option<Template> {
    let raw = read_text(file)?.replace("\r\n", "\n");
    let name = file.file_stem()?.to_string_lossy().into_owned();
    let mut description = String::new();
    let mut body = raw.as_str();
    if let Some(rest) = raw.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            for l in rest[..end].lines() {
                if let Some(v) = l.strip_prefix("description:") { description = v.trim().to_string(); }
            }
            body = &rest[end + 4..];
            body = body.strip_prefix('\n').unwrap_or(body);
        }
    }
    Some(Template { name, description, body: body.trim_end_matches('\n').to_string(), file: file.to_path_buf() })
}

pub fn list_templates() -> Vec<Template> {
    let mut out: Vec<Template> = fs::read_dir(&paths().templates)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|p| p.extension().map(|x| x == "md").unwrap_or(false))
                .filter_map(|p| parse_template(&p))
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn save_template(name: &str, description: &str, body: &str) {
    let dir = &paths().templates;
    let _ = fs::create_dir_all(dir);
    let desc = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let text = format!("---\ndescription: {desc}\n---\n{}\n", body.trim_end_matches('\n'));
    let _ = fs::write(dir.join(format!("{name}.md")), text);
}

pub fn delete_template(name: &str) {
    let _ = fs::remove_file(paths().templates.join(format!("{name}.md")));
}

/// Chats run inside promptpad, newest first.
pub fn load_chats() -> Vec<ChatRecord> { read_json::<ChatsFile>(&paths().chats).map(|f| f.chats).unwrap_or_default() }

/// Save or update a chat and move it to the top. `replaces` is the session id
/// it had before, when the agent gave the conversation a new one.
pub fn remember_chat(rec: &ChatRecord, replaces: Option<&str>) {
    let mut list = load_chats();
    add_chat(&mut list, rec.clone(), replaces);
    write_json(&paths().chats, &ChatsFile { chats: list });
}

fn add_chat(list: &mut Vec<ChatRecord>, rec: ChatRecord, replaces: Option<&str>) {
    list.retain(|c| {
        let same_thread = !rec.thread.is_empty() && c.thread == rec.thread;
        let same_session = c.agent == rec.agent && ((!rec.session.is_empty() && c.session == rec.session) || (replaces.is_some() && Some(c.session.as_str()) == replaces));
        !(same_thread || same_session)
    });
    list.insert(0, rec);
    list.sort_by(|a, b| b.updated.cmp(&a.updated));
    list.truncate(MAX_CHATS);
}

/// A chat's title: the first line of its first prompt that has words in it.
/// Where a thread's messages are kept.
pub fn thread_file(id: &str) -> PathBuf { paths().root.join("threads").join(format!("{id}.jsonl")) }

/// A new thread id: the time, and the process, so two windows never clash.
pub fn new_thread_id() -> String { format!("t{}-{}", now_ms(), std::process::id()) }

pub fn chat_title(prompt: &str) -> String {
    let line = prompt.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() > 80 { format!("{}…", line.chars().take(79).collect::<String>()) } else { line.to_string() }
}

pub fn load_draft() -> String { read_text(&paths().draft).unwrap_or_default() }
pub fn save_draft(text: &str) { let _ = fs::write(&paths().draft, text); }

pub fn append_history(e: &HistoryEntry) {
    if let Ok(line) = serde_json::to_string(e) {
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&paths().history) {
            let _ = writeln!(f, "{line}");
        }
    }
}

pub fn load_history(limit: usize) -> Vec<HistoryEntry> {
    let s = fs::read_to_string(&paths().history).unwrap_or_default();
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    let start = lines.len().saturating_sub(limit);
    lines[start..].iter().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// Wrap a prompt in a promptlate. {{prompt}} marks where the prompt goes; without
/// it the prompt is appended. {{cwd}}, {{project}}, {{stack}} and {{date}} are filled in too.
pub fn compose(prompt: &str, tpl: Option<&Template>, cwd: &str, project: Option<&str>, stack: Option<&str>) -> String {
    let prompt = prompt.trim_end();
    let Some(tpl) = tpl else { return prompt.to_string() };
    let project_name = project.map(|s| s.to_string()).unwrap_or_else(|| {
        Path::new(cwd).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    });
    let date = today();
    let mut has_prompt = false;
    let mut out = String::new();
    let mut rest = tpl.body.as_str();
    while let Some(i) = rest.find("{{") {
        let after = &rest[i + 2..];
        if let Some(j) = after.find("}}") {
            let key = after[..j].trim();
            let val = match key {
                "prompt" => { has_prompt = true; Some(prompt.to_string()) }
                "cwd" => Some(cwd.to_string()),
                "project" => Some(project_name.clone()),
                "stack" => Some(stack.map(|s| s.to_string()).unwrap_or_else(|| project_name.clone())),
                "date" => Some(date.clone()),
                _ => None,
            };
            if let Some(v) = val {
                out.push_str(&rest[..i]);
                out.push_str(&v);
                rest = &after[j + 2..];
                continue;
            }
        }
        out.push_str(&rest[..i + 2]);
        rest = &rest[i + 2..];
    }
    out.push_str(rest);
    if has_prompt { out } else { format!("{}\n\n{}", out.trim_end(), prompt) }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// (year, month, day) from days since 1970-01-01 (UTC).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + if m <= 2 { 1 } else { 0 }, m, d)
}

pub fn date_of(ms: u64) -> String {
    let (y, m, d) = civil_from_days((ms / 86_400_000) as i64);
    format!("{y:04}-{m:02}-{d:02}")
}

pub fn today() -> String { date_of(now_ms()) }

pub fn ago(ms: u64) -> String {
    let s = now_ms().saturating_sub(ms) / 1000;
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        86_400..=604_799 => format!("{}d ago", s / 86_400),
        _ => date_of(ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(body: &str) -> Template { Template { name: "t".into(), description: String::new(), body: body.into(), file: PathBuf::new() } }
    #[test]
    fn compose_fills_or_appends() {
        assert_eq!(compose("hi  \n", Some(&t("A\n{{prompt}}\nB")), "/x", None, None), "A\nhi\nB");
        assert_eq!(compose("hi", Some(&t("Think.\n")), "/x", None, None), "Think.\n\nhi");
        assert_eq!(compose("$& $1", Some(&t("<{{ prompt }}>")), "/x", None, None), "<$& $1>");
        assert_eq!(compose("x", Some(&t("{{project}}|{{cwd}}|{{nope}}")), "/a/b", Some("Proj"), None), "Proj|/a/b|{{nope}}\n\nx");
        assert_eq!(compose("plain", None, "/x", None, None), "plain");
        assert_eq!(compose("x", Some(&t("{{project}}/{{stack}}: {{prompt}}")), "/a/api", Some("Shop"), Some("api")), "Shop/api: x");
        assert_eq!(compose("x", Some(&t("{{stack}}: {{prompt}}")), "/a/b", Some("Shop"), None), "Shop: x", "no stack: the project name");
    }
    #[test]
    fn dates() {
        assert_eq!(date_of(0), "1970-01-01");
        assert_eq!(date_of(1_798_000_000_000), "2026-12-23");
    }
    #[test]
    fn config_reads_older_format() {
        let n: Config = serde_json::from_str(r#"{"activePromptlate":"api","activeStack":"web"}"#).unwrap();
        assert_eq!((n.active_template.as_deref(), n.active_stack.as_deref()), (Some("api"), Some("web")));
        assert!(serde_json::to_string(&n).unwrap().contains("\"activePromptlate\""));
        let c: Config = serde_json::from_str(r#"{"defaultAgent":"claude","activeTemplate":null,"mode":"headless"}"#).unwrap();
        assert_eq!(c.default_agent.as_deref(), Some("claude"));
        assert_eq!(c.active_template, None);
        let d: Config = serde_json::from_str("{}").unwrap();
        assert_eq!((d.active_template.as_deref(), d.access.as_str(), d.fresh_start, d.usage_bar), (None, "full", true, true), "new installs: no promptlate, full access");
    }

    fn app(name: &str, path: &str, role: &str) -> StackApp { StackApp { name: name.into(), path: path.into(), role: role.into() } }

    #[test]
    fn stacks_hold_several_apps() {
        let shop = Stack { id: "shop".into(), name: "Shop".into(), apps: vec![app("web", "/code/shop/web", "ui"), app("api", "/code/shop/api", "api"), app("auth", "/code/shop/auth", "api"), app("billing", "/code/shop/billing", "service")], ..Default::default() };
        assert_eq!(shop.dir().as_deref(), Some(Path::new("/code/shop").to_str().unwrap()), "starts in the folder that holds them");
        assert!(shop.extra_dirs().is_empty());
        assert_eq!(shop.connections(), [
            "web (UI) calls api and auth (API).",
            "The APIs api and auth call each other.",
            "api and auth (API) and billing (microservice) call each other.",
        ]);
        let p = shop.prompt();
        assert!(p.starts_with("You are working on the Shop stack: 4 apps"), "{p}");
        assert!(p.contains("- billing (microservice): /code/shop/billing"));
        let apart = Stack { apps: vec![app("web", "/a/web", "ui"), app("api", "/b/api", "api")], ..Default::default() };
        assert_eq!(apart.dir().as_deref(), Some("/a/web"), "no shared project folder: the first app");
        assert_eq!(apart.extra_dirs(), ["/b/api"]);
        let own = Stack { links: "web posts orders to api\napi sends events to billing".into(), ..shop.clone() };
        assert_eq!(own.connections(), ["web posts orders to api", "api sends events to billing"], "the user's words win");
    }

    #[test]
    fn chats_without_a_session_are_kept_by_thread() {
        let mut list = vec![];
        let a = ChatRecord { agent: "codex".into(), thread: "t1".into(), title: "one".into(), updated: 1, ..Default::default() };
        let b = ChatRecord { agent: "codex".into(), thread: "t2".into(), title: "two".into(), updated: 2, ..Default::default() };
        add_chat(&mut list, a.clone(), None);
        add_chat(&mut list, b, None);
        assert_eq!(list.len(), 2, "no session id: told apart by thread");
        add_chat(&mut list, ChatRecord { messages: 3, updated: 3, ..a }, None);
        assert_eq!((list.len(), list[0].thread.as_str(), list[0].messages), (2, "t1", 3), "the same thread is updated, not added");
    }

    #[test]
    fn old_stacks_move_into_a_stack() {
        let p: Project = serde_json::from_str(r#"{"id":"snype","name":"snype","path":"C:\\x","stacks":[{"id":"arena","name":"SnypeArena","path":"C:\\x\\arena","promptlate":"ui"},{"id":"api","name":"orders-api","path":"C:\\x\\api"}]}"#).unwrap();
        let s = migrate_stacks(&[p.clone()]);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].name.as_str(), s[0].apps.len(), s[0].apps[1].role.as_str()), ("snype", 2, "api"));
        assert!(!serde_json::to_string(&p).unwrap().contains("stacks"), "old stacks are not written back");
    }

    fn rec(agent: &str, session: &str, updated: u64) -> ChatRecord {
        ChatRecord { agent: agent.into(), session: session.into(), dir: "C:\\work".into(), title: format!("chat {session}"), created: updated, updated, messages: 1, ..Default::default() }
    }

    #[test]
    fn chat_records() {
        let mut list = vec![];
        add_chat(&mut list, rec("claude", "a", 1), None);
        add_chat(&mut list, rec("claude", "b", 2), None);
        add_chat(&mut list, rec("codex", "a", 3), None);
        let order = |l: &[ChatRecord]| l.iter().map(|c| format!("{}:{}", c.agent, c.session)).collect::<Vec<_>>();
        assert_eq!(order(&list), ["codex:a", "claude:b", "claude:a"], "newest first");

        // Sending again updates the record and moves it to the top.
        let mut again = rec("claude", "a", 4);
        again.messages = 3;
        add_chat(&mut list, again, None);
        assert_eq!(order(&list), ["claude:a", "codex:a", "claude:b"]);
        assert_eq!(list[0].messages, 3);
        assert_eq!(list.len(), 3, "no duplicate");

        // A new session id for the same conversation replaces the old record.
        add_chat(&mut list, rec("claude", "a2", 5), Some("a"));
        assert_eq!(order(&list), ["claude:a2", "codex:a", "claude:b"]);

        // At most MAX_CHATS are kept, dropping the oldest.
        for i in 0..MAX_CHATS + 10 { add_chat(&mut list, rec("claude", &format!("x{i}"), 10 + i as u64), None); }
        assert_eq!(list.len(), MAX_CHATS);
        assert_eq!(list[0].session, format!("x{}", MAX_CHATS + 9));
        assert!(!list.iter().any(|c| c.session == "a2"));

        // The file format round-trips.
        let s = serde_json::to_string(&ChatsFile { chats: list[..2].to_vec() }).unwrap();
        assert!(s.contains("\"updated\""));
        let back: ChatsFile = serde_json::from_str(&s).unwrap();
        assert_eq!(back.chats, list[..2].to_vec());
    }

    #[test]
    fn chat_titles() {
        assert_eq!(chat_title("\n  Fix the login bug  \nmore"), "Fix the login bug");
        let long = "x".repeat(120);
        assert_eq!(chat_title(&long).chars().count(), 80);
        assert_eq!(chat_title(""), "");
    }
}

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
            root,
        }
    })
}

// ---- data types ------------------------------------------------------------

fn default_template() -> Option<String> { Some("think-first".into()) }
fn default_mode() -> String { "inside".into() }
fn default_access() -> String { "edits".into() }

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
}

impl Default for Config {
    fn default() -> Self {
        Config { default_agent: None, active_template: default_template(), mode: default_mode(), active_project: None, active_stack: None, access: default_access() }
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
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    /// Parts of the project that live in their own folders: an API, a UI, a service…
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stacks: Vec<Stack>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Stack {
    pub id: String,
    pub name: String,
    pub path: String,
    /// The promptlate chosen automatically when this stack is picked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub promptlate: Option<String>,
}

impl Project {
    pub fn stack(&self, id: Option<&str>) -> Option<&Stack> { id.and_then(|i| self.stacks.iter().find(|s| s.id == i)) }
}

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
}

#[derive(Serialize, Deserialize, Default)]
struct ChatsFile {
    #[serde(default)]
    chats: Vec<ChatRecord>,
}

/// How many chats `promptpad --resume` remembers.
pub const MAX_CHATS: usize = 100;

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
    list.retain(|c| !(c.agent == rec.agent && (c.session == rec.session || Some(c.session.as_str()) == replaces)));
    list.insert(0, rec);
    list.sort_by(|a, b| b.updated.cmp(&a.updated));
    list.truncate(MAX_CHATS);
}

/// A chat's title: the first line of its first prompt that has words in it.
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
        assert_eq!(d.active_template.as_deref(), Some("think-first"));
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

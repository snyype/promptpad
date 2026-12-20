//! Running an agent inside pp. The agent runs in the background with
//! machine-readable output; each line it prints becomes an [`Ev`] that the
//! chat screen draws. Follow-ups continue the same conversation by passing
//! the session id back (`claude --resume`, `codex exec resume`).

use crate::agents;
use crate::store::Agent;
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

// ---- access levels --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Access { ReadOnly, Edits, Full }

impl Access {
    pub fn parse(s: &str) -> Access {
        match s { "read-only" => Access::ReadOnly, "full" => Access::Full, _ => Access::Edits }
    }
    pub fn as_str(self) -> &'static str {
        match self { Access::ReadOnly => "read-only", Access::Edits => "edits", Access::Full => "full" }
    }
    pub fn label(self) -> &'static str {
        match self { Access::ReadOnly => "read only", Access::Edits => "can edit files", Access::Full => "full access" }
    }
    pub fn blurb(self) -> &'static str {
        match self {
            Access::ReadOnly => "reads and answers; edits and commands are blocked",
            Access::Edits => "edits files in the project; commands are blocked",
            Access::Full => "edits files and runs any command without asking",
        }
    }
    pub fn next(self) -> Access {
        match self { Access::ReadOnly => Access::Edits, Access::Edits => Access::Full, Access::Full => Access::ReadOnly }
    }
}

// ---- which output format an agent speaks ------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Flavor { Claude, Codex, Plain }

pub fn flavor(a: &Agent) -> Flavor {
    match a.kind.as_str() {
        "claude" | "claude-api" => Flavor::Claude,
        "codex" => Flavor::Codex,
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
            let mode = match access { Access::ReadOnly => "default", Access::Edits => "acceptEdits", Access::Full => "bypassPermissions" };
            let mut v = s(&["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages", "--permission-mode", mode]);
            v.extend(extra_flags(a, &["-p", "--print"]));
            if let Some(id) = session { v.extend(s(&["--resume", id])); }
            // The prompt goes in on stdin: no command-line length limit, line breaks intact.
            (v, Some(prompt.to_string()))
        }
        Flavor::Codex => {
            let sandbox = match access { Access::ReadOnly => "read-only", Access::Edits => "workspace-write", Access::Full => "danger-full-access" };
            let mut v = s(&["exec", "--json", "--skip-git-repo-check", "--sandbox", sandbox]);
            v.extend(extra_flags(a, &["exec"]));
            if let Some(id) = session { v.extend(s(&["resume", id])); }
            v.push(prompt.to_string());
            (v, None)
        }
        Flavor::Plain => (a.headless_args.iter().map(|x| x.replace("{prompt}", prompt)).collect(), None),
    }
}

// ---- events ----------------------------------------------------------------------

#[derive(Debug, PartialEq, Clone)]
pub enum Ev {
    /// The conversation id to resume with.
    Session(String),
    /// A piece of reply text arriving live.
    Delta(String),
    /// A finished block of reply text (replaces the live text, if any).
    Text(String),
    Thinking,
    Tool { id: String, label: String },
    ToolDone { id: String, ok: bool, note: String },
    Denied { id: String, note: String },
    /// The turn ended.
    Done { ok: bool, note: Option<String>, cost: Option<f64> },
    /// A line from an agent without structured output.
    Line(String),
    Stderr(String),
    /// The agent's output ended.
    Eof,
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
        "Task" | "Agent" => format!("Subagent: {}", f("description")),
        "TodoWrite" => "Update the task list".into(),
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
    match str_of(&j, "type") {
        "system" if str_of(&j, "subtype") == "init" => {
            let id = str_of(&j, "session_id");
            if !id.is_empty() { out.push(Ev::Session(id.into())); }
        }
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
                    "text" => out.push(Ev::Text(str_of(c, "text").into())),
                    "tool_use" => out.push(Ev::Tool { id: str_of(c, "id").into(), label: tool_label(str_of(c, "name"), &c["input"]) }),
                    _ => {}
                }
            }
        }
        "user" => {
            for c in j["message"]["content"].as_array().into_iter().flatten() {
                if str_of(c, "type") != "tool_result" { continue; }
                let id = str_of(c, "tool_use_id").to_string();
                let text = result_text(&c["content"]);
                let err = c.get("is_error").and_then(Value::as_bool).unwrap_or(false);
                if err && text.contains("requested permissions") {
                    out.push(Ev::Denied { id, note: first_line(&text, 120) });
                } else if err {
                    out.push(Ev::ToolDone { id, ok: false, note: first_line(&text, 120) });
                } else {
                    let n = text.lines().count();
                    out.push(Ev::ToolDone { id, ok: true, note: if n > 1 { format!("{n} lines") } else { first_line(&text, 80) } });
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
                out.push(Ev::Tool { id, label: format!("$ {}", first_line(&cmd, 90)) });
            }
            "exec_command_end" => {
                let code = m["exit_code"].as_i64().unwrap_or(0);
                out.push(Ev::ToolDone { id, ok: code == 0, note: if code == 0 { String::new() } else { format!("exit code {code}") } });
            }
            "patch_apply_begin" => {
                let files = m["changes"].as_object().map(|o| o.keys().map(|k| short_file(k)).collect::<Vec<_>>().join(", ")).unwrap_or_default();
                out.push(Ev::Tool { id, label: format!("Edit {files}") });
            }
            "patch_apply_end" => out.push(Ev::ToolDone { id, ok: m["success"].as_bool().unwrap_or(true), note: String::new() }),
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
        ("item.started", "command_execution") => out.push(Ev::Tool { id: iid, label: format!("$ {}", first_line(str_of(item, "command"), 90)) }),
        ("item.completed", "command_execution") => {
            let code = item["exit_code"].as_i64().unwrap_or(0);
            let ok = code == 0 && str_of(item, "status") != "failed";
            let note = if ok { String::new() } else { format!("exit code {code}") };
            out.push(Ev::ToolDone { id: iid, ok, note });
        }
        ("item.completed", "file_change") => {
            let files = item["changes"].as_array().map(|a| a.iter().map(|c| short_file(str_of(c, "path"))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
            out.push(Ev::Tool { id: iid.clone(), label: format!("Edit {files}") });
            out.push(Ev::ToolDone { id: iid, ok: str_of(item, "status") != "failed", note: String::new() });
        }
        ("item.started", "mcp_tool_call") => out.push(Ev::Tool { id: iid, label: format!("{} {}", str_of(item, "server"), str_of(item, "tool")) }),
        ("item.completed", "mcp_tool_call") => out.push(Ev::ToolDone { id: iid, ok: str_of(item, "status") != "failed", note: String::new() }),
        ("item.started", "web_search") => out.push(Ev::Tool { id: iid, label: format!("Web search {}", first_line(str_of(item, "query"), 80)) }),
        ("item.completed", "web_search") => out.push(Ev::ToolDone { id: iid, ok: true, note: String::new() }),
        ("item.completed", "error") => out.push(Ev::Stderr(str_of(item, "message").into())),
        ("turn.completed", _) => out.push(Ev::Done { ok: true, note: None, cost: None }),
        ("turn.failed", _) => out.push(Ev::Done { ok: false, note: Some(first_line(str_of(&j["error"], "message"), 160)), cost: None }),
        ("error", _) => out.push(Ev::Stderr(str_of(&j, "message").into())),
        _ => {}
    }
    out
}

// ---- running ---------------------------------------------------------------------

pub struct Run {
    child: Child,
    pub rx: Receiver<Ev>,
}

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
        agents::apply_env(a, &mut c)?;
        let mut child = c.spawn()?;
        let (tx, rx) = mpsc::channel();
        if let (Some(text), Some(mut stdin)) = (stdin_text, child.stdin.take()) {
            thread::spawn(move || { let _ = stdin.write_all(text.as_bytes()); });
        }
        if let Some(out) = child.stdout.take() {
            let tx: Sender<Ev> = tx.clone();
            thread::spawn(move || {
                for line in BufReader::new(out).lines() {
                    let Ok(line) = line else { break };
                    let evs = match fl {
                        Flavor::Claude => parse_claude(&line),
                        Flavor::Codex => parse_codex(&line),
                        Flavor::Plain => vec![Ev::Line(line)],
                    };
                    for e in evs { if tx.send(e).is_err() { return; } }
                }
                let _ = tx.send(Ev::Eof);
            });
        }
        if let Some(err) = child.stderr.take() {
            thread::spawn(move || {
                for line in BufReader::new(err).lines() {
                    let Ok(line) = line else { break };
                    if !line.trim().is_empty() && tx.send(Ev::Stderr(line)).is_err() { return; }
                }
            });
        }
        Ok(Run { child, rx })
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
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if self.exit_code().is_none() { self.stop(); }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::{create, NewAgent};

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
        assert_eq!(parse_claude(tool), vec![Ev::Tool { id: "toolu_1".into(), label: "$ cargo test".into() }]);
        let res = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_1","content":"1\thello\n2\t"}]}}"#;
        assert_eq!(parse_claude(res), vec![Ev::ToolDone { id: "toolu_1".into(), ok: true, note: "2 lines".into() }]);
        let denied = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_2","is_error":true,"content":"Claude requested permissions to write to C:\\x\\out.txt, but you haven't granted it yet."}]}}"#;
        assert!(matches!(&parse_claude(denied)[..], [Ev::Denied { id, .. }] if id == "toolu_2"));
        let done = r#"{"type":"result","subtype":"success","is_error":false,"result":"ok","total_cost_usd":0.11,"session_id":"9f37e87f","num_turns":2}"#;
        assert_eq!(parse_claude(done), vec![Ev::Done { ok: true, note: None, cost: Some(0.11) }]);
        assert!(parse_claude("not json").is_empty());
    }

    #[test]
    fn codex_stream() {
        assert_eq!(parse_codex(r#"{"type":"thread.started","thread_id":"t-1"}"#), vec![Ev::Session("t-1".into())]);
        assert_eq!(parse_codex(r#"{"type":"item.started","item":{"id":"i1","type":"command_execution","command":"ls -la","status":"in_progress"}}"#),
            vec![Ev::Tool { id: "i1".into(), label: "$ ls -la".into() }]);
        assert_eq!(parse_codex(r#"{"type":"item.completed","item":{"id":"i1","type":"command_execution","command":"ls","exit_code":2,"status":"failed"}}"#),
            vec![Ev::ToolDone { id: "i1".into(), ok: false, note: "exit code 2".into() }]);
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
        assert_eq!(stdin.as_deref(), Some("hi\nthere"));
        assert!(a.windows(2).any(|w| w == ["--permission-mode", "acceptEdits"]));
        assert!(a.windows(2).any(|w| w == ["--model", "opus"]), "user flags carry over: {a:?}");
        assert!(a.windows(2).any(|w| w == ["--resume", "s1"]));
        assert_eq!(a.iter().filter(|x| *x == "-p").count(), 1);

        let x = create("codex", "x", NewAgent::default());
        let (a, stdin) = build_args(&x, "go", Access::ReadOnly, None);
        assert_eq!(a, vec!["exec", "--json", "--skip-git-repo-check", "--sandbox", "read-only", "go"]);
        assert!(stdin.is_none());
        let (a, _) = build_args(&x, "go", Access::Full, Some("t-1"));
        assert!(a.ends_with(&["resume".to_string(), "t-1".into(), "go".into()]));
    }

    /// Runs the real `claude` CLI (costs a little usage). Run with:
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
        let evs = collect("What word did you write? Reply with just the word.", Some(&sid), Access::ReadOnly);
        let reply: String = evs.iter().filter_map(|e| if let Ev::Text(t) = e { Some(t.as_str()) } else { None }).collect();
        assert!(reply.to_lowercase().contains("marmalade"), "remembers: {reply}");

        // Read-only blocks edits and says so.
        let evs = collect("Create blocked.txt containing hi. If you can't, say so briefly.", Some(&sid), Access::ReadOnly);
        assert!(evs.iter().any(|e| matches!(e, Ev::Denied { .. })), "edit blocked in read-only");
        assert!(!dir.join("blocked.txt").exists());
    }

    #[test]
    fn access_round_trip() {
        for a in [Access::ReadOnly, Access::Edits, Access::Full] { assert_eq!(Access::parse(a.as_str()), a); }
        assert_eq!(Access::parse("nonsense"), Access::Edits);
        assert_eq!(Access::Full.next(), Access::ReadOnly);
    }
}

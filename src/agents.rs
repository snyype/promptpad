//! Agent presets, PATH lookup, and launching agents with the terminal handed over.

use crate::store::{self, Agent, AgentsDb};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Preset {
    pub kind: &'static str,
    pub label: &'static str,
    pub title: &'static str,
    pub blurb: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub headless: &'static [&'static str],
    pub login: Option<&'static [&'static str]>,
    pub login_note: Option<&'static str>,
    pub install: Option<&'static str>,
    pub profile_env: Option<&'static str>,
}

const CLAUDE_INSTALL: &str = if cfg!(windows) {
    "powershell -NoProfile -ExecutionPolicy Bypass -Command \"irm https://claude.ai/install.ps1 | iex\""
} else {
    "curl -fsSL https://claude.ai/install.sh | bash"
};

pub static PRESETS: &[Preset] = &[
    Preset {
        kind: "claude",
        label: "Claude Code",
        title: "Claude Code — Claude subscription",
        blurb: "Pro, Max, Team or Enterprise. Logs in through your browser.",
        command: "claude",
        args: &["{prompt}"],
        headless: &["-p", "{prompt}"],
        login: Some(&[]),
        login_note: Some("Claude Code is starting. If it asks how to log in, choose your Claude account (subscription) and finish in the browser. Already logged in and want another account? Type /login. Type /exit when you are done."),
        install: Some(CLAUDE_INSTALL),
        profile_env: Some("CLAUDE_CONFIG_DIR"),
    },
    Preset {
        kind: "claude-api",
        label: "Claude Code (API key)",
        title: "Claude Code — Anthropic API key",
        blurb: "Pay as you go with a key from the Anthropic Console.",
        command: "claude",
        args: &["{prompt}"],
        headless: &["-p", "{prompt}"],
        login: None,
        login_note: None,
        install: Some(CLAUDE_INSTALL),
        profile_env: Some("CLAUDE_CONFIG_DIR"),
    },
    Preset {
        kind: "codex",
        label: "Codex",
        title: "OpenAI Codex CLI",
        blurb: "Log in with ChatGPT (Plus, Pro, Team) or an OpenAI API key.",
        command: "codex",
        args: &["{prompt}"],
        headless: &["exec", "{prompt}"],
        login: Some(&["login"]),
        login_note: Some("Running \"codex login\". A browser window opens so you can sign in with ChatGPT."),
        install: Some("npm install -g @openai/codex"),
        profile_env: Some("CODEX_HOME"),
    },
    Preset {
        kind: "grok",
        label: "Grok",
        title: "xAI Grok CLI",
        blurb: "Log in with your Grok account.",
        command: "grok",
        args: &["{prompt}"],
        headless: &["-p", "{prompt}"],
        login: Some(&["login"]),
        login_note: Some("Running \"grok login\". A browser window opens so you can sign in to Grok."),
        install: None,
        profile_env: None,
    },
    Preset {
        kind: "gemini",
        label: "Gemini CLI",
        title: "Google Gemini CLI",
        blurb: "Log in with a Google account or a Gemini API key.",
        command: "gemini",
        args: &["-i", "{prompt}"],
        headless: &["-p", "{prompt}"],
        login: Some(&[]),
        login_note: Some("Gemini CLI is starting and will ask how you want to sign in. Type /quit when you are done."),
        install: Some("npm install -g @google/gemini-cli"),
        profile_env: None,
    },
    Preset {
        kind: "custom",
        label: "Custom agent",
        title: "Custom command",
        blurb: "Any other CLI agent: aider, opencode, your own script…",
        command: "",
        args: &["{prompt}"],
        headless: &[],
        login: None,
        login_note: None,
        install: None,
        profile_env: None,
    },
];

pub fn preset(kind: &str) -> Option<&'static Preset> { PRESETS.iter().find(|p| p.kind == kind) }

/// The command to run an agent by: its name when it's on PATH, otherwise where its
/// installer puts it. Grok installs to ~/.grok/bin without adding that to PATH.
pub fn installed_path(cmd: &str) -> String {
    if which(cmd).is_some() { return cmd.to_string(); }
    let home = store::home_dir();
    let spots: &[PathBuf] = match cmd {
        "grok" => &[home.join(".grok").join("bin").join(if cfg!(windows) { "grok.exe" } else { "grok" })],
        _ => &[],
    };
    spots.iter().find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| cmd.to_string())
}

// ---- finding programs ------------------------------------------------------

pub fn which(cmd: &str) -> Option<PathBuf> {
    if cmd.is_empty() { return None; }
    let mut exts = vec![String::new()];
    if cfg!(windows) {
        let pe = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
        exts.extend(pe.split(';').filter(|s| !s.is_empty()).map(|s| s.to_string()));
    }
    if cmd.contains('/') || cmd.contains('\\') {
        return exts.iter().map(|e| PathBuf::from(format!("{cmd}{e}"))).find(|p| p.is_file());
    }
    let has_ext = Path::new(cmd).extension().is_some();
    for dir in env::split_paths(&env::var_os("PATH")?) {
        for e in &exts {
            // On Windows skip extensionless files (npm puts sh scripts there).
            if cfg!(windows) && e.is_empty() && !has_ext { continue; }
            let p = dir.join(format!("{cmd}{e}"));
            if p.is_file() { return Some(p); }
        }
    }
    None
}

/// npm installs CLIs on Windows as .cmd shims, and cmd.exe can't pass
/// multi-line arguments. Find the JS file the shim runs so we can call node directly.
fn shim_js(shim: &Path) -> Option<PathBuf> {
    let txt = fs::read_to_string(shim).ok()?;
    let mut from = 0;
    while let Some(f) = txt[from..].find("dp0") {
        let start = from + f + 3;
        let rest = &txt[start..];
        let rest = rest.strip_prefix('%').unwrap_or(rest);
        if let Some(r) = rest.strip_prefix('\\') {
            if let Some(end) = r.find('"') {
                let rel = &r[..end];
                if !rel.contains('%') && (rel.ends_with(".js") || rel.ends_with(".cjs") || rel.ends_with(".mjs")) {
                    let js = shim.parent()?.join(rel);
                    if js.is_file() { return Some(js); }
                }
            }
        }
        from = start;
    }
    None
}

pub(crate) fn resolve(cmd: &str, args: Vec<String>) -> io::Result<(PathBuf, Vec<String>)> {
    let p = which(cmd).ok_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, format!("Can't find \"{cmd}\" on your PATH. Install it from the Agents screen (Ctrl+G, then i)."))
    })?;
    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if cfg!(windows) && (ext == "cmd" || ext == "bat") {
        if let (Some(js), Some(node)) = (shim_js(&p), which("node")) {
            let mut a = vec![js.to_string_lossy().into_owned()];
            a.extend(args);
            return Ok((node, a));
        }
        // cmd.exe can't take line breaks in arguments.
        return Ok((p, args.into_iter().map(|a| a.replace("\r\n", " ").replace('\n', " ")).collect()));
    }
    Ok((p, args))
}

pub fn profile_dir(profile: &str) -> PathBuf { store::paths().profiles.join(profile) }

fn expand_env(v: &str) -> String {
    let mut out = String::new();
    let mut rest = v;
    while let Some(i) = rest.find("${env:") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 6..];
        match after.find('}') {
            Some(j) => { out.push_str(&env::var(&after[..j]).unwrap_or_default()); rest = &after[j + 1..]; }
            None => { out.push_str(&rest[i..]); rest = ""; }
        }
    }
    out.push_str(rest);
    out
}

pub(crate) fn apply_env(a: &Agent, c: &mut Command) -> io::Result<()> {
    c.env_remove("CLAUDECODE"); // let Claude Code start even if pp was opened from inside it
    for (k, v) in &a.env {
        let val = expand_env(v);
        if !val.is_empty() { c.env(k, val); }
    }
    if let (Some(prof), Some(var)) = (&a.profile, preset(&a.kind).and_then(|p| p.profile_env)) {
        let dir = profile_dir(prof);
        fs::create_dir_all(&dir)?;
        c.env(var, dir);
    }
    Ok(())
}

pub(crate) fn spawn_inherit(a: &Agent, args: Vec<String>, cwd: &Path) -> io::Result<i32> {
    let (prog, args) = resolve(&a.command, args)?;
    let mut c = Command::new(prog);
    c.args(args).current_dir(cwd);
    apply_env(a, &mut c)?;
    Ok(c.status()?.code().unwrap_or(-1))
}

/// What `<agent> mcp list` prints in `cwd`: the agent's MCP servers and whether they
/// connect. Claude, Codex, Grok and Gemini all have the command.
pub fn mcp_list(a: &Agent, cwd: &Path) -> Result<String, String> {
    let (prog, args) = resolve(&a.command, vec!["mcp".into(), "list".into()]).map_err(|e| format!("{} can't be started: {e}", a.label))?;
    let mut c = Command::new(prog);
    c.args(args).current_dir(cwd).stdin(std::process::Stdio::null());
    apply_env(a, &mut c).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000); } // no console window
    let out = c.output().map_err(|e| format!("{} can't be started: {e}", a.label))?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() && text.trim().is_empty() { return Err(format!("{} mcp list failed.", a.label)); }
    Ok(text)
}

pub fn run(a: &Agent, prompt: &str, mode: &str, cwd: &Path, full: bool) -> io::Result<i32> {
    let tpl = if mode == "headless" && !a.headless_args.is_empty() { &a.headless_args } else { &a.args };
    let pf = &store::paths().last_prompt;
    fs::write(pf, prompt)?;
    let pfs = pf.to_string_lossy();
    let args = launch_args(a, tpl, prompt, &pfs, full);
    spawn_inherit(a, args, cwd)
}

/// The arguments for a launch outside promptpad. With full access Claude starts
/// with --dangerously-skip-permissions, so it never stops to ask.
fn launch_args(a: &Agent, tpl: &[String], prompt: &str, prompt_file: &str, full: bool) -> Vec<String> {
    let mut args: Vec<String> = tpl.iter().map(|x| x.replace("{promptFile}", prompt_file).replace("{prompt}", prompt)).collect();
    if full && a.kind == "claude" && !args.iter().any(|x| x == "--dangerously-skip-permissions") {
        args.insert(0, "--dangerously-skip-permissions".into());
    }
    if full && a.kind == "grok" && !args.iter().any(|x| x == "--always-approve") {
        args.insert(0, "--always-approve".into());
    }
    args
}

pub fn login(a: &Agent) -> io::Result<i32> {
    let cwd = env::current_dir()?;
    spawn_inherit(a, a.login_args.clone().unwrap_or_default(), &cwd)
}

pub fn shell(cmdline: &str) -> io::Result<()> {
    #[cfg(windows)]
    let status = {
        use std::os::windows::process::CommandExt;
        Command::new("cmd").raw_arg("/C").raw_arg(cmdline).status()?
    };
    #[cfg(not(windows))]
    let status = Command::new("sh").arg("-c").arg(cmdline).status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("Command exited with code {}", status.code().unwrap_or(-1)))) }
}

pub fn install_cmd(a: &Agent) -> Option<String> {
    a.install.clone().or_else(|| preset(&a.kind).and_then(|p| p.install).map(|s| s.to_string()))
}

pub fn login_note(a: &Agent) -> String {
    preset(&a.kind).and_then(|p| p.login_note).map(|s| s.to_string())
        .unwrap_or_else(|| format!("Running: {} {}", a.command, a.login_args.clone().unwrap_or_default().join(" ")))
}

// ---- creating agents -------------------------------------------------------------

#[derive(Default)]
pub struct NewAgent {
    pub label: String,
    pub command: Option<String>,
    pub args: Option<Vec<String>>,
    pub headless: Option<Vec<String>>,
    pub isolated: bool,
    pub env: Vec<(String, String)>,
}

pub fn create(kind: &str, id: &str, o: NewAgent) -> Agent {
    let p = preset(kind).expect("known preset");
    let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    Agent {
        id: id.to_string(),
        kind: kind.to_string(),
        label: if o.label.is_empty() { p.label.to_string() } else { o.label },
        command: o.command.unwrap_or_else(|| installed_path(p.command)),
        args: o.args.unwrap_or_else(|| v(p.args)),
        headless_args: o.headless.unwrap_or_else(|| v(p.headless)),
        login_args: p.login.map(v),
        env: o.env.into_iter().collect(),
        profile: if o.isolated && p.profile_env.is_some() { Some(id.to_string()) } else { None },
        install: None,
    }
}

/// Agents that came after your setup was made: added once when promptpad finds them
/// installed (Grok so far). Returns true when the list changed.
pub fn add_found(db: &mut AgentsDb) -> bool {
    let mut changed = false;
    for kind in ["grok"] {
        if db.found.iter().any(|k| k == kind) { continue; }
        let path = installed_path(kind);
        if which(&path).is_none() { continue; }
        db.found.push(kind.into());
        changed = true;
        if db.agents.iter().any(|a| a.kind == kind) { continue; }
        let mut id = kind.to_string();
        let mut n = 2;
        while db.agents.iter().any(|a| a.id == id) { id = format!("{kind}-{n}"); n += 1; }
        db.agents.push(create(kind, &id, NewAgent::default()));
    }
    changed
}

pub fn default_db() -> AgentsDb {
    let mut agents = vec![create("claude", "claude", NewAgent::default())];
    if which("codex").is_some() { agents.push(create("codex", "codex", NewAgent::default())); }
    if which("gemini").is_some() { agents.push(create("gemini", "gemini", NewAgent::default())); }
    if which(&installed_path("grok")).is_some() { agents.push(create("grok", "grok", NewAgent::default())); }
    let found = agents.iter().filter(|a| a.kind == "grok").map(|a| a.kind.clone()).collect();
    AgentsDb { agents, found }
}

/// Split an argument string like a shell would (quotes group words).
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut quote, mut any) = (String::new(), None::<char>, false);
    for ch in s.chars() {
        if let Some(q) = quote {
            if ch == q { quote = None } else { cur.push(ch) }
            continue;
        }
        if ch == '"' || ch == '\'' { quote = Some(ch); any = true; continue; }
        if ch.is_whitespace() {
            if !cur.is_empty() || any { out.push(std::mem::take(&mut cur)); }
            any = false;
            continue;
        }
        cur.push(ch);
    }
    if !cur.is_empty() || any { out.push(cur); }
    out
}

fn show_args(args: &[String]) -> String {
    args.iter()
        .map(|x| if x == "{prompt}" { "<prompt>".to_string() } else if x.contains(' ') { format!("\"{x}\"") } else { x.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn describe(a: &Agent, installed: Option<&Path>) -> String {
    let mut lines = vec![
        format!("Run:        {} {}", a.command, show_args(&a.args)),
        format!("Headless:   {}", if a.headless_args.is_empty() { "not available (falls back to interactive)".to_string() } else { format!("{} {}", a.command, show_args(&a.headless_args)) }),
    ];
    if let Some(l) = &a.login_args { lines.push(format!("Log in:     {} {}", a.command, l.join(" ")).trim_end().to_string()); }
    if preset(&a.kind).and_then(|p| p.profile_env).is_some() {
        lines.push(match &a.profile {
            Some(p) => format!("Account:    its own login, stored in {}", profile_dir(p).display()),
            None => format!("Account:    shares the login you use when you run \"{}\" yourself", a.command),
        });
    }
    for (k, v) in &a.env {
        let shown = if v.starts_with("${env:") { v.clone() } else if ["KEY", "TOKEN", "SECRET"].iter().any(|s| k.to_uppercase().contains(s)) { "•••• (saved)".into() } else { v.clone() };
        lines.push(format!("Env:        {k}={shown}"));
    }
    lines.push(match installed {
        Some(p) => format!("Installed:  {}", p.display()),
        None => format!("Installed:  no{}", install_cmd(a).map(|c| format!(" — press i to run: {c}")).unwrap_or_default()),
    });
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_args_works() {
        assert_eq!(split_args("--message \"{prompt}\" -y 'a b' \"\""), vec!["--message", "{prompt}", "-y", "a b", ""]);
    }
    #[test]
    fn create_with_own_login() {
        let a = create("claude", "work", NewAgent { label: "Work".into(), isolated: true, ..Default::default() });
        assert_eq!(a.profile.as_deref(), Some("work"));
        assert_eq!(a.headless_args, vec!["-p", "{prompt}"]);
        assert_eq!(a.login_args, Some(vec![]));
        let g = create("gemini", "g", NewAgent { isolated: true, ..Default::default() });
        assert_eq!(g.profile, None, "gemini has no profile support");
    }
    #[test]
    fn agents_json_from_older_versions_parses() {
        let s = r#"{"agents":[{"id":"claude","kind":"claude","label":"Claude Code","command":"claude","args":["{prompt}"],"headlessArgs":["-p","{prompt}"],"loginArgs":[],"env":{}}]}"#;
        let db: AgentsDb = serde_json::from_str(s).unwrap();
        assert_eq!(db.agents[0].headless_args, vec!["-p", "{prompt}"]);
    }
    #[test]
    fn env_expansion() {
        std::env::set_var("PP_TEST_X", "val");
        assert_eq!(expand_env("a${env:PP_TEST_X}b${env:PP_NOPE_Y}c"), "avalbc");
    }
}

#[cfg(test)]
mod launch_tests {
    use super::*;

    #[test]
    fn grok_is_added_once() {
        let mut db = AgentsDb { agents: vec![create("claude", "claude", NewAgent::default())], found: vec![] };
        if which(&installed_path("grok")).is_none() { return; }
        assert!(add_found(&mut db));
        assert_eq!(db.agents.iter().filter(|a| a.kind == "grok").count(), 1);
        db.agents.retain(|a| a.kind != "grok");
        assert!(!add_found(&mut db), "deleted stays deleted");
        assert!(db.agents.iter().all(|a| a.kind != "grok"));
    }

    #[test]
    fn full_access_skips_claude_permissions() {
        let a = create("claude", "c", NewAgent::default());
        let tpl = vec!["{prompt}".to_string()];
        assert_eq!(launch_args(&a, &tpl, "hi", "f", true), ["--dangerously-skip-permissions", "hi"]);
        assert_eq!(launch_args(&a, &tpl, "hi", "f", false), ["hi"]);
        let x = create("codex", "x", NewAgent::default());
        assert_eq!(launch_args(&x, &tpl, "hi", "f", true), ["hi"], "the flag is Claude's alone");
    }
}

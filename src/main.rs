//! promptpad: write prompts without fear of hitting Enter, then send them to
//! Claude Code, Codex, Gemini CLI or any other CLI agent.

mod agents;
mod app;
mod clip;
mod editor;
mod input;
mod session;
mod sessions;
mod skills;
mod store;
mod tasks;
mod style;
mod term;
mod update;
mod usage;

use std::io::IsTerminal;
use std::path::Path;
use std::process::ExitCode;

const HELP: &str = "promptpad — write prompts without fear of hitting Enter, then send them to Claude Code, Codex or Gemini.

Usage
  promptpad                        open the editor (your last draft is restored)
  promptpad <file>                 open the editor with the text of a file
  promptpad --agent <id>           start with this agent selected
  promptpad --promptlate <name|none> start with this promptlate active
  promptpad --project <name>       start in a saved project
  promptpad projects               list your projects
  promptpad projects add [folder] [name]   save a folder as a project (default: here)
  promptpad agents                 list your agents
  promptpad promptlates            list your promptlates
  promptpad sessions               pick a past session and prompt (every prompt you send is saved)
  promptpad --resume               reopen a chat you had inside promptpad (also -r)
  promptpad where                  show where promptpad keeps its files
  promptpad update [--check]       update promptpad to the latest release
  promptpad changelog              show where to read what changed

pp is a short name for promptpad: every command above also works as pp.

Inside: Enter = new line, Ctrl+S = send, Ctrl+P projects, stacks, threads and skills, Ctrl+T promptlates, Ctrl+R sessions, Ctrl+G agents, Ctrl+O settings, F1 help.";

/// What the command line asks for.
enum Cli {
    Help,
    Version,
    Update { check: bool },
    Bad(String),
    /// A command that prints and exits, with its arguments.
    Cmd(String, Vec<String>),
    /// Open promptpad, maybe with a file's text.
    Open(app::Opts, Option<String>),
}

/// `tty`: whether promptpad can open its screens. Without one, the commands
/// that open a list print it instead.
fn parse_args(argv: &[String], tty: bool) -> Cli {
    let mut opts = app::Opts { agent: None, sessions: false, resume: false, template: None, project: None, text: None };
    let mut file: Option<String> = None;
    let mut cmd: Option<(String, Vec<String>)> = None;
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        let mut val = || { i += 1; argv.get(i).cloned() };
        match a {
            "-h" | "--help" => return Cli::Help,
            "-v" | "--version" => return Cli::Version,
            "-a" | "--agent" => opts.agent = val(),
            "-t" | "--promptlate" | "--template" => opts.template = val(),
            "-p" | "--project" => opts.project = val(),
            "agents" | "where" | "changelog" => cmd = Some((a.to_string(), vec![])),
            "promptlates" | "templates" => cmd = Some(("promptlates".to_string(), vec![])),
            "sessions" => if tty { opts.sessions = true; } else { cmd = Some((a.to_string(), vec![])); },
            "-r" | "--resume" => if tty { opts.resume = true; } else { cmd = Some(("resume".to_string(), vec![])); },
            "update" => return Cli::Update { check: argv[i + 1..].iter().any(|x| x == "--check") },
            "projects" => { cmd = Some((a.to_string(), argv[i + 1..].to_vec())); break; }
            _ if !a.starts_with('-') => file = Some(a.to_string()),
            _ => return Cli::Bad(a.to_string()),
        }
        i += 1;
    }
    match cmd {
        Some((c, rest)) => Cli::Cmd(c, rest),
        None => Cli::Open(opts, file),
    }
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let tty = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let (mut opts, file) = match parse_args(&argv, tty) {
        Cli::Help => { println!("{HELP}"); return ExitCode::SUCCESS; }
        Cli::Version => { println!("{}", env!("CARGO_PKG_VERSION")); return ExitCode::SUCCESS; }
        Cli::Update { check } => {
            update::cleanup_old();
            return match update::run(check) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => { eprintln!("promptpad update: {e}"); ExitCode::FAILURE }
            };
        }
        Cli::Bad(a) => { eprintln!("Unknown option: {a}\n\n{HELP}"); return ExitCode::FAILURE; }
        Cli::Cmd(c, rest) => return subcommand(&c, &rest),
        Cli::Open(o, f) => (o, f),
    };

    if !tty {
        eprintln!("promptpad needs an interactive terminal.");
        return ExitCode::FAILURE;
    }
    if let Some(f) = file {
        match std::fs::read_to_string(&f) {
            Ok(t) => opts.text = Some(t),
            Err(e) => { eprintln!("Can't read {f}: {e}"); return ExitCode::FAILURE; }
        }
    }

    update::cleanup_old();
    update::ensure_both_names();
    update::check_in_background();
    ignore_ctrl_c();
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        term::leave();
        default_hook(info);
    }));

    match app::App::new(opts).run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => { eprintln!("promptpad: {e}"); ExitCode::FAILURE }
    }
}

/// Ctrl+C while an agent runs belongs to the agent; promptpad must not die.
/// (While promptpad itself is open, Ctrl+C arrives as a normal key.)
/// A handler function, unlike "ignore", is not inherited by the agent.
#[cfg(windows)]
fn ignore_ctrl_c() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(handler: Option<unsafe extern "system" fn(u32) -> i32>, add: i32) -> i32;
    }
    unsafe extern "system" fn handler(ctrl_type: u32) -> i32 {
        // CTRL_C_EVENT = 0, CTRL_BREAK_EVENT = 1: swallow. Others (close, logoff): default.
        (ctrl_type <= 1) as i32
    }
    unsafe { SetConsoleCtrlHandler(Some(handler), 1); }
}

#[cfg(unix)]
fn ignore_ctrl_c() {
    extern "C" {
        fn signal(sig: i32, handler: extern "C" fn(i32)) -> usize;
    }
    extern "C" fn noop(_: i32) {}
    unsafe { signal(2, noop); } // SIGINT
}

#[cfg(not(any(windows, unix)))]
fn ignore_ctrl_c() {}

fn subcommand(c: &str, rest: &[String]) -> ExitCode {
    store::ensure();
    let cfg = store::load_config();
    match c {
        "where" => println!("{}", store::paths().root.display()),
        "changelog" => println!("promptpad {}\nChangelog: {}", update::VERSION, update::changelog_url(update::VERSION)),
        "sessions" => {
            let all = sessions::list();
            if all.is_empty() { println!("No sessions yet. Every prompt you send is saved in a session."); }
            for s in &all {
                println!("{:<24} {:>3} prompt{}  {}", s.name, s.count, if s.count == 1 { " " } else { "s" }, s.last);
            }
            println!("\n{}", store::paths().sessions.display());
        }
        "resume" => {
            let chats = store::load_chats();
            if chats.is_empty() { println!("No chats to resume yet. Chats you have with an agent inside promptpad are listed here."); }
            let db = store::load_agents().unwrap_or_else(agents::default_db);
            for c in &chats {
                let agent = db.agents.iter().find(|a| a.id == c.agent).map(|a| a.label.as_str()).unwrap_or(&c.agent);
                let title: String = if c.title.chars().count() > 50 { format!("{}…", c.title.chars().take(49).collect::<String>()) } else { c.title.clone() };
                println!("{title:<50}  {agent:<16}  {:<10}  {}", store::ago(c.updated), c.dir);
            }
            if !chats.is_empty() { println!("\nRun promptpad --resume in a terminal to reopen one."); }
        }
        "promptlates" => {
            for t in store::list_templates() {
                let on = if cfg.active_template.as_deref() == Some(t.name.as_str()) { "●" } else { " " };
                println!("{on} {:<20} {}", t.name, t.description);
            }
            println!("\n{}", store::paths().templates.display());
        }
        "agents" => {
            let db = store::load_agents().unwrap_or_else(agents::default_db);
            let def = cfg.default_agent.clone().filter(|d| db.agents.iter().any(|a| &a.id == d)).or_else(|| db.agents.first().map(|a| a.id.clone()));
            for a in &db.agents {
                let on = if def.as_ref() == Some(&a.id) { "●" } else { " " };
                let inst = if agents::which(&a.command).is_some() { "installed" } else { "NOT INSTALLED" };
                println!("{on} {:<18} {:<26} {inst}{}", a.id, a.label, if a.profile.is_some() { "  (own login)" } else { "" });
            }
        }
        "projects" => {
            let mut projects = store::load_projects();
            match rest.first().map(|s| s.as_str()) {
                Some("add") => {
                    let folder = rest.get(1).map(|s| s.as_str()).unwrap_or(".");
                    let dir = match std::path::absolute(folder) {
                        Ok(d) if d.is_dir() => d,
                        _ => { eprintln!("Not a folder: {folder}"); return ExitCode::FAILURE; }
                    };
                    let dir_s = dir.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
                    let dir_s = if dir_s.ends_with(':') { format!("{dir_s}\\") } else { dir_s };
                    let same = |p: &str| if cfg!(windows) { p.to_lowercase() == dir_s.to_lowercase() } else { p == dir_s };
                    if let Some(f) = projects.iter().find(|p| same(&p.path)) {
                        println!("Already saved as \"{}\"", f.name);
                        return ExitCode::SUCCESS;
                    }
                    let name = if rest.len() > 2 { rest[2..].join(" ") } else {
                        Path::new(&dir_s).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| dir_s.clone())
                    };
                    let base = { let s = style::slug(&name); if s.is_empty() { "project".to_string() } else { s } };
                    let mut id = base.clone();
                    let mut n = 2;
                    while projects.iter().any(|p| p.id == id) { id = format!("{base}-{n}"); n += 1; }
                    projects.push(store::Project { id, name: name.clone(), path: dir_s.clone(), ..Default::default() });
                    store::save_projects(&projects);
                    println!("Added project \"{name}\" → {dir_s}");
                }
                Some(_) => { eprintln!("Usage: promptpad projects [add [folder] [name]]"); return ExitCode::FAILURE; }
                None => {
                    if projects.is_empty() { println!("No projects yet. Add one with: promptpad projects add [folder]   (or Ctrl+P inside promptpad)"); }
                    for p in &projects {
                        let on = if cfg.active_project.as_deref() == Some(p.id.as_str()) { "●" } else { " " };
                        let missing = if Path::new(&p.path).is_dir() { "" } else { "  (missing)" };
                        println!("{on} {:<24} {}{missing}", p.name, p.path);
                    }
                }
            }
        }
        _ => unreachable!(),
    }
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &str) -> Vec<String> { s.split_whitespace().map(String::from).collect() }

    #[test]
    fn resume_flag() {
        for a in ["--resume", "-r", "--agent claude --resume"] {
            match parse_args(&args(a), true) {
                Cli::Open(o, None) => assert!(o.resume && !o.sessions, "{a}"),
                _ => panic!("{a} should open promptpad"),
            }
            assert!(matches!(parse_args(&args(a), false), Cli::Cmd(c, _) if c == "resume"), "{a} without a terminal lists the chats");
        }
        assert!(matches!(parse_args(&args(""), true), Cli::Open(o, None) if !o.resume));
        assert!(matches!(parse_args(&args("notes.md"), true), Cli::Open(_, Some(f)) if f == "notes.md"));
        assert!(matches!(parse_args(&args("--nope"), true), Cli::Bad(a) if a == "--nope"));
        assert!(matches!(parse_args(&args("sessions"), true), Cli::Open(o, _) if o.sessions));
        assert!(matches!(parse_args(&args("update --check"), true), Cli::Update { check: true }));
        assert!(matches!(parse_args(&args("projects add . web"), true), Cli::Cmd(c, r) if c == "projects" && r == ["add", ".", "web"]));
    }
}

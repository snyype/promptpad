//! promptpad: write prompts without fear of hitting Enter, then send them to
//! Claude Code, Codex, Gemini CLI or any other CLI agent.

mod agents;
mod app;
mod editor;
mod input;
mod session;
mod sessions;
mod skills;
mod store;
mod style;
mod term;
mod update;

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
  promptpad where                  show where promptpad keeps its files
  promptpad update [--check]       update promptpad to the latest release
  promptpad changelog              show where to read what changed

pp is a short name for promptpad: every command above also works as pp.

Inside: Enter = new line, Ctrl+S = send, Ctrl+P projects, stacks and skills, Ctrl+T promptlates, Ctrl+R sessions, Ctrl+G agents, Ctrl+O settings, F1 help.";

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let mut opts = app::Opts { agent: None, sessions: false, template: None, project: None, text: None };
    let mut file: Option<String> = None;
    let mut cmd: Option<(String, Vec<String>)> = None;
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_str();
        let mut val = || { i += 1; argv.get(i).cloned() };
        match a {
            "-h" | "--help" => { println!("{HELP}"); return ExitCode::SUCCESS; }
            "-v" | "--version" => { println!("{}", env!("CARGO_PKG_VERSION")); return ExitCode::SUCCESS; }
            "-a" | "--agent" => opts.agent = val(),
            "-t" | "--promptlate" | "--template" => opts.template = val(),
            "-p" | "--project" => opts.project = val(),
            "agents" | "where" | "changelog" => cmd = Some((a.to_string(), vec![])),
            "promptlates" | "templates" => cmd = Some(("promptlates".to_string(), vec![])),
            "sessions" => {
                if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() { opts.sessions = true; } else { cmd = Some((a.to_string(), vec![])); }
            }
            "update" => {
                update::cleanup_old();
                let check = argv[i + 1..].iter().any(|x| x == "--check");
                return match update::run(check) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => { eprintln!("promptpad update: {e}"); ExitCode::FAILURE }
                };
            }
            "projects" => { cmd = Some((a.to_string(), argv[i + 1..].to_vec())); break; }
            _ if !a.starts_with('-') => file = Some(a.to_string()),
            _ => { eprintln!("Unknown option: {a}\n\n{HELP}"); return ExitCode::FAILURE; }
        }
        i += 1;
    }

    if let Some((c, rest)) = cmd { return subcommand(&c, &rest); }

    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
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

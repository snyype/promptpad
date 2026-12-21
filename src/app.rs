//! The promptpad TUI: an editor where Enter never sends, plus screens for
//! sending, projects, templates, agents and history. Every screen is a small
//! loop that draws, reads keys, and returns when it is done.

use crate::agents::{self, NewAgent};
use crate::editor::{parse_list, Editor, VRow};
use crate::input::{self, Key, K};
use crate::store::{self, Agent, AgentsDb, Config, HistoryEntry, Project, Stack, Template};
use crate::style::*;
use crate::term;
use crate::session::{self, Access};
use crate::skills;
use crate::sessions;

mod chat;
mod settings;
mod more;
mod slash;
mod md;
mod table;
mod taskpane;
use more::{Nav, Threads};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const G: usize = 7; // gutter: "  12 │ "
/// Columns between the threads and tasks counts in the editor header (about 40px).
const THREADS_GAP: usize = 5;

/// What a click on the editor header opens.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit { Agent, Promptlate, Place, Threads }

/// The editor rows on screen from the last draw: (screen row, line, first char, end char).
static EDITOR_MAP: std::sync::Mutex<Vec<(usize, usize, usize, usize)>> = std::sync::Mutex::new(Vec::new());

/// The (line, column) of the text under a screen cell, if the text area is there.
fn text_pos(x: usize, y: usize) -> Option<(usize, usize)> {
    let map = EDITOR_MAP.lock().ok()?;
    let &(_, line, s, e) = map.iter().find(|r| r.0 == y).or_else(|| map.last().filter(|r| y > r.0))?;
    let col = if map.last().is_some_and(|r| y > r.0) { e } else { (s + x.saturating_sub(G)).min(e) };
    Some((line, col))
}
const STARTER: &str = "Think it through before you start, and use any skills or tools that fit.\n\n- \n\n## Task\n\n{{prompt}}";
const TICK: Duration = Duration::from_millis(500);

type Hints = &'static [(&'static str, &'static str)];

pub struct Opts {
    pub agent: Option<String>,
    /// Open the sessions list first (`promptpad sessions`).
    pub sessions: bool,
    /// Open the list of chats to reopen first (`promptpad --resume`).
    pub resume: bool,
    pub template: Option<String>,
    pub project: Option<String>,
    pub text: Option<String>,
}

struct Screen {
    rows: Vec<String>,
    cursor: Option<(usize, usize)>,
}

type Status = Option<(String, bool)>;

// ---- free helpers ----------------------------------------------------------------

fn cwd() -> String { std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| ".".into()) }
fn is_dir(p: &str) -> bool { Path::new(p).is_dir() }
fn norm_path(p: &str) -> String {
    let abs = std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p));
    let s = abs.to_string_lossy().trim_end_matches(['\\', '/']).to_string();
    if cfg!(windows) { s.to_lowercase() } else { s }
}
fn same_path(a: &str, b: &str) -> bool { norm_path(a) == norm_path(b) }
fn expand_home(p: &str) -> String {
    if p == "~" { return store::home_dir().to_string_lossy().into_owned(); }
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        return store::home_dir().join(rest).to_string_lossy().into_owned();
    }
    p.to_string()
}
fn first_line(t: &str) -> String { t.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim().to_string() }
/// "full access" as "Full access".
fn cap(s: &str) -> String { let mut c = s.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }

fn rule(w: usize) -> String { edge(&"─".repeat(w)) }

/// The tab row of the Projects screen: Projects | Stacks | Skills.
fn project_tabs(active: usize) -> String {
    let tab = |s: &str, on: bool| if on { inv(&format!(" {s} ")) } else { gray(&format!(" {s} ")) };
    format!("{} {} {} {}", tab("Projects", active == 0), tab("Stacks", active == 1), tab("Threads", active == 2), tab("Skills", active == 3))
}

fn header(title: &str, right: &str, w: usize) -> String {
    let left = format!("{} {title}", inv(&bold(" promptpad ")));
    // A newer promptpad, found in the background: shown on every screen while there's room.
    if let Some(n) = crate::update::notice() {
        let with = format!("{}   {right}", green(&format!("↑ {n}")));
        if vlen(&left) + vlen(&with) + 2 <= w { return join_lr(&left, &with, w, ' '); }
    }
    join_lr(&left, right, w, ' ')
}

fn footer(st: &Status, w: usize, hints: &[(&str, &str)], right: &str) -> [String; 2] {
    let s = match st {
        Some((t, true)) => red(&format!(" {t} ")),
        Some((t, false)) => green(&format!(" {t} ")),
        None => String::new(),
    };
    let r = if right.is_empty() { String::new() } else { format!(" {right} {}", edge("──")) };
    // While the borders show an access mode, the mode is named on the left, with its key.
    let mode = match session::Access::of_edge(edge_code()) {
        Some(a) if s.is_empty() => format!(" {} {} ", edge(&format!("⏵ {}", a.label())), gray("(⇧Tab)")),
        _ => String::new(),
    };
    [join_lr(&format!("{}{mode}{s}", edge("──")), &r, w, '─'), hints_line(hints, w)]
}

fn draw(sc: &Screen) -> io::Result<()> {
    // A new size (or a resize event) clears the whole screen in the same write.
    let (w, h, clear) = term::frame_size();
    let s = term::frame(&sc.rows, sc.cursor, w, h, clear);
    let mut o = io::stdout().lock();
    o.write_all(s.as_bytes())?;
    o.flush()
}

fn style_chunk(line: &[char], r: &VRow) -> String {
    let t: Vec<char> = line[r.s..r.e].to_vec();
    let text: String = t.iter().collect();
    if r.s == 0 {
        let hashes = line.iter().take_while(|&&c| c == '#').count();
        if (1..=6).contains(&hashes) && line.get(hashes) == Some(&' ') { return bold(&magenta(&text)); }
        if let Some(m) = parse_list(line) {
            let end = m.len.min(t.len());
            let ind = m.indent.min(end);
            let a: String = t[..ind].iter().collect();
            let b: String = t[ind..end].iter().collect();
            let rest: String = t[end..].iter().collect();
            let rest = if m.checkbox == Some(true) { gray(&rest) } else { hl(&rest) };
            return format!("{a}{}{rest}", cyan(&b));
        }
    }
    hl(&text)
}

#[allow(clippy::too_many_arguments)]
fn render_editor(ed: &mut Editor, st: &Status, title: &str, right: &str, hints: &[(&str, &str)], placeholder: &str, below: Vec<String>) -> Screen {
    let (w, h) = term::size();
    let ww = w.saturating_sub(1);
    let mut rows = vec![header(title, right, ww), rule(ww)];
    // Rows under the text (the used-command cards) only while there's room for both.
    let below = if h > below.len() + 10 { below } else { vec![] };
    let hh = h.saturating_sub(4 + below.len()).max(1);
    let v = ed.view(ww.saturating_sub(G + 1).max(10), hh);
    if let Ok(mut m) = EDITOR_MAP.lock() { *m = v.rows.iter().enumerate().map(|(y, r)| (2 + y, r.i, r.s, r.e)).collect(); }
    for y in 0..hh {
        match v.rows.get(y) {
            Some(r) => {
                let num = if r.s == 0 { format!("{:>4}", r.i + 1) } else { "    ".into() };
                rows.push(format!("{}{}{}", gray(&format!("{num} ")), edge("│ "), style_chunk(&ed.lines[r.i], r)));
            }
            None => rows.push(String::new()),
        }
    }
    if ed.is_empty() && ed.lines.len() == 1 && !placeholder.is_empty() {
        rows[2] = format!("{}{}{}", gray("   1 "), edge("│ "), gray(placeholder));
    }
    rows.extend(below);
    let more = if v.total > hh { format!("{}% · ", ((ed.scroll + hh) * 100) / v.total) } else { String::new() };
    let info = gray(&format!("{more}Ln {}, Col {} · {} words", ed.row + 1, ed.col + 1, ed.word_count()));
    rows.extend(footer(st, ww, hints, &info));
    Screen { rows, cursor: Some((G + v.cx, 2 + v.cy)) }
}

/// Editing keys shared by the prompt and template editors. Returns a status message, if any.
fn edit_key(ed: &mut Editor, k: &Key) -> Option<String> {
    if k.is_clear_all() {
        if ed.is_empty() { return None; }
        ed.set_text("");
        return Some("Cleared everything. Ctrl+Z brings it back.".into());
    }
    let word = k.ctrl || k.alt;
    match &k.k {
        K::Paste(t) => ed.insert_text(t, "paste"),
        K::Char(c) if k.ctrl => match c {
            'a' => ed.home(),
            'e' => ed.end(),
            'b' => ed.toggle_bullet(),
            'l' => ed.toggle_numbered(),
            'x' => ed.toggle_checkbox(),
            'k' => ed.kill_to_end(),
            'u' => ed.kill_to_start(),
            'w' => ed.delete_word_back(),
            'z' => ed.undo(),
            'y' => ed.redo(),
            _ => {}
        },
        K::Char(c) if !k.alt => ed.insert_text(&c.to_string(), "type"),
        K::Enter if !k.alt => ed.newline(),
        K::Backspace => if word { ed.delete_word_back() } else { ed.backspace() },
        K::Delete => if k.ctrl { ed.delete_word_fwd() } else { ed.del() },
        K::Tab => ed.tab(),
        K::BackTab => ed.outdent(),
        K::Left => if word { ed.word_left() } else { ed.left() },
        K::Right => if word { ed.word_right() } else { ed.right() },
        K::Up => if k.alt { ed.move_line(-1) } else { ed.up() },
        K::Down => if k.alt { ed.move_line(1) } else { ed.down() },
        K::Home => if k.ctrl { ed.doc_start() } else { ed.home() },
        K::End => if k.ctrl { ed.doc_end() } else { ed.end() },
        K::PageUp => ed.page(-1),
        K::PageDown => ed.page(1),
        _ => {}
    }
    None
}

fn drives() -> Vec<String> {
    "CDEFGHIJKLMNOPQRSTUVWXYZAB".chars().map(|l| format!("{l}:\\")).filter(|d| is_dir(d)).collect()
}

// ---- list screens ------------------------------------------------------------------

#[derive(Clone, Default)]
struct Item {
    label: String,
    tag: String,
    detail: String,
}

impl Item {
    fn new(label: impl Into<String>, detail: impl Into<String>) -> Self { Item { label: label.into(), tag: String::new(), detail: detail.into() } }
    fn tagged(mut self, on: bool) -> Self { self.tag = if on { green("●") } else { " ".into() }; self }
}

struct ListSpec {
    title: String,
    subtitle: Option<String>,
    items: Vec<Item>,
    previews: Option<Vec<String>>,
    preview_title: &'static str,
    hints: Hints,
    empty: &'static str,
}

#[derive(Default)]
struct LS {
    sel: usize,
    scroll: usize,
}

enum LE {
    Select(usize),
    Key(Key),
    Cancel,
}

// ---- the app ------------------------------------------------------------------------

pub struct App {
    cfg: Config,
    db: AgentsDb,
    templates: Vec<Template>,
    projects: Vec<Project>,
    project: Option<String>,
    stacks: Vec<Stack>,
    /// Clickable parts of the editor header, from the last draw: (first column, end, what).
    head_hits: Vec<(usize, usize, Hit)>,
    /// Text being selected with the mouse, as (column, row) screen cells: start and now.
    sel: Option<((usize, usize), (usize, usize))>,
    selecting: bool,
    /// The active stack, by id. While one is active the agent works on its apps, not on a project.
    stack: Option<String>,
    /// This run's session folder name, created when the first prompt is sent.
    session: Option<String>,
    open_sessions_first: bool,
    open_resume_first: bool,
    menu: slash::Menu,
    ed: Editor,
    status: Option<(String, bool, Instant)>,
    last_save: Instant,
}

impl App {
    pub fn new(o: Opts) -> Self {
        store::ensure();
        let mut cfg = store::load_config();
        let mut db = store::load_agents().unwrap_or_else(|| {
            let d = agents::default_db();
            store::save_agents(&d);
            d
        });
        if agents::add_found(&mut db) { store::save_agents(&db); }
        if !db.agents.iter().any(|a| Some(&a.id) == cfg.default_agent.as_ref()) {
            cfg.default_agent = db.agents.first().map(|a| a.id.clone());
        }
        if let Some(a) = &o.agent {
            if db.agents.iter().any(|x| &x.id == a) { cfg.default_agent = Some(a.clone()); }
        }
        let templates = store::list_templates();
        // Each start begins fresh unless turned off in Settings: no promptlate, full access.
        if cfg.fresh_start {
            cfg.active_template = None;
            cfg.access = "full".into();
            store::save_config(&cfg);
        }
        if let Some(t) = &o.template { cfg.active_template = if t == "none" { None } else { Some(t.clone()) }; }
        if let Some(t) = &cfg.active_template {
            if !templates.iter().any(|x| &x.name == t) { cfg.active_template = None; }
        }
        let projects = store::load_projects();
        let text = o.text.clone().unwrap_or_else(store::load_draft);
        let stacks = store::load_stacks();
        let mut app = App { cfg, db, templates, projects, project: None, stacks, head_hits: vec![], sel: None, selecting: false, stack: None, session: None, open_sessions_first: o.sessions, open_resume_first: o.resume, menu: slash::Menu::default(), ed: Editor::new(&text), status: None, last_save: Instant::now() };
        app.project = app.start_project(o.project.as_deref());
        // Every start begins without a stack; pick one in Ctrl+P, Stacks.
        app.set_stack(None);
        if o.project.is_some() && app.project.is_none() {
            app.set_status(format!("No project called \"{}\". Using the current folder.", o.project.unwrap()), true);
        }
        app
    }

    pub fn run(mut self) -> io::Result<()> {
        term::enter()?;
        // Have Claude's command list ready for the first "/".
        if let Some(a) = self.agent().cloned() { slash::refresh_in_background(&a, Path::new(&self.work_dir(self.project.as_deref()))); }
        let r = (|| {
            if self.open_resume_first { self.open_resume()?; } else if self.open_sessions_first { self.open_sessions()?; }
            self.main_loop()
        })();
        self.save_draft();
        term::leave();
        if r.is_ok() && !self.ed.is_empty() {
            println!("{}", gray("promptpad: your draft is saved. Run promptpad to pick up where you left off."));
        }
        r
    }

    fn main_loop(&mut self) -> io::Result<()> {
        loop {
            // The mouse clicks the header and selects text; on again after a chat turns it off.
            term::mouse(true);
            let mut sc = self.render_main();
            if let Some((a, b)) = self.sel { chat::highlight(&mut sc.rows, a, b); }
            draw(&sc)?;
            for k in self.keys()? {
                if self.main_key(k)? { return Ok(()); }
            }
            if self.ed.dirty && self.last_save.elapsed() > Duration::from_millis(400) { self.save_draft(); }
        }
    }

    fn keys(&mut self) -> io::Result<Vec<Key>> { input::read_keys(TICK) }

    fn save_draft(&mut self) {
        store::save_draft(&self.ed.text());
        self.ed.dirty = false;
        self.last_save = Instant::now();
    }

    fn set_status(&mut self, t: impl Into<String>, err: bool) { self.status = Some((t.into(), err, Instant::now())); }
    fn st(&self) -> Status {
        self.status.as_ref().filter(|s| s.2.elapsed() < Duration::from_secs(5)).map(|s| (s.0.clone(), s.1))
    }

    fn agent(&self) -> Option<&Agent> { self.db.agents.iter().find(|a| Some(&a.id) == self.cfg.default_agent.as_ref()) }
    fn template(&self, name: Option<&str>) -> Option<&Template> { name.and_then(|n| self.templates.iter().find(|t| t.name == n)) }
    fn project_by(&self, id: Option<&str>) -> Option<&Project> { id.and_then(|i| self.projects.iter().find(|p| p.id == i)) }
    fn stack_by(&self, id: Option<&str>) -> Option<&Stack> { id.and_then(|i| self.stacks.iter().find(|s| s.id == i)) }
    /// The folder an agent starts in: the stack's, else the project's, else the current folder.
    fn dir_of(&self, proj: Option<&str>, stack: Option<&str>) -> String {
        if let Some(d) = self.stack_by(stack).and_then(|s| s.dir()) { return d; }
        self.project_by(proj).map(|p| p.path.clone()).unwrap_or_else(cwd)
    }
    /// The folder for `id`, or the active stack's while one is active.
    fn work_dir(&self, id: Option<&str>) -> String {
        self.dir_of(id, self.stack.as_deref())
    }
    fn stack_name(&self, _proj: Option<&str>, stack: Option<&str>) -> Option<String> {
        self.stack_by(stack).map(|s| s.name.clone())
    }
    fn reload_templates(&mut self) { self.templates = store::list_templates(); }

    // ---- projects ---------------------------------------------------------------
    /// The project named on the command line; else the saved project that
    /// contains the folder pp started in; else, when started from the home
    /// folder, the last project used; else none (the current folder).
    fn start_project(&self, name: Option<&str>) -> Option<String> {
        if let Some(n) = name {
            let n = n.to_lowercase();
            return self.projects.iter().find(|p| p.id == n || p.name.to_lowercase() == n).map(|p| p.id.clone());
        }
        let here = norm_path(&cwd());
        let sep = std::path::MAIN_SEPARATOR;
        let inside = self.projects.iter()
            .filter(|p| { let pp = norm_path(&p.path); here == pp || here.starts_with(&format!("{pp}{sep}")) })
            .max_by_key(|p| p.path.len());
        if let Some(p) = inside { return Some(p.id.clone()); }
        if same_path(&cwd(), &store::home_dir().to_string_lossy()) {
            return self.cfg.active_project.clone().filter(|id| self.projects.iter().any(|p| &p.id == id));
        }
        None
    }

    /// Pick a project (None: the current folder). It replaces the active stack.
    fn set_project(&mut self, id: Option<String>) {
        if id.is_some() {
            self.stack = None;
            self.cfg.active_stack = None;
        }
        self.cfg.active_project = id.clone();
        self.project = id;
        store::save_config(&self.cfg);
    }

    /// Pick a stack (None: back to the project or current folder).
    fn set_stack(&mut self, id: Option<String>) {
        self.cfg.active_stack = id.clone();
        self.stack = id;
        store::save_config(&self.cfg);
    }

    /// Save a sent prompt: into this run's session folder, and the history list.
    fn record(&mut self, text: &str, agent: &Agent, promptlate: Option<&str>, mode: &str, dir: &str, proj: Option<&str>, stack: Option<&str>) {
        if self.session.is_none() { self.session = sessions::start().ok(); }
        let project = self.project_by(proj).map(|p| p.name.clone());
        let stack_name = self.stack_name(proj, stack);
        if let Some(s) = &self.session {
            let meta = sessions::Meta { agent: &agent.label, promptlate, project: project.as_deref(), stack: stack_name.as_deref(), mode, folder: dir };
            if let Err(e) = sessions::save(s, text, &meta) { self.set_status(format!("Couldn't save the prompt to your session: {e}"), true); }
        }
        store::append_history(&HistoryEntry { ts: store::now_ms(), agent: agent.id.clone(), template: promptlate.map(String::from), mode: mode.into(), cwd: dir.into(), project: proj.map(String::from), text: text.into() });
    }

    // ---- main editor ------------------------------------------------------------
    fn render_main(&mut self) -> Screen {
        // The borders show the access mode: red full access, magenta can edit files, cyan asks first.
        let _edge = EdgeGuard::new(Access::parse(&self.cfg.access).edge());
        let st = self.st();
        let title = format!(
            "{}{}{}{}",
            gray("agent "),
            self.agent().map(|a| cyan(&a.label)).unwrap_or_else(|| red("none")),
            gray("   promptlate "),
            self.cfg.active_template.as_deref().map(yellow).unwrap_or_else(|| gray("none")),
        );
        let right = match (self.stack_by(self.stack.as_deref()), self.project_by(self.project.as_deref())) {
            (Some(s), _) => {
                let missing = s.apps.iter().filter(|a| !is_dir(&a.path)).count();
                let n = s.apps.len();
                format!("{}{}{}{}", gray("stack "), cyan(&s.name), gray(&format!(" · {n} app{}", if n == 1 { "" } else { "s" })), if missing > 0 { red(&format!(" ({missing} folder{} missing)", if missing == 1 { "" } else { "s" })) } else { String::new() })
            }
            (None, Some(p)) => {
                let dir = self.work_dir(self.project.as_deref());
                format!("{}{}{}", gray("project "), cyan(&p.name), if is_dir(&dir) { String::new() } else { red(" (folder missing)") })
            }
            (None, None) => gray(&format!("folder {}", short_path(&cwd(), 36))),
        };
        // The threads of where you are, then this project's tasks (worked through in the chat, F4 there).
        let of = match (self.stack_by(self.stack.as_deref()), self.project_by(self.project.as_deref())) {
            (Some(s), _) => Threads::Stack(s.id.clone(), String::new()),
            (None, Some(p)) => Threads::Project(p.id.clone(), String::new()),
            (None, None) => Threads::Folder(cwd()),
        };
        let tn = store::load_chats().iter().filter(|c| of.holds(c)).count();
        let threads = cyan(&format!("{tn} thread{}", if tn == 1 { "" } else { "s" }));
        let key = crate::tasks::key(self.project.as_deref(), &self.work_dir(self.project.as_deref()));
        let (d, n) = crate::tasks::count(&crate::tasks::load(&key));
        let chip = crate::tasks::label(d, n);
        let tasks = if n > 0 && d == n { green(&chip) } else { cyan(&chip) };
        let place = right;
        // Short of room, the threads and tasks go first, so the project stays.
        let ww = term::size().0.saturating_sub(1);
        let full = format!("{threads}{}{tasks}   {place}", " ".repeat(THREADS_GAP));
        let fits = 12 + vlen(&title) + vlen(&full) + 1 <= ww;
        let right = if fits { full } else { place.clone() };
        // Where a click on the header goes: agent, promptlate, threads, project or stack.
        let a_end = 12 + 6 + vlen(&self.agent().map(|a| a.label.clone()).unwrap_or_else(|| "none".into()));
        let t_start = a_end + 3;
        let t_end = t_start + 11 + vlen(self.cfg.active_template.as_deref().unwrap_or("none"));
        let r_end = ww;
        let r_start = r_end.saturating_sub(vlen(&right));
        self.head_hits = vec![(12, a_end, Hit::Agent), (t_start, t_end, Hit::Promptlate), (r_end.saturating_sub(vlen(&place)), r_end, Hit::Place)];
        if fits { self.head_hits.push((r_start, r_start + vlen(&threads), Hit::Threads)); }
        const HINTS: Hints = &[("^S", "send"), ("/", "commands"), ("⇧Tab", "access"), ("^P", "project"), ("^T", "promptlates"), ("^G", "agents"), ("^R", "sessions"), ("^O", "settings"), ("^B", "bullet"), ("^L", "1."), ("^X", "[ ]"), ("Tab", "indent"), ("^Z", "undo"), ("F1", "help"), ("^Q", "quit")];
        let mut sc = render_editor(&mut self.ed, &st, &title, &right, HINTS, "Write your prompt. Enter only adds a new line. Nothing is sent until you press Ctrl+S. Type / for commands.", vec![]);
        // The command list: for the / menu, the highlighting and the cards.
        let agent = self.agent().cloned();
        let dir = self.work_dir(self.project.as_deref());
        let key = format!("{}|{dir}|{}", agent.as_ref().map(|a| a.id.as_str()).unwrap_or(""), agent.as_ref().map(slash::cache_stamp).unwrap_or(0));
        self.menu.load(key, || {
            if let Some(a) = &agent { slash::refresh_in_background(a, Path::new(&dir)); }
            let mut v = slash::ours(slash::MAIN);
            if let Some(a) = &agent { v.extend(slash::agent_commands(a, Path::new(&dir))); }
            v
        });
        let ww = term::size().0.saturating_sub(1);
        let mut below: Vec<String> = slash::cards(&slash::used_in(&self.ed.text(), self.menu.cmds()), ww.saturating_sub(G + 1)).into_iter().map(|l| format!("{}{l}", " ".repeat(G))).collect();
        // The / menu sits at the bottom, above the key hints, not over the text.
        if slash::typed(&self.ed).is_some() {
            let menu = self.menu.rows(&self.ed, ww);
            below.extend(menu);
        }
        if let Some(bar) = self.usage_row(ww) { below.push(bar); }
        if !below.is_empty() {
            let st = self.st();
            let ph = if slash::typed(&self.ed).is_some() { "" } else { "Write your prompt. Enter only adds a new line. Nothing is sent until you press Ctrl+S. Type / for commands." };
            sc = render_editor(&mut self.ed, &st, &title, &right, HINTS, ph, below);
        }
        sc
    }

    /// The prompt with the stack's description in front, while on a stack.
    fn with_stack(&self, stk: Option<&str>, text: String) -> String {
        match self.stack_by(stk).filter(|s| !s.apps.is_empty()) {
            Some(s) => format!("{}\n\n---\n\n{text}", s.prompt()),
            None => text,
        }
    }

    /// Claude, allowed into the stack's app folders outside the one it starts in.
    fn stack_agent(&self, mut a: Agent, stk: Option<&str>) -> Agent {
        if a.kind != "claude" { return a; }
        let Some(s) = self.stack_by(stk) else { return a };
        for d in s.extra_dirs().into_iter().rev() {
            for list in [&mut a.args, &mut a.headless_args] { list.insert(0, d.clone()); list.insert(0, "--add-dir".into()); }
        }
        a
    }

    /// The usage bar under the editor: Claude only, and only while it's on in Settings.
    fn usage_row(&self, w: usize) -> Option<String> {
        if !self.cfg.usage_bar || self.agent().map(|a| a.kind.as_str()) != Some("claude") { return None; }
        Some(crate::usage::row(crate::usage::load().as_ref(), w))
    }

    /// Run one of promptpad's commands from the main editor. Returns true to quit.
    fn main_command(&mut self, name: &str) -> io::Result<bool> {
        match name {
            "sessions" => self.open_sessions()?,
            "resume" => self.open_resume()?,
            "mcp" => { self.open_mcp()?; }
            "threads" => {
                // The active stack's or project's threads; with none there yet, every thread.
                let of = match (self.stack_by(self.stack.as_deref()), self.project_by(self.project.as_deref())) {
                    (Some(s), _) => Threads::Stack(s.id.clone(), s.name.clone()),
                    (None, Some(p)) => Threads::Project(p.id.clone(), p.name.clone()),
                    (None, None) => Threads::Folder(cwd()),
                };
                let of = if self.latest_thread(&of).is_some() { of } else { Threads::All };
                self.open_threads(of)?;
            }
            "projects" => self.open_projects()?,
            "promptlates" => self.open_templates()?,
            "agents" => self.open_agents()?,
            "settings" => self.open_settings()?,
            "help" => self.open_help()?,
            "quit" => return Ok(true),
            "subagents" => {
                let Some(agent) = self.agent().cloned() else { return Ok(false) };
                let dir = self.work_dir(self.project.as_deref());
                if let Some(line) = self.pick_subagent(&agent, Path::new(&dir))? {
                    let had = self.ed.text();
                    self.ed.set_text(&if had.trim().is_empty() { line } else { format!("{line}\n{had}") });
                    self.ed.cursor_to_start();
                    self.ed.end();
                }
            }
            _ => {}
        }
        self.menu.refresh();
        Ok(false)
    }

    /// Clicks, drags and the wheel in the editor. None: not a mouse event.
    fn main_mouse(&mut self, k: &Key) -> io::Result<Option<bool>> {
        let pos = |x: u16, y: u16| (x as usize, y as usize);
        match k.k {
            K::Click(x, y) => {
                let (x, y) = pos(x, y);
                self.sel = None;
                if y == 0 {
                    if let Some(h) = self.head_hits.iter().find(|(a, b, _)| x >= *a && x < *b).map(|t| t.2) {
                        return self.open_hit(h).map(Some);
                    }
                } else if let Some((line, col)) = text_pos(x, y) {
                    self.ed.row = line;
                    self.ed.col = col;
                    self.sel = Some(((x, y), (x, y)));
                    self.selecting = true;
                }
                Ok(Some(false))
            }
            K::Drag(x, y) => {
                if let (true, Some(s)) = (self.selecting, self.sel.as_mut()) { s.1 = pos(x, y); }
                Ok(Some(false))
            }
            K::Release(x, y) => {
                if !self.selecting { return Ok(Some(false)); }
                self.selecting = false;
                let Some((a, _)) = self.sel else { return Ok(Some(false)) };
                let b = pos(x, y);
                if a == b { self.sel = None; return Ok(Some(false)); }
                self.sel = Some((a, b));
                let (Some(p), Some(q)) = (text_pos(a.0, a.1), text_pos(b.0, b.1)) else { return Ok(Some(false)) };
                let text = self.text_between(p, q);
                if !text.is_empty() {
                    let how = if crate::clip::copy(&text) { "" } else { " (through the terminal)" };
                    self.set_status(format!("Copied {} characters{how}.", text.chars().count()), false);
                }
                Ok(Some(false))
            }
            K::WheelUp | K::WheelDown => {
                for _ in 0..3 { if k.k == K::WheelUp { self.ed.up() } else { self.ed.down() } }
                Ok(Some(false))
            }
            _ => {
                // Any key ends a selection; the copy stays on the clipboard.
                self.sel = None;
                Ok(None)
            }
        }
    }

    /// The editor text between two (line, column) points, in either order.
    fn text_between(&self, p: (usize, usize), q: (usize, usize)) -> String {
        let (s, e) = if p <= q { (p, q) } else { (q, p) };
        let mut out = String::new();
        for l in s.0..=e.0.min(self.ed.lines.len().saturating_sub(1)) {
            let line = &self.ed.lines[l];
            let from = if l == s.0 { s.1.min(line.len()) } else { 0 };
            let to = if l == e.0 { e.1.min(line.len()) } else { line.len() };
            out.extend(line[from..to.max(from)].iter());
            if l != e.0 { out.push('\n'); }
        }
        out
    }

    /// Open what a header click points at.
    fn open_hit(&mut self, h: Hit) -> io::Result<bool> {
        match h {
            Hit::Agent => self.open_agents()?,
            Hit::Promptlate => self.open_templates()?,
            Hit::Place => self.open_projects()?,
            Hit::Threads => return self.main_command("threads"),
        }
        Ok(false)
    }

    /// Returns true to quit.
    fn main_key(&mut self, k: Key) -> io::Result<bool> {
        if let Some(quit) = self.main_mouse(&k)? { return Ok(quit); }
        // Shift+Tab changes the access mode. (Backspace after a list marker still outdents.)
        if k.k == K::BackTab {
            let a = Access::parse(&self.cfg.access).next();
            self.cfg.access = a.as_str().into();
            store::save_config(&self.cfg);
            self.set_status(format!("{}: {}.", cap(a.label()), a.blurb()), false);
            return Ok(false);
        }
        if let Some(p) = self.menu.key(&mut self.ed, &k) {
            if let slash::Pick::Run(c) = p { return self.main_command(&c.name); }
            return Ok(false);
        }
        // Enter runs a promptpad command typed out on its own, like /sessions: it never goes to the agent.
        if k.k == K::Enter && !k.ctrl && !k.alt {
            if let Some((name, args)) = slash::own(slash::MAIN, &self.ed.text()).filter(|_| !self.ed.text().trim().contains('\n')) {
                if args.is_empty() { self.ed.set_text(""); return self.main_command(&name); }
            }
        }
        if k.is_ctrl('s') || (k.alt && k.k == K::Enter) {
            // A whole promptpad command typed out, like /sessions, runs here.
            if let Some((name, args)) = slash::split(&self.ed.text()) {
                if args.is_empty() && slash::MAIN.iter().any(|(n, _)| *n == name) {
                    self.ed.set_text("");
                    return self.main_command(&name);
                }
            }
            self.open_send()?;
            return Ok(false);
        }
        if k.is_ctrl('t') { self.open_templates()?; return Ok(false); }
        if k.is_ctrl('g') { self.open_agents()?; return Ok(false); }
        if k.is_ctrl('p') { self.open_projects()?; return Ok(false); }
        if k.is_ctrl('r') { self.open_sessions()?; return Ok(false); }
        if k.is_ctrl('q') || k.is_ctrl('c') || k.is_ctrl('d') { return Ok(true); }
        if k.k == K::F(1) { self.open_help()?; return Ok(false); }
        if k.is_ctrl('o') { self.open_settings()?; return Ok(false); }
        if k.is_ctrl('n') {
            if !self.ed.is_empty() { self.ed.set_text(""); self.set_status("Cleared. Ctrl+Z brings it back.", false); }
            return Ok(false);
        }
        if k.k == K::Esc { return Ok(false); }
        if let Some(msg) = edit_key(&mut self.ed, &k) { self.set_status(msg, false); }
        Ok(false)
    }

    // ---- generic screens ----------------------------------------------------------
    fn render_list(&self, sp: &ListSpec, st: &mut LS) -> Screen {
        let (w, h) = term::size();
        let ww = w.saturating_sub(1);
        let mut rows = vec![header(&bold(&sp.title), "", ww), rule(ww)];
        if let Some(sub) = &sp.subtitle {
            for l in wrap_plain(sub, ww.saturating_sub(2)) { rows.push(format!(" {}", gray(&l))); }
            rows.push(String::new());
        }
        let n = sp.items.len();
        if n > 0 && st.sel >= n { st.sel = n - 1; }
        let avail = h.saturating_sub(rows.len() + 2).max(1);
        let has_prev = sp.previews.is_some() && n > 0;
        let list_h = if has_prev { (avail * 45 / 100).min(n).max(1) } else { avail };
        if n == 0 { rows.push(format!("  {}", gray(sp.empty))); }
        if st.sel < st.scroll { st.scroll = st.sel; }
        if st.sel >= st.scroll + list_h { st.scroll = st.sel + 1 - list_h; }
        let label_w = (sp.items.iter().map(|i| vlen(&i.label)).max().unwrap_or(4).max(4) + 2).min(38);
        for idx in st.scroll..(st.scroll + list_h).min(n) {
            let it = &sp.items[idx];
            let on = idx == st.sel;
            let lab = fit(&it.label, label_w);
            rows.push(format!(
                "{}{} {}{}",
                if on { cyan(" › ") } else { "   ".into() },
                if on { bold(&lab) } else { lab },
                if it.tag.is_empty() { String::new() } else { format!("{} ", it.tag) },
                gray(&it.detail)
            ));
        }
        if has_prev {
            rows.push(String::new());
            rows.push(gray(&format!("── {} {}", sp.preview_title, "─".repeat(ww.saturating_sub(12)))));
            let pv = wrap_plain(&sp.previews.as_ref().unwrap()[st.sel], ww.saturating_sub(3));
            let room = h.saturating_sub(rows.len() + 2);
            for l in pv.iter().take(room) { rows.push(format!("  {}", hl(l))); }
            if pv.len() > room && room > 0 {
                let last = rows.len() - 1;
                rows[last] = format!("  {}", gray(&format!("… {} more lines", pv.len() - room + 1)));
            }
        }
        rows.resize(h.saturating_sub(2), String::new());
        let info = if n > 0 { gray(&format!("{}/{}", st.sel + 1, n)) } else { String::new() };
        rows.extend(footer(&self.st(), ww, sp.hints, &info));
        Screen { rows, cursor: None }
    }

    fn list(&mut self, sp: &ListSpec, st: &mut LS) -> io::Result<LE> {
        loop {
            let sc = self.render_list(sp, st);
            draw(&sc)?;
            let n = sp.items.len();
            for k in self.keys()? {
                match k.k {
                    K::Up => st.sel = st.sel.saturating_sub(1),
                    K::Down => { if st.sel + 1 < n { st.sel += 1 } }
                    K::PageUp => st.sel = st.sel.saturating_sub(10),
                    K::PageDown => st.sel = (st.sel + 10).min(n.saturating_sub(1)),
                    K::Home => st.sel = 0,
                    K::End => st.sel = n.saturating_sub(1),
                    K::Esc => return Ok(LE::Cancel),
                    K::Char('q') if k.ctrl => return Ok(LE::Cancel),
                    K::Enter => { if n > 0 { return Ok(LE::Select(st.sel)); } }
                    K::Redraw => {}
                    _ => return Ok(LE::Key(k)),
                }
            }
        }
    }

    fn simple_rows(&self, title: &str, body: &str) -> Vec<String> {
        let (w, _) = term::size();
        let ww = w.saturating_sub(1);
        let mut rows = vec![header(&bold(title), "", ww), rule(ww), String::new()];
        for l in wrap_plain(body, ww.saturating_sub(2)) { rows.push(format!(" {l}")); }
        rows
    }

    fn finish(&self, mut rows: Vec<String>, hints: &[(&str, &str)]) -> Vec<String> {
        let (w, h) = term::size();
        rows.resize(h.saturating_sub(2), String::new());
        rows.extend(footer(&self.st(), w.saturating_sub(1), hints, ""));
        rows
    }

    fn ask_text(&mut self, title: &str, prompt: &str, value: &str, mask: bool, hint: &str) -> io::Result<Option<String>> {
        let mut v: Vec<char> = value.chars().collect();
        let mut cur = v.len();
        loop {
            let (w, _) = term::size();
            let mut rows = self.simple_rows(title, prompt);
            rows.push(String::new());
            let fw = w.saturating_sub(6).max(5);
            let off = (cur + 1).saturating_sub(fw);
            let shown: String = if mask { "•".repeat(v.len()) } else { v.iter().collect() };
            let shown: String = shown.chars().skip(off).take(fw).collect();
            rows.push(format!(" {} {shown}", cyan("›")));
            let cy = rows.len() - 1;
            rows.push(String::new());
            for l in wrap_plain(hint, w.saturating_sub(3)) { if !hint.is_empty() { rows.push(format!(" {}", gray(&l))); } }
            let rows = self.finish(rows, &[("Enter", "OK"), ("Esc", "cancel")]);
            draw(&Screen { rows, cursor: Some((3 + cur - off, cy)) })?;
            for k in self.keys()? {
                match &k.k {
                    K::Enter => return Ok(Some(v.iter().collect())),
                    K::Esc => return Ok(None),
                    _ if k.is_clear_all() || k.is_ctrl('u') => { v.clear(); cur = 0; }
                    K::Char(c) if !k.ctrl && !k.alt => { v.insert(cur, *c); cur += 1; }
                    K::Paste(t) => {
                        for c in t.lines().next().unwrap_or("").chars() { v.insert(cur, c); cur += 1; }
                    }
                    K::Backspace => { if cur > 0 { cur -= 1; v.remove(cur); } }
                    K::Delete => { if cur < v.len() { v.remove(cur); } }
                    K::Left => cur = cur.saturating_sub(1),
                    K::Right => cur = (cur + 1).min(v.len()),
                    K::Home => cur = 0,
                    K::End => cur = v.len(),
                    K::Char('a') if k.ctrl => cur = 0,
                    K::Char('e') if k.ctrl => cur = v.len(),
                    _ => {}
                }
            }
        }
    }

    fn ask_yes_no(&mut self, title: &str, msg: &str, def: bool) -> io::Result<Option<bool>> {
        loop {
            let mut rows = self.simple_rows(title, msg);
            rows.push(String::new());
            rows.push(format!(" {}", if def { format!("{}{}", bold(&cyan("[Y]es")), gray(" / [n]o")) } else { format!("{}{}", gray("[y]es / "), bold(&cyan("[N]o"))) }));
            let rows = self.finish(rows, &[("y", "yes"), ("n", "no"), ("Enter", if def { "yes" } else { "no" }), ("Esc", "cancel")]);
            draw(&Screen { rows, cursor: None })?;
            for k in self.keys()? {
                match (k.plain().map(|c| c.to_ascii_lowercase()), &k.k) {
                    (Some('y'), _) => return Ok(Some(true)),
                    (Some('n'), _) => return Ok(Some(false)),
                    (_, K::Enter) => return Ok(Some(def)),
                    (_, K::Esc) => return Ok(None),
                    _ => {}
                }
            }
        }
    }

    fn ask_pick(&mut self, title: &str, subtitle: &str, items: Vec<Item>) -> io::Result<Option<usize>> {
        let spec = ListSpec {
            title: title.into(), subtitle: Some(subtitle.into()), items, previews: None, preview_title: "",
            hints: &[("↑/↓", "move"), ("Enter", "choose"), ("Esc", "cancel")], empty: "",
        };
        let mut st = LS::default();
        loop {
            match self.list(&spec, &mut st)? {
                LE::Select(i) => return Ok(Some(i)),
                LE::Cancel => return Ok(None),
                LE::Key(_) => {}
            }
        }
    }

    fn show_message(&mut self, title: &str, text: &str) -> io::Result<()> {
        let mut scroll = 0usize;
        loop {
            let (w, h) = term::size();
            let ww = w.saturating_sub(1);
            let body = wrap_plain(text, ww.saturating_sub(2));
            let room = h.saturating_sub(4);
            scroll = scroll.min(body.len().saturating_sub(room));
            let mut rows = vec![header(&bold(title), "", ww), rule(ww)];
            for l in body.iter().skip(scroll).take(room) { rows.push(format!(" {l}")); }
            let rows = self.finish(rows, &[("↑/↓", "scroll"), ("Esc / Enter", "close")]);
            draw(&Screen { rows, cursor: None })?;
            for k in self.keys()? {
                match k.k {
                    K::Up => scroll = scroll.saturating_sub(1),
                    K::Down => scroll += 1,
                    K::PageUp => scroll = scroll.saturating_sub(10),
                    K::PageDown => scroll += 10,
                    K::Esc | K::Enter | K::Char('q') => return Ok(()),
                    _ => {}
                }
            }
        }
    }

    /// Hand the terminal to another program, then come back. Returns whether it ran.
    fn external(&mut self, note: &str, wait: bool, f: impl FnOnce() -> io::Result<()>) -> io::Result<bool> {
        term::leave();
        println!("\n{}\n", cyan(note));
        let r = f();
        let ok = r.is_ok();
        if let Err(e) = r { println!("\n{}", red(&format!("✗ {e}"))); }
        if wait || !ok {
            print!("\n{}", gray("Press any key to go back to promptpad…"));
            io::stdout().flush()?;
            term::wait_key()?;
        }
        term::enter()?;
        Ok(ok)
    }

    // ---- send ---------------------------------------------------------------------
    fn open_send(&mut self) -> io::Result<()> {
        if self.ed.is_empty() {
            self.set_status("Nothing to send yet. Write a prompt first.", true);
            return Ok(());
        }
        if self.db.agents.is_empty() {
            if self.ask_yes_no("No agents", "You have no agents set up yet. Add one now?", true)? == Some(true) { self.add_agent()?; }
            if self.db.agents.is_empty() { return Ok(()); }
        }
        let mut ai = self.db.agents.iter().position(|a| Some(&a.id) == self.cfg.default_agent.as_ref()).unwrap_or(0);
        let mut tpl = self.cfg.active_template.clone();
        let mut mode = self.cfg.mode.clone();
        let mut proj = self.project.clone();
        let mut stk = self.stack.clone();
        let mut scroll = 0usize;
        let mut inst: HashMap<String, bool> = HashMap::new();
        loop {
            let (w, h) = term::size();
            let ww = w.saturating_sub(1);
            let a = self.db.agents[ai].clone();
            let installed = *inst.entry(a.id.clone()).or_insert_with(|| agents::which(&a.command).is_some());
            let dir = self.dir_of(proj.as_deref(), stk.as_deref());
            let pname = self.project_by(proj.as_deref()).map(|p| p.name.clone());
            let sname = self.stack_name(proj.as_deref(), stk.as_deref());
            let raw = self.ed.text();
            let as_cmd = slash::prepare(&self.db.agents[ai], Path::new(&dir), &raw);
            let text = as_cmd.clone().unwrap_or_else(|| self.with_stack(stk.as_deref(), store::compose(&raw, self.template(tpl.as_deref()), &dir, pname.as_deref(), sname.as_deref())));
            let label = |s: &str| format!("  {}", gray(&format!("{s:<10}")));
            let many = self.db.agents.len() > 1;
            let mut rows = vec![header(&bold("Ready to send"), "", ww), rule(ww), String::new()];
            rows.push(format!(
                "{}{}{}{}   {}",
                label("Agent"),
                if many { cyan("‹ ") } else { String::new() },
                bold(&a.label),
                if many { cyan(" ›") } else { String::new() },
                if installed { green("ready") } else { red(&format!("\"{}\" isn't installed (Ctrl+G to set it up)", a.command)) }
            ));
            rows.push(format!("{}{}", label("Promptlate"), if as_cmd.is_some() { gray("skipped: this is one of the agent's slash commands, sent as a command") } else { tpl.as_deref().map(yellow).unwrap_or_else(|| gray("none: your prompt goes as written")) }));
            let no_headless = mode == "headless" && a.headless_args.is_empty();
            rows.push(format!("{}{}", label("Mode"), match mode.as_str() {
                "inside" => match session::unsupported(&a) {
                    None => format!("{}{}", bold("inside promptpad"), gray("  replies and tool calls show here; follow-ups use this editor")),
                    Some(_) => format!("{}{}", bold("inside promptpad"), red("  this agent has no headless command (press m for another mode)")),
                },
                "interactive" => format!("{}{}", bold("interactive"), gray("  opens the agent's own interface with your prompt")),
                _ => format!("{}{}", bold("headless"), gray(if no_headless { "  not supported by this agent, will open interactive" } else { "  runs once, prints the answer, then comes back" })),
            }));
            if mode == "inside" {
                let acc = Access::parse(&self.cfg.access);
                let name = if acc == Access::Full { red(acc.label()) } else { bold(acc.label()) };
                rows.push(format!("{}{name}{}", label("Access"), gray(&format!("  {}", acc.blurb()))));
            }
            rows.push(format!(
                "{}{}  {}",
                label(if sname.is_some() { "Stack" } else { "Project" }),
                match (&pname, &sname) { (_, Some(s)) => format!("{} {}", bold(s), gray(&format!("({})", self.stack_by(stk.as_deref()).map(|x| x.apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default()))), (Some(p), None) => bold(p), _ => gray("current folder") },
                if is_dir(&dir) { gray(&short_path(&dir, ww.saturating_sub(40).max(10))) } else { red(&format!("folder not found: {dir}")) }
            ));
            rows.push(String::new());
            let nlines = text.lines().count();
            rows.push(join_lr(&gray("── what the agent will receive "), &gray(&format!(" {nlines} lines · {} chars ──", text.chars().count())), ww, '─'));
            let pv = wrap_plain(&text, ww.saturating_sub(4));
            let room = h.saturating_sub(rows.len() + 2).max(1);
            scroll = scroll.min(pv.len().saturating_sub(room));
            for l in pv.iter().skip(scroll).take(room) { rows.push(format!("  {}", hl(l))); }
            let mut hints = vec![("Enter", "launch"), ("←/→", "agent"), ("p", "project"), ("t", "promptlate"), ("m", "mode")];
            if mode == "inside" { hints.push(("a", "access")); }
            hints.extend([("↑/↓", "scroll"), ("Esc", "back to editing")]);
            let rows = self.finish(rows, &hints);
            draw(&Screen { rows, cursor: None })?;

            let n = self.db.agents.len();
            for k in self.keys()? {
                match (&k.k, k.plain()) {
                    (K::Esc, _) => return Ok(()),
                    (K::Char('q'), _) if k.ctrl => return Ok(()),
                    (K::Enter, _) => return self.launch(ai, tpl, mode, proj, stk),
                    (K::Char('s'), _) if k.ctrl => return self.launch(ai, tpl, mode, proj, stk),
                    (K::Left, _) => ai = (ai + n - 1) % n,
                    (K::Right | K::Tab, _) => ai = (ai + 1) % n,
                    (K::Up, _) => scroll = scroll.saturating_sub(1),
                    (K::Down, _) => scroll += 1,
                    (K::PageUp, _) => scroll = scroll.saturating_sub(10),
                    (K::PageDown, _) => scroll += 10,
                    (_, Some('t')) => {
                        let names: Vec<Option<String>> = std::iter::once(None).chain(self.templates.iter().map(|t| Some(t.name.clone()))).collect();
                        let i = names.iter().position(|x| *x == tpl).unwrap_or(0);
                        tpl = names[(i + 1) % names.len()].clone();
                    }
                    (_, Some('p')) => {
                        // Steps through: current folder, each project, then each stack.
                        let mut places: Vec<(Option<String>, Option<String>)> = vec![(None, None)];
                        for p in &self.projects { places.push((Some(p.id.clone()), None)); }
                        for s in &self.stacks { if !s.apps.is_empty() { places.push((None, Some(s.id.clone()))); } }
                        let i = places.iter().position(|x| x.0 == proj && x.1 == stk).unwrap_or(0);
                        (proj, stk) = places[(i + 1) % places.len()].clone();
                    }
                    (_, Some('m')) => mode = match mode.as_str() { "inside" => "interactive", "interactive" => "headless", _ => "inside" }.into(),
                    (_, Some('a')) if mode == "inside" => {
                        self.cfg.access = Access::parse(&self.cfg.access).next().as_str().into();
                        store::save_config(&self.cfg);
                    }
                    _ => {}
                }
            }
        }
    }

    fn launch(&mut self, ai: usize, tpl: Option<String>, mode: String, proj: Option<String>, stk: Option<String>) -> io::Result<()> {
        let agent = self.db.agents[ai].clone();
        let dir = self.dir_of(proj.as_deref(), stk.as_deref());
        let pname = self.project_by(proj.as_deref()).map(|p| p.name.clone());
        let sname = self.stack_name(proj.as_deref(), stk.as_deref());
        if !is_dir(&dir) {
            self.set_status(format!("The project folder doesn't exist anymore: {dir}"), true);
            return Ok(());
        }
        self.cfg.default_agent = Some(agent.id.clone());
        self.cfg.active_template = tpl.clone();
        self.cfg.mode = mode.clone();
        self.set_project(proj.clone());
        self.set_stack(stk.clone());
        let raw = self.ed.text();
        // An agent slash command goes as typed: a promptlate around it would stop it being a command.
        // On a stack, Claude may work in every app folder, not just the one it starts in.
        let agent = self.stack_agent(agent, stk.as_deref());
        let text = slash::prepare(&agent, Path::new(&dir), &raw).unwrap_or_else(|| self.with_stack(stk.as_deref(), store::compose(&raw, self.template(tpl.as_deref()), &dir, pname.as_deref(), sname.as_deref())));
        if mode == "inside" {
            if let Some(why) = session::unsupported(&agent) {
                self.set_status(why, true);
                return Ok(());
            }
            self.record(&raw, &agent, tpl.as_deref(), &mode, &dir, proj.as_deref(), stk.as_deref());
            self.ed.set_text("");
            self.save_draft();
            let place = match (pname, sname) {
                (_, Some(s)) => format!("stack {s}"),
                (Some(p), None) => p,
                _ => short_path(&dir, 40),
            };
            return self.chat(agent, text, &raw, dir, place, proj, stk);
        }
        let full = Access::parse(&self.cfg.access) == Access::Full;
        let note = format!("promptpad → {} ({mode}) in {dir}", agent.label);
        let ok = self.external(&note, mode == "headless", || agents::run(&agent, &text, &mode, Path::new(&dir), full).map(|_| ()))?;
        if ok {
            self.record(&raw, &agent, tpl.as_deref(), &mode, &dir, proj.as_deref(), stk.as_deref());
            self.ed.set_text("");
            self.save_draft();
            self.set_status(format!("Sent to {}. Ctrl+Z brings the prompt back, Ctrl+R shows your sessions.", agent.label), false);
        }
        Ok(())
    }

    // ---- templates ----------------------------------------------------------------
    fn open_templates(&mut self) -> io::Result<()> {
        let mut st = LS { sel: self.cfg.active_template.as_deref().and_then(|a| self.templates.iter().position(|t| t.name == a)).map(|i| i + 1).unwrap_or(0), scroll: 0 };
        loop {
            let active = self.cfg.active_template.clone();
            let mut items = vec![Item::new("(none)", "send prompts exactly as written").tagged(active.is_none())];
            let mut previews = vec!["Your prompt is sent unchanged.".to_string()];
            for t in &self.templates {
                items.push(Item::new(&t.name, &t.description).tagged(active.as_deref() == Some(t.name.as_str())));
                previews.push(t.body.clone());
            }
            let spec = ListSpec {
                title: "Promptlates".into(),
                subtitle: Some(format!("The active promptlate (●) wraps every prompt you send. {{{{prompt}}}} marks where your text goes. Promptlates are plain .md files in {}", store::paths().templates.display())),
                items, previews: Some(previews), preview_title: "promptlate",
                hints: &[("Enter", "use"), ("e", "edit"), ("n", "new"), ("s", "save prompt as promptlate"), ("i", "insert into prompt"), ("c", "copy"), ("d", "delete"), ("Esc", "back")],
                empty: "",
            };
            let ev = self.list(&spec, &mut st)?;
            let cur = if st.sel > 0 { self.templates.get(st.sel - 1).cloned() } else { None };
            match ev {
                LE::Cancel => return Ok(()),
                LE::Select(i) => {
                    self.cfg.active_template = if i == 0 { None } else { Some(self.templates[i - 1].name.clone()) };
                    store::save_config(&self.cfg);
                    let msg = match &self.cfg.active_template {
                        Some(n) => format!("Promptlate \"{n}\" will wrap your prompt"),
                        None => "No promptlate: prompts go as written".into(),
                    };
                    self.set_status(msg, false);
                    return Ok(());
                }
                LE::Key(k) => match (k.plain(), cur) {
                    (Some('e'), Some(t)) => self.edit_template(t, false)?,
                    (Some('n'), _) => self.new_template(None)?,
                    (Some('s'), _) => {
                        if self.ed.is_empty() { self.set_status("The editor is empty.", true); } else { let body = self.ed.text(); self.new_template(Some(body))?; }
                    }
                    (Some('i'), Some(t)) => {
                        let (a, b) = match t.body.find("{{prompt}}") {
                            Some(i) => (t.body[..i].to_string(), t.body[i + 10..].replace("{{prompt}}", "")),
                            None => (t.body.clone(), String::new()),
                        };
                        self.ed.insert_around(&a, &b);
                        self.set_status(format!("Inserted \"{}\". Your cursor is where {{{{prompt}}}} was.", t.name), false);
                        return Ok(());
                    }
                    (Some('c'), Some(t)) => {
                        let name = self.ask_text("Copy promptlate", "Name for the copy:", &format!("{}-copy", t.name), false, "")?;
                        let name = slug(&name.unwrap_or_default());
                        if name.is_empty() { continue; }
                        if self.templates.iter().any(|x| x.name == name) { self.set_status(format!("\"{name}\" already exists"), true); continue; }
                        store::save_template(&name, &t.description, &t.body);
                        self.reload_templates();
                        self.set_status(format!("Copied to \"{name}\""), false);
                    }
                    (Some('d'), Some(t)) => {
                        let msg = format!("Delete the promptlate \"{}\"? This removes {}.", t.name, t.file.display());
                        if self.ask_yes_no("Delete promptlate", &msg, false)? == Some(true) {
                            store::delete_template(&t.name);
                            if self.cfg.active_template.as_deref() == Some(t.name.as_str()) { self.cfg.active_template = None; store::save_config(&self.cfg); }
                            self.reload_templates();
                            self.set_status(format!("Deleted \"{}\"", t.name), false);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    fn new_template(&mut self, body: Option<String>) -> io::Result<()> {
        let raw = self.ask_text("New promptlate", "Name (letters, numbers and dashes):", "", false, "Example: refactor-safely")?;
        let name = slug(&raw.unwrap_or_default());
        if name.is_empty() { return Ok(()); }
        if self.templates.iter().any(|t| t.name == name) {
            self.set_status(format!("A promptlate called \"{name}\" already exists"), true);
            return Ok(());
        }
        let Some(description) = self.ask_text("New promptlate", "One line about what it is for (optional):", "", false, "")? else { return Ok(()) };
        let t = Template { name, description, body: body.unwrap_or_else(|| STARTER.into()), file: PathBuf::new() };
        self.edit_template(t, true)
    }

    fn edit_template(&mut self, mut t: Template, is_new: bool) -> io::Result<()> {
        let mut ed = Editor::new(&t.body);
        ed.cursor_to_start();
        let mut meta_changed = false;
        const HINTS: Hints = &[("^S", "save"), ("Esc", "close"), ("^D", "description"), ("^B", "bullet"), ("^L", "1."), ("Tab", "indent"), ("^Z", "undo"), ("{{prompt}}", "your text goes here")];
        loop {
            let title = format!(
                "{}{}{}{}",
                bold("Editing promptlate "),
                yellow(&t.name),
                if is_new { gray(" (new)") } else { String::new() },
                if ed.is_modified() || meta_changed { gray("  • unsaved") } else { String::new() }
            );
            let st = self.st();
            let sc = render_editor(&mut ed, &st, &title, &gray(&t.description), HINTS,
                "Write the promptlate. Put {{prompt}} where your prompt should go; leave it out and your prompt is added at the end.", vec![]);
            draw(&sc)?;
            for k in self.keys()? {
                if k.is_ctrl('s') {
                    store::save_template(&t.name, &t.description, &ed.text());
                    self.reload_templates();
                    self.set_status(format!("Saved promptlate \"{}\"", t.name), false);
                    return Ok(());
                }
                if k.k == K::Esc || k.is_ctrl('q') {
                    if ed.is_modified() || meta_changed || is_new {
                        if self.ask_yes_no("Unsaved changes", &format!("Close \"{}\" without saving?", t.name), false)? != Some(true) { break; }
                    }
                    return Ok(());
                }
                if k.is_ctrl('d') {
                    if let Some(d) = self.ask_text("Description", "One line about what this promptlate is for:", &t.description, false, "")? {
                        t.description = d;
                        meta_changed = true;
                    }
                    break;
                }
                if let Some(msg) = edit_key(&mut ed, &k) { self.set_status(msg, false); }
            }
        }
    }

    // ---- agents -------------------------------------------------------------------
    fn open_agents(&mut self) -> io::Result<()> {
        let mut st = LS { sel: self.db.agents.iter().position(|a| Some(&a.id) == self.cfg.default_agent.as_ref()).unwrap_or(0), scroll: 0 };
        let mut found: HashMap<String, Option<PathBuf>> = HashMap::new();
        loop {
            let mut items = vec![];
            let mut previews = vec![];
            for a in &self.db.agents {
                let at = found.entry(a.id.clone()).or_insert_with(|| agents::which(&a.command)).clone();
                let detail = format!("{}{}", if at.is_some() { String::new() } else { red("not installed  ") }, gray(&format!("{}{}", a.command, if a.profile.is_some() { "  · own login" } else { "" })));
                items.push(Item { label: a.label.clone(), tag: String::new(), detail }.tagged(Some(&a.id) == self.cfg.default_agent.as_ref()));
                previews.push(agents::describe(a, at.as_deref()));
            }
            let spec = ListSpec {
                title: "Agents".into(),
                subtitle: Some("Coding agents promptpad can hand your prompt to. An agent can have its own login, so you can keep several Claude or Codex accounts side by side. ● = default.".into()),
                items, previews: Some(previews), preview_title: "details",
                hints: &[("Enter", "make default"), ("a", "add"), ("l", "log in"), ("i", "install"), ("r", "rename"), ("d", "remove"), ("Esc", "back")],
                empty: "No agents yet. Press a to add one.",
            };
            let ev = self.list(&spec, &mut st)?;
            let cur = self.db.agents.get(st.sel).cloned();
            match ev {
                LE::Cancel => return Ok(()),
                LE::Select(i) => {
                    let a = &self.db.agents[i];
                    self.cfg.default_agent = Some(a.id.clone());
                    let msg = format!("Default agent: {}", a.label);
                    store::save_config(&self.cfg);
                    self.set_status(msg, false);
                }
                LE::Key(k) => match (k.plain(), cur) {
                    (Some('a'), _) => { self.add_agent()?; found.clear(); }
                    (Some('l'), Some(a)) => { self.login_agent(&a)?; found.clear(); }
                    (Some('i'), Some(a)) => { self.install_agent(&a, false)?; found.clear(); }
                    (Some('r'), Some(a)) => {
                        if let Some(name) = self.ask_text("Rename agent", "New display name:", &a.label, false, "")? {
                            if !name.trim().is_empty() {
                                if let Some(x) = self.db.agents.iter_mut().find(|x| x.id == a.id) { x.label = name.trim().into(); }
                                store::save_agents(&self.db);
                            }
                        }
                    }
                    (Some('d'), Some(a)) => {
                        let keep = if a.profile.is_some() { " Its login folder stays on disk in case you want it back." } else { "" };
                        if self.ask_yes_no("Remove agent", &format!("Remove \"{}\" from promptpad?{keep}", a.label), false)? == Some(true) {
                            self.db.agents.retain(|x| x.id != a.id);
                            if self.cfg.default_agent.as_ref() == Some(&a.id) { self.cfg.default_agent = self.db.agents.first().map(|x| x.id.clone()); }
                            store::save_agents(&self.db);
                            store::save_config(&self.cfg);
                            self.set_status(format!("Removed {}", a.label), false);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    fn install_agent(&mut self, a: &Agent, skip_confirm: bool) -> io::Result<()> {
        let Some(cmd) = agents::install_cmd(a) else {
            return self.show_message("Install", &format!("promptpad doesn't know how to install \"{}\". Install it yourself, make sure it is on your PATH, then come back.", a.command));
        };
        if !skip_confirm {
            let found = agents::which(&a.command);
            let q = match &found {
                Some(p) => format!("\"{}\" is already installed at {}. Run the installer again anyway?\n\nThis runs:\n  {cmd}", a.command, p.display()),
                None => format!("Install \"{}\"?\n\nThis runs:\n  {cmd}", a.command),
            };
            if self.ask_yes_no("Install", &q, found.is_none())? != Some(true) { return Ok(()); }
        }
        self.external(&format!("Running: {cmd}"), true, || agents::shell(&cmd))?;
        Ok(())
    }

    fn login_agent(&mut self, a: &Agent) -> io::Result<()> {
        if a.login_args.is_none() {
            let msg = if a.kind == "claude-api" {
                format!("{} uses an API key, so there is nothing to log in to. To change the key, remove this agent and add it again.", a.label)
            } else {
                format!("{} has no login step set up. If it needs one, log in with its own command.", a.label)
            };
            return self.show_message("Log in", &msg);
        }
        if agents::which(&a.command).is_none() {
            if self.ask_yes_no("Not installed", &format!("\"{}\" isn't installed. Install it first?", a.command), true)? == Some(true) {
                self.install_agent(a, true)?;
            }
            if agents::which(&a.command).is_none() { return Ok(()); }
        }
        let note = agents::login_note(a);
        self.external(&note, true, || agents::login(a).map(|_| ()))?;
        Ok(())
    }

    fn add_agent(&mut self) -> io::Result<()> {
        let items = agents::PRESETS.iter().map(|p| Item::new(p.title, p.blurb)).collect();
        let Some(pi) = self.ask_pick("Add agent", "What do you want to add? You can add the same kind more than once, for example two Claude subscriptions.", items)? else { return Ok(()) };
        let p = &agents::PRESETS[pi];
        let kind = p.kind;
        let same = self.db.agents.iter().filter(|a| a.kind == kind || (p.profile_env.is_some() && a.command == p.command)).count();
        let def_name = if same > 0 { format!("{} {}", p.label, same + 1) } else { p.label.to_string() };

        let Some(label) = self.ask_text("Add agent", "Display name:", if kind == "custom" { "" } else { &def_name }, false, "")? else { return Ok(()) };
        let label = if label.trim().is_empty() { def_name.clone() } else { label.trim().to_string() };
        let base = { let s = slug(&label); if s.is_empty() { kind.to_string() } else { s } };
        let mut id = base.clone();
        let mut n = 2;
        while self.db.agents.iter().any(|a| a.id == id) { id = format!("{base}-{n}"); n += 1; }
        let mut o = NewAgent { label: label.clone(), ..Default::default() };

        if kind == "custom" {
            let Some(cmd) = self.ask_text("Custom agent", "Command to run (on your PATH, or a full path):", "", false, "Examples: aider, opencode, C:\\tools\\my-agent.exe")? else { return Ok(()) };
            if cmd.trim().is_empty() { return Ok(()); }
            o.command = Some(cmd.trim().into());
            let Some(args) = self.ask_text("Custom agent", "Arguments. {prompt} becomes your prompt; {promptFile} becomes the path of a file that contains it.", "{prompt}", false, "")? else { return Ok(()) };
            o.args = Some(agents::split_args(&args));
            let Some(h) = self.ask_text("Custom agent", "Arguments for headless mode (run once and print). Leave empty if it has none.", "", false, "")? else { return Ok(()) };
            o.headless = Some(if h.trim().is_empty() { vec![] } else { agents::split_args(&h) });
        }

        if kind == "claude-api" {
            o.isolated = true;
            let hint = format!("A key typed here is saved in plain text in {}.", store::paths().agents.display());
            let Some(key) = self.ask_text("API key", "Anthropic API key (starts with sk-ant-). Leave empty to read ANTHROPIC_API_KEY from your environment each time.", "", true, &hint)? else { return Ok(()) };
            let v = if key.trim().is_empty() { "${env:ANTHROPIC_API_KEY}".to_string() } else { key.trim().to_string() };
            o.env.push(("ANTHROPIC_API_KEY".into(), v));
        } else if p.profile_env.is_some() {
            let q = format!("Give \"{label}\" its own login?\n\nYes: it gets its own account, separate from your other {} agents (use this for a second subscription).\nNo: it shares the login you already use when you run \"{}\" yourself.", p.label, p.command);
            let Some(iso) = self.ask_yes_no("Separate login?", &q, same > 0)? else { return Ok(()) };
            o.isolated = iso;
        }

        let a = agents::create(kind, &id, o);
        self.db.agents.push(a.clone());
        if self.agent().is_none() { self.cfg.default_agent = Some(a.id.clone()); }
        store::save_agents(&self.db);
        store::save_config(&self.cfg);
        self.set_status(format!("Added {}", a.label), false);

        if agents::which(&a.command).is_none() {
            if let Some(cmd) = agents::install_cmd(&a) {
                if self.ask_yes_no("Install", &format!("\"{}\" isn't installed yet. Install it now?\n\nThis runs:\n  {cmd}", a.command), true)? == Some(true) {
                    self.install_agent(&a, true)?;
                }
            }
        }
        if a.login_args.is_some() && agents::which(&a.command).is_some() {
            let extra = if a.profile.is_some() { " It has its own login, so you can use a different account here." } else { "" };
            if self.ask_yes_no("Log in", &format!("Log in to {} now?{extra}", a.label), a.profile.is_some())? == Some(true) {
                let note = agents::login_note(&a);
                self.external(&note, true, || agents::login(&a).map(|_| ()))?;
            }
        }
        Ok(())
    }

    // ---- projects -----------------------------------------------------------------
    fn open_projects(&mut self) -> io::Result<()> {
        let mut st = LS { sel: self.project.as_deref().and_then(|id| self.projects.iter().position(|p| p.id == id)).map(|i| i + 1).unwrap_or(0), scroll: 0 };
        loop {
            let chats = store::load_chats();
            let threads = |of: Threads| { let n = chats.iter().filter(|c| of.holds(c)).count(); if n == 0 { String::new() } else { gray(&format!("  {n} thread{}", if n == 1 { "" } else { "s" })) } };
            let mut items = vec![Item::new("Current folder", format!("{}{}", short_path(&cwd(), 70), threads(Threads::Folder(cwd())))).tagged(self.project.is_none() && self.stack.is_none())];
            for p in &self.projects {
                let detail = format!("{}{}{}", short_path(&p.path, 70), if is_dir(&p.path) { String::new() } else { red("  folder missing") }, threads(Threads::Project(p.id.clone(), String::new())));
                items.push(Item { label: p.name.clone(), tag: String::new(), detail }.tagged(self.project.as_deref() == Some(p.id.as_str())));
            }
            let add_detail = if self.projects.is_empty() { "No projects yet. Add the folders you work in so you can switch between them." } else { "" };
            items.push(Item { label: cyan("+ Add a folder…"), tag: " ".into(), detail: add_detail.into() });
            let add_idx = items.len() - 1;
            let spec = ListSpec {
                title: project_tabs(0),
                subtitle: Some("Agents start inside the selected project (●), so they work on the right code. Pick one, or add a folder. Tab shows your stacks, then the project's skills.".into()),
                items, previews: None, preview_title: "",
                hints: &[("Enter", "open latest thread"), ("u", "use, new prompt"), ("h", "threads"), ("Tab", "stacks"), ("a", "add folder"), ("r", "rename"), ("d", "remove"), ("Esc", "back")],
                empty: "",
            };
            let ev = self.list(&spec, &mut st)?;
            let cur = if st.sel >= 1 && st.sel < add_idx { self.projects.get(st.sel - 1).cloned() } else { None };
            if let LE::Key(Key { k: k @ (K::Tab | K::BackTab), .. }) = &ev {
                // Skills of the highlighted row; on "Add a folder", of the active project.
                let (dir, name) = match (&cur, st.sel) {
                    (Some(p), _) => (p.path.clone(), p.name.clone()),
                    (None, 0) => (cwd(), "the current folder".to_string()),
                    _ => (self.work_dir(self.project.as_deref()), self.project_by(self.project.as_deref()).map(|p| p.name.clone()).unwrap_or_else(|| "the current folder".into())),
                };
                if !is_dir(&dir) { self.set_status(format!("That folder doesn't exist anymore: {dir}"), true); continue; }
                let pid = match (&cur, st.sel) { (Some(p), _) => Some(p.id.clone()), (None, 0) => None, _ => self.project.clone() };
                // 1 = Stacks, 2 = Threads, 3 = Skills; stepping past either end comes back here.
                let mut tab = if *k == K::Tab { 1 } else { 3 };
                loop {
                    let nav = match tab { 1 => self.project_stacks(pid.clone(), &name)?, 2 => self.threads_tab()?, _ => self.project_skills(&dir, &name)? };
                    match nav {
                        Nav::Close => return Ok(()),
                        Nav::Next => { tab += 1; if tab > 3 { break; } }
                        Nav::Prev => { tab -= 1; if tab < 1 { break; } }
                    }
                }
                continue;
            }
            match ev {
                LE::Cancel => return Ok(()),
                LE::Select(i) if i == add_idx => { self.add_project()?; }
                LE::Select(0) => {
                    self.set_project(None);
                    self.set_stack(None);
                    self.set_status(format!("Using the current folder: {}", cwd()), false);
                    return Ok(());
                }
                LE::Select(i) => {
                    let p = self.projects[i - 1].clone();
                    if !is_dir(&p.path) { self.set_status(format!("That folder doesn't exist anymore: {}", p.path), true); continue; }
                    self.set_project(Some(p.id.clone()));
                    // A project with threads opens on its latest one; /threads there switches.
                    if let Some(rec) = self.latest_thread(&Threads::Project(p.id.clone(), String::new())) {
                        if self.reopen(rec)? { return Ok(()); }
                    }
                    self.set_status(format!("Project: {}", p.name), false);
                    return Ok(());
                }
                LE::Key(k) => match (k.plain(), cur) {
                    (Some('a'), _) => { self.add_project()?; }
                    (Some('h'), Some(p)) => self.open_threads(Threads::Project(p.id.clone(), p.name.clone()))?,
                    (Some('u'), Some(p)) => {
                        if !is_dir(&p.path) { self.set_status(format!("That folder doesn't exist anymore: {}", p.path), true); continue; }
                        self.set_project(Some(p.id.clone()));
                        self.set_status(format!("Project: {} (new prompt)", p.name), false);
                        return Ok(());
                    }
                    (Some('h'), None) if st.sel == 0 => self.open_threads(Threads::Folder(cwd()))?,
                    (Some('r'), Some(p)) => {
                        if let Some(name) = self.ask_text("Rename project", "New name:", &p.name, false, "")? {
                            if !name.trim().is_empty() {
                                if let Some(x) = self.projects.iter_mut().find(|x| x.id == p.id) { x.name = name.trim().into(); }
                                store::save_projects(&self.projects);
                            }
                        }
                    }
                    (Some('d'), Some(p)) => {
                        let msg = format!("Remove \"{}\" from your projects? The folder itself is not touched.", p.name);
                        if self.ask_yes_no("Remove project", &msg, false)? == Some(true) {
                            self.projects.retain(|x| x.id != p.id);
                            store::save_projects(&self.projects);
                            if self.project.as_deref() == Some(p.id.as_str()) { self.set_project(None); }
                            self.set_status(format!("Removed {}", p.name), false);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    /// The Skills tab of the Projects screen.
    fn project_skills(&mut self, dir: &str, name: &str) -> io::Result<Nav> {
        let load = || {
            let found = skills::find(Path::new(dir));
            let texts: Vec<String> = found.iter().map(|s| std::fs::read_to_string(&s.path).unwrap_or_default().replace("\r\n", "\n")).collect();
            (found, texts)
        };
        let (mut found, mut texts) = load();
        let mut st = LS::default();
        loop {
            let items = found.iter().map(|s| {
                let desc = if s.description.is_empty() { String::new() } else { format!("{}  ", s.description) };
                Item::new(s.name.clone(), format!("{desc}{}", s.rel))
            }).collect();
            let count = match found.len() { 0 => "no skills".to_string(), 1 => "1 skill".to_string(), n => format!("{n} skills") };
            let spec = ListSpec {
                title: project_tabs(3),
                subtitle: Some(format!("{count} in {name} ({}). promptpad looks for SKILL.md, skills.md and SKILLS.md files, such as .claude/skills/<name>/SKILL.md.", short_path(dir, 50))),
                items,
                previews: Some(texts.clone()),
                preview_title: "skill file",
                hints: &[("Enter", "use in prompt"), ("v", "view file"), ("r", "rescan"), ("Tab", "projects"), ("Shift+Tab", "threads"), ("Esc", "back")],
                empty: "No skills in this folder. Add a SKILL.md (for example .claude/skills/<name>/SKILL.md), then press r.",
            };
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(Nav::Close),
                LE::Select(i) => {
                    let s = &found[i];
                    let line = format!("Use the {} skill.", s.name);
                    let on_empty_line = self.ed.lines.get(self.ed.row).is_none_or(|l| l.iter().all(|c| c.is_whitespace()));
                    self.ed.insert_text(&if on_empty_line { line } else { format!("\n{line}") }, "paste");
                    self.set_status(format!("Added the {} skill to your prompt.", s.name), false);
                    return Ok(Nav::Close);
                }
                LE::Key(k) => match (&k.k, k.plain()) {
                    (K::Tab, _) => return Ok(Nav::Next),
                    (K::BackTab, _) => return Ok(Nav::Prev),
                    (_, Some('v')) if !found.is_empty() => {
                        let s = found[st.sel].clone();
                        let text = format!("{}\n\n{}", s.path.display(), texts[st.sel]);
                        self.show_message(&s.name, &text)?;
                    }
                    (_, Some('r')) => {
                        (found, texts) = load();
                        self.set_status(format!("Found {}.", match found.len() { 1 => "1 skill".to_string(), n => format!("{n} skills") }), false);
                    }
                    _ => {}
                },
            }
        }
    }

    fn add_project(&mut self) -> io::Result<()> {
        let start = self.project_by(self.project.as_deref())
            .filter(|p| is_dir(&p.path))
            .and_then(|p| Path::new(&p.path).parent().map(|x| x.to_string_lossy().into_owned()))
            .unwrap_or_else(cwd);
        let Some(dir) = self.browse_folder(&start)? else { return Ok(()) };
        if let Some(ex) = self.projects.iter().find(|p| same_path(&p.path, &dir)) {
            let msg = format!("\"{}\" already points at that folder", ex.name);
            self.set_status(msg, true);
            return Ok(());
        }
        let def = Path::new(&dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| dir.clone());
        let Some(name) = self.ask_text("Add project", &format!("Name for {dir}:"), &def, false, "")? else { return Ok(()) };
        let name = if name.trim().is_empty() { def } else { name.trim().to_string() };
        let base = { let s = slug(&name); if s.is_empty() { "project".to_string() } else { s } };
        let mut id = base.clone();
        let mut n = 2;
        while self.projects.iter().any(|p| p.id == id) { id = format!("{base}-{n}"); n += 1; }
        self.projects.push(Project { id: id.clone(), name: name.clone(), path: dir, ..Default::default() });
        store::save_projects(&self.projects);
        if self.ask_yes_no("Project added", &format!("Added \"{name}\". Switch to it now?"), true)? == Some(true) { self.set_project(Some(id)); }
        self.set_status(format!("Added project {name}"), false);
        Ok(())
    }

    /// A folder picker: arrows to move, Enter to open, Backspace to go up.
    fn browse_folder(&mut self, start: &str) -> io::Result<Option<String>> {
        // None = the list of drives (Windows).
        let mut dir: Option<PathBuf> = Some(if is_dir(start) { std::path::absolute(start).unwrap_or_else(|_| start.into()) } else { store::home_dir() });
        let mut st = LS::default();
        let mut cache: Option<(Option<PathBuf>, Vec<(Item, Option<PathBuf>, u8)>)> = None;
        loop {
            if cache.as_ref().map(|c| c.0 != dir).unwrap_or(true) {
                // kind: 0 = use this folder, 1 = up, 2 = folder, 3 = info
                let mut entries: Vec<(Item, Option<PathBuf>, u8)> = vec![];
                match &dir {
                    None => for d in drives() { entries.push((Item::new(&d, ""), Some(PathBuf::from(&d)), 2)); },
                    Some(d) => {
                        entries.push((Item::new(green("✓ Use this folder"), d.to_string_lossy()), None, 0));
                        entries.push((Item::new("..", "up one level"), None, 1));
                        match std::fs::read_dir(d) {
                            Ok(rd) => {
                                let mut names: Vec<String> = rd.filter_map(|e| e.ok())
                                    .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                                    .map(|e| e.file_name().to_string_lossy().into_owned())
                                    .filter(|n| !n.starts_with('.') && !n.starts_with('$') && n != "node_modules")
                                    .collect();
                                names.sort_by_key(|a| a.to_lowercase());
                                for (i, n) in names.iter().enumerate() {
                                    let p = d.join(n);
                                    let git = i < 400 && p.join(".git").exists();
                                    let item = Item { label: format!("{n}{}", std::path::MAIN_SEPARATOR), tag: if git { magenta("git") } else { "   ".into() }, detail: String::new() };
                                    entries.push((item, Some(p), 2));
                                }
                            }
                            Err(e) => entries.push((Item::new(red("Can't open this folder"), e.to_string()), None, 3)),
                        }
                    }
                }
                cache = Some((dir.clone(), entries));
                st = LS::default();
            }
            let entries = &cache.as_ref().unwrap().1;
            let spec = ListSpec {
                title: "Choose a folder".into(),
                subtitle: Some(dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_else(|| "Pick a drive".into())),
                items: entries.iter().map(|e| e.0.clone()).collect(),
                previews: None, preview_title: "",
                hints: &[("Enter", "open / use"), ("→", "open"), ("← Bksp", "up"), ("t", "type a path"), ("~", "home"), ("Esc", "cancel")],
                empty: "",
            };
            let ev = self.list(&spec, &mut st)?;
            let sel = entries.get(st.sel).map(|e| (e.1.clone(), e.2));
            let up = |d: &Option<PathBuf>| -> Option<Option<PathBuf>> {
                let d = d.as_ref()?;
                match d.parent() {
                    Some(p) => Some(Some(p.to_path_buf())),
                    None if cfg!(windows) => Some(None),
                    None => None,
                }
            };
            match ev {
                LE::Cancel => return Ok(None),
                LE::Select(i) => match entries[i].2 {
                    0 => return Ok(dir.map(|d| d.to_string_lossy().into_owned())),
                    1 => { if let Some(nd) = up(&dir) { dir = nd; } }
                    2 => dir = entries[i].1.clone(),
                    _ => {}
                },
                LE::Key(k) => match (&k.k, k.plain()) {
                    (K::Backspace | K::Left, _) => { if let Some(nd) = up(&dir) { dir = nd; } }
                    (K::Right, _) => { if let Some((Some(p), 2)) = sel { dir = Some(p); } }
                    (_, Some('~')) => dir = Some(store::home_dir()),
                    (_, Some('t')) => {
                        let cur = dir.as_ref().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
                        if let Some(v) = self.ask_text("Folder path", "Type or paste the full path of a folder:", &cur, false, "")? {
                            let v = expand_home(v.trim().trim_matches('"'));
                            let p = std::path::absolute(&v).unwrap_or_else(|_| PathBuf::from(&v));
                            if p.is_dir() { dir = Some(p); } else { self.set_status(format!("Not a folder: {}", p.display()), true); }
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    // ---- history & help -------------------------------------------------------------
    fn open_history(&mut self) -> io::Result<()> {
        let mut hist = store::load_history(300);
        hist.reverse();
        let name_of = |id: &str| self.db.agents.iter().find(|a| a.id == id).map(|a| a.label.clone()).unwrap_or_else(|| id.to_string());
        let items: Vec<Item> = hist.iter().map(|h| {
            let folder = Path::new(&h.cwd).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            let tpl = h.template.as_ref().map(|t| format!(" · {t}")).unwrap_or_default();
            Item::new(first_line(&h.text).chars().take(60).collect::<String>(), format!("{} · {} · {folder}{tpl}", store::ago(h.ts), name_of(&h.agent)))
        }).collect();
        let spec = ListSpec {
            title: "History".into(), subtitle: None, items,
            previews: Some(hist.iter().map(|h| h.text.clone()).collect()), preview_title: "prompt",
            hints: &[("Enter", "load into editor"), ("Esc", "back")], empty: "Nothing sent yet.",
        };
        let mut st = LS::default();
        loop {
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(()),
                LE::Select(i) => {
                    let text = hist[i].text.clone();
                    if !self.ed.is_empty() && self.ed.text() != text
                        && self.ask_yes_no("Replace text?", "Replace what is in the editor with this prompt? Ctrl+Z undoes it.", true)? != Some(true) {
                        continue;
                    }
                    self.ed.set_text(&text);
                    return Ok(());
                }
                LE::Key(_) => {}
            }
        }
    }

    fn open_help(&mut self) -> io::Result<()> {
        let p = store::paths();
        let text = format!("WRITING
  Enter                      new line. It never sends.
  Ctrl+S  (or Alt+Enter)     review the final prompt, then Enter to launch
  Ctrl+B                     bullet on / off for this line
  Ctrl+L                     numbered item on / off
  Ctrl+X                     checkbox on / off, and ticks [ ] / [x]
  Tab / Backspace            indent / outdent (Backspace right after a list marker)
  Shift+Tab                  access: full access, can edit files, asks first
  Enter on an empty item     ends the list
  Backspace after a bullet   removes the bullet
  Alt+Up / Alt+Down          move the line up / down
  Ctrl+Z / Ctrl+Y            undo / redo
  Ctrl+K / Ctrl+U            delete to end / start of line
  Ctrl+W, Ctrl+Backspace     delete the word before the cursor
  Ctrl+Left / Ctrl+Right     jump by word
  Ctrl+Shift+Backspace       clear everything (Ctrl+Z brings it back)
                             also Ctrl+Shift+Delete or Ctrl+N
  Pasting                    pasted line breaks never trigger anything

SCREENS
  Ctrl+P   projects, stacks, threads and skills (Tab switches)
  Ctrl+T   promptlates    Ctrl+G   agents      Ctrl+R   sessions
  Ctrl+O   settings       F1       this help
  Ctrl+Q   quit (draft is kept)

MODES (Ctrl+O, or m on the send screen)
  inside promptpad   the agent runs here: replies and tool calls
                stream in, and follow-ups use this editor (Enter adds a
                line, Ctrl+S sends, Esc stops it or goes back)
  interactive   opens the agent's own interface with your prompt
  headless      runs it once and prints the answer
  Access (inside promptpad): full access, can edit files, or asks first (it asks
  you before each edit or command). Shift+Tab changes it, in the editor and in a
  chat; the borders turn red, magenta or cyan to match.
  In a chat: Ctrl+↑ picks a tool call, Enter opens it. Subagents and what
  they are doing show on the right in wide windows; F2 hides or shows them.
  Tasks: each project keeps a task list. F4 (or the “2/5 tasks done” in
  the header) opens it on the right; /tasks [ ] Add a login page adds one.
  Click a task to put “now let's work on this task” in the message box.
  Claude ticks it off by writing “[✓] Add a login page” in a reply; space
  ticks the highlighted one by hand. a adds, e edits, d removes.
  When Claude needs approval or asks you something (a skill offering
  choices), the message box turns into a picker: ↑/↓ and Enter. Read only
  refuses on its own; questions always reach you.

PROJECTS
  Agents start inside the selected project's folder. Ctrl+P to switch or
  add folders (a folder browser opens; t lets you paste a path). On the
  send screen, p switches project and stack for that send. promptpad picks
  the project that contains the folder you start it from; started from your
  home folder, it remembers the last project you used.

STACKS
  A stack is a group of apps in their own folders that work together: a UI,
  APIs, microservices. Ctrl+P, then Tab: n makes a stack and adds its folders,
  each with a role. e edits the folders, c says how they connect. Picking a
  stack lets the agent work in all its folders, and every prompt starts by
  telling it what each app is and how they talk to each other. You start
  with no stack each time; No stack at the top goes back to none.

THREADS
  Every conversation inside promptpad is kept as a thread, under the project,
  stack or folder it ran in. In Ctrl+P, Enter on a project or stack opens its
  latest thread (u picks it for a new prompt instead), and h lists its threads.
  The Threads tab lists every thread with when it was last updated and where it
  belongs. /threads in the editor lists the threads where you are; in a chat
  it switches to another thread there or starts a new one. /resume lists every thread too.

SKILLS
  Ctrl+P, then Tab twice: every SKILL.md, skills.md or SKILLS.md in the
  project. Enter adds a line asking the agent to use that skill.

PROMPTLATES
  The active promptlate wraps every prompt. In a promptlate, {{{{prompt}}}} is
  replaced by your text, {{{{project}}}} by the project name, {{{{stack}}}} by
  the stack, {{{{cwd}}}} by the folder, {{{{date}}}} by today. Without
  {{{{prompt}}}}, your text is added after the promptlate. Built in: think-first,
  plan-only, bug-hunt, review, and api, ui, microservice for stacks.

SESSIONS
  Every prompt you send is saved as a Markdown file in a session folder
  (sessions/session-YYYY-MM-DD). Ctrl+R or promptpad sessions lists them:
  open one, load any prompt back, or continue the session.

RESUMING A CHAT
  Closed promptpad in the middle of a chat? promptpad --resume (or /resume
  in the editor) lists your recent chats inside promptpad, newest first.
  Pick one to see the conversation again and carry on where you left off.

SLASH COMMANDS
  Type / at the start of an empty prompt for promptpad's commands and the
  agent's. A /skill or /command in your prompt is highlighted, and a card
  under it says which ones the prompt uses.

AGENTS
  Claude Code and Codex show their tool calls inside promptpad and keep the
  conversation across follow-ups. Other agents with a headless command
  show their plain output. Agents with their own login keep it in {}.

FILES
  {}", p.profiles.display(), p.root.display());
        self.show_message("Help", &text)
    }
}

#[cfg(test)]
mod look {
    use super::*;

    #[test]
    fn borders_show_the_access_mode() {
        let plain = footer(&None, 60, &[], "");
        assert!(!strip(&plain[0]).contains("full access") && plain[0].contains("\x1b[90m"), "gray, unnamed: {:?}", plain[0]);
        {
            let _e = EdgeGuard::new(Access::Full.edge());
            let f = footer(&None, 60, &[], "");
            assert!(strip(&f[0]).contains("⏵ full access (⇧Tab)") && f[0].contains("\x1b[31m"), "red and named: {:?}", f[0]);
            assert!(rule(10).contains("\x1b[31m"));
        }
        {
            let _e = EdgeGuard::new(Access::Edits.edge());
            assert!(rule(10).contains("\x1b[35m") && strip(&footer(&None, 60, &[], "")[0]).contains("can edit files"));
        }
        let _e = EdgeGuard::new(Access::Ask.edge());
        assert!(rule(10).contains("\x1b[36m") && strip(&footer(&None, 60, &[], "")[0]).contains("asks first"));
        drop(_e);
        assert!(rule(10).contains("\x1b[90m"), "back to gray once the editor is drawn");
    }

    /// PROMPTPAD_HOME=<empty dir> PP_TEST_SIZE=110x26 cargo test look -- --ignored --nocapture
    #[test]
    #[ignore]
    fn look() {
        let u = crate::usage::Usage { five_hour: Some(crate::usage::Window { used: 0.07, resets: store::now_ms() / 1000 + 11_520 }), week: Some(crate::usage::Window { used: 0.36, resets: store::now_ms() / 1000 + 248_400 }) };
        crate::usage::save(&u);
        let mut app = App::new(Opts { agent: None, sessions: false, resume: false, template: None, project: None, text: Some("/se".into()) });
        app.ed.end();
        app.stacks = vec![Stack { id: "shop".into(), name: "Shop".into(), apps: vec![
            store::StackApp { name: "web".into(), path: "C:\\code\\shop\\web".into(), role: "ui".into() },
            store::StackApp { name: "orders-api".into(), path: "C:\\code\\shop\\orders-api".into(), role: "api".into() },
            store::StackApp { name: "billing".into(), path: "C:\\code\\shop\\billing".into(), role: "service".into() },
        ], ..Default::default() }];
        app.stack = Some("shop".into());
        println!("access {} promptlate {:?}", app.cfg.access, app.cfg.active_template);
        let rows = app.render_main().rows;
        let head: Vec<char> = strip(&rows[0]).chars().collect();
        for (a, b, h) in app.head_hits.clone() { println!("{h:?} -> {:?}", head[a..b.min(head.len())].iter().collect::<String>()); }
        for r in rows { println!("|{}", strip(&r)); }
        println!("{}", app.with_stack(Some("shop"), "Add a coupon field".into()));
    }
}

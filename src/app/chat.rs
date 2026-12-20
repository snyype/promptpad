//! The chat screen: an agent running inside pp. Replies and tool calls stream
//! into a transcript; the box at the bottom is pp's editor, so Enter still
//! only adds a line and Ctrl+S sends the follow-up.

use super::*;
use crate::session::{self, Access, Ev, Kind, Run};

enum ToolState { Running, Ok(String), Failed(String), Denied, /** The agent ended or was stopped first. */ Stopped }

/// One tool call. Drawn as a single line until opened.
struct Tool {
    id: String,
    label: String,
    kind: Kind,
    /// What it was given: the command, the edit as -/+ lines, and so on.
    input: String,
    /// What it returned.
    output: String,
    state: ToolState,
    /// The subagent call it runs inside.
    parent: Option<String>,
    /// What a running subagent is doing now.
    now: String,
    open: bool,
    /// A subagent that carries on in the background after its call returns.
    background: bool,
    started: Instant,
    /// How long it ran, once it has finished.
    took: Option<Duration>,
}

impl Tool {
    fn finish(&mut self, state: ToolState) {
        self.state = state;
        self.now.clear();
        if self.took.is_none() { self.took = Some(self.started.elapsed()); }
    }
}

enum Entry {
    You(String),
    Reply { text: String, live: bool },
    Tool(Tool),
    Note(String),
    Error(String),
}

struct Chat {
    agent: Agent,
    dir: String,
    place: String,
    access: Access,
    session: Option<String>,
    run: Option<Run>,
    eof: bool,
    got_done: bool,
    thinking: bool,
    blocked: bool,
    turn_start: Instant,
    entries: Vec<Entry>,
    stderr: Vec<String>,
    ed: Editor,
    scroll_up: usize,
    sent: usize,
    status: Option<(String, bool, Instant)>,
    menu: slash::Menu,
    /// The highlighted tool call (an index into entries), while choosing with Ctrl+↑/↓.
    sel: Option<usize>,
    /// Scroll so the highlighted tool call shows, on the next draw.
    follow: bool,
    /// The subagents panel on the right (F2 hides it).
    panel: bool,
}

const MAX_YOU_LINES: usize = 8;
const RETRY: &str = "You have permission now. Retry what was blocked, then carry on.";

impl Chat {
    fn running(&self) -> bool { self.run.is_some() }

    fn say(&mut self, t: impl Into<String>, err: bool) { self.status = Some((t.into(), err, Instant::now())); }

    fn send(&mut self, text: String) {
        self.entries.push(Entry::You(text.clone()));
        self.scroll_up = 0;
        self.stderr.clear();
        self.eof = false;
        self.got_done = false;
        self.blocked = false;
        self.thinking = false;
        self.turn_start = Instant::now();
        let session = if session::keeps_session(&self.agent) { self.session.clone() } else { None };
        match Run::start(&self.agent, &text, self.access, session.as_deref(), Path::new(&self.dir)) {
            Ok(r) => self.run = Some(r),
            Err(e) => self.entries.push(Entry::Error(e.to_string())),
        }
        self.sent += 1;
    }

    /// The agent has ended: nothing it started is still running.
    fn settle(&mut self) {
        for e in &mut self.entries {
            if let Entry::Tool(t) = e {
                if matches!(t.state, ToolState::Running) { t.finish(ToolState::Stopped); }
            }
        }
    }

    fn close_live(&mut self) {
        if let Some(Entry::Reply { live, .. }) = self.entries.last_mut() { *live = false; }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut Tool> {
        self.entries.iter_mut().rev().find_map(|e| match e { Entry::Tool(t) if t.id == id => Some(t), _ => None })
    }

    /// The next tool call before (-1) or after (+1) the highlighted one.
    fn step_tool(&mut self, dir: i32) {
        let tools: Vec<usize> = self.entries.iter().enumerate().filter(|(_, e)| matches!(e, Entry::Tool(_))).map(|(i, _)| i).collect();
        if tools.is_empty() { self.say("No tool calls yet.", false); return; }
        self.sel = match (self.sel, dir < 0) {
            (None, true) => tools.last().copied(),
            (None, false) => None,
            (Some(s), true) => tools.iter().rev().find(|&&i| i < s).copied().or(Some(s)),
            (Some(s), false) => tools.iter().find(|&&i| i > s).copied(),
        };
        self.follow = true;
    }

    fn toggle(&mut self, open: Option<bool>) {
        if let Some(Entry::Tool(t)) = self.sel.and_then(|i| self.entries.get_mut(i)) {
            t.open = open.unwrap_or(!t.open);
            self.follow = true;
        }
    }

    /// Where a subagent's next tool call goes: after its last one, or after it.
    fn child_slot(&self, parent: &str) -> Option<usize> {
        let at = self.entries.iter().position(|e| matches!(e, Entry::Tool(t) if t.id == parent))?;
        let mut end = at;
        for (i, e) in self.entries.iter().enumerate().skip(at + 1) {
            if matches!(e, Entry::Tool(t) if t.parent.as_deref() == Some(parent)) { end = i; }
        }
        Some(end + 1)
    }

    fn apply(&mut self, ev: Ev) {
        match ev {
            Ev::Session(id) => self.session = Some(id),
            Ev::Catalog(cat) => {
                slash::save_catalog(&self.agent, Path::new(&self.dir), &cat);
                self.menu.refresh();
            }
            Ev::Thinking => self.thinking = true,
            Ev::Delta(t) => {
                self.thinking = false;
                match self.entries.last_mut() {
                    Some(Entry::Reply { text, live: true }) => text.push_str(&t),
                    _ => self.entries.push(Entry::Reply { text: t, live: true }),
                }
            }
            Ev::Text(t) => {
                self.thinking = false;
                if t.trim().is_empty() { self.close_live(); return; }
                match self.entries.last_mut() {
                    Some(Entry::Reply { text, live }) if *live => { *text = t; *live = false; }
                    _ => self.entries.push(Entry::Reply { text: t, live: false }),
                }
            }
            Ev::Line(l) => match self.entries.last_mut() {
                Some(Entry::Reply { text, live: true }) => { text.push('\n'); text.push_str(&l); }
                _ => self.entries.push(Entry::Reply { text: l, live: true }),
            },
            Ev::Tool { id, label, kind, input, parent } => {
                // Show paths inside the project relative to it.
                let label = strip_dir(&label, &self.dir);
                let input = strip_dir(&input, &self.dir);
                self.thinking = false;
                if self.tool_mut(&id).is_some() { return; }
                let slot = parent.as_deref().and_then(|p| self.child_slot(p));
                let e = Entry::Tool(Tool { id, label, kind, input, output: String::new(), state: ToolState::Running, parent, now: String::new(), open: false, background: false, started: Instant::now(), took: None });
                match slot {
                    Some(i) => {
                        self.entries.insert(i, e);
                        // Keep the highlight on the same call.
                        if let Some(s) = self.sel.as_mut() { if *s >= i { *s += 1; } }
                    }
                    None => { self.close_live(); self.entries.push(e); }
                }
            }
            Ev::Background { id } => {
                if let Some(t) = self.tool_mut(&id) {
                    t.background = true;
                    if t.now.is_empty() { t.now = "working in the background".into(); }
                }
            }
            Ev::TaskDone { id, ok, note, output } => {
                if let Some(t) = self.tool_mut(&id) {
                    t.finish(if ok { ToolState::Ok(note) } else { ToolState::Failed(note) });
                    if !output.is_empty() { t.output = output; }
                }
            }
            Ev::Progress { id, note } => {
                if let Some(t) = self.tool_mut(&id) { t.now = note; }
            }
            Ev::ToolDone { id, ok, note, output } => match self.tool_mut(&id) {
                Some(t) => {
                    // A background subagent's call returns at once; it isn't done yet.
                    if ok && t.kind == Kind::Agent && (t.background || output.starts_with("Async agent launched")) {
                        t.background = true;
                        if t.now.is_empty() { t.now = "working in the background".into(); }
                        return;
                    }
                    t.finish(if ok { ToolState::Ok(note) } else { ToolState::Failed(note) });
                    t.output = output;
                }
                None if !ok => self.entries.push(Entry::Error(note)),
                None => {}
            },
            Ev::Denied { id, note } => {
                self.blocked = true;
                if let Some(t) = self.tool_mut(&id) { t.finish(ToolState::Denied); t.output = note; }
            }
            // With background subagents Claude reports the end twice; say it once.
            Ev::Done { .. } if self.got_done => {}
            Ev::Done { ok, note, cost } => {
                self.got_done = true;
                self.thinking = false;
                self.close_live();
                if !ok { self.entries.push(Entry::Error(note.unwrap_or_else(|| "The agent stopped with an error.".into()))); }
                let mut s = format!("done in {}", took(self.turn_start.elapsed()));
                if let (Some(c), "claude-api") = (cost, self.agent.kind.as_str()) { s.push_str(&format!(" · ${c:.2}")); }
                if self.blocked {
                    s.push_str(" · something was blocked: Ctrl+O to allow more, then Ctrl+S to retry");
                }
                self.entries.push(Entry::Note(s));
            }
            Ev::Stderr(l) => {
                self.stderr.push(l);
                if self.stderr.len() > 40 { self.stderr.remove(0); }
            }
            Ev::Eof => self.eof = true,
        }
    }

    /// Take in whatever the agent printed since last time.
    fn pump(&mut self) {
        let Some(run) = self.run.as_mut() else { return };
        let mut evs = vec![];
        while let Ok(e) = run.rx.try_recv() { evs.push(e); }
        for e in evs { self.apply(e); }
        if !self.eof { return; }
        let Some(code) = self.run.as_mut().and_then(|r| r.exit_code()) else { return };
        // Give the stderr reader a moment to finish, then collect it.
        std::thread::sleep(Duration::from_millis(30));
        let mut rest = vec![];
        if let Some(r) = self.run.as_mut() { while let Ok(e) = r.rx.try_recv() { rest.push(e); } }
        for e in rest { self.apply(e); }
        self.run = None;
        self.close_live();
        self.settle();
        if !self.got_done {
            if code != 0 {
                let tail: Vec<String> = self.stderr.iter().rev().take(6).rev().cloned().collect();
                let msg = if tail.is_empty() { format!("{} exited with code {code}.", self.agent.label) } else { tail.join("\n") };
                self.entries.push(Entry::Error(msg));
            } else {
                self.entries.push(Entry::Note(format!("done in {}", took(self.turn_start.elapsed()))));
            }
        }
    }

    fn stop(&mut self) {
        if let Some(mut r) = self.run.take() { r.stop(); }
        self.settle();
        self.close_live();
        self.thinking = false;
        self.entries.push(Entry::Note("Stopped. Your next message continues the conversation.".into()));
    }

    /// The transcript lines, and the line range of the highlighted tool call.
    fn transcript(&self, w: usize) -> (Vec<String>, Option<(usize, usize)>) {
        let w = w.max(20);
        let mut out: Vec<String> = vec![];
        let mut sel_lines = None;
        let mut prev_tool = false;
        let spin = SPIN[(self.turn_start.elapsed().as_millis() / 100) as usize % SPIN.len()];
        for (idx, e) in self.entries.iter().enumerate() {
            let is_tool = matches!(e, Entry::Tool { .. });
            if !out.is_empty() && !(is_tool && prev_tool) { out.push(String::new()); }
            prev_tool = is_tool;
            match e {
                Entry::You(t) => {
                    let lines = wrap_plain(t.trim_end(), w - 2);
                    let n = lines.len();
                    let shown = if n > MAX_YOU_LINES { MAX_YOU_LINES - 1 } else { n };
                    for (i, l) in lines.iter().take(shown).enumerate() {
                        out.push(format!("{}{}", if i == 0 { cyan("› ") } else { "  ".into() }, bold(l)));
                    }
                    if n > shown { out.push(gray(&format!("  … {} more lines", n - shown))); }
                }
                Entry::Reply { text, .. } => {
                    let mut code = false;
                    for raw in text.trim_end().split('\n') {
                        let fence = raw.trim_start().starts_with("```");
                        for l in wrap_plain(raw, w - 2) {
                            let styled = if fence || code { gray(&l) }
                                else if l.starts_with('#') { bold(l.trim_start_matches('#').trim_start()) }
                                else { hl(&l) };
                            out.push(format!("  {styled}"));
                        }
                        if fence { code = !code; }
                    }
                }
                Entry::Tool(t) => {
                    let on = self.sel == Some(idx);
                    let first = out.len();
                    out.extend(tool_lines(t, on, w, spin));
                    if on { sel_lines = Some((first, out.len())); }
                }
                Entry::Note(t) => out.push(gray(&format!("  {t}"))),
                Entry::Error(t) => {
                    for (i, l) in wrap_plain(t, w - 4).iter().enumerate() {
                        out.push(format!("  {}", red(&format!("{}{l}", if i == 0 { "✗ " } else { "  " }))));
                    }
                }
            }
        }
        if self.running() {
            let live = matches!(self.entries.last(), Some(Entry::Reply { live: true, .. }));
            if !live {
                out.push(String::new());
                let what = if self.thinking { "thinking" } else { "working" };
                out.push(gray(&format!("  {spin} {what}… {}  (Esc stops it)", took(self.turn_start.elapsed()))));
            }
        }
        (out, sel_lines)
    }

    /// Subagents of this conversation: running ones first, then the most recent.
    fn subagents(&self) -> Vec<&Tool> {
        let mut v: Vec<&Tool> = self.entries.iter().filter_map(|e| match e { Entry::Tool(t) if t.kind == Kind::Agent => Some(t), _ => None }).collect();
        v.reverse();
        v.sort_by_key(|t| !matches!(t.state, ToolState::Running));
        v
    }

    /// The subagents panel: what each one is, what it is doing, how long it has run.
    fn subagent_panel(&self, w: usize, h: usize) -> Vec<String> {
        let spin = SPIN[(self.turn_start.elapsed().as_millis() / 100) as usize % SPIN.len()];
        let subs = self.subagents();
        let running = subs.iter().filter(|t| matches!(t.state, ToolState::Running)).count();
        let count = if running > 0 { magenta(&format!("{running} running")) } else { gray("none running") };
        let mut out = vec![join_lr(&gray("subagents"), &count, w, ' '), String::new()];
        for (i, t) in subs.iter().enumerate() {
            let live = matches!(t.state, ToolState::Running);
            // "Subagent Explore: find the handlers" -> ("Explore", "find the handlers")
            let rest = t.label.strip_prefix("Subagent").unwrap_or(&t.label).trim_start_matches(':').trim();
            let (kind, what) = match rest.split_once(": ") { Some((k, d)) => (k.trim(), d.trim()), None => ("subagent", rest) };
            let kind = if kind.is_empty() { "subagent" } else { kind };
            let elapsed = took(t.took.unwrap_or_else(|| t.started.elapsed()));
            let mark = match &t.state {
                ToolState::Running => yellow(&format!("{spin} {elapsed}")),
                ToolState::Ok(_) => format!("{} {}", green("✓"), gray(&elapsed)),
                ToolState::Failed(_) => red(&format!("✗ {elapsed}")),
                ToolState::Denied => yellow("⊘ blocked"),
                ToolState::Stopped => gray(&format!("■ {elapsed}")),
            };
            let name = if live { bold(kind) } else { gray(kind) };
            let icon = if live { magenta("◆") } else { gray("◇") };
            let bg = if t.background { gray(" bg") } else { String::new() };
            let block_start = out.len();
            out.push(join_lr(&format!("{icon} {name}{bg}"), &mark, w, ' '));
            let text_w = w.saturating_sub(2);
            let cut = |s: &str, n: usize| if s.chars().count() > n { format!("{}…", s.chars().take(n.saturating_sub(1)).collect::<String>()) } else { s.to_string() };
            // The task, up to two lines.
            let task = wrap_plain(what, text_w);
            for (j, l) in task.iter().take(2).enumerate() {
                let l = if j == 1 && task.len() > 2 { format!("{}…", l.chars().take(text_w.saturating_sub(1)).collect::<String>()) } else { l.clone() };
                out.push(format!("  {}", if live { l } else { gray(&l) }));
            }
            let kids: Vec<&Tool> = self.entries.iter().filter_map(|e| match e { Entry::Tool(c) if c.parent.as_deref() == Some(t.id.as_str()) => Some(c), _ => None }).collect();
            if live {
                // What it is doing now: its own words, else its latest tool call.
                let doing = if !t.now.is_empty() && t.now != "working in the background" { Some(format!("{} {}", cyan("›"), cut(&t.now, text_w.saturating_sub(2)))) }
                    else { kids.last().map(|c| format!("{} {}", cyan(c.kind.icon()), cut(&c.label, text_w.saturating_sub(2)))) };
                out.push(format!("  {}", doing.unwrap_or_else(|| gray("starting…"))));
            }
            if !kids.is_empty() {
                let n = kids.len();
                out.push(format!("  {}", gray(&format!("{n} tool call{}", if n == 1 { "" } else { "s" }))));
            }
            out.push(String::new());
            // Keep whole blocks: drop one that doesn't fit, and say how many are left.
            if out.len().saturating_sub(1) > h {
                out.truncate(block_start.min(h.saturating_sub(1)));
                let left = subs.len() - i;
                out.push(gray(&format!("+ {left} more")));
                break;
            }
        }
        out.truncate(h);
        out
    }

    fn render(&mut self) -> Screen {
        let (w, h) = term::size();
        let ww = w.saturating_sub(1);
        let state = if self.running() {
            yellow(&format!("● working {}", took(self.turn_start.elapsed())))
        } else if self.blocked {
            yellow("● blocked")
        } else {
            green("● ready")
        };
        let acc = if self.access == Access::Full { red(self.access.label()) } else { gray(self.access.label()) };
        let title = format!("{}{}", cyan(&self.agent.label), gray(&format!("  in {}", self.place)));
        let has_subs = self.entries.iter().any(|e| matches!(e, Entry::Tool(t) if t.kind == Kind::Agent));
        // The panel needs room; a narrow window gets a count in the header instead.
        let side = self.panel && has_subs && ww >= 96;
        let pw = if side { (ww * 30 / 100).clamp(30, 44) } else { 0 };
        let tw = if side { ww - pw - 3 } else { ww };
        let running = self.subagents().iter().filter(|t| matches!(t.state, ToolState::Running)).count();
        let subs_note = if !side && running > 0 { magenta(&format!("◆ {running} subagent{} running   ", if running == 1 { "" } else { "s" })) } else { String::new() };
        let mut rows = vec![header(&title, &format!("{subs_note}{acc}   {state}"), ww), rule(ww)];

        let eh = self.ed.lines.len().clamp(2, (h / 4).max(2));
        let room = h.saturating_sub(5 + eh).max(1);
        let (lines, sel_lines) = self.transcript(tw);
        let max_up = lines.len().saturating_sub(room);
        self.scroll_up = self.scroll_up.min(max_up);
        if let (true, Some((a, b))) = (self.follow, sel_lines) {
            // Bring the highlighted call into view; when it's taller than the screen, its top.
            let l = lines.len();
            let end = l - self.scroll_up;
            let start = end.saturating_sub(room);
            let want_end = if b - a > room || a < start { a + room } else if b > end { b } else { end };
            self.scroll_up = l.saturating_sub(want_end.min(l)).min(max_up);
        }
        self.follow = false;
        let end = lines.len() - self.scroll_up;
        let start = end.saturating_sub(room);
        for l in &lines[start..end] { rows.push(l.clone()); }
        while rows.len() < 2 + room { rows.push(String::new()); }
        if side {
            // Beside the transcript only: the message box below keeps the full width.
            let panel = self.subagent_panel(pw, room);
            for (i, r) in rows.iter_mut().skip(2).take(room).enumerate() {
                let right = panel.get(i).map(String::as_str).unwrap_or("");
                *r = format!("{}{}{right}", fit(r, tw), gray(" │ "));
            }
        }

        let label = if self.scroll_up > 0 { yellow(&format!(" ↓ {} more lines below (PgDn) ", self.scroll_up)) } else { String::new() };
        let tip = if self.running() { "type your next message while it works " } else { "Enter adds a line, Ctrl+S sends " };
        rows.push(join_lr(&format!("{}{label}", gray("── message ")), &gray(tip), ww, '─'));

        let v = self.ed.view(ww.saturating_sub(3).max(10), eh);
        let top = rows.len();
        for y in 0..eh {
            let prefix = if y == 0 { cyan("› ") } else { "  ".into() };
            match v.rows.get(y) {
                Some(r) => rows.push(format!("{prefix}{}", style_chunk(&self.ed.lines[r.i], r))),
                None => rows.push(if y == 0 { prefix } else { String::new() }),
            }
        }
        if self.ed.is_empty() && self.ed.lines.len() == 1 {
            let ph = if self.blocked && !self.running() { "Ctrl+O gives more access; Ctrl+S on an empty box then retries." }
                else if session::keeps_session(&self.agent) || self.sent == 0 { "Write a follow-up. It continues the same conversation." }
                else { "Write another prompt. This agent doesn't remember earlier messages." };
            rows[top] = format!("{}{}", cyan("› "), gray(ph));
        }

        if slash::typed(&self.ed).is_some() {
            let (agent, dir) = (self.agent.clone(), self.dir.clone());
            self.menu.load(format!("{}|{dir}|{}", agent.id, slash::cache_stamp(&agent)), || {
                let mut v = slash::ours(slash::CHAT);
                v.extend(slash::agent_commands(&agent, Path::new(&dir)));
                v
            });
            let menu = self.menu.rows(&self.ed, ww);
            slash::overlay(&mut rows, menu, top - 1);
        }

        let st = self.status.as_ref().filter(|s| s.2.elapsed() < Duration::from_secs(5)).map(|s| (s.0.clone(), s.1));
        let can_take = self.session.is_some() && session::takeover_args(&self.agent, "").is_some();
        let hints: Vec<(&str, &str)> = if self.sel.is_some() {
            vec![("Enter", "open / close"), ("→ ←", "open, close"), ("^↑ ^↓", "previous, next"), ("Esc", "back to typing")]
        } else if self.panel && self.subagents().iter().any(|t| matches!(t.state, ToolState::Running)) && self.running() {
            vec![("Esc", "stop"), ("^↑", "tool calls"), ("F2", "hide subagents"), ("PgUp/PgDn", "scroll"), ("^O", "access")]
        } else if self.running() {
            vec![("Esc", "stop"), ("^↑", "tool calls"), ("PgUp/PgDn", "scroll"), ("^O", "access"), ("^S", "send when done")]
        } else {
            let mut v = vec![("^S", "send"), ("/", "commands"), ("^↑", "tool calls"), ("^O", "access"), ("PgUp/PgDn", "scroll")];
            if can_take { v.push(("^T", "open in the agent")); }
            v.push(("Esc", "back to promptpad"));
            v
        };
        let sid = self.session.as_deref().map(|s| gray(&format!("session {}", s.chars().take(8).collect::<String>()))).unwrap_or_default();
        rows.extend(footer(&st, ww, &hints, &sid));
        Screen { rows, cursor: Some((2 + v.cx, top + v.cy)) }
    }
}

const SPIN: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];

/// Output lines shown when a tool call is opened.
const OPEN_OUTPUT_LINES: usize = 20;

/// A tool call: one line with its icon and result, then, when opened, what it
/// was given and what came back.
fn tool_lines(t: &Tool, on: bool, w: usize, spin: char) -> Vec<String> {
    let child = t.parent.is_some();
    let lead = if on { cyan("▌") } else { " ".into() };
    let indent = if child { gray("   └ ") } else { " ".into() };
    let arrow = if t.open { "▾" } else { "▸" };
    let arrow = if on { cyan(arrow) } else { gray(arrow) };
    let icon = match t.kind { Kind::Agent => magenta(t.kind.icon()), Kind::Edit => yellow(t.kind.icon()), _ => cyan(t.kind.icon()) };
    let status = match &t.state {
        ToolState::Running if !t.now.is_empty() => yellow(&format!("{spin} {}", t.now)),
        ToolState::Running => yellow(&format!("{spin} running")),
        ToolState::Ok(n) if n.is_empty() => green("✓"),
        ToolState::Ok(n) => format!("{} {}", gray(n), green("✓")),
        ToolState::Failed(n) if n.is_empty() => red("✗ failed"),
        ToolState::Failed(n) => red(&format!("✗ {}", n.chars().take(50).collect::<String>())),
        ToolState::Denied => yellow("⊘ blocked: needs more access"),
        ToolState::Stopped => gray("■ stopped"),
    };
    let head = format!("{lead}{indent}{arrow} {icon} ");
    let room = w.saturating_sub(vlen(&head) + vlen(&status) + 3).max(8);
    let label: String = if t.label.chars().count() > room { format!("{}…", t.label.chars().take(room - 1).collect::<String>()) } else { t.label.clone() };
    let label = if on { bold(&label) } else { label };
    let mut out = vec![join_lr(&format!("{head}{label}"), &format!("{status} "), w, ' ')];
    if !t.open { return out; }

    let bar = format!("{}{}", if on { cyan("▌") } else { " ".into() }, gray(if child { "       │ " } else { "   │ " }));
    let tw = w.saturating_sub(vlen(&bar) + 1).max(10);
    let mut push = |s: String| out.push(format!("{bar}{s}"));
    for (i, raw) in t.input.lines().enumerate() {
        for l in wrap_plain(raw, tw) {
            push(match t.kind {
                Kind::Edit if raw.starts_with("- ") => red(&l),
                Kind::Edit if raw.starts_with("+ ") => green(&l),
                Kind::Shell => if i == 0 { format!("{} {}", gray("$"), bold(&l)) } else { format!("  {l}") },
                _ if i == 0 => bold(&l),
                _ => l,
            });
        }
    }
    if t.input.trim().is_empty() { push(gray("(no input)")); }
    let failed = matches!(t.state, ToolState::Failed(_) | ToolState::Denied);
    match &t.state {
        ToolState::Running if t.background => push(gray(&format!("{spin} working in the background; its tool calls show below"))),
        ToolState::Running => push(gray(&format!("{spin} waiting for the result…"))),
        ToolState::Stopped if t.output.trim().is_empty() => push(gray("── stopped before it finished")),
        _ if t.output.trim().is_empty() => push(gray("── no output")),
        _ => {
            push(gray("── output"));
            let lines: Vec<&str> = t.output.lines().collect();
            for raw in lines.iter().take(OPEN_OUTPUT_LINES) {
                for l in wrap_plain(raw, tw) { push(if failed { red(&l) } else { gray(&l) }); }
            }
            if lines.len() > OPEN_OUTPUT_LINES { push(gray(&format!("… {} more lines", lines.len() - OPEN_OUTPUT_LINES))); }
        }
    }
    out
}

fn strip_dir(label: &str, dir: &str) -> String {
    let dir = dir.trim_end_matches(['\\', '/']);
    if dir.is_empty() { return label.to_string(); }
    let mut out = String::new();
    let mut rest = label;
    loop {
        let hay = if cfg!(windows) { rest.to_lowercase() } else { rest.to_string() };
        let needle = if cfg!(windows) { dir.to_lowercase() } else { dir.to_string() };
        match hay.find(&needle) {
            // Byte offsets match because lowercasing ASCII paths keeps lengths.
            Some(i) if rest.len() == hay.len() && matches!(rest.as_bytes().get(i + dir.len()), Some(b'\\' | b'/')) => {
                out.push_str(&rest[..i]);
                rest = &rest[i + dir.len() + 1..];
            }
            _ => { out.push_str(rest); return out; }
        }
    }
}

fn took(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 { format!("{s}s") } else { format!("{}m {:02}s", s / 60, s % 60) }
}

impl App {
    /// One of promptpad's chat commands. Returns true to leave the chat.
    fn chat_command(&mut self, c: &mut Chat, name: &str, args: &str) -> io::Result<bool> {
        match name {
            "exit" => return Ok(true),
            "clear" => {
                if c.running() { c.say("Still working. Esc stops it first.", true); return Ok(false); }
                c.session = None;
                c.blocked = false;
                c.entries.push(Entry::Note("── fresh conversation: the agent won't remember anything above ──".into()));
                c.scroll_up = 0;
            }
            "access" => {
                c.access = match args.to_lowercase().as_str() {
                    "" => c.access.next(),
                    a if a.starts_with("read") => Access::ReadOnly,
                    a if a.starts_with("full") => Access::Full,
                    a if a.starts_with("edit") => Access::Edits,
                    other => { c.say(format!("\"{other}\" isn't an access level. Try /access read, /access edits or /access full."), true); return Ok(false); }
                };
                self.cfg.access = c.access.as_str().into();
                store::save_config(&self.cfg);
                c.say(format!("Access: {} ({}).", c.access.label(), c.access.blurb()), c.access == Access::Full);
            }
            "subagents" => {
                let (a, d) = (c.agent.clone(), c.dir.clone());
                if let Some(line) = self.pick_subagent(&a, Path::new(&d))? {
                    let had = c.ed.text();
                    c.ed.set_text(&if had.trim().is_empty() { line } else { format!("{line}\n{had}") });
                    c.ed.cursor_to_start();
                    c.ed.end();
                }
            }
            "help" => {
                let mut lines = vec!["promptpad commands: /clear starts a fresh conversation, /subagents picks a subagent, /access read|edits|full, /exit goes back.".to_string()];
                let theirs = slash::agent_commands(&c.agent, Path::new(&c.dir));
                if theirs.is_empty() {
                    lines.push(format!("{} has no custom commands here.", c.agent.label));
                } else {
                    lines.push(format!("{}: {}", c.agent.label, theirs.iter().map(|x| format!("/{}", x.name)).collect::<Vec<_>>().join(" ")));
                }
                for l in lines { c.entries.push(Entry::Note(l)); }
                c.scroll_up = 0;
            }
            _ => {}
        }
        c.menu.refresh();
        Ok(false)
    }

    /// Run `agent` inside pp with `first` as the opening message.
    pub(super) fn chat(&mut self, agent: Agent, first: String, dir: String, place: String, proj: Option<String>, stk: Option<String>) -> io::Result<()> {
        let mut c = Chat {
            access: Access::parse(&self.cfg.access),
            agent, dir, place,
            session: None, run: None, eof: false, got_done: false, thinking: false, blocked: false,
            turn_start: Instant::now(), entries: vec![], stderr: vec![], ed: Editor::new(""),
            scroll_up: 0, sent: 0, status: None, menu: slash::Menu::default(), sel: None, follow: false, panel: true,
        };
        c.send(first);
        'chat: loop {
            c.pump();
            let sc = c.render();
            draw(&sc)?;
            let wait = if c.running() { Duration::from_millis(80) } else { TICK };
            for k in input::read_keys(wait)? {
                let page = term::size().1.saturating_sub(10).max(3);
                // Choosing tool calls: Ctrl+↑/↓ move, Enter or →/← open and close, Esc stops choosing.
                match (&k.k, k.ctrl && !k.alt) {
                    (K::Up, true) => { c.step_tool(-1); continue; }
                    (K::Down, true) => { c.step_tool(1); continue; }
                    _ => {}
                }
                if c.sel.is_some() {
                    match k.k {
                        K::Enter if !k.ctrl && !k.alt => { c.toggle(None); continue; }
                        K::Right if !k.ctrl => { c.toggle(Some(true)); continue; }
                        K::Left if !k.ctrl => { c.toggle(Some(false)); continue; }
                        K::Esc => { c.sel = None; continue; }
                        // Anything else goes back to typing.
                        _ => c.sel = None,
                    }
                }
                if let Some(p) = c.menu.key(&mut c.ed, &k) {
                    if let slash::Pick::Run(cmd) = p { if self.chat_command(&mut c, &cmd.name, "")? { break 'chat; } }
                    continue;
                }
                match &k.k {
                    K::Esc => {
                        if c.running() { c.stop(); } else { break 'chat; }
                    }
                    K::Char('q') if k.ctrl => {
                        if c.running() { c.stop(); }
                        break 'chat;
                    }
                    K::Char('s') if k.ctrl => {
                        if c.running() {
                            c.say("Still working. Ctrl+S again when it's done, or Esc to stop it.", true);
                        } else if c.ed.is_empty() {
                            if c.blocked { c.send(RETRY.into()); } else { c.say("Write a message first.", true); }
                        } else {
                            let text = c.ed.text();
                            if let Some((name, args)) = slash::split(&text).filter(|(n, _)| slash::CHAT.iter().any(|(x, _)| x == n)) {
                                c.ed.set_text("");
                                if self.chat_command(&mut c, &name, &args)? { break 'chat; }
                                continue;
                            }
                            let (a, d) = (c.agent.clone(), c.dir.clone());
                            self.record(&text, &a, None, "inside", &d, proj.as_deref(), stk.as_deref());
                            let to_send = slash::prepare(&a, Path::new(&d), &text).unwrap_or(text);
                            c.ed.set_text("");
                            c.send(to_send);
                        }
                    }
                    K::Char('o') if k.ctrl => {
                        c.access = c.access.next();
                        self.cfg.access = c.access.as_str().into();
                        store::save_config(&self.cfg);
                        let when = if c.running() { "from your next message" } else { "for your next message" };
                        c.say(format!("Access: {} ({}), {when}.", c.access.label(), c.access.blurb()), c.access == Access::Full);
                    }
                    K::Char('t') if k.ctrl && !c.running() => {
                        let Some(id) = c.session.clone() else { c.say("There's no conversation to open yet.", true); continue };
                        let Some(args) = session::takeover_args(&c.agent, &id) else { continue };
                        let note = format!("promptpad → continuing this conversation in {}. Exit it to come back.", c.agent.label);
                        let (a, d) = (c.agent.clone(), c.dir.clone());
                        if self.external(&note, false, || agents::spawn_inherit(&a, args, Path::new(&d)).map(|_| ()))? {
                            c.entries.push(Entry::Note(format!("Continued in {}. Messages here pick up from there.", c.agent.label)));
                        }
                    }
                    K::F(2) => {
                        c.panel = !c.panel;
                        c.say(if c.panel { "Subagents panel on (F2 hides it)." } else { "Subagents panel hidden (F2 shows it)." }, false);
                    }
                    K::PageUp => c.scroll_up += page,
                    K::PageDown => c.scroll_up = c.scroll_up.saturating_sub(page),
                    _ => {
                        if let Some(msg) = edit_key(&mut c.ed, &k) { c.say(msg, false); }
                    }
                }
            }
        }
        let turns = c.sent;
        self.set_status(format!("Back from {} ({turns} message{}). Ctrl+R shows history.", c.agent.label, if turns == 1 { "" } else { "s" }), false);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::strip;

    fn tool(open: bool, state: ToolState) -> Tool {
        Tool {
            id: "t1".into(), label: "Edit src/a.rs".into(), kind: Kind::Edit,
            input: "src/a.rs\n- let x = 1;\n+ let x = 2;".into(),
            output: (1..=30).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"),
            state, parent: None, now: String::new(), open, background: false, started: Instant::now(), took: None,
        }
    }

    fn chat() -> Chat {
        Chat {
            agent: crate::agents::create("claude", "claude", crate::agents::NewAgent::default()),
            dir: ".".into(), place: String::new(), access: Access::Edits, session: None, run: None,
            eof: false, got_done: false, thinking: false, blocked: false, turn_start: Instant::now(),
            entries: vec![], stderr: vec![], ed: Editor::new(""), scroll_up: 0, sent: 0, status: None,
            menu: slash::Menu::default(), sel: None, follow: false, panel: true,
        }
    }

    fn state_of(c: &Chat, id: &str) -> String {
        c.entries.iter().find_map(|e| match e {
            Entry::Tool(t) if t.id == id => Some(match &t.state { ToolState::Running => format!("running: {}", t.now), ToolState::Ok(n) => format!("ok: {n}"), ToolState::Failed(n) => format!("failed: {n}"), ToolState::Denied => "denied".into(), ToolState::Stopped => "stopped".into() }),
            _ => None,
        }).unwrap_or_default()
    }

    #[test]
    fn background_subagent_runs_until_it_reports() {
        let mut c = chat();
        let tool = |id: &str, kind, parent: Option<&str>| Ev::Tool { id: id.into(), label: id.into(), kind, input: String::new(), parent: parent.map(String::from) };
        c.apply(tool("agent", Kind::Agent, None));
        c.apply(Ev::Background { id: "agent".into() });
        c.apply(Ev::ToolDone { id: "agent".into(), ok: true, note: "1 line".into(), output: "Async agent launched successfully.".into() });
        assert_eq!(state_of(&c, "agent"), "running: working in the background", "its call returned, but it is still working");
        c.apply(tool("read", Kind::Read, Some("agent")));
        c.apply(Ev::Done { ok: true, note: None, cost: None });
        c.apply(Ev::Done { ok: true, note: None, cost: None });
        assert_eq!(c.entries.iter().filter(|e| matches!(e, Entry::Note(_))).count(), 1, "the end is reported once");
        c.apply(Ev::TaskDone { id: "agent".into(), ok: true, note: "done".into(), output: "found it".into() });
        assert_eq!(state_of(&c, "agent"), "ok: done");
        assert_eq!(state_of(&c, "read"), "running: ");
        c.settle();
        assert_eq!(state_of(&c, "read"), "stopped", "nothing spins after the agent ends");
        assert_eq!(state_of(&c, "agent"), "ok: done");
    }

    /// PP_REPLAY=stream.jsonl cargo test replay -- --ignored --nocapture
    #[test]
    #[ignore]
    fn replay() {
        let Ok(f) = std::env::var("PP_REPLAY") else { return };
        let mut c = chat();
        for line in std::fs::read_to_string(f).unwrap().lines() { for e in session::parse_claude(line) { c.apply(e); } }
        for e in &c.entries { if let Entry::Tool(t) = e { println!("{} {} -> {}", if t.parent.is_some() { "  child" } else { "tool" }, t.label, state_of(&c, &t.id)); } }
        println!("notes: {}", c.entries.iter().filter(|e| matches!(e, Entry::Note(_))).count());
        if std::env::var("PP_TEST_SIZE").is_ok() { for r in c.render().rows { println!("|{}", strip(&r)); } }
    }

    #[test]
    fn subagents_panel() {
        let mut c = chat();
        let tool = |id: &str, label: &str, kind, parent: Option<&str>| Ev::Tool { id: id.into(), label: label.into(), kind, input: String::new(), parent: parent.map(String::from) };
        c.apply(tool("a1", "Subagent Explore: Find where login is handled", Kind::Agent, None));
        c.apply(tool("r1", "Grep login", Kind::Search, Some("a1")));
        c.apply(tool("a2", "Subagent general-purpose: Read note.txt", Kind::Agent, None));
        c.apply(Ev::ToolDone { id: "a2".into(), ok: true, note: "3 lines".into(), output: "hello".into() });
        let p: Vec<String> = c.subagent_panel(36, 30).iter().map(|l| strip(l)).collect();
        assert!(p[0].starts_with("subagents") && p[0].ends_with("1 running"), "{p:?}");
        let at = |s: &str| p.iter().position(|l| l.contains(s)).unwrap_or(99);
        assert!(at("◆ Explore") < at("◇ general-purpose"), "running first: {p:?}");
        assert!(p.iter().any(|l| l.contains("⌕ Grep login")), "what it is doing: {p:?}");
        assert!(p.iter().any(|l| l.trim() == "1 tool call"));
        assert!(p.iter().all(|l| vlen(l) <= 36), "fits its width");
        let small: Vec<String> = c.subagent_panel(36, 6).iter().map(|l| strip(l)).collect();
        assert!(small.len() <= 6 && small.iter().any(|l| l.starts_with("+ 1 more")), "{small:?}");
    }

    #[test]
    fn tool_calls_start_closed() {
        let lines = tool_lines(&tool(false, ToolState::Ok("30 lines".into())), false, 80, '⠋');
        assert_eq!(lines.len(), 1);
        let l = strip(&lines[0]);
        assert!(l.starts_with("  ▸ ✎ Edit src/a.rs"), "{l}");
        assert!(l.trim_end().ends_with("30 lines ✓"), "{l}");
        assert_eq!(vlen(&lines[0]), 80, "fills the width");
    }

    #[test]
    fn opened_tool_call_shows_input_and_output() {
        let lines: Vec<String> = tool_lines(&tool(true, ToolState::Ok("30 lines".into())), true, 80, '⠋').iter().map(|l| strip(l)).collect();
        assert!(lines[0].starts_with("▌ ▾ ✎"), "highlighted and open: {}", lines[0]);
        assert!(lines.iter().any(|l| l.ends_with("- let x = 1;")) && lines.iter().any(|l| l.ends_with("+ let x = 2;")));
        assert!(lines.iter().any(|l| l.ends_with("── output")));
        assert!(lines.iter().any(|l| l.ends_with("line 20")) && !lines.iter().any(|l| l.ends_with("line 21")));
        assert!(lines.last().unwrap().ends_with("… 10 more lines"));
    }

    #[test]
    fn subagent_calls_are_indented() {
        let mut t = tool(false, ToolState::Running);
        t.parent = Some("p".into());
        t.now = String::new();
        let l = strip(&tool_lines(&t, false, 60, '⠋')[0]);
        assert!(l.starts_with("    └ ▸ ✎"), "{l}");
        assert!(l.contains("⠋ running"), "{l}");
    }
    #[test]
    fn paths_relative_to_project() {
        let dir = if cfg!(windows) { r"C:\Work\App" } else { "/work/app" };
        let file = if cfg!(windows) { r"Read c:\work\app\src\main.rs" } else { "Read /work/app/src/main.rs" };
        let want = if cfg!(windows) { r"Read src\main.rs" } else { "Read src/main.rs" };
        assert_eq!(strip_dir(file, dir), want);
        assert_eq!(strip_dir("$ cargo test", dir), "$ cargo test");
        let other = if cfg!(windows) { r"Read C:\Work\Apple\x" } else { "Read /work/apple/x" };
        assert_eq!(strip_dir(other, dir), other, "only whole folder names");
    }
}

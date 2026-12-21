//! The chat screen: an agent running inside pp. Replies and tool calls stream
//! into a transcript; the box at the bottom is pp's editor, so Enter still
//! only adds a line and Ctrl+S sends the follow-up.

use super::*;
use crate::session::{self, Access, Ev, Kind, Run};
use std::collections::HashSet;
use super::taskpane::{Act, TaskPane};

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
    /// Where a background shell writes its output, as Claude reports it.
    out_file: Option<String>,
}

impl Tool {
    fn finish(&mut self, state: ToolState) {
        self.state = state;
        self.now.clear();
        if self.took.is_none() { self.took = Some(self.started.elapsed()); }
    }
}

/// A message written while the agent works.
struct Queued {
    /// As typed: what comes back to the box on Esc.
    typed: String,
    /// What goes to the agent (commands and skills expanded).
    sent: String,
    /// Handed to Claude while it works; it shows in the conversation once Claude reads it.
    delivered: bool,
}

/// Something in the transcript that opens and closes: a group of tool calls
/// (by its first entry) or one tool call. Both are indexes into entries.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target { Group(usize), Tool(usize) }

impl Target {
    fn idx_mut(&mut self) -> &mut usize { match self { Target::Group(i) | Target::Tool(i) => i } }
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
    /// The highlighted tool call or group, while choosing with Ctrl+↑/↓.
    sel: Option<Target>,
    /// Open groups of tool calls, by the id of their first call.
    open_groups: HashSet<String>,
    /// Screen rows a click opens or closes, from the last draw.
    hits: Vec<(usize, Target)>,
    /// Messages written while the agent works, oldest first.
    queue: Vec<Queued>,
    /// The message the current run started with, until Claude echoes it.
    opening: Option<String>,
    /// The background shell being watched full screen (its tool id), and how far up it is scrolled.
    view: Option<String>,
    view_up: usize,
    /// Text being selected with the mouse: where the drag started and where it
    /// is now, as (column, row). Kept, highlighted, after the button is let go.
    drag: Option<((usize, usize), (usize, usize))>,
    dragging: bool,
    /// The rows of the last draw, to read a selection from.
    screen: Vec<String>,
    /// How each of those rows is copied (rows past its end are copied as shown).
    copy: Vec<CopyAs>,
    /// Scroll so the highlighted tool call shows, on the next draw.
    follow: bool,
    /// Requests from Claude waiting for the user, oldest first.
    asks: Vec<session::Ask>,
    pick: Pick,
    /// The subagents panel on the right (F2 hides it).
    panel: bool,
    /// This project's tasks, on the right while open (F4).
    tk: TaskPane,
    /// This chat as `promptpad --resume` lists it. Saved once the agent names the
    /// conversation; None keeps it off the list.
    rec: Option<store::ChatRecord>,
    /// Claude plan usage for the footer, when the usage bar is on.
    usage: Option<crate::usage::Usage>,
    usage_bar: bool,
}

const MAX_YOU_LINES: usize = 8;
/// Prompts shown when reopening a saved conversation.
const MAX_REPLAYED: usize = 50;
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
        self.opening = Some(text.clone());
        match Run::start(&self.agent, &text, self.access, session.as_deref(), Path::new(&self.dir)) {
            Ok(r) => self.run = Some(r),
            Err(e) => self.entries.push(Entry::Error(e.to_string())),
        }
        self.sent += 1;
        if let Some(r) = self.rec.as_mut() {
            if r.title.is_empty() { r.title = store::chat_title(&text); }
            r.messages += 1;
            r.updated = store::now_ms();
        }
        self.save_thread();
    }

    /// The agent named the conversation: remember it for `promptpad --resume`.
    fn named(&mut self, id: String) {
        self.session = Some(id.clone());
        let Some(r) = self.rec.as_mut() else { return };
        if r.session == id { return; }
        let replaces = std::mem::replace(&mut r.session, id);
        let replaces = Some(replaces).filter(|s| !s.is_empty());
        r.updated = store::now_ms();
        store::remember_chat(r, replaces.as_deref());
    }

    /// Show a conversation Claude Code saved, as if it had just happened.
    fn replay_claude(&mut self, saved: &str) {
        let mut past: Vec<session::Past> = saved.lines().flat_map(session::parse_claude_saved).collect();
        // A very long conversation shows its end.
        let mut you = 0;
        if let Some(cut) = past.iter().rposition(|p| { you += matches!(p, session::Past::You(_)) as usize; you > MAX_REPLAYED }) {
            past.drain(..=cut);
            self.entries.push(Entry::Note(format!("── earlier messages are not shown: only the last {MAX_REPLAYED} prompts are ──")));
        }
        for p in past {
            match p {
                session::Past::You(t) => { self.close_live(); self.entries.push(Entry::You(t)); }
                session::Past::Summary => { self.close_live(); self.entries.push(Entry::Note("── Claude summarized the conversation above this point ──".into())); }
                session::Past::Ev(e) => self.apply(e),
            }
        }
        self.close_live();
        self.thinking = false;
        for e in &mut self.entries {
            if let Entry::Tool(t) = e {
                if matches!(t.state, ToolState::Running) {
                    t.finish(if t.output.trim().is_empty() { ToolState::Stopped } else { ToolState::Ok(String::new()) });
                }
                // How long they took isn't known.
                t.took = None;
            }
        }
    }

    /// The agent has ended: nothing it started is still running.
    fn settle(&mut self) {
        self.asks.clear();
        self.pick = Pick::default();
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

    /// Runs of tool calls drawn as one group: (first, end) entry ranges with
    /// at least two top-level calls. A skill or a file change always stands on its
    /// own line, so it never hides inside a group, and its diff can show.
    fn groups(&self) -> Vec<(usize, usize)> {
        let groupable = |e: &Entry| matches!(e, Entry::Tool(t) if !matches!(t.kind, Kind::Skill | Kind::Edit));
        let mut out = vec![];
        let mut i = 0;
        while i < self.entries.len() {
            if !groupable(&self.entries[i]) { i += 1; continue; }
            let start = i;
            while i < self.entries.len() && groupable(&self.entries[i]) { i += 1; }
            let top = self.entries[start..i].iter().filter(|e| matches!(e, Entry::Tool(t) if t.parent.is_none())).count();
            if top >= 2 { out.push((start, i)); }
        }
        out
    }

    fn group_open(&self, start: usize) -> bool {
        matches!(self.entries.get(start), Some(Entry::Tool(t)) if self.open_groups.contains(&t.id))
    }

    /// What Ctrl+↑/↓ steps through, in transcript order: each group, the calls
    /// of an open group, and calls outside groups.
    fn targets(&self) -> Vec<Target> {
        let groups = self.groups();
        let mut out = vec![];
        let mut i = 0;
        while i < self.entries.len() {
            if let Some(&(start, end)) = groups.iter().find(|g| g.0 == i) {
                out.push(Target::Group(start));
                if self.group_open(start) { out.extend((start..end).map(Target::Tool)); }
                i = end;
                continue;
            }
            if matches!(self.entries[i], Entry::Tool(_)) { out.push(Target::Tool(i)); }
            i += 1;
        }
        out
    }

    /// The next tool call or group before (-1) or after (+1) the highlighted one.
    fn step_tool(&mut self, dir: i32) {
        let all = self.targets();
        if all.is_empty() { self.say("No tool calls yet.", false); return; }
        let at = self.sel.and_then(|s| all.iter().position(|&t| t == s));
        self.sel = match (at, dir < 0) {
            (None, true) => all.last().copied(),
            (None, false) => None,
            (Some(p), true) => Some(all[p.saturating_sub(1)]),
            (Some(p), false) => all.get(p + 1).copied(),
        };
        self.follow = true;
    }

    fn toggle(&mut self, open: Option<bool>) {
        match self.sel {
            Some(Target::Tool(i)) => if let Some(Entry::Tool(t)) = self.entries.get_mut(i) { t.open = open.unwrap_or(!t.open); },
            Some(Target::Group(i)) => {
                let Some(Entry::Tool(t)) = self.entries.get(i) else { return };
                let id = t.id.clone();
                let now = !self.open_groups.contains(&id);
                if open.unwrap_or(now) { self.open_groups.insert(id); } else { self.open_groups.remove(&id); }
            }
            None => return,
        }
        self.follow = true;
    }

    /// Background shells, newest first, running ones before finished ones.
    fn shells(&self) -> Vec<&Tool> {
        let mut v: Vec<&Tool> = self.entries.iter().rev().filter_map(|e| match e { Entry::Tool(t) if t.kind == Kind::Shell && t.background => Some(t), _ => None }).collect();
        v.sort_by_key(|t| !matches!(t.state, ToolState::Running));
        v
    }

    /// Watch a background shell full screen: `id`, or the first running one.
    fn watch(&mut self, id: Option<String>) -> bool {
        let id = id.or_else(|| self.shells().first().map(|t| t.id.clone()));
        if id.is_none() { return false; }
        self.view = id;
        self.view_up = 0;
        true
    }

    /// The shell viewer: the command, its state, and its output as it is written.
    fn render_view(&mut self, ww: usize, h: usize) -> Option<Screen> {
        let id = self.view.clone()?;
        let spin = SPIN[(self.turn_start.elapsed().as_millis() / 100) as usize % SPIN.len()];
        let shells = self.shells();
        let Some(t) = shells.iter().find(|t| t.id == id) else { self.view = None; return None };
        let pos = shells.iter().position(|x| x.id == id).unwrap_or(0);
        let elapsed = took(t.took.unwrap_or_else(|| t.started.elapsed()));
        let state = match &t.state {
            ToolState::Running => yellow(&format!("{spin} running {elapsed}")),
            ToolState::Ok(_) => format!("{} {}", green("✓ done"), gray(&format!("in {elapsed}"))),
            ToolState::Failed(n) => red(&format!("✗ {n}")),
            ToolState::Denied => yellow("⊘ blocked"),
            ToolState::Stopped => gray("■ stopped"),
        };
        let which = if shells.len() > 1 { gray(&format!("shell {} of {}   ", pos + 1, shells.len())) } else { String::new() };
        let cmd = t.input.lines().next().unwrap_or(&t.label).to_string();
        let mut rows = vec![header(&format!("{} {}", cyan("❯"), bold(&cmd)), &format!("{which}{state}"), ww), rule(ww)];
        let lines = match &t.out_file {
            Some(f) => shell_output(f).unwrap_or_else(|| vec![gray("(no output yet)")]),
            None => t.output.lines().map(String::from).collect(),
        };
        let (running, n, file) = (matches!(t.state, ToolState::Running), shells.len(), t.out_file.clone());
        let lines: Vec<String> = lines.iter().flat_map(|l| wrap_plain(l, ww.saturating_sub(2))).collect();
        let room = h.saturating_sub(4).max(1);
        let max_up = lines.len().saturating_sub(room);
        self.view_up = self.view_up.min(max_up);
        let end = lines.len() - self.view_up;
        for l in &lines[end.saturating_sub(room)..end] { rows.push(format!("  {l}")); }
        if lines.is_empty() { rows.push(gray("  (no output yet)")); }
        rows.resize(h.saturating_sub(2), String::new());
        let right = if self.view_up > 0 { yellow(&format!("↓ {} more lines (End follows)", self.view_up)) }
            else if running { gray("following the output") }
            else { file.as_deref().map(|f| gray(&short_path(f, 50))).unwrap_or_default() };
        let mut hints = vec![("Esc", "back to the chat"), ("wheel / PgUp", "scroll"), ("End", "follow")];
        if n > 1 { hints.push(("←/→", "other shells")); }
        rows.extend(footer(&None, ww, &hints, &right));
        Some(Screen { rows, cursor: None })
    }

    /// Keys while watching a shell. True when the key was used.
    fn view_key(&mut self, k: &Key) -> bool {
        if self.view.is_none() { return false; }
        let page = term::size().1.saturating_sub(6).max(3);
        match k.k {
            K::Esc | K::Enter | K::Char('q') => self.view = None,
            K::F(3) => self.view = None,
            K::Up | K::WheelUp => self.view_up += if k.k == K::WheelUp { 3 } else { 1 },
            K::Down | K::WheelDown => self.view_up = self.view_up.saturating_sub(if k.k == K::WheelDown { 3 } else { 1 }),
            K::PageUp => self.view_up += page,
            K::PageDown => self.view_up = self.view_up.saturating_sub(page),
            K::Home => self.view_up = usize::MAX / 2,
            K::End => self.view_up = 0,
            K::Left | K::Right => {
                let ids: Vec<String> = self.shells().iter().map(|t| t.id.clone()).collect();
                if let Some(p) = ids.iter().position(|i| Some(i) == self.view.as_ref()) {
                    let n = ids.len();
                    let next = if k.k == K::Right { (p + 1) % n } else { (p + n - 1) % n };
                    self.view = Some(ids[next].clone());
                    self.view_up = 0;
                }
            }
            _ => {}
        }
        true
    }

    /// Tasks ticked off in finished replies ("[✓] Add a login page") or in the
    /// user's own messages.
    fn check_tasks(&mut self) {
        let mut texts = vec![];
        let mut i = self.tk.scanned;
        while i < self.entries.len() {
            match &self.entries[i] {
                Entry::Reply { live: true, .. } => break,
                Entry::Reply { text, .. } => texts.push(text.clone()),
                // Not the task request itself: it quotes the line to write when done.
                Entry::You(text) if !text.contains(crate::tasks::ASK_TAIL) => texts.push(text.clone()),
                _ => {}
            }
            i += 1;
        }
        self.tk.scanned = i;
        let mut done = vec![];
        for t in texts { done.extend(self.tk.tick(&t)); }
        if done.is_empty() { return; }
        let (d, n) = self.tk.count();
        let at_end = !matches!(self.entries.last(), Some(Entry::Reply { live: true, .. }));
        for name in &done {
            if at_end { self.entries.push(Entry::Note(format!("✓ task done: {name}  ({d}/{n})"))); }
        }
        self.tk.scanned = self.tk.scanned.max(if at_end { self.entries.len() } else { 0 });
        self.say(format!("Task done: {} ({d}/{n} done).", done.join(", ")), false);
    }

    /// What a key or click in the tasks panel asks of the chat.
    fn task_act(&mut self, a: Act) {
        match a {
            Act::Say(m) => self.say(m, false),
            Act::Ask(text) => {
                let had = self.ed.text();
                self.ed.set_text(&if had.trim().is_empty() { text } else { format!("{}\n\n{text}", had.trim_end()) });
                self.ed.cursor_to_start();
                self.ed.end();
                let how = if self.running() { "Ctrl+S queues it for Claude." } else { "Ctrl+S sends it to Claude." };
                self.say(format!("Task is in the message box. {how}"), false);
            }
            Act::Unfocus => self.say("Back to typing. F4 or a click goes back to the tasks.", false),
            Act::Close | Act::None => {}
        }
    }

    /// A left click at (column, row): the header's task count opens the tasks,
    /// the tasks panel takes its own clicks, the rest is the transcript.
    fn click_at(&mut self, x: usize, row: usize) {
        let (a, b) = self.tk.chip;
        if row == 0 && b > a && x >= a && x < b { self.tk.toggle(); return; }
        if let (true, Some((px, top, bottom))) = (self.tk.open, self.tk.area) {
            if x >= px && row >= top && row < bottom {
                let act = self.tk.click(x - px, row - top);
                self.task_act(act);
                return;
            }
        }
        self.tk.focus = false;
        self.click(row);
    }

    /// A click on the transcript: open or close the tool call or group on that row.
    fn click(&mut self, row: usize) -> bool {
        // The header's "1 shell running": watch it.
        if row == 0 { return self.watch(None); }
        let Some(&(_, t)) = self.hits.iter().find(|h| h.0 == row) else { return false };
        if let Target::Tool(i) = t {
            if let Some(Entry::Tool(tool)) = self.entries.get(i) {
                if tool.kind == Kind::Shell && tool.background { let id = tool.id.clone(); self.sel = Some(t); return self.watch(Some(id)); }
            }
        }
        self.sel = Some(t);
        self.toggle(None);
        // Leave the view where it is: the user is pointing at it.
        self.follow = false;
        true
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
            Ev::Session(id) => self.named(id),
            Ev::Ask(a) => {
                if let Some(t) = self.tool_mut(&a.tool_use_id) { t.now = "waiting for you".into(); }
                self.asks.push(a);
                self.scroll_up = 0;
            }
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
                let e = Entry::Tool(Tool { id, label, kind, input, output: String::new(), state: ToolState::Running, parent, now: String::new(), open: kind == Kind::Edit, background: false, started: Instant::now(), took: None, out_file: None });
                match slot {
                    Some(i) => {
                        self.entries.insert(i, e);
                        // Keep the highlight on the same call.
                        if let Some(s) = self.sel.as_mut().map(|t| t.idx_mut()) { if *s >= i { *s += 1; } }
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
                Some(t) if matches!(t.state, ToolState::Denied) => { if t.output.is_empty() { t.output = output; } }
                Some(t) => {
                    // A background subagent or shell returns at once; it isn't done yet.
                    let launched = output.starts_with("Async agent launched") || output.starts_with("Command running in background");
                    if ok && matches!(t.kind, Kind::Agent | Kind::Shell) && (t.background || launched) {
                        t.background = true;
                        if t.out_file.is_none() { t.out_file = output_file(&output); }
                        if t.now.is_empty() { t.now = "working in the background".into(); }
                        if t.output.is_empty() { t.output = output; }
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
            Ev::Picked(t) => self.picked(&t),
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
                self.save_thread();
            }
            Ev::Usage(u) => { crate::usage::save(&u); self.usage = Some(u); }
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
        self.check_tasks();
        // Messages that couldn't go yet: try again while Claude still listens.
        if let Some(run) = self.run.as_ref() {
            for q in self.queue.iter_mut().filter(|q| !q.delivered) { q.delivered = run.say(&q.sent); }
        }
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
        self.check_tasks();
        if !self.got_done {
            if code != 0 {
                let tail: Vec<String> = self.stderr.iter().rev().take(6).rev().cloned().collect();
                let msg = if tail.is_empty() { format!("{} exited with code {code}.", self.agent.label) } else { tail.join("\n") };
                self.entries.push(Entry::Error(msg));
            } else {
                self.entries.push(Entry::Note(format!("done in {}", took(self.turn_start.elapsed()))));
            }
        }
        if let Some(next) = self.take_queued() { self.send(next); }
    }

    /// A message written while the agent works. Claude gets it at once when it
    /// can take it (it reads it at its next chance, even mid-turn); otherwise it
    /// waits and goes as soon as the run ends.
    fn enqueue(&mut self, typed: String, sent: String) {
        let delivered = self.run.as_ref().is_some_and(|r| r.say(&sent));
        self.queue.push(Queued { typed, sent, delivered });
        self.scroll_up = 0;
        self.say(if delivered { "Sent. Claude reads it at its next chance; Esc stops it and puts it back in the box." } else { "Queued. It's sent as soon as Claude finishes; Esc puts it back in the box." }, false);
    }

    /// Claude read a message sent while it worked: it joins the conversation here.
    fn picked(&mut self, text: &str) {
        if self.opening.as_deref() == Some(text) { self.opening = None; return; }
        let at = self.queue.iter().position(|q| q.delivered && q.sent == text).or_else(|| self.queue.iter().position(|q| q.delivered));
        let Some(i) = at else { return };
        let q = self.queue.remove(i);
        self.close_live();
        self.entries.push(Entry::You(q.sent));
        // An answer is coming, even when the last turn had ended.
        self.got_done = false;
        self.turn_start = Instant::now();
    }

    /// Everything Claude hasn't read, as one message for the next run.
    fn take_queued(&mut self) -> Option<String> {
        if self.queue.is_empty() { return None; }
        Some(self.queue.drain(..).map(|q| q.sent).collect::<Vec<_>>().join("\n\n"))
    }

    fn stop(&mut self) {
        if let Some(mut r) = self.run.take() { r.stop(); }
        self.settle();
        self.close_live();
        self.thinking = false;
        self.entries.push(Entry::Note("Stopped. Your next message continues the conversation.".into()));
        self.save_thread();
        // Queued messages aren't sent after a stop: they go back in the box to send or change.
        if !self.queue.is_empty() {
            let mut parts: Vec<String> = self.queue.drain(..).map(|q| q.typed).collect();
            if !self.ed.is_empty() { parts.push(self.ed.text()); }
            self.ed.set_text(&parts.join("\n\n"));
            self.say("Stopped. Your queued messages are back in the box.", false);
        }
    }

    /// The transcript lines, the line range of the highlighted tool call or
    /// group, the lines a click opens or closes, and the lines copied other
    /// than as shown.
    #[allow(clippy::type_complexity)]
    fn transcript(&self, w: usize) -> (Vec<String>, Option<(usize, usize)>, Vec<(usize, Target)>, Vec<(usize, CopyAs)>) {
        let w = w.max(20);
        let mut out: Vec<String> = vec![];
        let mut sel_lines = None;
        let mut hits = vec![];
        let mut copy = vec![];
        let mut prev_tool = false;
        let spin = SPIN[(self.turn_start.elapsed().as_millis() / 100) as usize % SPIN.len()];
        let groups = self.groups();
        let mut idx = 0;
        while idx < self.entries.len() {
            let e = &self.entries[idx];
            let is_tool = matches!(e, Entry::Tool { .. });
            if !out.is_empty() && !(is_tool && prev_tool) { out.push(String::new()); }
            prev_tool = is_tool;
            if let Some(&(start, end)) = groups.iter().find(|g| g.0 == idx) {
                let on = self.sel == Some(Target::Group(start));
                let open = self.group_open(start);
                let first = out.len();
                hits.push((first, Target::Group(start)));
                out.extend(self.group_lines(start, end, on, open, w, spin));
                if on { sel_lines = Some((first, out.len())); }
                if open {
                    for i in start..end {
                        let Entry::Tool(t) = &self.entries[i] else { continue };
                        let on = self.sel == Some(Target::Tool(i));
                        let first = out.len();
                        hits.push((first, Target::Tool(i)));
                        let last = i + 1 == end;
                        for (j, l) in tool_lines(t, on, w - 3, spin).into_iter().enumerate() {
                            let b = match (j == 0, last) { (true, false) => gray("  ├"), (true, true) => gray("  └"), (false, false) => gray("  │"), (false, true) => "   ".into() };
                            out.push(format!("{b}{l}"));
                        }
                        if on { sel_lines = Some((first, out.len())); }
                    }
                }
                idx = end;
                continue;
            }
            idx += 1;
            match e {
                Entry::You(t) => {
                    let lines = wrap_plain(t.trim_end(), w - 2);
                    let n = lines.len();
                    let shown = if n > MAX_YOU_LINES { MAX_YOU_LINES - 1 } else { n };
                    // On a shaded band across the transcript, so what you asked stands out from the replies.
                    for (i, l) in lines.iter().take(shown).enumerate() {
                        copy.push((out.len(), CopyAs { cut: 2, ..CopyAs::default() }));
                        out.push(band(&format!("{}{}", if i == 0 { bold(&cyan("› ")) } else { "  ".into() }, bold(&hl(l))), w));
                    }
                    if n > shown { out.push(band(&gray(&format!("  … {} more lines", n - shown)), w)); }
                    for l in slash::cards(&slash::used_in(t, self.menu.cmds()), w - 2) { out.push(format!("  {l}")); }
                }
                Entry::Reply { text, .. } => {
                    for (l, kind) in md::reply_rows(text, w - 2) {
                        // "  " leads every reply row, and "│ " a code row.
                        let how = match kind {
                            md::Row::Text => CopyAs { cut: 2, ..CopyAs::default() },
                            md::Row::Fence => CopyAs { skip: true, ..CopyAs::default() },
                            md::Row::Code => CopyAs { cut: 4, ..CopyAs::default() },
                            md::Row::CodeCont => CopyAs { cut: 4, join: true, ..CopyAs::default() },
                        };
                        copy.push((out.len(), how));
                        out.push(format!("  {l}"));
                    }
                }
                Entry::Tool(t) => {
                    let at = idx - 1;
                    let on = self.sel == Some(Target::Tool(at));
                    let first = out.len();
                    hits.push((first, Target::Tool(at)));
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
        if !self.queue.is_empty() {
            out.push(String::new());
            for q in &self.queue {
                let typed = &q.typed;
                let first = first_line(typed);
                let more = typed.trim().lines().count().saturating_sub(1);
                let more = if more > 0 { format!("  +{more} line{}", if more == 1 { "" } else { "s" }) } else { String::new() };
                let tag = if q.delivered { "  · sent, Claude reads it next" } else { "  · queued" };
                let room = w.saturating_sub(4 + tag.chars().count() + more.chars().count()).max(8);
                let first = if first.chars().count() > room { format!("{}…", first.chars().take(room - 1).collect::<String>()) } else { first };
                out.push(format!("{} {}{}{}", cyan("›"), first, gray(&more), gray(tag)));
            }
        }
        (out, sel_lines, hits, copy)
    }

    /// A run of tool calls as one block: a header with what they were, then
    /// (while closed) the call running right now.
    fn group_lines(&self, start: usize, end: usize, on: bool, open: bool, w: usize, spin: char) -> Vec<String> {
        let tools: Vec<&Tool> = self.entries[start..end].iter().filter_map(|e| match e { Entry::Tool(t) => Some(t), _ => None }).collect();
        let top: Vec<&&Tool> = tools.iter().filter(|t| t.parent.is_none()).collect();
        let lead = if on { cyan("▌") } else { " ".into() };
        let arrow = if open { "▾" } else { "▸" };
        let arrow = if on { cyan(arrow) } else { gray(arrow) };
        let n = top.len();
        let title = format!("{n} tool calls");
        let title = if on { bold(&cyan(&title)) } else { bold(&title) };
        // "❯ 3 commands · ≡ 2 reads", in the order they first ran.
        let mut kinds: Vec<(Kind, usize)> = vec![];
        for t in &top {
            match kinds.iter_mut().find(|k| k.0 == t.kind) { Some(k) => k.1 += 1, None => kinds.push((t.kind, 1)) }
        }
        let summary = kinds.iter().map(|&(k, c)| format!("{} {c} {}", k.icon(), kind_noun(k, c))).collect::<Vec<_>>().join(" · ");

        let running = tools.iter().filter(|t| matches!(t.state, ToolState::Running)).count();
        let failed = tools.iter().filter(|t| matches!(t.state, ToolState::Failed(_))).count();
        let blocked = tools.iter().filter(|t| matches!(t.state, ToolState::Denied)).count();
        let begun = tools.iter().map(|t| t.started).min().unwrap_or_else(Instant::now);
        let ended = tools.iter().map(|t| t.took.map_or_else(Instant::now, |d| t.started + d)).max().unwrap_or(begun);
        let elapsed = took(ended.saturating_duration_since(begun));
        let mut status = vec![];
        if running > 0 { status.push(yellow(&format!("{spin} {running} running"))); }
        if blocked > 0 { status.push(yellow(&format!("⊘ {blocked} blocked"))); }
        if failed > 0 { status.push(red(&format!("✗ {failed} failed"))); }
        if running == 0 && blocked + failed == 0 { status.push(format!("{} {}", gray(&elapsed), green("✓"))); }
        let status = format!("{} ", status.join(gray(" · ").as_str()));

        let head = format!("{lead} {arrow} {title}");
        let room = w.saturating_sub(vlen(&head) + vlen(&status) + 4);
        let summary = if summary.chars().count() > room { format!("{}…", summary.chars().take(room.saturating_sub(1)).collect::<String>()) } else { summary };
        let summary = if room > 1 { format!("  {}", gray(&summary)) } else { String::new() };
        let mut out = vec![join_lr(&format!("{head}{summary}"), &status, w, ' ')];
        if !open {
            // What it is doing now, so a closed group still shows progress.
            if let Some(t) = tools.iter().rev().find(|t| matches!(t.state, ToolState::Running) && t.parent.is_none()) {
                let mut line = tool_lines(t, false, w - 3, spin).swap_remove(0);
                if t.open { line = line.replacen('▾', "▸", 1); }
                out.push(format!("{}{line}", gray("  └")));
            }
        }
        out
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
        let _edge = EdgeGuard::new(self.access.edge());
        let (w, h) = term::size();
        let ww = w.saturating_sub(1);
        if let Some(sc) = self.render_view(ww, h) { return sc; }
        // The command list: for the / menu, the highlighting and the cards.
        let (agent, dir) = (self.agent.clone(), self.dir.clone());
        self.menu.load(format!("{}|{dir}|{}", agent.id, slash::cache_stamp(&agent)), || {
            let mut v = slash::ours(slash::CHAT);
            v.extend(slash::agent_commands(&agent, Path::new(&dir)));
            v
        });
        let shells = self.entries.iter().filter(|e| matches!(e, Entry::Tool(t) if t.kind == Kind::Shell && t.background && matches!(t.state, ToolState::Running))).count();
        let bg_subs = self.subagents().iter().filter(|t| t.background && matches!(t.state, ToolState::Running)).count();
        let state = if self.running() && self.got_done && shells + bg_subs > 0 {
            yellow(&format!("● waiting on {}", waiting_on(shells, bg_subs)))
        } else if self.running() {
            yellow(&format!("● working {}", took(self.turn_start.elapsed())))
        } else if self.blocked {
            yellow("● blocked")
        } else {
            green("● ready")
        };
        let acc = (match self.access { Access::Full => red, Access::Edits => magenta, Access::Ask => cyan })(self.access.label());
        let title = format!("{}{}", cyan(&self.agent.label), gray(&format!("  in {}", self.place)));
        let has_subs = self.entries.iter().any(|e| matches!(e, Entry::Tool(t) if t.kind == Kind::Agent));
        // The panel needs room; a narrow window gets a count in the header instead.
        // The tasks panel takes the right side while open: beside the
        // transcript, or in its place in a narrow window.
        let tside = self.tk.open;
        let side = !tside && self.panel && has_subs && ww >= 96;
        let pw = if tside { if ww >= 80 { (ww * 36 / 100).clamp(34, 56) } else { ww } } else if side { (ww * 30 / 100).clamp(30, 44) } else { 0 };
        let tw = if pw == ww { ww } else if pw > 0 { ww - pw - 3 } else { ww };
        let running = self.subagents().iter().filter(|t| matches!(t.state, ToolState::Running)).count();
        let subs_note = if !side && running > 0 { magenta(&format!("◆ {running} subagent{} running   ", if running == 1 { "" } else { "s" })) } else { String::new() };
        let shells_note = if shells > 0 { cyan(&format!("❯ {shells} shell{} running (click) ", if shells == 1 { "" } else { "s" })) } else { String::new() };
        let (td, tn) = self.tk.count();
        // Always shown, so the task list can be found (and clicked) before it has any.
        let mut tasks_note = {
            let s = format!("{}   ", self.tk.summary());
            if tn > 0 && td == tn { green(&s) } else { cyan(&s) }
        };
        let rest = format!("{shells_note}{subs_note}{acc}   {state}");
        // Short of room, the task count goes first, so the rest of the right side stays.
        if 12 + vlen(&title) + vlen(&tasks_note) + vlen(&rest) + 1 > ww { tasks_note.clear(); }
        let right = format!("{tasks_note}{rest}");
        // Where the task count is drawn, for clicks: the right side ends at the last column.
        let at = ww.saturating_sub(vlen(&right));
        // A narrow header drops its right side (" promptpad " and a space come before the title).
        let fits = 12 + vlen(&title) + vlen(&right) + 1 <= ww;
        self.tk.chip = if tasks_note.is_empty() || !fits { (0, 0) } else { (at, at + vlen(&tasks_note)) };
        let mut rows = vec![header(&title, &right, ww), rule(ww)];

        // While Claude waits for an answer, its request takes the message box's place.
        let (ask_lines, ask_cur) = self.ask_rows(ww);
        let asking = !ask_lines.is_empty();
        let eh = if asking { ask_lines.len().saturating_sub(1).clamp(1, (h / 2).max(1)) } else { self.ed.lines.len().clamp(2, (h / 4).max(2)) };
        let room = h.saturating_sub(5 + eh).max(1);
        let (lines, sel_lines, hits, copy) = self.transcript(tw);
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
        // Transcript line i is drawn on screen row 2 + i - start.
        self.hits = hits.into_iter().filter(|h| h.0 >= start && h.0 < end).map(|(l, t)| (2 + l - start, t)).collect();
        self.copy = vec![CopyAs::default(); 2 + end - start];
        for (l, how) in copy.into_iter().filter(|c| c.0 >= start && c.0 < end) { self.copy[2 + l - start] = how; }
        while rows.len() < 2 + room { rows.push(String::new()); }
        self.tk.area = None;
        if pw > 0 {
            // Beside the transcript only: the message box below keeps the full width.
            let panel = if tside { self.tk.render(pw, room, &self.place) } else { self.subagent_panel(pw, room) };
            if pw == ww {
                for (i, r) in rows.iter_mut().skip(2).take(room).enumerate() { *r = panel.get(i).cloned().unwrap_or_default(); }
                self.hits.clear();
                self.copy.clear();
            } else {
                for (i, r) in rows.iter_mut().skip(2).take(room).enumerate() {
                    let right = panel.get(i).map(String::as_str).unwrap_or("");
                    *r = format!("{}{}{right}", fit(r, tw), gray(" │ "));
                }
                // A copy of the transcript stops where the panel starts.
                self.copy.resize(2 + room, CopyAs::default());
                for c in self.copy.iter_mut().skip(2) { c.width = tw; }
            }
            if tside { self.tk.area = Some((if pw == ww { 0 } else { tw + 3 }, 2, 2 + room)); }
        }

        if asking {
            let top = rows.len();
            for l in ask_lines.into_iter().take(eh + 1) { rows.push(l); }
            let question = self.asking().is_some_and(|a| a.is_question());
            let multi = self.asking().is_some_and(|a| questions(a).get(self.pick.q).is_some_and(|q| q.multi));
            let hints: Vec<(&str, &str)> = if question {
                let mut v = vec![("↑/↓", "choose")];
                if multi { v.push(("Space", "tick")); }
                v.extend([("Enter", "answer"), ("←/→", "questions"), ("Esc", "dismiss"), (("wheel / PgUp", "scroll"))]);
                v
            } else {
                vec![("↑/↓", "choose"), ("1-3", "pick"), ("Enter", "answer"), ("Esc", "no"), (("wheel / PgUp", "scroll"))]
            };
            let st = self.status.as_ref().filter(|s| s.2.elapsed() < Duration::from_secs(5)).map(|s| (s.0.clone(), s.1));
            rows.extend(footer(&st, ww, &hints, &gray("Claude is waiting for you")));
            return Screen { rows, cursor: ask_cur.map(|(x, y)| (x, top + y)) };
        }

        let label = if self.scroll_up > 0 { yellow(&format!(" ↓ {} more lines below (wheel, PgDn or End) ", self.scroll_up)) } else { String::new() };
        let tip = if self.running() { "Ctrl+S queues a message for when it's done " } else { "Enter adds a line, Ctrl+S sends " };
        rows.push(join_lr(&format!("{}{label}", edge("── message ")), &gray(tip), ww, '─'));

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
            let ph = if self.blocked && !self.running() { "Shift+Tab gives more access; Ctrl+S on an empty box then retries." }
                else if session::keeps_session(&self.agent) || self.sent == 0 { "Write a follow-up. It continues the same conversation." }
                else { "Write another prompt. This agent doesn't remember earlier messages." };
            rows[top] = format!("{}{}", cyan("› "), gray(ph));
        }

        if slash::typed(&self.ed).is_some() {
            let menu = self.menu.rows(&self.ed, ww);
            slash::overlay(&mut rows, menu, top - 1);
        }

        let st = self.status.as_ref().filter(|s| s.2.elapsed() < Duration::from_secs(5)).map(|s| (s.0.clone(), s.1));
        let can_take = self.session.is_some() && session::takeover_args(&self.agent, "").is_some();
        let hints: Vec<(&str, &str)> = if self.tk.focus {
            if self.tk.typing() { vec![("Enter", "add the task"), ("Esc", "stop adding")] }
            else { vec![("click / ↵", "work on the task"), ("space", "done"), ("a", "add"), ("Tab", "back to typing"), ("F4 / Esc", "close tasks")] }
        } else if self.sel.is_some() {
            vec![("Enter", "open / close"), ("→ ←", "open, close"), ("^↑ ^↓", "previous, next"), ("click", "open / close"), ("drag", "copy"), ("Esc", "back to typing")]
        } else if self.panel && self.subagents().iter().any(|t| matches!(t.state, ToolState::Running)) && self.running() {
            vec![("Esc", "stop"), ("^↑", "tool calls"), ("F2", "hide subagents"), (("wheel / PgUp", "scroll")), ("⇧Tab", "access")]
        } else if shells > 0 {
            vec![("F3", "watch shell"), ("Esc", "stop"), ("^↑", "tool calls"), (("wheel / PgUp", "scroll")), ("^S", "queue")]
        } else if self.running() {
            vec![("Esc", "stop"), ("^↑", "tool calls"), (("wheel / PgUp", "scroll")), ("⇧Tab", "access"), ("^S", "queue")]
        } else {
            let mut v = vec![("^S", "send"), ("/", "commands"), ("⇧Tab", "access"), ("F4", "tasks"), ("^↑", "tool calls"), (("wheel / PgUp", "scroll"))];
            if can_take { v.push(("^T", "open in the agent")); }
            v.push(("Esc", "back to promptpad"));
            v
        };
        let sid = if self.usage_bar && self.agent.kind == "claude" { crate::usage::compact(self.usage.as_ref()) } else { self.session.as_deref().map(|s| gray(&format!("session {}", s.chars().take(8).collect::<String>()))).unwrap_or_default() };
        rows.extend(footer(&st, ww, &hints, &sid));
        let cursor = if self.tk.focus { None } else { Some((2 + v.cx, top + v.cy)) };
        Screen { rows, cursor }
    }
}

/// Codex and Grok can't stop to ask when promptpad runs them, so for them "asks first" means
/// they only read: anything that needs your OK is refused.
fn ask_note(a: &crate::store::Agent, access: Access) -> &'static str {
    if access == Access::Ask && session::flavor(a) != session::Flavor::Claude && session::flavor(a) != session::Flavor::Plain {
        " This agent can't stop to ask inside promptpad, so it only reads; edits and commands are refused."
    } else { "" }
}

// ---- Claude asking: approvals and questions ------------------------------------------

/// Where the user is in answering the first waiting request.
#[derive(Default)]
struct Pick {
    /// The question shown (questions only).
    q: usize,
    /// The highlighted option.
    sel: usize,
    /// Ticked options, per question.
    chosen: Vec<Vec<usize>>,
    /// Typed answers ("Other"), per question; for approvals, what to tell Claude instead.
    other: Vec<String>,
}

struct Question { text: String, header: String, multi: bool, options: Vec<(String, String)> }

fn questions(a: &session::Ask) -> Vec<Question> {
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    a.input["questions"].as_array().into_iter().flatten().map(|q| Question {
        text: s(q, "question"),
        header: s(q, "header"),
        multi: q["multiSelect"].as_bool().unwrap_or(false),
        options: q["options"].as_array().into_iter().flatten().map(|o| (s(o, "label"), s(o, "description"))).collect(),
    }).collect()
}

/// The approval choices: Yes, Yes and don't ask again (when Claude offers a rule), No.
fn approval_options(a: &session::Ask) -> Vec<String> {
    let mut v = vec!["Yes".to_string()];
    let rules = a.rules();
    if !rules.is_empty() { v.push(format!("Yes, and don't ask again for {}", rules.join(", "))); }
    v.push("No, and tell Claude what to do instead".into());
    v
}

/// "run a command", "edit src/app.rs" …
fn wants_to(a: &session::Ask) -> String {
    let f = |k: &str| a.input.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    match a.tool.as_str() {
        "Bash" | "PowerShell" => "run a command".into(),
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => format!("edit {}", Path::new(&f("file_path")).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "a file".into())),
        "WebFetch" => "fetch a web page".into(),
        "WebSearch" => "search the web".into(),
        t => format!("use {t}"),
    }
}

impl Chat {
    fn asking(&self) -> Option<&session::Ask> { self.asks.first() }

    /// /clear: a fresh conversation and an empty screen. The old one stays
    /// reachable through promptpad --resume.
    fn clear(&mut self) {
        // The old conversation stays readable in its thread.
        self.save_thread();
        self.session = None;
        self.blocked = false;
        self.thinking = false;
        self.entries.clear();
        self.stderr.clear();
        self.sel = None;
        self.scroll_up = 0;
        // The next message starts a chat of its own in promptpad --resume.
        if let Some(r) = self.rec.as_mut() {
            let now = store::now_ms();
            *r = store::ChatRecord { session: String::new(), thread: String::new(), title: String::new(), created: now, updated: now, messages: 0, ..r.clone() };
        }
        self.entries.push(Entry::Note("Fresh conversation. The agent starts with nothing from before.".into()));
    }

    fn menu_open(&self) -> bool { !self.menu.rows(&self.ed, 80).is_empty() }

    /// Lines for the request panel, in place of the message box, and the cursor in it.
    fn ask_rows(&self, w: usize) -> (Vec<String>, Option<(usize, usize)>) {
        let Some(a) = self.asking() else { return (vec![], None) };
        let p = &self.pick;
        let waiting = if self.asks.len() > 1 { format!(" {} waiting ", self.asks.len()) } else { String::new() };
        let mut out = vec![];
        let mut cursor = None;
        let tw = w.saturating_sub(6).max(10);
        if a.is_question() {
            let qs = questions(a);
            let Some(q) = qs.get(p.q) else { return (vec![], None) };
            let tabs = if qs.len() > 1 {
                qs.iter().enumerate().map(|(i, x)| {
                    let name = if x.header.is_empty() { format!("{}", i + 1) } else { x.header.clone() };
                    let done = p.chosen.get(i).is_some_and(|c| !c.is_empty()) || p.other.get(i).is_some_and(|o| !o.trim().is_empty());
                    let name = if done { format!("✓ {name}") } else { name };
                    if i == p.q { inv(&format!(" {name} ")) } else { gray(&format!(" {name} ")) }
                }).collect::<Vec<_>>().join(" ")
            } else { String::new() };
            out.push(join_lr(&format!("{} ", magenta("── ? Claude asks")), &format!("{tabs}{}", gray(&format!("{waiting}──"))), w, '─'));
            for l in wrap_plain(&q.text, tw) { out.push(format!("  {}", bold(&l))); }
            if q.multi { out.push(gray("  pick any: Space ticks, Enter goes on")); }
            let label_w = q.options.iter().map(|o| o.0.chars().count()).max().unwrap_or(5).max(6).min(30) + 2;
            let chosen = p.chosen.get(p.q).cloned().unwrap_or_default();
            for (i, (label, desc)) in q.options.iter().enumerate() {
                let on = i == p.sel;
                let mark = if q.multi { if chosen.contains(&i) { green("[x]") } else { gray("[ ]") } } else if on { cyan("(•)") } else { gray("( )") };
                let lab = fit(label, label_w);
                let room = w.saturating_sub(label_w + 10);
                let d: String = desc.chars().take(room).collect();
                out.push(format!("{}{mark} {} {}", if on { cyan("› ") } else { "  ".into() }, if on { bold(&cyan(&lab)) } else { lab }, gray(&d)));
            }
            // "Other": type your own answer.
            let i = q.options.len();
            let on = p.sel == i;
            let typed = p.other.get(p.q).cloned().unwrap_or_default();
            let mark = if q.multi { if !typed.trim().is_empty() { green("[x]") } else { gray("[ ]") } } else if on { cyan("(•)") } else { gray("( )") };
            let text = if typed.is_empty() && !on { gray("Other: type your own answer") } else if typed.is_empty() { gray("Other: start typing…") } else { format!("{} {typed}", gray("Other:")) };
            out.push(format!("{}{mark} {text}", if on { cyan("› ") } else { "  ".into() }));
            if on { cursor = Some((6 + "Other: ".len() + typed.chars().count(), out.len() - 1)); }
        } else {
            out.push(join_lr(&format!("{} ", yellow(&format!("── ! Claude wants to {}", wants_to(a)))), &gray(&format!("{waiting}──")), w, '─'));
            let shown = session::tool_input(&a.tool, &a.input);
            let lines: Vec<&str> = shown.lines().collect();
            for (i, raw) in lines.iter().take(6).enumerate() {
                for l in wrap_plain(raw, tw).into_iter().take(3) {
                    out.push(match a.tool.as_str() {
                        "Bash" | "PowerShell" if i == 0 => format!("  {} {}", gray("$"), bold(&l)),
                        _ if raw.starts_with("- ") => format!("  {}", diff_del(&l, tw)),
                        _ if raw.starts_with("+ ") => format!("  {}", diff_add(&l, tw)),
                        _ if i > 0 && raw.starts_with("  ") => format!("  {}", gray(&l)),
                        _ if i == 0 => format!("  {}", bold(&l)),
                        _ => format!("  {l}"),
                    });
                }
            }
            if lines.len() > 6 { out.push(gray(&format!("  … {} more lines", lines.len() - 6))); }
            if !a.desc.is_empty() { out.push(gray(&format!("  {}", a.desc.chars().take(tw).collect::<String>()))); }
            let opts = approval_options(a);
            let no = opts.len() - 1;
            for (i, o) in opts.iter().enumerate() {
                let on = i == p.sel;
                let typed = p.other.first().cloned().unwrap_or_default();
                let text = if i == no && on { format!("{}{}", o, if typed.is_empty() { gray(": type here, or just Enter") } else { format!(": {typed}") }) } else { o.clone() };
                let text: String = if vlen(&text) > tw { fit(&text, tw) } else { text };
                out.push(format!("{}{} {}", if on { cyan("› ") } else { "  ".into() }, gray(&format!("{}.", i + 1)), if on { bold(&text) } else { text }));
                if i == no && on { cursor = Some((5 + o.chars().count() + 2 + typed.chars().count(), out.len() - 1)); }
            }
        }
        (out, cursor)
    }

    /// A key while Claude is waiting. Returns what to send back, once the user has decided.
    fn ask_key(&mut self, k: &Key) -> Option<Answer> {
        let a = self.asking()?.clone();
        let p = &mut self.pick;
        if a.is_question() {
            let qs = questions(&a);
            let n = qs.len();
            if p.chosen.len() < n { p.chosen.resize(n, vec![]); p.other.resize(n, String::new()); }
            let q = &qs[p.q.min(n - 1)];
            let count = q.options.len() + 1;
            let on_other = p.sel == q.options.len();
            match k.k {
                K::Esc => return Some(Answer::Dismiss),
                K::Up => p.sel = (p.sel + count - 1) % count,
                K::Down | K::Tab => p.sel = (p.sel + 1) % count,
                K::Left if !on_other || p.other[p.q].is_empty() => { if p.q > 0 { p.q -= 1; p.sel = 0; } }
                K::Right if !on_other || p.other[p.q].is_empty() => { if p.q + 1 < n { p.q += 1; p.sel = 0; } }
                K::Char(' ') if q.multi && !on_other => {
                    let c = &mut p.chosen[p.q];
                    if let Some(i) = c.iter().position(|&x| x == p.sel) { c.remove(i); } else { c.push(p.sel); }
                }
                K::Char(ch) if on_other && !k.ctrl && !k.alt => p.other[p.q].push(ch),
                K::Paste(ref s) if on_other => p.other[p.q].push_str(&s.replace(['\r', '\n'], " ")),
                K::Backspace if on_other => { p.other[p.q].pop(); }
                K::Enter => {
                    if !q.multi && !on_other { p.chosen[p.q] = vec![p.sel]; p.other[p.q].clear(); }
                    if !q.multi && on_other { p.chosen[p.q].clear(); }
                    let answered = |i: usize| !p.chosen[i].is_empty() || !p.other[i].trim().is_empty();
                    if !answered(p.q) { return None; }
                    // Next unanswered question, or send them all.
                    if let Some(next) = (0..n).find(|&i| !answered(i)) { p.q = next; p.sel = 0; return None; }
                    let mut answers = serde_json::Map::new();
                    for (i, q) in qs.iter().enumerate() {
                        let mut picked: Vec<String> = p.chosen[i].iter().filter_map(|&j| q.options.get(j).map(|o| o.0.clone())).collect();
                        if !p.other[i].trim().is_empty() { picked.push(p.other[i].trim().to_string()); }
                        answers.insert(q.text.clone(), serde_json::Value::String(picked.join(", ")));
                    }
                    return Some(Answer::Questions(answers));
                }
                _ => {}
            }
            None
        } else {
            let opts = approval_options(&a);
            let no = opts.len() - 1;
            if p.other.is_empty() { p.other.push(String::new()); }
            match k.k {
                K::Esc => return Some(Answer::No(String::new())),
                K::Up => p.sel = (p.sel + opts.len() - 1) % opts.len(),
                K::Down | K::Tab => p.sel = (p.sel + 1) % opts.len(),
                K::Char(c) if p.sel != no && c.is_ascii_digit() && !k.ctrl => {
                    let i = (c as usize).wrapping_sub('1' as usize);
                    if i < opts.len() { p.sel = i; if i != no { return Some(if i == 0 { Answer::Yes } else { Answer::Always }); } }
                }
                K::Char(c) if p.sel == no && !k.ctrl && !k.alt => p.other[0].push(c),
                K::Paste(ref s) if p.sel == no => p.other[0].push_str(&s.replace(['\r', '\n'], " ")),
                K::Backspace if p.sel == no => { p.other[0].pop(); }
                K::Enter => return Some(match p.sel {
                    0 => Answer::Yes,
                    i if i == no => Answer::No(p.other[0].trim().to_string()),
                    _ => Answer::Always,
                }),
                _ => {}
            }
            None
        }
    }

    /// Send the answer to Claude and move on to the next request.
    fn answer(&mut self, ans: Answer) {
        if self.asks.is_empty() { return; }
        let a = self.asks.remove(0);
        self.pick = Pick::default();
        let Some(run) = self.run.as_ref() else { return };
        match ans {
            Answer::Yes => run.allow(&a, a.input.clone(), false),
            Answer::Always => {
                run.allow(&a, a.input.clone(), true);
                self.say(format!("Allowed. Claude won't ask again for {}.", a.rules().join(", ")), false);
            }
            Answer::No(why) => {
                let msg = if why.is_empty() { "The user said no to this. Don't try it another way; ask what they want instead.".to_string() } else { format!("The user said no to this, and said: {why}") };
                run.deny(&a, &msg);
            }
            Answer::Questions(answers) => {
                let mut input = a.input.clone();
                let summary = answers.iter().map(|(q, v)| format!("{} → {}", q, v.as_str().unwrap_or(""))).collect::<Vec<_>>().join("  ·  ");
                input["answers"] = serde_json::Value::Object(answers);
                run.allow(&a, input, false);
                self.entries.push(Entry::Note(format!("you answered: {summary}")));
            }
            Answer::Dismiss => run.deny(&a, "The user dismissed the question without answering. Carry on with sensible defaults, or ask in plain text."),
        }
    }
}

enum Answer { Yes, Always, No(String), Questions(serde_json::Map<String, serde_json::Value>), Dismiss }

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
                Kind::Edit if raw.starts_with("- ") => diff_del(&l, tw),
                Kind::Edit if raw.starts_with("+ ") => diff_add(&l, tw),
                Kind::Edit if i > 0 && raw.starts_with("  ") => gray(&l),
                Kind::Shell => if i == 0 { format!("{} {}", gray("$"), bold(&l)) } else { format!("  {l}") },
                _ if i == 0 => bold(&l),
                _ => l,
            });
        }
    }
    if t.input.trim().is_empty() { push(gray("(no input)")); }
    let failed = matches!(t.state, ToolState::Failed(_) | ToolState::Denied);
    match &t.state {
        ToolState::Running if t.background && t.kind == Kind::Shell => push(gray(&format!("{spin} running in the background: click it, or F3, to watch its output"))),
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

/// The file a background shell writes to, from Claude's "Output is being written to: <path>".
fn output_file(result: &str) -> Option<String> {
    let rest = result.split("Output is being written to:").nth(1)?;
    // "…/tasks/b1.output. You will be notified when it completes." The path has
    // no spaces (Claude makes it from ids); the full stop after it ends the sentence.
    let path = rest.split_whitespace().next()?;
    let path = path.strip_suffix('.').filter(|_| !Path::new(path).exists()).unwrap_or(path);
    (!path.is_empty()).then(|| path.to_string())
}

/// The end of a shell's output file, as lines: escape codes removed, and a
/// line redrawn with carriage returns (a progress bar) shown as it ended.
fn shell_output(path: &str) -> Option<Vec<String>> {
    use std::io::{Read, Seek, SeekFrom};
    const TAIL: u64 = 256 * 1024;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    if len > TAIL { f.seek(SeekFrom::Start(len - TAIL)).ok()?; }
    let mut buf = vec![];
    f.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<String> = text.split('\n').map(|l| strip(l.trim_end_matches('\r').rsplit('\r').next().unwrap_or("")).replace('\t', "    ")).collect();
    if len > TAIL && !lines.is_empty() { lines.remove(0); }
    while lines.last().is_some_and(|l| l.is_empty()) { lines.pop(); }
    Some(lines)
}

/// The selection from `a` to `b` (either order), as (column, row) pairs, in reading order.
fn ordered(a: (usize, usize), b: (usize, usize)) -> ((usize, usize), (usize, usize)) {
    if (a.1, a.0) <= (b.1, b.0) { (a, b) } else { (b, a) }
}

/// The columns of row `r` a selection covers, like a terminal's: from the
/// start column on its first row, to the end column on its last, whole rows between.
fn span(r: usize, s: (usize, usize), e: (usize, usize)) -> (usize, usize) {
    (if r == s.1 { s.0 } else { 0 }, if r == e.1 { e.0 } else { usize::MAX })
}

/// How a screen row is copied: `skip` leaves it out (a code block's "┌ sql"
/// and "└"), `cut` drops that many columns on the left (the reply indent, a
/// code block's "│ " gutter, the "› " before your message), `join` glues it
/// to the row above with no line break (a code line wrapped onto more rows),
/// and `width`, when not 0, ends it there (the transcript, beside a panel).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct CopyAs { skip: bool, cut: usize, join: bool, width: usize }

/// A message you sent, on a shaded band `w` columns wide. Colors inside that
/// end with a full reset (or a background reset, as a chip does) get the band back.
fn band(s: &str, w: usize) -> String {
    const BG: &str = "\x1b[48;5;237m";
    let pad = w.saturating_sub(vlen(s));
    let mut out = String::from(BG);
    let mut rest = s;
    while let Some(i) = rest.find("\x1b[") {
        let Some(j) = rest[i + 2..].find('m') else { break };
        let params = &rest[i + 2..i + 2 + j];
        out.push_str(&rest[..i + 3 + j]);
        // "\x1b[m", "\x1b[0m" and anything with 49 ("\x1b[39;49m") drop the background.
        if params.is_empty() || params.split(';').any(|p| p == "0" || p == "49") { out.push_str(BG); }
        rest = &rest[i + 3 + j..];
    }
    out.push_str(rest);
    format!("{out}{}\x1b[49m", " ".repeat(pad))
}

/// The text a selection covers on screen, each row copied as `copy` says
/// (rows past its end as shown), trailing spaces dropped from each line.
fn selected_text(rows: &[String], copy: &[CopyAs], a: (usize, usize), b: (usize, usize)) -> String {
    let (s, e) = ordered(a, b);
    // Started in the panel beside the transcript: copied as shown.
    let in_panel = copy.get(s.1).is_some_and(|c| c.width > 0 && s.0 >= c.width);
    let mut parts: Vec<(String, bool)> = vec![];
    for r in s.1..=e.1.min(rows.len().saturating_sub(1)) {
        let how = if in_panel { CopyAs::default() } else { copy.get(r).copied().unwrap_or_default() };
        if how.skip { continue; }
        let (from, to) = span(r, s, e);
        let from = from.max(how.cut);
        let to = if how.width > 0 { to.min(how.width - 1) } else { to };
        let mut col = 0;
        let mut line = String::new();
        for ch in strip(&rows[r]).chars() {
            if col >= from && col <= to { line.push(ch); }
            col += cw(ch);
        }
        parts.push((line, how.join && !parts.is_empty()));
    }
    let mut out = String::new();
    for i in 0..parts.len() {
        let (line, join) = &parts[i];
        if i > 0 && !join { out.push('\n'); }
        // A row continued below keeps its trailing spaces: they are part of the line.
        let continued = parts.get(i + 1).is_some_and(|p| p.1);
        out.push_str(if continued { line } else { line.trim_end() });
    }
    out
}

/// Show the selection in reverse video. Selected rows lose their colors while
/// highlighted, which keeps the columns exact.
pub(super) fn highlight(rows: &mut [String], a: (usize, usize), b: (usize, usize)) {
    let (s, e) = ordered(a, b);
    for r in s.1..=e.1.min(rows.len().saturating_sub(1)) {
        let (from, to) = span(r, s, e);
        let mut col = 0;
        let (mut line, mut inv_on) = (String::new(), false);
        for ch in strip(&rows[r]).chars() {
            let on = col >= from && col <= to;
            if on != inv_on { line.push_str(if on { "\x1b[7m" } else { "\x1b[27m" }); inv_on = on; }
            line.push(ch);
            col += cw(ch);
        }
        if inv_on { line.push_str("\x1b[27m"); }
        rows[r] = line;
    }
}

/// "command", "commands", "search", "searches" …
fn kind_noun(k: Kind, n: usize) -> String {
    let one = match k {
        Kind::Read => "read", Kind::Edit => "edit", Kind::Shell => "command", Kind::Search => "search",
        Kind::Web => "web call", Kind::Agent => "subagent", Kind::Skill => "skill", Kind::Todo => "todo update",
        Kind::Ask => "question", Kind::Other => "other",
    };
    match (n, k) { (1, _) => one.into(), (_, Kind::Search) => "searches".into(), _ => format!("{one}s") }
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
            "mcp" => { self.open_mcp()?; }
            "threads" => {
                if c.running() { c.say("Still working. Esc stops it first.", true); return Ok(false); }
                let of = match c.rec.as_ref() {
                    Some(r) if r.stack.is_some() => more::Threads::Stack(r.stack.clone().unwrap_or_default(), c.place.clone()),
                    Some(r) if r.project.is_some() => more::Threads::Project(r.project.clone().unwrap_or_default(), c.place.clone()),
                    _ => more::Threads::Folder(c.dir.clone()),
                };
                match self.pick_thread(of, true)? {
                    None => {}
                    Some(more::ThreadPick::New) => { c.clear(); c.say("New thread. The one before is in /threads.", false); }
                    Some(more::ThreadPick::Open(rec)) => {
                        let Some(agent) = self.db.agents.iter().find(|a| a.id == rec.agent).cloned() else { c.say(format!("The agent \"{}\" isn't set up anymore.", rec.agent), true); return Ok(false) };
                        if !is_dir(&rec.dir) { c.say(format!("That thread's folder doesn't exist anymore: {}", rec.dir), true); return Ok(false); }
                        c.save_thread();
                        *c = self.resumed(agent, rec);
                    }
                }
            }
            "clear" => {
                if c.running() { c.say("Still working. Esc stops it first.", true); return Ok(false); }
                c.clear();
                c.say("Cleared. The old conversation is still in promptpad --resume.", false);
            }
            "access" => {
                c.access = match args.to_lowercase().as_str() {
                    "" => c.access.next(),
                    a if a.starts_with("ask") || a.starts_with("read") => Access::Ask,
                    a if a.starts_with("full") => Access::Full,
                    a if a.starts_with("edit") => Access::Edits,
                    other => { c.say(format!("\"{other}\" isn't an access level. Try /access ask, /access edits or /access full."), true); return Ok(false); }
                };
                self.cfg.access = c.access.as_str().into();
                store::save_config(&self.cfg);
                c.say(format!("Access: {} ({}).{}", c.access.label(), c.access.blurb(), ask_note(&c.agent, c.access)), c.access == Access::Full);
            }
            "tasks" => {
                if args.trim().is_empty() {
                    if !c.tk.open { c.tk.toggle(); } else { c.tk.focus = true; }
                } else {
                    let n = c.tk.add(args);
                    if !c.tk.open { c.tk.toggle(); }
                    let (d, t) = c.tk.count();
                    c.say(format!("Added {n} task{} ({d}/{t} done). Click one to work on it.", if n == 1 { "" } else { "s" }), false);
                }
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
                let mut lines = vec!["promptpad commands: /clear clears the screen and starts a fresh conversation, /threads switches to another thread, /tasks shows this project's tasks (/tasks [ ] text adds one), /subagents picks a subagent, /access read|edits|full, /exit goes back.".to_string()];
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

    fn new_chat(&self, agent: Agent, dir: String, place: String, rec: store::ChatRecord) -> Chat {
        let tk = TaskPane::new(crate::tasks::key(rec.project.as_deref(), &dir));
        Chat {
            tk,
            access: Access::parse(&self.cfg.access),
            agent, dir, place,
            session: None, run: None, eof: false, got_done: false, thinking: false, blocked: false,
            turn_start: Instant::now(), entries: vec![], stderr: vec![], ed: Editor::new(""),
            scroll_up: 0, sent: 0, status: None, menu: slash::Menu::default(), sel: None, open_groups: HashSet::new(), hits: vec![], queue: vec![], opening: None, view: None, view_up: 0, drag: None, dragging: false, screen: vec![], copy: vec![], follow: false, panel: true, asks: vec![], pick: Pick::default(),
            rec: Some(rec),
            usage: crate::usage::load(), usage_bar: self.cfg.usage_bar,
        }
    }

    /// Run `agent` inside pp with `first` as the opening message. `title` is
    /// what promptpad --resume lists it as: the prompt as the user wrote it.
    pub(super) fn chat(&mut self, agent: Agent, first: String, title: &str, dir: String, place: String, proj: Option<String>, stk: Option<String>) -> io::Result<()> {
        let now = store::now_ms();
        let rec = store::ChatRecord {
            agent: agent.id.clone(), session: String::new(), dir: dir.clone(), place: place.clone(), project: proj.clone(), stack: stk.clone(),
            title: store::chat_title(title), created: now, updated: now, messages: 0, thread: String::new(),
        };
        let mut c = self.new_chat(agent, dir, place, rec);
        c.send(first);
        self.run_chat(c, proj, stk)
    }

    /// Reopen a chat from promptpad --resume: the earlier conversation shows in
    /// the transcript and nothing is sent until the user writes a message.
    pub(super) fn resume_chat(&mut self, agent: Agent, rec: store::ChatRecord) -> io::Result<()> {
        let (proj, stk) = (rec.project.clone(), rec.stack.clone());
        let c = self.resumed(agent, rec);
        self.run_chat(c, proj, stk)
    }

    /// A saved thread, ready to carry on.
    fn resumed(&self, agent: Agent, rec: store::ChatRecord) -> Chat {
        let place = if rec.place.is_empty() { short_path(&rec.dir, 40) } else { rec.place.clone() };
        let mut c = self.new_chat(agent, rec.dir.clone(), place, rec.clone());
        c.session = Some(rec.session.clone()).filter(|s| !s.is_empty());
        let saved = match session::flavor(&c.agent) {
            session::Flavor::Claude => session::find_claude_transcript(&slash::claude_home(&c.agent), &rec.session).and_then(|p| std::fs::read_to_string(p).ok()),
            _ => None,
        };
        match saved {
            Some(s) => c.replay_claude(&s),
            None if c.load_thread(&rec.thread) => {
                if c.session.is_none() { c.entries.push(Entry::Note(format!("{} doesn't remember this conversation, so your next message starts it afresh. The earlier messages above are promptpad's copy.", c.agent.label))); }
            }
            None => c.entries.push(Entry::Note(format!("The earlier messages of this conversation can't be shown here, but {} remembers them.", c.agent.label))),
        }
        let when = store::ago(rec.updated);
        c.tk.scanned = c.entries.len() + 1;
        c.entries.push(Entry::Note(format!("── reopened \"{}\" (last message {when}). Write below and Ctrl+S carries on the conversation ──", rec.title)));
        c
    }

    fn run_chat(&mut self, mut c: Chat, proj: Option<String>, stk: Option<String>) -> io::Result<()> {
        term::mouse(true);
        'chat: loop {
            c.pump();
            let mut sc = c.render();
            c.screen = sc.rows.clone();
            if let Some((a, b)) = c.drag { highlight(&mut sc.rows, a, b); }
            draw(&sc)?;
            let wait = if c.running() { Duration::from_millis(80) } else { TICK };
            for k in input::read_keys(wait)? {
                let page = term::size().1.saturating_sub(10).max(3);
                // Scrolling through the conversation works everywhere in the chat.
                let empty = c.ed.is_empty() && c.ed.lines.len() == 1;
                let scroll = match k.k {
                    K::WheelUp => Some(3isize),
                    K::WheelDown => Some(-3),
                    K::Up if empty && !c.tk.focus && !k.ctrl && !k.alt && c.sel.is_none() && c.asking().is_none() && !c.menu_open() => Some(1),
                    K::Down if empty && !c.tk.focus && !k.ctrl && !k.alt && c.sel.is_none() && c.asking().is_none() && !c.menu_open() => Some(-1),
                    K::Home if (k.ctrl || empty) && c.asking().is_none() && !c.tk.focus => Some(isize::MAX),
                    K::End if (k.ctrl || empty) && c.asking().is_none() && !c.tk.focus => Some(isize::MIN),
                    _ => None,
                };
                if let Some(n) = scroll {
                    c.scroll_up = match n {
                        isize::MAX => usize::MAX / 2,
                        isize::MIN => 0,
                        n if n > 0 => c.scroll_up.saturating_add(n as usize),
                        n => c.scroll_up.saturating_sub(n.unsigned_abs()),
                    };
                    continue;
                }
                // Watching a shell: its keys come first.
                if c.view.is_some() && !k.is_ctrl('q') {
                    if !matches!(k.k, K::Click(..) | K::Drag(..) | K::Release(..)) { c.view_key(&k); }
                    continue;
                }
                // The mouse: drag to select text (copied when let go), click a tool call or group to open or close it.
                match k.k {
                    K::Click(x, y) => { c.drag = Some(((x as usize, y as usize), (x as usize, y as usize))); c.dragging = true; continue; }
                    K::Drag(x, y) => { if let (Some(d), true) = (c.drag.as_mut(), c.dragging) { d.1 = (x as usize, y as usize); } continue; }
                    K::Release(x, y) => {
                        c.dragging = false;
                        match c.drag {
                            Some((a, _)) if a != (x as usize, y as usize) => {
                                let b = (x as usize, y as usize);
                                c.drag = Some((a, b));
                                let text = selected_text(&c.screen, &c.copy, a, b);
                                if text.trim().is_empty() { c.drag = None; }
                                else {
                                    let n = text.chars().count();
                                    let how = if crate::clip::copy(&text) { "" } else { " (through the terminal; install wl-copy or xclip if it doesn't paste)" };
                                    c.say(format!("Copied {n} character{}{how}.", if n == 1 { "" } else { "s" }), false);
                                }
                            }
                            _ => { c.drag = None; c.click_at(x as usize, y as usize); }
                        }
                        continue;
                    }
                    // Anything else drops the highlight: the text under it may move.
                    _ => if !c.dragging { c.drag = None; },
                }
                // Claude is waiting: keys answer it (scrolling and quitting still work).
                if c.asking().is_some() {
                    match k.k {
                        K::PageUp => c.scroll_up += page,
                        K::PageDown => c.scroll_up = c.scroll_up.saturating_sub(page),
                        K::Char('q') if k.ctrl => { c.stop(); break 'chat; }
                        _ => if let Some(ans) = c.ask_key(&k) { c.answer(ans); },
                    }
                    continue;
                }
                // The tasks panel has the keys while it's focused (Tab or a click elsewhere gives them back).
                if c.tk.focus && !k.is_ctrl('q') {
                    let act = c.tk.key(&k);
                    c.task_act(act);
                    continue;
                }
                // Choosing tool calls: Ctrl+↑/↓ move, Enter or →/← open and close, Esc stops choosing.
                match (&k.k, k.ctrl && !k.alt) {
                    (K::Up, true) => { c.step_tool(-1); continue; }
                    (K::Down, true) => { c.step_tool(1); continue; }
                    _ => {}
                }
                if c.sel.is_some() {
                    match k.k {
                        K::Enter if !k.ctrl && !k.alt => {
                            let shell = match c.sel { Some(Target::Tool(i)) => match c.entries.get(i) { Some(Entry::Tool(t)) if t.kind == Kind::Shell && t.background => Some(t.id.clone()), _ => None }, _ => None };
                            match shell { Some(id) => { c.watch(Some(id)); } None => c.toggle(None) }
                            continue;
                        }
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
                // Enter runs a promptpad command typed out on its own, like /threads or
                // /tasks [ ] text: it never goes to the agent.
                if k.k == K::Enter && !k.ctrl && !k.alt && !c.tk.focus && c.asking().is_none() {
                    let text = c.ed.text();
                    if !text.trim().contains('\n') {
                        if let Some((name, args)) = slash::own(slash::CHAT, &text) {
                            c.ed.set_text("");
                            if self.chat_command(&mut c, &name, &args)? { break 'chat; }
                            continue;
                        }
                    }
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
                        if c.running() && c.ed.is_empty() {
                            c.say("Still working. Write a message and Ctrl+S queues it for when Claude is done.", true);
                        } else if c.ed.is_empty() {
                            if c.blocked { c.send(RETRY.into()); } else { c.say("Write a message first.", true); }
                        } else {
                            let text = c.ed.text();
                            if let Some((name, args)) = slash::own(slash::CHAT, &text) {
                                c.ed.set_text("");
                                if self.chat_command(&mut c, &name, &args)? { break 'chat; }
                                continue;
                            }
                            let (a, d) = (c.agent.clone(), c.dir.clone());
                            self.record(&text, &a, None, "inside", &d, proj.as_deref(), stk.as_deref());
                            let to_send = slash::prepare(&a, Path::new(&d), &text).unwrap_or_else(|| text.clone());
                            c.ed.set_text("");
                            if c.running() { c.enqueue(text, to_send); } else { c.send(to_send); }
                        }
                    }
                    K::BackTab if !c.tk.focus => {
                        c.access = c.access.next();
                        self.cfg.access = c.access.as_str().into();
                        store::save_config(&self.cfg);
                        let when = if c.running() { "from your next message" } else { "for your next message" };
                        c.say(format!("Access: {} ({}), {when}.{}", c.access.label(), c.access.blurb(), ask_note(&c.agent, c.access)), c.access == Access::Full);
                    }
                    K::Char('o') if k.ctrl => {
                        c.access = c.access.next();
                        self.cfg.access = c.access.as_str().into();
                        store::save_config(&self.cfg);
                        let when = if c.running() { "from your next message" } else { "for your next message" };
                        c.say(format!("Access: {} ({}), {when}.{}", c.access.label(), c.access.blurb(), ask_note(&c.agent, c.access)), c.access == Access::Full);
                    }
                    K::Char('t') if k.ctrl && !c.running() => {
                        let Some(id) = c.session.clone() else { c.say("There's no conversation to open yet.", true); continue };
                        let Some(args) = session::takeover_args(&c.agent, &id) else { continue };
                        let note = format!("promptpad → continuing this conversation in {}. Exit it to come back.", c.agent.label);
                        let (a, d) = (c.agent.clone(), c.dir.clone());
                        if self.external(&note, false, || agents::spawn_inherit(&a, args, Path::new(&d)).map(|_| ()))? {
                            c.entries.push(Entry::Note(format!("Continued in {}. Messages here pick up from there.", c.agent.label)));
                        }
                        term::mouse(true);
                    }
                    K::F(4) => c.tk.toggle(),
                    K::F(3) => { if !c.watch(None) { c.say("No background shells in this chat.", false); } }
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
        term::mouse(false);
        c.save_thread();
        let turns = c.sent;
        let again = if c.rec.as_ref().is_some_and(|r| !r.thread.is_empty()) { " /resume reopens this chat, and it's in its project's or stack's threads (Ctrl+P, h)." } else { " Ctrl+R shows history." };
        self.set_status(format!("Back from {} ({turns} message{}).{again}", c.agent.label, if turns == 1 { "" } else { "s" }), false);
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
            state, parent: None, now: String::new(), open, background: false, started: Instant::now(), took: None, out_file: None,
        }
    }

    fn chat() -> Chat {
        Chat {
            agent: crate::agents::create("claude", "claude", crate::agents::NewAgent::default()),
            dir: ".".into(), place: String::new(), access: Access::Edits, session: None, run: None,
            eof: false, got_done: false, thinking: false, blocked: false, turn_start: Instant::now(),
            entries: vec![], stderr: vec![], ed: Editor::new(""), scroll_up: 0, sent: 0, status: None,
            menu: slash::Menu::default(), sel: None, open_groups: HashSet::new(), hits: vec![], queue: vec![], opening: None, view: None, view_up: 0, drag: None, dragging: false, screen: vec![], copy: vec![], follow: false, panel: true, asks: vec![], pick: Pick::default(), rec: None, tk: TaskPane::default(), usage: None, usage_bar: false,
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

    #[test]
    fn file_changes_show_open_and_alone() {
        let mut c = chat();
        let tool = |id: &str, kind| Ev::Tool { id: id.into(), label: id.into(), kind, input: "f\n- a\n+ b".into(), parent: None };
        c.apply(tool("grep", Kind::Search));
        c.apply(tool("edit", Kind::Edit));
        c.apply(tool("bash", Kind::Shell));
        c.apply(tool("git", Kind::Shell));
        let open = |id: &str| c.entries.iter().any(|e| matches!(e, Entry::Tool(t) if t.id == id && t.open));
        assert!(open("edit") && !open("grep") && !open("bash"), "only the file change starts open");
        assert_eq!(c.groups(), [(2, 4)], "the edit splits the run; only bash and git group");
        let mut c2 = chat();
        c2.apply(Ev::Tool { id: "w".into(), label: "Write big.rs".into(), kind: Kind::Edit, input: (0..100).map(|i| format!("+ line {i}")).collect::<Vec<_>>().join("\n"), parent: None });
        let Some(Entry::Tool(big)) = c2.entries.first() else { panic!() };
        let rows: Vec<String> = tool_lines(big, false, 80, ' ').iter().map(|l| strip(l)).collect();
        assert!(rows.iter().any(|l| l.contains("+ line 99")) && rows.iter().filter(|l| l.contains("+ line")).count() == 100, "every added line shows");
    }

    #[test]
    fn threads_round_trip() {
        let mut c = chat();
        c.entries.push(Entry::You("fix the login".into()));
        c.apply(Ev::Tool { id: "t1".into(), label: "Edit auth.rs".into(), kind: Kind::Edit, input: "auth.rs\n- a\n+ b".into(), parent: None });
        c.apply(Ev::ToolDone { id: "t1".into(), ok: true, note: String::new(), output: "ok".into() });
        c.apply(Ev::Text("Fixed it.".into()));
        c.close_live();
        let saved = thread_lines(&c.entries);
        let back = thread_entries(&saved);
        assert_eq!(thread_lines(&back), saved, "what is read back saves the same");
        assert!(matches!(&back[0], Entry::You(t) if t == "fix the login"));
        assert!(back.iter().any(|e| matches!(e, Entry::Tool(t) if t.kind == Kind::Edit && t.label == "Edit auth.rs" && matches!(t.state, ToolState::Ok(_)))));
        assert!(back.iter().any(|e| matches!(e, Entry::Reply { text, live: false } if text == "Fixed it.")));
    }

    #[test]
    fn background_shell_shows_until_it_ends() {
        let mut c = chat();
        c.apply(Ev::Tool { id: "sh".into(), label: "npm run dev".into(), kind: Kind::Shell, input: String::new(), parent: None });
        for e in session::parse_claude(r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"sh","type":"tool_result","content":"Command running in background with ID: b1. Output is being written to: x.output"}]}}"#) { c.apply(e); }
        assert_eq!(state_of(&c, "sh"), "running: working in the background", "its call returned, but the shell still runs");
        let header = strip(&c.render().rows[0]);
        assert!(header.contains("1 shell running"), "{header}");
        c.apply(Ev::TaskDone { id: "sh".into(), ok: false, note: "failed".into(), output: "exit 1".into() });
        assert_eq!(state_of(&c, "sh"), "failed: failed");
        assert!(!strip(&c.render().rows[0]).contains("shell running"));
        assert_eq!(waiting_on(1, 0), "1 shell");
        assert_eq!(waiting_on(0, 2), "2 subagents");
        assert_eq!(waiting_on(2, 1), "2 shells and 1 subagent");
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

    /// PP_SAVED=~/.claude/projects/<folder>/<id>.jsonl cargo test saved_replay -- --ignored --nocapture
    #[test]
    #[ignore]
    fn saved_replay() {
        let Ok(f) = std::env::var("PP_SAVED") else { return };
        let mut c = chat();
        c.replay_claude(&std::fs::read_to_string(f).unwrap());
        for e in &c.entries {
            let line = match e {
                Entry::You(t) => format!("YOU   {}", t.lines().next().unwrap_or("")),
                Entry::Reply { text, .. } => format!("REPLY {}", text.lines().next().unwrap_or("")),
                Entry::Tool(t) => format!("TOOL  {} -> {}", t.label, state_of(&c, &t.id)),
                Entry::Note(n) => format!("NOTE  {n}"),
                Entry::Error(e) => format!("ERROR {e}"),
            };
            println!("{}", line.chars().take(140).collect::<String>());
        }
    }

    #[test]
    fn reopened_conversation_shows_earlier_messages() {
        let mut c = chat();
        c.replay_claude(session::SAVED_SAMPLE);
        let shown: Vec<String> = c.entries.iter().map(|e| match e {
            Entry::You(t) => format!("you: {t}"),
            Entry::Reply { text, live } => format!("reply{}: {text}", if *live { " (live)" } else { "" }),
            Entry::Tool(t) => format!("tool {} -> {}", t.label, state_of(&c, &t.id)),
            Entry::Note(n) => format!("note: {n}"),
            Entry::Error(e) => format!("error: {e}"),
        }).collect();
        assert_eq!(shown, [
            "you: Fix the login bug\nin auth.rs",
            "reply: Looking at auth.rs first.",
            "tool $ cargo test -> ok: test result: ok",
            "reply: Fixed it.",
            "you: /review auth.rs",
            "you: now check the docs",
            "tool Subagent Explore: Read the docs -> ok: done",
        ], "{shown:#?}");
        assert!(!c.running() && !c.thinking);

        // A call that never got its result is shown stopped, not running.
        let mut c = chat();
        c.replay_claude(r#"{"type":"assistant","isSidechain":false,"message":{"role":"assistant","content":[{"type":"tool_use","id":"t9","name":"Bash","input":{"command":"sleep 100"}}]}}"#);
        assert_eq!(state_of(&c, "t9"), "stopped");

        // A long conversation shows only its last prompts.
        let mut c = chat();
        let many: String = (0..MAX_REPLAYED + 5).map(|i| format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"prompt {i}\"}}}}\n")).collect();
        c.replay_claude(&many);
        let you = c.entries.iter().filter(|e| matches!(e, Entry::You(_))).count();
        assert_eq!(you, MAX_REPLAYED);
        assert!(matches!(&c.entries[0], Entry::Note(n) if n.contains("not shown")));
        assert!(matches!(&c.entries[1], Entry::You(t) if t == "prompt 5"));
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

    fn key(k: K) -> Key { Key::new(k) }

    fn ask(tool: &str, input: serde_json::Value, suggestions: serde_json::Value) -> session::Ask {
        session::Ask { request_id: "r".into(), tool: tool.into(), input, desc: String::new(), suggestions, tool_use_id: "t".into() }
    }

    #[test]
    fn answering_questions() {
        let mut c = chat();
        let input = serde_json::json!({ "questions": [
            { "question": "Which color?", "header": "Color", "multiSelect": false, "options": [{ "label": "Red", "description": "" }, { "label": "Blue", "description": "" }] },
            { "question": "Which sizes?", "header": "Size", "multiSelect": true, "options": [{ "label": "S", "description": "" }, { "label": "M", "description": "" }, { "label": "L", "description": "" }] }
        ]});
        c.asks.push(ask("AskUserQuestion", input, serde_json::Value::Null));
        assert!(c.ask_key(&key(K::Down)).is_none());
        assert!(c.ask_key(&key(K::Enter)).is_none(), "Blue chosen; on to the next question");
        assert_eq!(c.pick.q, 1);
        assert!(c.ask_key(&key(K::Enter)).is_none(), "nothing ticked yet");
        c.ask_key(&key(K::Char(' ')));
        c.ask_key(&key(K::Down)); c.ask_key(&key(K::Down));
        c.ask_key(&key(K::Char(' ')));
        c.ask_key(&key(K::Down));
        for ch in "XL".chars() { c.ask_key(&key(K::Char(ch))); }
        let Some(Answer::Questions(a)) = c.ask_key(&key(K::Enter)) else { panic!("answers sent") };
        assert_eq!(a["Which color?"], "Blue");
        assert_eq!(a["Which sizes?"], "S, L, XL");
        let rows: Vec<String> = c.ask_rows(80).0.iter().map(|l| strip(l)).collect();
        assert!(rows[0].contains("Claude asks") && rows[0].contains("✓ Color"), "{rows:?}");
    }

    #[test]
    fn approving_tool_calls() {
        let mut c = chat();
        let rules = serde_json::json!([{ "type": "addRules", "rules": [{ "toolName": "Bash", "ruleContent": "npm test *" }], "behavior": "allow" }]);
        c.asks.push(ask("Bash", serde_json::json!({ "command": "npm test" }), rules.clone()));
        let rows: Vec<String> = c.ask_rows(90).0.iter().map(|l| strip(l)).collect();
        assert!(rows[0].contains("Claude wants to run a command"), "{rows:?}");
        assert!(rows.iter().any(|l| l.contains(" test")));
        assert!(rows.iter().any(|l| l.contains("2. Yes, and don't ask again for Bash(npm test *)")));
        assert!(matches!(c.ask_key(&key(K::Char('2'))), Some(Answer::Always)));
        c.pick = Pick::default();
        assert!(matches!(c.ask_key(&key(K::Enter)), Some(Answer::Yes)));
        c.ask_key(&key(K::Up));
        for ch in "use yarn".chars() { c.ask_key(&key(K::Char(ch))); }
        assert!(matches!(c.ask_key(&key(K::Enter)), Some(Answer::No(w)) if w == "use yarn"));
        assert!(matches!(c.ask_key(&key(K::Esc)), Some(Answer::No(w)) if w.is_empty()));
        let mut d = chat();
        d.asks.push(ask("Bash", serde_json::json!({ "command": "ls" }), serde_json::Value::Null));
        assert_eq!(approval_options(&d.asks[0]).len(), 2, "no rule offered: just yes and no");
    }

    #[test]
    fn sent_messages_show_used_skills() {
        let mut c = chat();
        c.menu.load("k".into(), || vec![slash::Cmd { name: "dataviz".into(), desc: String::new(), src: slash::Src::Skill("Claude Code".into()) }]);
        c.entries.push(Entry::You("Chart last week's sales with /dataviz please".into()));
        let lines: Vec<String> = c.transcript(80).0.iter().map(|l| strip(l)).collect();
        if std::env::var("PP_SHOW").is_ok() { for l in &lines { println!("|{l}"); } }
        assert!(lines[0].contains("/dataviz please"));
        assert!(lines[1].contains("── skill ─╮") && lines[2].contains("│ used: /dataviz") && lines[3].contains("╰"), "{lines:?}");
        assert!(c.transcript(80).0[0].contains("\x1b[36;48;5;236m/dataviz"), "the /name stands out");
        crate::style::set_commands(vec![]);
    }

    #[test]
    fn wheel_events() {
        use crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
        let m = |kind| Event::Mouse(MouseEvent { kind, column: 0, row: 0, modifiers: KeyModifiers::NONE });
        assert_eq!(crate::input::map_for_test(m(MouseEventKind::ScrollUp)).map(|k| k.k), Some(K::WheelUp));
        assert_eq!(crate::input::map_for_test(m(MouseEventKind::ScrollDown)).map(|k| k.k), Some(K::WheelDown));
    }

    #[test]
    fn clear_empties_the_screen() {
        let mut c = chat();
        c.session = Some("s1".into());
        c.entries.push(Entry::You("old prompt".into()));
        c.apply(Ev::Text("old reply".into()));
        c.apply(Ev::Tool { id: "t".into(), label: "Read a.rs".into(), kind: Kind::Read, input: String::new(), parent: None });
        c.sel = Some(Target::Tool(2));
        c.scroll_up = 5;
        c.clear();
        assert_eq!(c.session, None, "the next message starts a new conversation");
        assert_eq!((c.entries.len(), c.sel, c.scroll_up), (1, None, 0));
        assert!(matches!(&c.entries[0], Entry::Note(n) if n.starts_with("Fresh conversation")));
        let text = c.transcript(80).0.join("\n");
        assert!(!text.contains("old prompt") && !text.contains("old reply") && !text.contains("Read a.rs"));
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
        assert!(lines.iter().any(|l| l.trim_end().ends_with("- let x = 1;")) && lines.iter().any(|l| l.trim_end().ends_with("+ let x = 2;")));
        let raw = tool_lines(&tool(true, ToolState::Ok("30 lines".into())), true, 80, '⠋');
        assert!(raw.iter().any(|l| l.contains("48;5;52m- let x = 1;")) && raw.iter().any(|l| l.contains("48;5;22m+ let x = 2;")), "removed lines on red, added on green");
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
    fn run_tools(c: &mut Chat, tools: &[(&str, &str, Kind)]) {
        for (id, label, kind) in tools {
            c.apply(Ev::Tool { id: (*id).into(), label: (*label).into(), kind: *kind, input: String::new(), parent: None });
            c.apply(Ev::ToolDone { id: (*id).into(), ok: true, note: String::new(), output: "x".into() });
        }
    }

    #[test]
    fn tool_runs_are_grouped() {
        let mut c = chat();
        c.entries.push(Entry::You("go".into()));
        run_tools(&mut c, &[("b1", "npm test", Kind::Shell), ("r1", "Read a.rs", Kind::Read), ("b2", "npm run lint", Kind::Shell)]);
        let lines: Vec<String> = c.transcript(80).0.iter().map(|l| strip(l)).collect();
        let tool_rows: Vec<&String> = lines.iter().filter(|l| l.contains("tool calls") || l.contains("npm") || l.contains("Read a.rs")).collect();
        assert_eq!(tool_rows.len(), 1, "closed, the run is one line: {lines:?}");
        assert!(tool_rows[0].contains("▸ 3 tool calls") && tool_rows[0].contains("❯ 2 commands · ≡ 1 read") && tool_rows[0].trim_end().ends_with("✓"), "{}", tool_rows[0]);

        c.sel = Some(Target::Group(1));
        c.toggle(None);
        let lines: Vec<String> = c.transcript(80).0.iter().map(|l| strip(l)).collect();
        assert!(lines.iter().any(|l| l.contains("▾ 3 tool calls")), "{lines:?}");
        assert!(lines.iter().any(|l| l.starts_with("  ├") && l.contains("npm test")));
        assert!(lines.iter().any(|l| l.starts_with("  └") && l.contains("npm run lint")), "{lines:?}");
        assert!(lines.iter().all(|l| vlen(l) <= 80));
    }

    #[test]
    fn closed_group_shows_the_running_call() {
        let mut c = chat();
        run_tools(&mut c, &[("r1", "Read a.rs", Kind::Read)]);
        c.apply(Ev::Tool { id: "b1".into(), label: "cargo build".into(), kind: Kind::Shell, input: String::new(), parent: None });
        let lines: Vec<String> = c.transcript(80).0.iter().map(|l| strip(l)).collect();
        assert!(lines[0].contains("2 tool calls") && lines[0].contains("1 running"), "{lines:?}");
        assert!(lines[1].starts_with("  └") && lines[1].contains("cargo build"), "{lines:?}");
    }

    #[test]
    fn skills_stay_visible_outside_groups() {
        let mut c = chat();
        run_tools(&mut c, &[("r1", "Read a.rs", Kind::Read), ("s1", "Skill dataviz", Kind::Skill), ("r2", "Read b.rs", Kind::Read)]);
        assert!(c.groups().is_empty(), "a skill splits the run, leaving single calls");
        let text = strip(&c.transcript(80).0.join("\n"));
        assert!(text.contains("★ Skill dataviz"), "{text}");
    }

    #[test]
    fn clicking_opens_and_closes() {
        let mut c = chat();
        run_tools(&mut c, &[("b1", "npm test", Kind::Shell), ("b2", "npm run lint", Kind::Shell)]);
        let rows = c.render().rows;
        let (row, t) = c.hits[0];
        assert_eq!(t, Target::Group(0));
        assert!(strip(&rows[row]).contains("2 tool calls"), "the hit is where the group is drawn");
        assert!(c.click(row));
        assert!(c.group_open(0));
        c.render();
        let (row, t) = *c.hits.iter().find(|h| h.1 == Target::Tool(1)).expect("its calls can be clicked");
        assert!(c.click(row));
        assert!(matches!(&c.entries[1], Entry::Tool(t) if t.open), "{t:?}");
        assert!(!c.click(0), "the header row opens nothing");
    }

    #[test]
    fn stepping_goes_through_groups_then_their_calls() {
        let mut c = chat();
        run_tools(&mut c, &[("b1", "npm test", Kind::Shell), ("b2", "npm run lint", Kind::Shell)]);
        c.step_tool(-1);
        assert_eq!(c.sel, Some(Target::Group(0)), "a closed group is one stop");
        c.toggle(Some(true));
        c.step_tool(1);
        assert_eq!(c.sel, Some(Target::Tool(0)));
        c.step_tool(1);
        assert_eq!(c.sel, Some(Target::Tool(1)));
        c.step_tool(1);
        assert_eq!(c.sel, None);
    }

    #[test]
    fn queued_messages_go_together() {
        let mut c = chat();
        assert_eq!(c.take_queued(), None);
        c.enqueue("fix the test".into(), "fix the test".into());
        c.enqueue("/dataviz chart it".into(), "<expanded skill> chart it".into());
        let text = strip(&c.transcript(80).0.join("\n"));
        assert!(text.contains("› fix the test  · queued") && text.contains("› /dataviz chart it  · queued"), "no run to take them yet: {text}");
        assert_eq!(c.take_queued().as_deref(), Some("fix the test\n\n<expanded skill> chart it"), "sent as expanded, in order");
        assert!(c.queue.is_empty());
    }

    #[test]
    fn a_read_message_joins_the_conversation() {
        let mut c = chat();
        c.got_done = true;
        c.queue.push(Queued { typed: "/x go".into(), sent: "expanded go".into(), delivered: true });
        c.queue.push(Queued { typed: "later".into(), sent: "later".into(), delivered: false });
        assert!(strip(&c.transcript(80).0.join("\n")).contains("› /x go  · sent, Claude reads it next"));
        c.opening = Some("the opening prompt".into());
        c.apply(Ev::Picked("the opening prompt".into()));
        assert_eq!(c.queue.len(), 2, "the run's own prompt echoes first: not a queued message");
        c.apply(Ev::Picked("echoed a little differently".into()));
        assert_eq!(c.queue.len(), 1, "an echo matching nothing sent takes the oldest sent one");
        assert!(matches!(c.entries.last(), Some(Entry::You(t)) if t == "expanded go"));
        assert!(!c.got_done, "Claude answers it next");
        c.apply(Ev::Picked("unknown".into()));
        assert_eq!(c.queue.len(), 1, "messages not yet handed over stay queued");
    }

    #[test]
    fn stopping_puts_queued_messages_back() {
        let mut c = chat();
        c.enqueue("first\nsecond line".into(), "first\nsecond line".into());
        c.ed.set_text("draft");
        c.stop();
        assert!(c.queue.is_empty(), "nothing is sent after a stop");
        assert_eq!(c.ed.text(), "first\nsecond line\n\ndraft");
    }

    #[test]
    fn selecting_reads_what_is_on_screen() {
        let rows = vec!["\x1b[1m  hello world\x1b[22m   ".to_string(), "  second line".into(), "  third".into()];
        assert_eq!(selected_text(&rows, &[], (2, 0), (6, 0)), "hello");
        assert_eq!(selected_text(&rows, &[], (8, 0), (7, 1)), "world\n  second", "from the start column to the end column, both included");
        assert_eq!(selected_text(&rows, &[], (7, 1), (8, 0)), "world\n  second", "dragging upwards selects the same");
        let mut shown = rows.clone();
        highlight(&mut shown, (2, 0), (6, 0));
        assert_eq!(shown[0], "  \x1b[7mhello\x1b[27m world   ");
        assert_eq!(shown[1], rows[1], "rows outside are untouched");
    }

    /// The transcript at width `w` as screen rows, each with how it is copied.
    fn copy_view(c: &Chat, w: usize) -> (Vec<String>, Vec<CopyAs>) {
        let (rows, _, _, tags) = c.transcript(w);
        let mut copy = vec![CopyAs::default(); rows.len()];
        for (l, how) in tags { copy[l] = how; }
        (rows, copy)
    }

    #[test]
    fn copying_a_code_block_gives_back_the_code() {
        let mut c = chat();
        let sql = "UPDATE permissions\nSET sort = 6\nWHERE id = '521f700f-fd2a-11f1-a7e6-005056855168';";
        c.entries.push(Entry::Reply { text: format!("Run this:\n\n```sql\n{sql}\n```\nThen check."), live: false });
        let (rows, copy) = copy_view(&c, 40);
        assert!(rows.iter().any(|r| strip(r).starts_with("  │ WHERE id = '521f")), "the long line wraps: {rows:?}");
        let last = rows.len() - 1;
        // Drag over the whole reply, gutter and fences included.
        let all = selected_text(&rows, &copy, (0, 0), (200, last));
        assert_eq!(all, format!("Run this:\n\n{sql}\nThen check."), "no ┌ sql, └ or │, and the wrapped line is whole again");
        // Just the code rows.
        let first_code = rows.iter().position(|r| strip(r).contains("UPDATE")).unwrap();
        let last_code = rows.iter().rposition(|r| strip(r).starts_with("  │ ")).unwrap();
        assert_eq!(selected_text(&rows, &copy, (0, first_code), (200, last_code)), sql);
        // Text beside a panel stops where the panel starts.
        let mut boxed: Vec<String> = rows.iter().map(|r| format!("{}{}panel text", fit(r, 40), gray(" │ "))).collect();
        let narrow: Vec<CopyAs> = copy.iter().map(|h| CopyAs { width: 40, ..*h }).collect();
        assert_eq!(selected_text(&boxed, &narrow, (0, first_code), (200, last_code)), sql);
        boxed[0] = format!("{}{}panel text", fit(&rows[0], 40), gray(" │ "));
        assert_eq!(selected_text(&boxed, &narrow, (43, 0), (52, 0)), "panel text", "a drag that starts in the panel copies the panel");
    }

    #[test]
    fn your_messages_stand_out() {
        let mut c = chat();
        c.entries.push(Entry::You("fix the login page".into()));
        c.entries.push(Entry::Reply { text: "Done.".into(), live: false });
        let (rows, copy) = copy_view(&c, 40);
        assert!(rows[0].contains("\x1b[48;5;237m"), "a shaded band: {:?}", rows[0]);
        assert_eq!(vlen(&rows[0]), 40, "across the whole transcript");
        assert!(!rows[2].contains("\x1b[48;5;237m"), "replies are not shaded");
        assert_eq!(selected_text(&rows, &copy, (0, 0), (200, 0)), "fix the login page", "copied without the › marker");
    }

    #[test]
    fn the_band_survives_a_chip() {
        let b = band(&format!("use {} now", crate::style::chip("/x")), 20);
        assert!(b.contains("\x1b[39;49m\x1b[48;5;237m"), "after the chip the band comes back: {b:?}");
        assert_eq!(vlen(&b), 20);
    }

    #[test]
    fn watching_a_background_shell() {
        let dir = std::env::temp_dir().join(format!("pp-shell-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("b1.output");
        std::fs::write(&file, "compiling\n\x1b[32mok\x1b[0m\n10%\r50%\r100%\n").unwrap();
        let mut c = chat();
        c.apply(Ev::Tool { id: "sh".into(), label: "$ npm run dev".into(), kind: Kind::Shell, input: "npm run dev".into(), parent: None });
        c.apply(Ev::ToolDone { id: "sh".into(), ok: true, note: String::new(), output: format!("Command running in background with ID: b1. Output is being written to: {}. You will be notified when it completes. To check interim output, use Read on that file path.", file.display()) });
        assert!(c.click(0), "the header's shell count opens it");
        let rows: Vec<String> = c.render().rows.iter().map(|r| strip(r)).collect();
        assert!(rows[0].contains("❯ npm run dev") && rows[0].contains("running"), "{}", rows[0]);
        let body = rows.join("\n");
        assert!(body.contains("  compiling\n  ok\n  100%"), "output as it was left: {body}");
        assert!(c.view_key(&Key::new(K::Esc)));
        assert!(c.view.is_none(), "Esc goes back to the chat");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(output_file("Command running in background with ID: x. Output is being written to: /tmp/a/x.output. You will be notified when it completes."), Some("/tmp/a/x.output".into()));
        assert_eq!(output_file("no file"), None);
    }

    #[test]
    fn left_clicks_are_keys() {
        use crossterm::event::{Event, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
        let ev = Event::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: 4, row: 7, modifiers: KeyModifiers::NONE });
        assert_eq!(crate::input::map_for_test(ev).map(|k| k.k), Some(K::Click(4, 7)));
        let ev = Event::Mouse(MouseEvent { kind: MouseEventKind::Drag(MouseButton::Left), column: 9, row: 7, modifiers: KeyModifiers::NONE });
        assert_eq!(crate::input::map_for_test(ev).map(|k| k.k), Some(K::Drag(9, 7)));
        let ev = Event::Mouse(MouseEvent { kind: MouseEventKind::Up(MouseButton::Left), column: 9, row: 7, modifiers: KeyModifiers::NONE });
        assert_eq!(crate::input::map_for_test(ev).map(|k| k.k), Some(K::Release(9, 7)));
    }

    #[test]
    fn task_count_shows_with_no_tasks() {
        // The chip is how the task list is found, so it is there before the first task.
        let mut c = chat();
        let sc = c.render();
        assert!(strip(&sc.rows[0]).contains("0 tasks"), "{}", strip(&sc.rows[0]));
        let (a, b) = c.tk.chip;
        assert!(b > a, "clickable");
        c.click_at(a + 1, 0);
        assert!(c.tk.open && c.tk.focus);
    }

    #[test]
    fn tasks_panel_and_ticking() {
        let mut c = chat();
        c.tk.add("[ ] Add a login page\n[ ] Add signup");
        let sc = c.render();
        assert!(strip(&sc.rows[0]).contains("0/2 tasks done") && !strip(&sc.rows[0]).contains("✓ 0/2"), "{}", strip(&sc.rows[0]));
        // Clicking the count opens the panel on the right.
        let (a, _) = c.tk.chip;
        c.click_at(a + 1, 0);
        assert!(c.tk.open && c.tk.focus);
        let sc = c.render();
        let (px, top, _) = c.tk.area.expect("drawn");
        let row = sc.rows.iter().position(|r| strip(r).contains("○ Add signup")).expect("task shown");
        // Clicking a task puts it in the message box.
        c.click_at(px + 8, row);
        assert!(c.ed.text().starts_with("Now let's work on this task: Add signup"), "{}", c.ed.text());
        assert!(!c.tk.focus && row >= top);
        // Sending it doesn't tick it; Claude's "[✓]" line does.
        c.entries.push(Entry::You(c.ed.text()));
        c.check_tasks();
        assert_eq!(c.tk.count(), (0, 2));
        c.entries.push(Entry::Reply { text: "Added it.\n\n[✓] Add signup".into(), live: true });
        c.check_tasks();
        assert_eq!(c.tk.count(), (0, 2), "not while the reply is still coming in");
        c.close_live();
        c.check_tasks();
        assert_eq!(c.tk.count(), (1, 2));
        assert!(matches!(c.entries.last(), Some(Entry::Note(n)) if n.contains("task done: Add signup")));
        let sc = c.render();
        assert!(strip(&sc.rows[0]).contains("1/2 tasks done") && !strip(&sc.rows[0]).contains("✓ 1/2"));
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

/// "1 shell", "2 subagents", "1 shell and 1 subagent".
fn waiting_on(shells: usize, subs: usize) -> String {
    let n = |k: usize, w: &str| format!("{k} {w}{}", if k == 1 { "" } else { "s" });
    match (shells, subs) {
        (0, s) => n(s, "subagent"),
        (s, 0) => n(s, "shell"),
        (a, b) => format!("{} and {}", n(a, "shell"), n(b, "subagent")),
    }
}


// ---- threads: promptpad's own copy of each conversation ----------------------------

fn kind_name(k: Kind) -> String { format!("{k:?}") }

fn kind_of(s: &str) -> Kind {
    match s { "Read" => Kind::Read, "Edit" => Kind::Edit, "Shell" => Kind::Shell, "Search" => Kind::Search, "Web" => Kind::Web, "Agent" => Kind::Agent, "Skill" => Kind::Skill, "Todo" => Kind::Todo, "Ask" => Kind::Ask, _ => Kind::Other }
}

/// The conversation as lines of JSON, one per message, tool call or note.
fn thread_lines(entries: &[Entry]) -> String {
    let mut out = String::new();
    for e in entries {
        let v = match e {
            Entry::You(t) => serde_json::json!({ "t": "you", "text": t }),
            Entry::Reply { text, .. } if text.trim().is_empty() => continue,
            Entry::Reply { text, .. } => serde_json::json!({ "t": "reply", "text": text }),
            Entry::Note(t) => serde_json::json!({ "t": "note", "text": t }),
            Entry::Error(t) => serde_json::json!({ "t": "error", "text": t }),
            Entry::Tool(t) => {
                let state = match &t.state { ToolState::Ok(n) => format!("ok:{n}"), ToolState::Failed(n) => format!("failed:{n}"), ToolState::Denied => "denied".into(), ToolState::Running | ToolState::Stopped => "stopped".into() };
                serde_json::json!({ "t": "tool", "id": t.id, "label": t.label, "kind": kind_name(t.kind), "input": t.input, "output": t.output, "state": state, "parent": t.parent })
            }
        };
        out.push_str(&v.to_string());
        out.push('\n');
    }
    out
}

/// A saved thread back as entries.
fn thread_entries(saved: &str) -> Vec<Entry> {
    saved.lines().filter_map(|l| serde_json::from_str::<serde_json::Value>(l).ok()).filter_map(|v| {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Some(match v["t"].as_str()? {
            "you" => Entry::You(s("text")),
            "reply" => Entry::Reply { text: s("text"), live: false },
            "note" => Entry::Note(s("text")),
            "error" => Entry::Error(s("text")),
            "tool" => {
                let st = s("state");
                let state = if let Some(n) = st.strip_prefix("ok:") { ToolState::Ok(n.into()) } else if let Some(n) = st.strip_prefix("failed:") { ToolState::Failed(n.into()) } else if st == "denied" { ToolState::Denied } else { ToolState::Stopped };
                Entry::Tool(Tool { id: s("id"), label: s("label"), kind: kind_of(&s("kind")), input: s("input"), output: s("output"), state, parent: v["parent"].as_str().map(String::from), now: String::new(), open: kind_of(&s("kind")) == Kind::Edit, background: false, started: Instant::now(), took: None, out_file: None })
            }
            _ => return None,
        })
    }).collect()
}

/// The last few messages of a saved thread, for a preview.
pub(super) fn thread_preview(id: &str, w: usize) -> String {
    let Ok(saved) = std::fs::read_to_string(store::thread_file(id)) else { return String::new() };
    let mut lines: Vec<String> = vec![];
    for e in thread_entries(&saved) {
        match e {
            Entry::You(t) => { lines.push(String::new()); lines.push(format!("You: {}", t.lines().next().unwrap_or(""))); }
            Entry::Reply { text, .. } => { for l in text.lines().filter(|l| !l.trim().is_empty()).take(3) { lines.push(format!("  {l}")); } }
            Entry::Tool(t) if t.parent.is_none() => lines.push(format!("  {} {}", t.kind.icon(), t.label)),
            _ => {}
        }
    }
    let keep = lines.len().saturating_sub(40);
    lines[keep..].iter().map(|l| l.chars().take(w).collect::<String>()).collect::<Vec<_>>().join("\n")
}

impl Chat {
    /// Write the conversation to its thread file and list it under its project or
    /// stack, so it can be read again later even if the agent forgets it.
    fn save_thread(&mut self) {
        if !self.entries.iter().any(|e| matches!(e, Entry::You(_))) { return; }
        let body = thread_lines(&self.entries);
        let Some(r) = self.rec.as_mut() else { return };
        if r.thread.is_empty() { r.thread = store::new_thread_id(); }
        let f = store::thread_file(&r.thread);
        if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
        let _ = std::fs::write(&f, body);
        store::remember_chat(r, None);
    }

    /// Show a thread promptpad saved.
    fn load_thread(&mut self, id: &str) -> bool {
        let Ok(saved) = std::fs::read_to_string(store::thread_file(id)) else { return false };
        let es = thread_entries(&saved);
        if es.is_empty() { return false; }
        self.entries.extend(es);
        true
    }
}

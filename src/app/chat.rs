//! The chat screen: an agent running inside pp. Replies and tool calls stream
//! into a transcript; the box at the bottom is pp's editor, so Enter still
//! only adds a line and Ctrl+S sends the follow-up.

use super::*;
use crate::session::{self, Access, Ev, Run};

enum ToolState { Running, Ok(String), Failed(String), Denied }

enum Entry {
    You(String),
    Reply { text: String, live: bool },
    Tool { id: String, label: String, state: ToolState },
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

    fn close_live(&mut self) {
        if let Some(Entry::Reply { live, .. }) = self.entries.last_mut() { *live = false; }
    }

    fn tool_mut(&mut self, id: &str) -> Option<&mut ToolState> {
        self.entries.iter_mut().rev().find_map(|e| match e { Entry::Tool { id: i, state, .. } if i == id => Some(state), _ => None })
    }

    fn apply(&mut self, ev: Ev) {
        match ev {
            Ev::Session(id) => self.session = Some(id),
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
            Ev::Tool { id, label } => {
                // Show paths inside the project relative to it.
                let label = strip_dir(&label, &self.dir);
                self.thinking = false;
                self.close_live();
                if self.tool_mut(&id).is_none() { self.entries.push(Entry::Tool { id, label, state: ToolState::Running }); }
            }
            Ev::ToolDone { id, ok, note } => match self.tool_mut(&id) {
                Some(s) => *s = if ok { ToolState::Ok(note) } else { ToolState::Failed(note) },
                None if !ok => self.entries.push(Entry::Error(note)),
                None => {}
            },
            Ev::Denied { id, .. } => {
                self.blocked = true;
                if let Some(s) = self.tool_mut(&id) { *s = ToolState::Denied; }
            }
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
        self.close_live();
        self.thinking = false;
        self.entries.push(Entry::Note("Stopped. Your next message continues the conversation.".into()));
    }

    fn transcript(&self, w: usize) -> Vec<String> {
        let w = w.max(20);
        let mut out: Vec<String> = vec![];
        let mut prev_tool = false;
        for e in &self.entries {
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
                Entry::Tool { label, state, .. } => out.push(match state {
                    ToolState::Running => format!("  {} {label}", yellow("•")),
                    ToolState::Ok(n) => format!("  {} {label}{}", green("✓"), if n.is_empty() { String::new() } else { gray(&format!("  {n}")) }),
                    ToolState::Failed(n) => format!("  {} {label}{}", red("✗"), if n.is_empty() { String::new() } else { red(&format!("  {n}")) }),
                    ToolState::Denied => format!("  {} {label}{}", yellow("⊘"), yellow("  blocked: needs more access")),
                }),
                Entry::Note(t) => out.push(gray(&format!("  {t}"))),
                Entry::Error(t) => {
                    for (i, l) in wrap_plain(t, w - 4).iter().enumerate() {
                        out.push(format!("  {}", red(&format!("{}{l}", if i == 0 { "✗ " } else { "  " }))));
                    }
                }
            }
        }
        if self.running() {
            let spin = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'][(self.turn_start.elapsed().as_millis() / 100) as usize % 10];
            let live = matches!(self.entries.last(), Some(Entry::Reply { live: true, .. }));
            if !live {
                out.push(String::new());
                let what = if self.thinking { "thinking" } else { "working" };
                out.push(gray(&format!("  {spin} {what}… {}  (Esc stops it)", took(self.turn_start.elapsed()))));
            }
        }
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
        let mut rows = vec![header(&title, &format!("{acc}   {state}"), ww), rule(ww)];

        let eh = self.ed.lines.len().clamp(2, (h / 4).max(2));
        let room = h.saturating_sub(5 + eh).max(1);
        let lines = self.transcript(ww);
        let max_up = lines.len().saturating_sub(room);
        self.scroll_up = self.scroll_up.min(max_up);
        let end = lines.len() - self.scroll_up;
        let start = end.saturating_sub(room);
        for l in &lines[start..end] { rows.push(l.clone()); }
        while rows.len() < 2 + room { rows.push(String::new()); }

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

        let st = self.status.as_ref().filter(|s| s.2.elapsed() < Duration::from_secs(5)).map(|s| (s.0.clone(), s.1));
        let can_take = self.session.is_some() && session::takeover_args(&self.agent, "").is_some();
        let hints: Vec<(&str, &str)> = if self.running() {
            vec![("Esc", "stop"), ("PgUp/PgDn", "scroll"), ("^O", "access"), ("^S", "send when done")]
        } else {
            let mut v = vec![("^S", "send"), ("^O", "access"), ("PgUp/PgDn", "scroll")];
            if can_take { v.push(("^T", "open in the agent")); }
            v.push(("Esc", "back to promptpad"));
            v
        };
        let sid = self.session.as_deref().map(|s| gray(&format!("session {}", s.chars().take(8).collect::<String>()))).unwrap_or_default();
        rows.extend(footer(&st, ww, &hints, &sid));
        Screen { rows, cursor: Some((2 + v.cx, top + v.cy)) }
    }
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
    /// Run `agent` inside pp with `first` as the opening message.
    pub(super) fn chat(&mut self, agent: Agent, first: String, dir: String, place: String, proj: Option<String>) -> io::Result<()> {
        let mut c = Chat {
            access: Access::parse(&self.cfg.access),
            agent, dir, place,
            session: None, run: None, eof: false, got_done: false, thinking: false, blocked: false,
            turn_start: Instant::now(), entries: vec![], stderr: vec![], ed: Editor::new(""),
            scroll_up: 0, sent: 0, status: None,
        };
        c.send(first);
        'chat: loop {
            c.pump();
            let sc = c.render();
            draw(&sc)?;
            let wait = if c.running() { Duration::from_millis(80) } else { TICK };
            for k in input::read_keys(wait)? {
                let page = term::size().1.saturating_sub(10).max(3);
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
                            store::append_history(&HistoryEntry { ts: store::now_ms(), agent: c.agent.id.clone(), template: None, mode: "inside".into(), cwd: c.dir.clone(), project: proj.clone(), text: text.clone() });
                            c.ed.set_text("");
                            c.send(text);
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
    use super::strip_dir;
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

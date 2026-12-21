//! The tasks panel on the right of the chat: this project's tasks, ticked off
//! by hand or by the agent writing "[✓] task" in a reply. F4 or a click on
//! the header's task count opens it.

use crate::input::{Key, K};
use crate::style::{bold, cyan, gray, green, join_lr, vlen, wrap_plain, yellow};
use crate::tasks::{self, Task};

/// What a panel row does when clicked.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row { Task(usize), Add }

/// What the chat should do after a key or click in the panel.
#[derive(Debug, PartialEq)]
pub(super) enum Act {
    None,
    /// Something changed: say this in the status line.
    Say(String),
    /// Put this in the message box for the agent and go back to typing.
    Ask(String),
    /// Leave the panel open and go back to typing.
    Unfocus,
    Close,
}

#[derive(Default)]
pub(super) struct TaskPane {
    key: String,
    pub(super) list: Vec<Task>,
    pub(super) open: bool,
    /// Keys go to the panel, not the message box.
    pub(super) focus: bool,
    sel: usize,
    /// A task being typed (new, or a change to `edit`).
    input: Option<String>,
    edit: Option<usize>,
    /// Rows of the last draw that a click acts on, counted from the panel's top.
    hits: Vec<(usize, Row)>,
    /// Transcript entries already looked at for ticked tasks.
    pub(super) scanned: usize,
    /// Columns of the header's task count, from the last draw.
    pub(super) chip: (usize, usize),
    /// Where the panel was drawn: (first column, first row, row after the last).
    pub(super) area: Option<(usize, usize, usize)>,
}

impl TaskPane {
    pub(super) fn new(key: String) -> Self {
        let list = tasks::load(&key);
        TaskPane { key, list, ..Default::default() }
    }

    pub(super) fn typing(&self) -> bool { self.input.is_some() }

    fn save(&self) { if !self.key.is_empty() { tasks::save(&self.key, &self.list); } }

    /// Pick up changes made elsewhere (another promptpad).
    fn reload(&mut self) {
        if self.key.is_empty() { return; }
        self.list = tasks::load(&self.key);
        self.sel = self.sel.min(self.list.len().saturating_sub(1));
    }

    pub(super) fn count(&self) -> (usize, usize) { tasks::count(&self.list) }

    /// "2/5 tasks done", for the header.
    pub(super) fn summary(&self) -> String {
        let (d, n) = self.count();
        format!("{d}/{n} task{} done", if n == 1 { "" } else { "s" })
    }

    /// Open and take the keys, or close.
    pub(super) fn toggle(&mut self) {
        if self.open { self.close(); } else { self.reload(); self.open = true; self.focus = true; }
    }

    pub(super) fn close(&mut self) { self.open = false; self.focus = false; self.input = None; self.edit = None; }

    /// Add tasks typed one per line ("[ ] Add a login page" or just the text).
    pub(super) fn add(&mut self, text: &str) -> usize {
        let new = tasks::parse_new(text);
        let n = new.len();
        for t in new {
            if !self.list.iter().any(|x| x.text.eq_ignore_ascii_case(&t.text)) { self.list.push(t); }
        }
        if n > 0 { self.sel = self.list.len() - 1; self.save(); }
        n
    }

    /// Tick off the open tasks `text` marks done ("[✓] …"). Returns their names.
    pub(super) fn tick(&mut self, text: &str) -> Vec<String> {
        let hit = tasks::ticked_in(text, &self.list);
        for &i in &hit { self.list[i].set_done(true); }
        if !hit.is_empty() { self.save(); }
        hit.iter().map(|&i| self.list[i].text.clone()).collect()
    }

    fn flip(&mut self, i: usize) -> Act {
        let Some(t) = self.list.get_mut(i) else { return Act::None };
        let done = !t.done;
        t.set_done(done);
        let name = t.text.clone();
        self.save();
        let (d, n) = self.count();
        Act::Say(format!("{} \"{name}\" ({d}/{n} done).", if done { "Done:" } else { "Not done:" }))
    }

    pub(super) fn key(&mut self, k: &Key) -> Act {
        if let Some(buf) = self.input.as_mut() {
            match &k.k {
                K::Esc => { self.input = None; self.edit = None; }
                K::Enter => {
                    let text = std::mem::take(buf);
                    if let Some(i) = self.edit.take() {
                        self.input = None;
                        let t = text.trim();
                        let t = tasks::checkbox(t).map(|(_, r)| r).unwrap_or(t).trim().to_string();
                        if !t.is_empty() { if let Some(x) = self.list.get_mut(i) { x.text = t; self.save(); } }
                    } else if text.trim().is_empty() {
                        self.input = None;
                    } else {
                        // Stays open for the next one.
                        self.add(&text);
                    }
                }
                K::Backspace => { buf.pop(); }
                K::Paste(p) => {
                    if p.contains('\n') && self.edit.is_none() {
                        let text = format!("{buf}{p}");
                        buf.clear();
                        let n = self.add(&text);
                        return Act::Say(format!("Added {n} task{}.", if n == 1 { "" } else { "s" }));
                    }
                    buf.push_str(p);
                }
                K::Char(c) if !k.ctrl && !k.alt => buf.push(*c),
                _ => {}
            }
            return Act::None;
        }
        let n = self.list.len();
        match &k.k {
            K::Esc | K::F(4) => { self.close(); return Act::Close; }
            K::Tab => { self.focus = false; return Act::Unfocus; }
            K::Up => self.sel = self.sel.saturating_sub(1),
            K::Down => if self.sel + 1 < n { self.sel += 1; },
            K::Home => self.sel = 0,
            K::End => self.sel = n.saturating_sub(1),
            K::Char(' ') | K::Char('x') if !k.ctrl => return self.flip(self.sel),
            K::Enter => {
                if let Some(t) = self.list.get(self.sel) {
                    self.focus = false;
                    return Act::Ask(tasks::ask(t));
                }
                self.input = Some(String::new());
            }
            K::Char('a') | K::Char('n') | K::Char('+') if !k.ctrl => { self.input = Some(String::new()); self.edit = None; }
            K::Paste(p) => { let n = self.add(p); return Act::Say(format!("Added {n} task{}.", if n == 1 { "" } else { "s" })); }
            K::Char('e') if !k.ctrl => {
                if let Some(t) = self.list.get(self.sel) { self.input = Some(t.text.clone()); self.edit = Some(self.sel); }
            }
            K::Delete | K::Char('d') if !k.ctrl => {
                if self.sel < n {
                    let t = self.list.remove(self.sel);
                    self.sel = self.sel.min(self.list.len().saturating_sub(1));
                    self.save();
                    return Act::Say(format!("Removed \"{}\".", t.text));
                }
            }
            K::Char('c') if !k.ctrl => {
                let before = self.list.len();
                self.list.retain(|t| !t.done);
                let gone = before - self.list.len();
                self.sel = self.sel.min(self.list.len().saturating_sub(1));
                if gone > 0 { self.save(); }
                return Act::Say(format!("Cleared {gone} finished task{}.", if gone == 1 { "" } else { "s" }));
            }
            K::Char('k') if k.alt || k.shift => self.nudge(-1),
            K::Char('j') if k.alt || k.shift => self.nudge(1),
            _ => {}
        }
        Act::None
    }

    /// Move the highlighted task up or down the list.
    fn nudge(&mut self, by: isize) {
        let to = self.sel as isize + by;
        if to < 0 || to as usize >= self.list.len() { return; }
        self.list.swap(self.sel, to as usize);
        self.sel = to as usize;
        self.save();
    }

    /// A click at (column, row) inside the panel: the box ticks a task, its
    /// text puts "now let's work on this task" in the message box, "+" adds one.
    pub(super) fn click(&mut self, x: usize, row: usize) -> Act {
        self.focus = true;
        match self.hits.iter().find(|h| h.0 == row).map(|h| h.1) {
            Some(Row::Task(i)) if x < 4 => { self.sel = i; self.flip(i) }
            Some(Row::Task(i)) => {
                self.sel = i;
                if self.input.is_some() { return Act::None; }
                match self.list.get(i) { Some(t) => { self.focus = false; Act::Ask(tasks::ask(t)) } None => Act::None }
            }
            Some(Row::Add) => { self.input = Some(String::new()); self.edit = None; Act::None }
            None => Act::None,
        }
    }

    /// The panel, `w` wide and at most `h` rows; `place` names the project.
    pub(super) fn render(&mut self, w: usize, h: usize, place: &str) -> Vec<String> {
        let (d, n) = self.count();
        let tw = w.saturating_sub(4).max(4);
        let mut out = vec![join_lr(&bold("☑ Tasks"), &gray(&crate::style::short_path(place, w.saturating_sub(10).max(4))), w, ' ')];
        if n > 0 {
            let label = format!(" {d}/{n} done");
            let bw = w.saturating_sub(vlen(&label)).max(4);
            let fill = if n == 0 { 0 } else { bw * d / n };
            let bar = format!("{}{}", green(&"━".repeat(fill)), gray(&"─".repeat(bw - fill)));
            out.push(format!("{bar}{}", if d == n { green(&label) } else { label }));
        } else {
            out.push(gray(&"─".repeat(w)));
        }
        out.push(String::new());
        let head = out.len();

        // Every task's lines, then the add row; a window of them keeps the highlighted one in view.
        let mut body: Vec<(String, Option<Row>)> = vec![];
        let mut sel_at = (0, 0);
        for (i, t) in self.list.iter().enumerate() {
            let on = i == self.sel && self.focus;
            let mark = if on { cyan("›") } else { " ".into() };
            let bx = if t.done { green("☑") } else if on { cyan("☐") } else { "☐".into() };
            let editing = self.edit == Some(i);
            let text = if editing { format!("{}█", self.input.as_deref().unwrap_or("")) } else { t.text.clone() };
            let start = body.len();
            for (j, l) in wrap_plain(&text, tw).iter().enumerate() {
                let l = if editing { yellow(l) } else if t.done { gray(l) } else if on { bold(l) } else { l.clone() };
                let l = if j == 0 { l } else { l.trim_start().to_string() };
                let lead = if j == 0 { format!("{mark} {bx} ") } else { "    ".into() };
                body.push((format!("{lead}{l}"), Some(Row::Task(i))));
            }
            if i == self.sel { sel_at = (start, body.len()); }
        }
        if self.list.is_empty() && self.input.is_none() {
            for l in ["No tasks here yet.", "", "Add them with a (or click + below),", "or /tasks in the message box:", "  /tasks [ ] Add a login page", "", "Claude marks one done by writing", "[✓] Add a login page in a reply."] {
                body.push((gray(l), None));
            }
            body.push((String::new(), None));
        } else {
            body.push((String::new(), None));
        }
        match (&self.input, self.edit) {
            (Some(buf), None) => {
                let shown: String = { let c: Vec<char> = buf.chars().collect(); c[c.len().saturating_sub(tw)..].iter().collect() };
                body.push((format!("  {} {}█", cyan("+"), shown), Some(Row::Add)));
                body.push((gray("  Enter adds · Esc stops"), None));
            }
            _ => body.push((gray("  + add a task"), Some(Row::Add))),
        }

        let hints: Vec<String> = if self.focus && self.input.is_none() {
            vec![
                gray("click / ↵ work on it  space done"),
                gray("a add  e edit  d remove  c clear done"),
                gray("↑↓ move  tab chat  esc close"),
            ]
        } else if !self.focus {
            vec![gray("click a task or F4 to use keys")]
        } else { vec![] };
        let room = h.saturating_sub(head + hints.len() + 1).max(1);
        let top = if self.input.is_some() && self.edit.is_none() { body.len().saturating_sub(room) }
            else if sel_at.1 > room { (sel_at.1 - room).min(sel_at.0) } else { 0 };
        self.hits.clear();
        for (r, (l, row)) in body.into_iter().skip(top).take(room).enumerate() {
            if let Some(row) = row { self.hits.push((head + r, row)); }
            out.push(l);
        }
        while out.len() + hints.len() < h { out.push(String::new()); }
        out.extend(hints);
        out.truncate(h);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::strip;

    fn pane() -> TaskPane { let mut p = TaskPane::default(); p.add("[ ] Add a login page\n[ ] Add signup\n[ ] Write tests"); p.open = true; p.focus = true; p.sel = 0; p }
    fn k(k: K) -> Key { Key::new(k) }

    #[test]
    fn keys_tick_add_and_remove() {
        let mut p = pane();
        assert!(matches!(p.key(&k(K::Char(' '))), Act::Say(_)));
        assert_eq!(p.count(), (1, 3));
        p.key(&k(K::Down));
        p.key(&k(K::Char('a')));
        for c in "Add a logout button".chars() { p.key(&k(K::Char(c))); }
        p.key(&k(K::Enter));
        assert!(p.typing(), "stays open for the next task");
        p.key(&k(K::Esc));
        assert_eq!(p.list.last().unwrap().text, "Add a logout button");
        p.key(&k(K::Char('d')));
        assert_eq!(p.list.len(), 3);
        p.key(&k(K::Char('c')));
        assert_eq!(p.count(), (0, 2), "finished tasks cleared");
        p.key(&k(K::Home));
        assert_eq!(p.key(&k(K::Enter)), Act::Ask(tasks::ask(&p.list[0])));
        assert!(!p.focus, "back to the message box");
    }

    #[test]
    fn drawn_panel_and_clicks() {
        let mut p = pane();
        let rows: Vec<String> = p.render(40, 20, "shop").iter().map(|l| strip(l)).collect();
        assert!(rows[0].starts_with("☑ Tasks") && rows[0].ends_with("shop"), "{rows:?}");
        assert!(rows[1].ends_with(" 0/3 done"), "{rows:?}");
        assert_eq!(rows[3], "› ☐ Add a login page");
        assert_eq!(rows[4], "  ☐ Add signup");
        // The box ticks; the text highlights, then asks.
        assert!(matches!(p.click(2, 4), Act::Say(_)));
        assert!(p.list[1].done);
        assert_eq!(p.click(10, 5), Act::Ask(tasks::ask(&p.list[2])));
        assert_eq!(p.sel, 2);
        let rows: Vec<String> = p.render(40, 20, "shop").iter().map(|l| strip(l)).collect();
        assert!(rows[4].starts_with("  ☑ Add signup") && rows[1].ends_with(" 1/3 done"), "{rows:?}");
        // "+ add a task" opens the input.
        let add = rows.iter().position(|r| r.contains("+ add a task")).unwrap();
        p.click(4, add);
        assert!(p.typing());
    }

    #[test]
    fn replies_tick_tasks() {
        let mut p = pane();
        assert_eq!(p.tick("Done.\n[✓] Add signup"), vec!["Add signup".to_string()]);
        assert_eq!(p.count(), (1, 3));
        assert!(p.tick("[✓] Add signup").is_empty());
    }
}

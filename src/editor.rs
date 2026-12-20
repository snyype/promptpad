//! Multi-line text editor model with list-aware editing and undo.
//! Lines are stored as Vec<char> so the cursor column is a plain index.

use std::time::{Duration, Instant};

/// A list line: `<indent><marker><spaces>[optional "[ ] " checkbox]`.
#[derive(Debug, Clone)]
pub struct ListMatch {
    pub indent: usize,
    pub marker: Vec<char>,
    pub spacing: usize,
    pub checkbox: Option<bool>,
    pub cb_len: usize,
    pub len: usize,
}

impl ListMatch {
    pub fn is_bullet(&self) -> bool { matches!(self.marker[0], '-' | '*' | '+' | '•') }
    pub fn is_numbered(&self) -> bool { self.marker[0].is_ascii_digit() }
}

pub fn parse_list(l: &[char]) -> Option<ListMatch> {
    let mut i = 0;
    while i < l.len() && l[i] == ' ' { i += 1; }
    let indent = i;
    let ms = i;
    if i < l.len() && matches!(l[i], '-' | '*' | '+' | '•') {
        i += 1;
    } else {
        let ds = i;
        while i < l.len() && l[i].is_ascii_digit() && i - ds < 4 { i += 1; }
        if i == ds || i >= l.len() || !(l[i] == '.' || l[i] == ')') { return None; }
        i += 1;
    }
    let marker = l[ms..i].to_vec();
    let ss = i;
    while i < l.len() && l[i] == ' ' { i += 1; }
    if i == ss { return None; }
    let spacing = i - ss;
    let (mut checkbox, mut cb_len) = (None, 0);
    if i + 2 < l.len() && l[i] == '[' && l[i + 2] == ']' && matches!(l[i + 1], ' ' | 'x' | 'X') {
        let mut j = i + 3;
        while j < l.len() && l[j] == ' ' { j += 1; }
        if j > i + 3 {
            checkbox = Some(l[i + 1] != ' ');
            cb_len = j - i;
            i = j;
        }
    }
    Some(ListMatch { indent, marker, spacing, checkbox, cb_len, len: i })
}

fn leading(l: &[char]) -> usize { l.iter().take_while(|&&c| c == ' ').count() }
fn is_word(c: char) -> bool { c.is_alphanumeric() || c == '_' }
fn blank(l: &[char]) -> bool { l.iter().all(|c| c.is_whitespace()) }

#[derive(Clone)]
struct Snap { lines: Vec<Vec<char>>, row: usize, col: usize }

/// One visual (soft-wrapped) row: line `i`, chars `s..e`.
#[derive(Clone, Copy, Debug)]
pub struct VRow { pub i: usize, pub s: usize, pub e: usize, pub last: bool }

pub struct View { pub rows: Vec<VRow>, pub cy: usize, pub cx: usize, pub total: usize }

pub struct Editor {
    pub lines: Vec<Vec<char>>,
    pub row: usize,
    pub col: usize,
    pub scroll: usize,
    pub width: usize,
    pub height: usize,
    /// Set on every change; the app clears it after saving the draft.
    pub dirty: bool,
    desired_x: Option<usize>,
    undo: Vec<Snap>,
    redo: Vec<Snap>,
    last_kind: Option<&'static str>,
    last_time: Instant,
    saved: String,
}

impl Editor {
    pub fn new(text: &str) -> Self {
        let mut e = Editor {
            lines: vec![vec![]], row: 0, col: 0, scroll: 0, width: 80, height: 20, dirty: false,
            desired_x: None, undo: vec![], redo: vec![], last_kind: None, last_time: Instant::now(), saved: String::new(),
        };
        e.load(text);
        e.saved = e.text();
        e
    }

    fn load(&mut self, text: &str) {
        let t = text.replace("\r\n", "\n").replace('\r', "\n");
        self.lines = t.split('\n').map(|l| l.chars().collect()).collect();
        self.row = self.lines.len() - 1;
        self.col = self.lines[self.row].len();
        self.scroll = 0;
        self.desired_x = None;
    }

    pub fn text(&self) -> String {
        self.lines.iter().map(|l| l.iter().collect::<String>()).collect::<Vec<_>>().join("\n")
    }
    pub fn is_empty(&self) -> bool { self.lines.iter().all(|l| blank(l)) }
    pub fn is_modified(&self) -> bool { self.text() != self.saved }
    pub fn set_text(&mut self, t: &str) { self.snapshot(None); self.load(t); self.changed(); }
    pub fn word_count(&self) -> usize { self.lines.iter().map(|l| l.iter().collect::<String>().split_whitespace().count()).sum() }
    pub fn cursor_to_start(&mut self) { self.row = 0; self.col = 0; }

    // ---- undo ---------------------------------------------------------------
    fn snap(&self) -> Snap { Snap { lines: self.lines.clone(), row: self.row, col: self.col } }
    fn restore(&mut self, s: Snap) { self.lines = s.lines; self.row = s.row; self.col = s.col; }
    fn snapshot(&mut self, kind: Option<&'static str>) {
        let now = Instant::now();
        if let Some(k) = kind {
            if self.last_kind == Some(k) && now.duration_since(self.last_time) < Duration::from_millis(1000) {
                self.last_time = now;
                return;
            }
        }
        self.undo.push(self.snap());
        if self.undo.len() > 500 { self.undo.remove(0); }
        self.redo.clear();
        self.last_kind = kind;
        self.last_time = now;
    }
    fn changed(&mut self) { self.desired_x = None; self.dirty = true; }
    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() { let cur = self.snap(); self.redo.push(cur); self.restore(s); self.last_kind = None; self.changed(); }
    }
    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() { let cur = self.snap(); self.undo.push(cur); self.restore(s); self.last_kind = None; self.changed(); }
    }

    // ---- editing --------------------------------------------------------------
    pub fn insert_text(&mut self, text: &str, kind: &'static str) {
        let t = text.replace("\r\n", "\n").replace('\r', "\n").replace('\t', "  ");
        let t: String = t.chars().filter(|&c| c == '\n' || !c.is_control()).collect();
        if t.is_empty() { return; }
        self.snapshot(Some(kind));
        let parts: Vec<Vec<char>> = t.split('\n').map(|p| p.chars().collect()).collect();
        let after = self.lines[self.row].split_off(self.col);
        self.lines[self.row].extend_from_slice(&parts[0]);
        if parts.len() == 1 {
            self.col += parts[0].len();
            self.lines[self.row].extend(after);
        } else {
            let n = parts.len();
            let last_len = parts[n - 1].len();
            let mut new_lines: Vec<Vec<char>> = parts[1..].to_vec();
            new_lines[n - 2].extend(after);
            let at = self.row + 1;
            self.lines.splice(at..at, new_lines);
            self.row += n - 1;
            self.col = last_len;
        }
        self.changed();
    }

    /// Insert `a`, then `b`, leaving the cursor between them.
    pub fn insert_around(&mut self, a: &str, b: &str) {
        self.insert_text(a, "paste");
        let (r, c) = (self.row, self.col);
        if !b.is_empty() { self.insert_text(b, "paste"); }
        self.row = r;
        self.col = c;
        self.last_kind = None;
    }

    fn split(&mut self, prefix: Vec<char>) {
        let after = self.lines[self.row].split_off(self.col);
        let plen = prefix.len();
        let mut nl = prefix;
        nl.extend(after);
        self.lines.insert(self.row + 1, nl);
        self.row += 1;
        self.col = plen;
    }

    fn shift(&mut self, delta: isize) {
        let l = &mut self.lines[self.row];
        if delta > 0 {
            for _ in 0..delta { l.insert(0, ' '); }
            self.col += delta as usize;
        } else {
            let n = ((-delta) as usize).min(leading(l));
            l.drain(0..n);
            self.col = self.col.saturating_sub(n);
        }
    }

    pub fn newline(&mut self) {
        self.snapshot(None);
        let l = self.lines[self.row].clone();
        if let Some(m) = parse_list(&l) {
            if self.col >= m.len {
                if blank(&l[m.len..]) {
                    // Enter on an empty list item ends the list (or steps out one level).
                    if m.indent > 0 { self.shift(-2); } else { self.lines[self.row].clear(); self.col = 0; }
                    return self.changed();
                }
                let mut mk = m.marker.clone();
                if m.is_numbered() {
                    let num: String = mk[..mk.len() - 1].iter().collect();
                    let n = num.parse::<u32>().unwrap_or(0) + 1;
                    mk = format!("{n}{}", mk[mk.len() - 1]).chars().collect();
                }
                let mut prefix = vec![' '; m.indent];
                prefix.extend(mk);
                prefix.extend(vec![' '; m.spacing]);
                if m.checkbox.is_some() { prefix.extend("[ ] ".chars()); }
                self.split(prefix);
                return self.changed();
            }
        }
        let ind = leading(&l);
        let keep = self.col >= ind && !blank(&l);
        self.split(if keep { vec![' '; ind] } else { vec![] });
        self.changed();
    }

    pub fn backspace(&mut self) {
        if self.col == 0 {
            if self.row == 0 { return; }
            self.snapshot(Some("bs"));
            let cur = self.lines.remove(self.row);
            self.row -= 1;
            self.col = self.lines[self.row].len();
            self.lines[self.row].extend(cur);
            return self.changed();
        }
        self.snapshot(Some("bs"));
        let l = self.lines[self.row].clone();
        if let Some(m) = parse_list(&l) {
            if self.col == m.len {
                // Backspace right after a marker removes the checkbox, then the indent, then the marker.
                if m.cb_len > 0 {
                    let at = m.len - m.cb_len;
                    self.lines[self.row].drain(at..m.len);
                    self.col = at;
                } else if m.indent >= 2 {
                    self.shift(-2);
                } else {
                    self.lines[self.row].drain(m.indent..m.len);
                    self.col = m.indent;
                }
                return self.changed();
            }
        }
        self.lines[self.row].remove(self.col - 1);
        self.col -= 1;
        self.changed();
    }

    pub fn del(&mut self) {
        if self.col >= self.lines[self.row].len() {
            if self.row + 1 >= self.lines.len() { return; }
            self.snapshot(Some("del"));
            let next = self.lines.remove(self.row + 1);
            self.lines[self.row].extend(next);
            return self.changed();
        }
        self.snapshot(Some("del"));
        self.lines[self.row].remove(self.col);
        self.changed();
    }

    pub fn delete_word_back(&mut self) {
        if self.col == 0 { return self.backspace(); }
        self.snapshot(Some("dw"));
        let l = &self.lines[self.row];
        let mut j = self.col;
        while j > 0 && l[j - 1] == ' ' { j -= 1; }
        if j > 0 && is_word(l[j - 1]) {
            while j > 0 && is_word(l[j - 1]) { j -= 1; }
        } else {
            while j > 0 && l[j - 1] != ' ' && !is_word(l[j - 1]) { j -= 1; }
        }
        let c = self.col;
        self.lines[self.row].drain(j..c);
        self.col = j;
        self.changed();
    }

    pub fn delete_word_fwd(&mut self) {
        let len = self.lines[self.row].len();
        if self.col >= len { return self.del(); }
        self.snapshot(Some("dwf"));
        let l = &self.lines[self.row];
        let mut j = self.col;
        while j < len && l[j] == ' ' { j += 1; }
        if j < len && is_word(l[j]) {
            while j < len && is_word(l[j]) { j += 1; }
        } else {
            while j < len && l[j] != ' ' && !is_word(l[j]) { j += 1; }
        }
        let c = self.col;
        self.lines[self.row].drain(c..j);
        self.changed();
    }

    pub fn kill_to_end(&mut self) {
        if self.col >= self.lines[self.row].len() { return self.del(); }
        self.snapshot(None);
        let c = self.col;
        self.lines[self.row].truncate(c);
        self.changed();
    }

    pub fn kill_to_start(&mut self) {
        if self.col == 0 { return; }
        self.snapshot(None);
        let c = self.col;
        self.lines[self.row].drain(0..c);
        self.col = 0;
        self.changed();
    }

    pub fn indent(&mut self) { self.snapshot(None); self.shift(2); self.changed(); }
    pub fn outdent(&mut self) {
        if leading(&self.lines[self.row]) == 0 { return; }
        self.snapshot(None);
        self.shift(-2);
        self.changed();
    }
    pub fn tab(&mut self) {
        let l = &self.lines[self.row];
        if parse_list(l).is_some() || self.col <= leading(l) { return self.indent(); }
        self.insert_text("  ", "type");
    }

    pub fn move_line(&mut self, d: isize) {
        let t = self.row as isize + d;
        if t < 0 || t as usize >= self.lines.len() { return; }
        self.snapshot(None);
        self.lines.swap(self.row, t as usize);
        self.row = t as usize;
        self.changed();
    }

    fn replace_line(&mut self, nl: Vec<char>) {
        let old = self.lines[self.row].len() as isize;
        let delta = nl.len() as isize - old;
        let col = (self.col as isize + delta).max(0) as usize;
        self.col = col.min(nl.len());
        self.lines[self.row] = nl;
        self.changed();
    }

    pub fn toggle_bullet(&mut self) {
        self.snapshot(None);
        let l = self.lines[self.row].clone();
        let nl: Vec<char> = match parse_list(&l) {
            Some(m) if m.is_bullet() => [vec![' '; m.indent], l[m.len..].to_vec()].concat(),
            Some(m) => {
                let cb: Vec<char> = l[m.len - m.cb_len..m.len].to_vec();
                [vec![' '; m.indent], "- ".chars().collect(), cb, l[m.len..].to_vec()].concat()
            }
            None => {
                let ind = leading(&l);
                [l[..ind].to_vec(), "- ".chars().collect(), l[ind..].to_vec()].concat()
            }
        };
        self.replace_line(nl);
    }

    pub fn toggle_numbered(&mut self) {
        self.snapshot(None);
        let l = self.lines[self.row].clone();
        let m = parse_list(&l);
        if let Some(m) = &m {
            if m.is_numbered() {
                return self.replace_line([vec![' '; m.indent], l[m.len..].to_vec()].concat());
            }
        }
        let ind = m.as_ref().map(|m| m.indent).unwrap_or_else(|| leading(&l));
        let mut n = 1;
        for k in (0..self.row).rev() {
            let Some(pm) = parse_list(&self.lines[k]) else {
                if blank(&self.lines[k]) { continue; }
                break;
            };
            if pm.indent < ind { break; }
            if pm.indent == ind {
                if pm.is_numbered() {
                    let s: String = pm.marker[..pm.marker.len() - 1].iter().collect();
                    n = s.parse::<u32>().unwrap_or(0) + 1;
                }
                break;
            }
        }
        let body: Vec<char> = match &m {
            Some(m) => l[m.len - m.cb_len..].to_vec(),
            None => l[ind..].to_vec(),
        };
        self.replace_line([vec![' '; ind], format!("{n}. ").chars().collect(), body].concat());
    }

    pub fn toggle_checkbox(&mut self) {
        self.snapshot(None);
        let l = self.lines[self.row].clone();
        let nl: Vec<char> = match parse_list(&l) {
            Some(m) if m.checkbox.is_some() => {
                let at = m.len - m.cb_len;
                let bx = if m.checkbox == Some(true) { "[ ] " } else { "[x] " };
                [l[..at].to_vec(), bx.chars().collect(), l[m.len..].to_vec()].concat()
            }
            Some(m) => [l[..m.len].to_vec(), "[ ] ".chars().collect(), l[m.len..].to_vec()].concat(),
            None => {
                let ind = leading(&l);
                [l[..ind].to_vec(), "- [ ] ".chars().collect(), l[ind..].to_vec()].concat()
            }
        };
        self.replace_line(nl);
    }

    // ---- movement -------------------------------------------------------------
    pub fn left(&mut self) {
        self.desired_x = None;
        if self.col > 0 { self.col -= 1; } else if self.row > 0 { self.row -= 1; self.col = self.lines[self.row].len(); }
    }
    pub fn right(&mut self) {
        self.desired_x = None;
        if self.col < self.lines[self.row].len() { self.col += 1; } else if self.row + 1 < self.lines.len() { self.row += 1; self.col = 0; }
    }
    pub fn home(&mut self) {
        self.desired_x = None;
        let l = &self.lines[self.row];
        let start = parse_list(l).map(|m| m.len).unwrap_or_else(|| leading(l));
        self.col = if self.col == start { 0 } else { start };
    }
    pub fn end(&mut self) { self.desired_x = None; self.col = self.lines[self.row].len(); }
    pub fn doc_start(&mut self) { self.desired_x = None; self.row = 0; self.col = 0; }
    pub fn doc_end(&mut self) { self.desired_x = None; self.row = self.lines.len() - 1; self.col = self.lines[self.row].len(); }
    pub fn word_left(&mut self) {
        if self.col == 0 { return self.left(); }
        self.desired_x = None;
        let l = &self.lines[self.row];
        let mut j = self.col;
        while j > 0 && !is_word(l[j - 1]) { j -= 1; }
        while j > 0 && is_word(l[j - 1]) { j -= 1; }
        self.col = j;
    }
    pub fn word_right(&mut self) {
        let len = self.lines[self.row].len();
        if self.col >= len { return self.right(); }
        self.desired_x = None;
        let l = &self.lines[self.row];
        let mut j = self.col;
        while j < len && !is_word(l[j]) { j += 1; }
        while j < len && is_word(l[j]) { j += 1; }
        self.col = j;
    }

    // ---- layout (soft wrap at word boundaries) -------------------------------
    pub fn layout(&self, width: usize) -> Vec<VRow> {
        let width = width.max(1);
        let mut rows = Vec::new();
        for (i, l) in self.lines.iter().enumerate() {
            let mut s = 0;
            while l.len() - s > width {
                let mut e = s + width;
                if let Some(p) = (s + 1..e).rev().find(|&p| l[p] == ' ') { e = p + 1; }
                rows.push(VRow { i, s, e, last: false });
                s = e;
            }
            rows.push(VRow { i, s, e: l.len(), last: true });
        }
        rows
    }

    fn cursor_index(&self, rows: &[VRow]) -> usize {
        rows.iter()
            .position(|r| r.i == self.row && self.col >= r.s && (self.col < r.e || r.last))
            .unwrap_or(rows.len() - 1)
    }

    fn vmove(&mut self, d: isize, clamp: bool) {
        let rows = self.layout(self.width);
        let k = self.cursor_index(&rows);
        let x = self.desired_x.unwrap_or(self.col - rows[k].s);
        let mut t = k as isize + d;
        if clamp { t = t.clamp(0, rows.len() as isize - 1); }
        if t < 0 { self.col = 0; self.desired_x = None; return; }
        if t as usize >= rows.len() { self.col = self.lines[self.row].len(); self.desired_x = None; return; }
        let r = rows[t as usize];
        let max = if r.last { r.e - r.s } else { r.e - r.s - 1 };
        self.row = r.i;
        self.col = r.s + x.min(max);
        self.desired_x = Some(x);
    }
    pub fn up(&mut self) { self.vmove(-1, false); }
    pub fn down(&mut self) { self.vmove(1, false); }
    pub fn page(&mut self, d: isize) { self.vmove(d * (self.height.max(2) as isize - 1), true); }

    pub fn view(&mut self, width: usize, height: usize) -> View {
        self.width = width;
        self.height = height;
        let rows = self.layout(width);
        let k = self.cursor_index(&rows);
        if k < self.scroll { self.scroll = k; }
        if k >= self.scroll + height { self.scroll = k + 1 - height; }
        self.scroll = self.scroll.min(rows.len().saturating_sub(height));
        let end = (self.scroll + height).min(rows.len());
        View { rows: rows[self.scroll..end].to_vec(), cy: k - self.scroll, cx: self.col - rows[k].s, total: rows.len() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn typ(ed: &mut Editor, s: &str) {
        for ch in s.chars() { if ch == '\n' { ed.newline() } else { ed.insert_text(&ch.to_string(), "type") } }
    }
    #[test] fn enter_adds_line() { let mut e = Editor::new(""); typ(&mut e, "hello\nworld"); assert_eq!(e.text(), "hello\nworld"); }
    #[test] fn bullets_continue_and_end() { let mut e = Editor::new(""); typ(&mut e, "- one\ntwo\n\nafter"); assert_eq!(e.text(), "- one\n- two\nafter"); }
    #[test] fn numbers_count_up() { let mut e = Editor::new(""); typ(&mut e, "1. a\nb\nc"); assert_eq!(e.text(), "1. a\n2. b\n3. c"); }
    #[test] fn checkbox_continues_unticked() { let mut e = Editor::new(""); typ(&mut e, "- [x] done\nnext"); assert_eq!(e.text(), "- [x] done\n- [ ] next"); }
    #[test] fn tab_nests_and_steps_out() {
        let mut e = Editor::new(""); typ(&mut e, "- a\n"); e.tab(); typ(&mut e, "b\n\nc");
        assert_eq!(e.text(), "- a\n  - b\n- c");
    }
    #[test] fn backspace_after_marker() { let mut e = Editor::new(""); typ(&mut e, "- "); e.backspace(); assert_eq!(e.text(), ""); }
    #[test] fn toggles() {
        let mut e = Editor::new("task"); e.toggle_bullet(); assert_eq!(e.text(), "- task");
        e.toggle_bullet(); assert_eq!(e.text(), "task");
        let mut e2 = Editor::new("1. a\nb"); e2.toggle_numbered(); assert_eq!(e2.text(), "1. a\n2. b");
        let mut e3 = Editor::new("thing"); e3.toggle_checkbox(); assert_eq!(e3.text(), "- [ ] thing");
        e3.toggle_checkbox(); assert_eq!(e3.text(), "- [x] thing");
    }
    #[test] fn paste_is_literal() { let mut e = Editor::new(""); e.insert_text("- a\r\n- b\r\n\tc", "paste"); assert_eq!(e.text(), "- a\n- b\n  c"); }
    #[test] fn paste_in_middle() { let mut e = Editor::new("AB"); e.col = 1; e.insert_text("x\ny", "paste"); assert_eq!(e.text(), "Ax\nyB"); assert_eq!((e.row, e.col), (1, 1)); }
    #[test] fn undo_redo() {
        let mut e = Editor::new(""); typ(&mut e, "abc\n"); e.toggle_bullet();
        e.undo(); assert_eq!(e.text(), "abc\n"); e.redo(); assert_eq!(e.text(), "abc\n- ");
    }
    #[test] fn wrap_and_vmove() {
        let mut e = Editor::new("aaaa bbbb cccc dddd"); e.width = 10;
        let rows = e.layout(10);
        let parts: Vec<String> = rows.iter().map(|r| e.lines[0][r.s..r.e].iter().collect()).collect();
        assert_eq!(parts, vec!["aaaa bbbb ", "cccc dddd"]);
        e.doc_start(); e.down(); assert_eq!(e.col, 10);
    }
    #[test] fn insert_around_cursor() { let mut e = Editor::new(""); e.insert_around("before\n", "\nafter"); e.insert_text("X", "type"); assert_eq!(e.text(), "before\nX\nafter"); }
    #[test] fn word_delete() { let mut e = Editor::new("hello big world"); e.delete_word_back(); assert_eq!(e.text(), "hello big "); }
    #[test] fn parse_list_rejects_non_lists() {
        assert!(parse_list(&"-x".chars().collect::<Vec<_>>()).is_none());
        assert!(parse_list(&"12345. a".chars().collect::<Vec<_>>()).is_none());
        assert!(parse_list(&"  10) a".chars().collect::<Vec<_>>()).is_some());
    }
}

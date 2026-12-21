//! Keyboard input: crossterm events mapped to simple keys, with paste detection.

use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use std::io;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum K {
    Char(char),
    Paste(String),
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Esc,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    /// Something happened (e.g. a resize) that only needs a redraw.
    Redraw,
    /// The mouse wheel (only where promptpad asks for mouse events: the chat).
    WheelUp,
    WheelDown,
    /// The left button pressed, dragged and let go at (column, row), counted from 0 at the top left.
    Click(u16, u16),
    Drag(u16, u16),
    Release(u16, u16),
}

#[derive(Clone, Debug)]
pub struct Key {
    pub k: K,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Key {
    pub fn new(k: K) -> Self { Key { k, ctrl: false, alt: false, shift: false } }
    /// Ctrl+Shift+Backspace (reported natively by the Windows console API and
    /// by CSI-u terminals) or Ctrl+Shift+Delete.
    pub fn is_clear_all(&self) -> bool { self.ctrl && self.shift && matches!(self.k, K::Backspace | K::Delete) }
    pub fn is_ctrl(&self, c: char) -> bool { self.ctrl && !self.alt && self.k == K::Char(c) }
    pub fn plain(&self) -> Option<char> {
        match self.k { K::Char(c) if !self.ctrl && !self.alt => Some(c), _ => None }
    }
}

fn map_key(ke: KeyEvent) -> Option<Key> {
    if ke.kind == KeyEventKind::Release { return None; }
    let m = ke.modifiers;
    let mut ctrl = m.contains(KeyModifiers::CONTROL);
    let mut alt = m.contains(KeyModifiers::ALT);
    let shift = m.contains(KeyModifiers::SHIFT);
    let k = match ke.code {
        KeyCode::Char(c) => {
            if ctrl && alt {
                // AltGr on Windows arrives as Ctrl+Alt: it is a typed character.
                ctrl = false;
                alt = false;
                K::Char(c)
            } else if ctrl {
                let lc = c.to_ascii_lowercase();
                if lc == 'h' { K::Backspace } else { K::Char(lc) }
            } else {
                K::Char(c)
            }
        }
        KeyCode::Enter => K::Enter,
        KeyCode::Tab => if shift { K::BackTab } else { K::Tab },
        KeyCode::BackTab => K::BackTab,
        KeyCode::Backspace => K::Backspace,
        KeyCode::Delete => K::Delete,
        KeyCode::Esc => K::Esc,
        KeyCode::Up => K::Up,
        KeyCode::Down => K::Down,
        KeyCode::Left => K::Left,
        KeyCode::Right => K::Right,
        KeyCode::Home => K::Home,
        KeyCode::End => K::End,
        KeyCode::PageUp => K::PageUp,
        KeyCode::PageDown => K::PageDown,
        KeyCode::F(n) => K::F(n),
        _ => return None,
    };
    Some(Key { k, ctrl, alt, shift })
}

#[cfg(test)]
pub fn map_for_test(ev: Event) -> Option<Key> { map(ev) }

fn map(ev: Event) -> Option<Key> {
    match ev {
        Event::Key(ke) => map_key(ke),
        Event::Paste(s) => Some(Key::new(K::Paste(s))),
        Event::Resize(..) => Some(Key::new(K::Redraw)),
        Event::Mouse(m) => match m.kind {
            MouseEventKind::ScrollUp => Some(Key::new(K::WheelUp)),
            MouseEventKind::ScrollDown => Some(Key::new(K::WheelDown)),
            MouseEventKind::Down(MouseButton::Left) => Some(Key::new(K::Click(m.column, m.row))),
            MouseEventKind::Drag(MouseButton::Left) => Some(Key::new(K::Drag(m.column, m.row))),
            MouseEventKind::Up(MouseButton::Left) => Some(Key::new(K::Release(m.column, m.row))),
            _ => None,
        },
        _ => None,
    }
}

fn is_text(k: &Key) -> bool { !k.ctrl && !k.alt && matches!(k.k, K::Char(_) | K::Enter | K::Tab) }

/// On Windows a paste arrives as a burst of ordinary key events. Nobody types
/// three keys within a few milliseconds, so a burst like that is a paste:
/// its Enters become plain line breaks and never trigger anything.
pub fn coalesce(evs: Vec<Key>) -> Vec<Key> {
    if evs.iter().filter(|k| is_text(k)).count() < 3 { return evs; }
    let mut out = Vec::new();
    let mut buf = String::new();
    for k in evs {
        if is_text(&k) {
            match k.k {
                K::Char(c) => buf.push(c),
                K::Enter => buf.push('\n'),
                K::Tab => buf.push('\t'),
                _ => {}
            }
        } else {
            if !buf.is_empty() { out.push(Key::new(K::Paste(std::mem::take(&mut buf)))); }
            out.push(k);
        }
    }
    if !buf.is_empty() { out.push(Key::new(K::Paste(buf))); }
    out
}

/// Wait up to `timeout` for input; returns every key available right now.
pub fn read_keys(timeout: Duration) -> io::Result<Vec<Key>> {
    if !event::poll(timeout)? { return Ok(vec![]); }
    let mut evs = Vec::new();
    let mut resizing = false;
    loop {
        let ev = event::read()?;
        if matches!(ev, Event::Resize(..)) {
            // The next frame starts from a cleared screen.
            crate::term::resized();
            resizing = true;
        }
        if let Some(k) = map(ev) { evs.push(k); }
        // Dragging a window edge sends a stream of resizes: wait for it to
        // settle a little, so one frame is drawn at the final size.
        let wait = Duration::from_millis(if resizing { 40 } else { 3 });
        if evs.len() > 500_000 || !event::poll(wait)? { break; }
    }
    Ok(coalesce(one_redraw(evs)))
}

/// Many resizes in one batch need one redraw, after the keys.
fn one_redraw(evs: Vec<Key>) -> Vec<Key> {
    let n = evs.len();
    let mut out: Vec<Key> = evs.into_iter().filter(|k| k.k != K::Redraw).collect();
    if out.len() < n { out.push(Key::new(K::Redraw)); }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ch(c: char) -> Key { Key::new(K::Char(c)) }
    #[test]
    fn bursts_become_pastes() {
        let out = coalesce(vec![ch('a'), Key::new(K::Enter), ch('b')]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].k, K::Paste("a\nb".into()));
    }
    #[test]
    fn single_keys_stay_keys() {
        let out = coalesce(vec![ch('a'), Key::new(K::Enter)]);
        assert_eq!(out.len(), 2);
    }
    #[test]
    fn ctrl_keys_split_a_burst() {
        let mut s = ch('s'); s.ctrl = true;
        let out = coalesce(vec![ch('a'), ch('b'), ch('c'), s]);
        assert_eq!(out.len(), 2);
        assert!(out[1].is_ctrl('s'));
    }
    #[test]
    fn clear_all_detection() {
        let k = map_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL | KeyModifiers::SHIFT)).unwrap();
        assert!(k.is_clear_all());
        let k = map_key(KeyEvent::new(KeyCode::Delete, KeyModifiers::CONTROL | KeyModifiers::SHIFT)).unwrap();
        assert!(k.is_clear_all());
        let k = map_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::CONTROL)).unwrap();
        assert!(!k.is_clear_all());
    }
    #[test]
    fn resizes_collapse_to_one_redraw() {
        let r = || Key::new(K::Redraw);
        let out = one_redraw(vec![r(), ch('a'), r(), r(), Key::new(K::Enter)]);
        assert_eq!(out.iter().map(|k| k.k.clone()).collect::<Vec<_>>(), vec![K::Char('a'), K::Enter, K::Redraw]);
        assert_eq!(one_redraw(vec![ch('a')]).len(), 1);
        assert_eq!(map(Event::Resize(40, 10)).map(|k| k.k), Some(K::Redraw));
    }
    #[test]
    fn altgr_types_a_character() {
        let k = map_key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT)).unwrap();
        assert_eq!(k.plain(), Some('@'));
    }
}

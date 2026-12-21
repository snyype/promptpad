//! Entering and leaving the full-screen terminal mode.

use crossterm::{cursor, event, execute, terminal};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

static ENHANCED: AtomicBool = AtomicBool::new(false);
static MOUSE: AtomicBool = AtomicBool::new(false);

/// Ask the terminal for mouse wheel, click and drag events (Shift+drag still uses the terminal's own selection).
pub fn mouse(on: bool) {
    if MOUSE.swap(on, Ordering::SeqCst) == on { return; }
    let mut o = io::stdout();
    let _ = if on { execute!(o, event::EnableMouseCapture) } else { execute!(o, event::DisableMouseCapture) };
}

/// The size of the last frame drawn; (0, 0) until the first one, after `enter`
/// and after a resize, so the next frame starts from a cleared screen.
static LAST_W: AtomicUsize = AtomicUsize::new(0);
static LAST_H: AtomicUsize = AtomicUsize::new(0);

/// The window was resized: the next frame clears the whole screen first, so
/// nothing the terminal reflowed or left behind at the old size survives.
pub fn resized() {
    LAST_W.store(0, Ordering::SeqCst);
    LAST_H.store(0, Ordering::SeqCst);
}

/// The size to draw the next frame at, and whether it needs a full clear
/// (first frame, or the size changed since the last one).
pub fn frame_size() -> (usize, usize, bool) {
    let (w, h) = size();
    (w, h, note_size(w, h))
}

/// Remember the size of the frame about to be drawn; true if it differs from the last.
fn note_size(w: usize, h: usize) -> bool {
    let old_w = LAST_W.swap(w, Ordering::SeqCst);
    let old_h = LAST_H.swap(h, Ordering::SeqCst);
    old_w != w || old_h != h
}

/// One frame as terminal output: every row is cut or padded to `w - 1`
/// columns (the last column stays empty, so nothing can wrap or scroll even
/// where autowrap is on), control characters become spaces, and with `clear`
/// the whole screen is wiped first in the same write (no flicker).
pub fn frame(rows: &[String], cursor: Option<(usize, usize)>, w: usize, h: usize, clear: bool) -> String {
    let mut s = String::from("\x1b[?25l");
    if clear { s.push_str("\x1b[0m\x1b[2J"); }
    for y in 0..h {
        let row = rows.get(y).map(|s| s.as_str()).unwrap_or("");
        let row = if row.chars().any(|c| c.is_control() && c != '\x1b') {
            std::borrow::Cow::Owned(row.chars().map(|c| if c.is_control() && c != '\x1b' { ' ' } else { c }).collect::<String>())
        } else {
            std::borrow::Cow::Borrowed(row)
        };
        s.push_str(&format!("\x1b[{};1H{}\x1b[0m\x1b[K", y + 1, crate::style::fit(&row, w.saturating_sub(1))));
    }
    if let Some((x, y)) = cursor {
        s.push_str(&format!("\x1b[{};{}H\x1b[?25h", y.min(h.saturating_sub(1)) + 1, x.min(w.saturating_sub(1)) + 1));
    }
    s
}

pub fn enter() -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let mut o = io::stdout();
    resized();
    // Autowrap off while promptpad owns the screen: a row that's too wide is
    // cut at the edge instead of spilling onto the next line or scrolling.
    execute!(o, terminal::EnterAlternateScreen, terminal::DisableLineWrap, terminal::Clear(terminal::ClearType::All))?;
    // Bracketed paste and the kitty keyboard protocol (which reports
    // Ctrl+Shift+Backspace) on terminals that support them. Windows reports
    // modifiers natively, and its paste bursts are handled in input.rs.
    #[cfg(not(windows))]
    {
        let _ = execute!(o, event::EnableBracketedPaste);
        if matches!(terminal::supports_keyboard_enhancement(), Ok(true)) {
            let flags = event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES;
            if execute!(o, event::PushKeyboardEnhancementFlags(flags)).is_ok() { ENHANCED.store(true, Ordering::SeqCst); }
        }
    }
    Ok(())
}

pub fn leave() {
    let mut o = io::stdout();
    mouse(false);
    if ENHANCED.swap(false, Ordering::SeqCst) { let _ = execute!(o, event::PopKeyboardEnhancementFlags); }
    #[cfg(not(windows))]
    let _ = execute!(o, event::DisableBracketedPaste);
    let _ = write!(o, "\x1b[0m");
    let _ = execute!(o, terminal::EnableLineWrap, cursor::Show, terminal::LeaveAlternateScreen);
    let _ = terminal::disable_raw_mode();
}

/// Wait for one key press (outside the full-screen mode).
pub fn wait_key() -> io::Result<()> {
    terminal::enable_raw_mode()?;
    while event::poll(Duration::from_millis(0))? { let _ = event::read()?; }
    loop {
        if let event::Event::Key(k) = event::read()? {
            if k.kind != event::KeyEventKind::Release { break; }
        }
    }
    terminal::disable_raw_mode()
}

pub fn size() -> (usize, usize) {
    #[cfg(test)]
    if let Some((w, h)) = std::env::var("PP_TEST_SIZE").ok().and_then(|s| { let (w, h) = s.split_once('x')?; Some((w.parse().ok()?, h.parse().ok()?)) }) { return (w, h); }
    terminal::size().map(|(w, h)| (w as usize, h as usize)).unwrap_or((80, 24))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{strip, vlen};

    /// The rows of a frame as the terminal would get them, by line.
    fn rows_of(f: &str) -> Vec<String> {
        let mut out = vec![];
        for y in 1.. {
            let Some(i) = f.find(&format!("\x1b[{y};1H")) else { break };
            let rest = &f[i + format!("\x1b[{y};1H").len()..];
            let end = rest.find("\x1b[0m\x1b[K").expect("each row ends by clearing the line");
            out.push(rest[..end].to_string());
        }
        out
    }

    #[test]
    fn every_row_fits_and_leaves_the_last_column_free() {
        let rows = vec![
            "x".repeat(200),
            "日本語のテキスト".repeat(10),
            format!("ok ✅ {}", "🚀".repeat(50)),
            "tab\there\r\nand a newline".into(),
            crate::style::red(&"colored ".repeat(30)),
        ];
        for w in [1, 2, 3, 10, 41, 80] {
            let f = frame(&rows, Some((500, 500)), w, 6, false);
            let out = rows_of(&f);
            assert_eq!(out.len(), 6);
            for r in &out {
                assert!(vlen(r) <= w.saturating_sub(1), "w={w}: {:?} is {} wide", strip(r), vlen(r));
                assert!(!strip(r).chars().any(|c| c.is_control()), "no control characters reach the terminal");
            }
            assert!(f.ends_with(&format!("\x1b[6;{}H\x1b[?25h", w)), "cursor stays on screen");
        }
    }

    #[test]
    fn a_new_size_clears_the_screen() {
        let f = frame(&["hi".to_string()], None, 20, 3, true);
        assert!(f.contains("\x1b[2J"));
        assert!(!frame(&["hi".to_string()], None, 20, 3, false).contains("\x1b[2J"));
    }

    #[test]
    fn resize_and_size_changes_force_a_clear() {
        // One test: these share the process-wide last frame size.
        resized();
        assert!(note_size(50, 10), "first frame clears");
        assert!(!note_size(50, 10), "same size: no clear");
        resized();
        assert!(note_size(50, 10), "after a resize event");
        assert!(note_size(30, 10), "narrower");
        assert!(!note_size(30, 10));
        assert!(note_size(30, 12), "taller");
    }
}

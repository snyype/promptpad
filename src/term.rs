//! Entering and leaving the full-screen terminal mode.

use crossterm::{cursor, event, execute, terminal};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static ENHANCED: AtomicBool = AtomicBool::new(false);
static MOUSE: AtomicBool = AtomicBool::new(false);

/// Ask the terminal for mouse wheel events (Shift+drag still selects text).
pub fn mouse(on: bool) {
    if MOUSE.swap(on, Ordering::SeqCst) == on { return; }
    let mut o = io::stdout();
    let _ = if on { execute!(o, event::EnableMouseCapture) } else { execute!(o, event::DisableMouseCapture) };
}

pub fn enter() -> io::Result<()> {
    terminal::enable_raw_mode()?;
    let mut o = io::stdout();
    execute!(o, terminal::EnterAlternateScreen, terminal::Clear(terminal::ClearType::All))?;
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
    let _ = execute!(o, cursor::Show, terminal::LeaveAlternateScreen);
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

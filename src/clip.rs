//! Copy text to the system clipboard: through the terminal (OSC 52, which also
//! works over SSH) and through the desktop's own tool when there is one.

use std::io::Write;
use std::process::{Command, Stdio};

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() { out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char); } else { out.push('='); }
        }
    }
    out
}

/// The clipboard tools to try on this system, best first.
fn tools() -> Vec<(&'static str, &'static [&'static str])> {
    if cfg!(target_os = "macos") { return vec![("pbcopy", &[])]; }
    if cfg!(windows) { return vec![("clip", &[])]; }
    let mut v: Vec<(&str, &[&str])> = vec![];
    if std::env::var_os("WAYLAND_DISPLAY").is_some() { v.push(("wl-copy", &[])); }
    v.push(("xclip", &["-selection", "clipboard"]));
    v.push(("xsel", &["--clipboard", "--input"]));
    v
}

/// Put `text` on the clipboard. True when a desktop tool took it; the
/// terminal is asked as well, so most terminals get it either way.
pub fn copy(text: &str) -> bool {
    let mut o = std::io::stdout();
    let _ = write!(o, "\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let _ = o.flush();
    for (cmd, args) in tools() {
        let Ok(mut child) = Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { continue };
        let wrote = child.stdin.take().map(|mut s| s.write_all(text.as_bytes()).is_ok()).unwrap_or(false);
        // Some tools (wl-copy, xclip) stay around to serve the clipboard: reap them later.
        std::thread::spawn(move || { let _ = child.wait(); });
        if wrote { return true; }
    }
    false
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64("héllo wörld".as_bytes()), "aMOpbGxvIHfDtnJsZA==");
    }
}

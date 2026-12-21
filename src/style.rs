//! ANSI colors and width-aware string helpers.

fn sty(open: u8, close: u8, s: &str) -> String {
    format!("\x1b[{open}m{s}\x1b[{close}m")
}
pub fn bold(s: &str) -> String { sty(1, 22, s) }
pub fn inv(s: &str) -> String { sty(7, 27, s) }
pub fn red(s: &str) -> String { sty(31, 39, s) }
pub fn green(s: &str) -> String { sty(32, 39, s) }
pub fn yellow(s: &str) -> String { sty(33, 39, s) }
pub fn magenta(s: &str) -> String { sty(35, 39, s) }
pub fn cyan(s: &str) -> String { sty(36, 39, s) }
pub fn gray(s: &str) -> String { sty(90, 39, s) }

/// Remove ANSI escape sequences.
pub fn strip(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' && it.peek() == Some(&'[') {
            it.next();
            for d in it.by_ref() {
                if d.is_ascii_alphabetic() || d == '~' { break; }
            }
            continue;
        }
        out.push(c);
    }
    out
}

/// Wide (two-column) code points: East Asian Wide/Fullwidth and emoji shown as
/// emoji by default. Sorted, inclusive.
const WIDE: &[(u32, u32)] = &[
    (0x1100, 0x115F), (0x231A, 0x231B), (0x2329, 0x232A), (0x23E9, 0x23EC), (0x23F0, 0x23F0),
    (0x23F3, 0x23F3), (0x25FD, 0x25FE), (0x2614, 0x2615), (0x2648, 0x2653), (0x267F, 0x267F),
    (0x2693, 0x2693), (0x26A1, 0x26A1), (0x26AA, 0x26AB), (0x26BD, 0x26BE), (0x26C4, 0x26C5),
    (0x26CE, 0x26CE), (0x26D4, 0x26D4), (0x26EA, 0x26EA), (0x26F2, 0x26F3), (0x26F5, 0x26F5),
    (0x26FA, 0x26FA), (0x26FD, 0x26FD), (0x2705, 0x2705), (0x270A, 0x270B), (0x2728, 0x2728),
    (0x274C, 0x274C), (0x274E, 0x274E), (0x2753, 0x2755), (0x2757, 0x2757), (0x2795, 0x2797),
    (0x27B0, 0x27B0), (0x27BF, 0x27BF), (0x2B1B, 0x2B1C), (0x2B50, 0x2B50), (0x2B55, 0x2B55),
    (0x2E80, 0x303E), (0x3041, 0x33FF), (0x3400, 0x4DBF), (0x4E00, 0x9FFF), (0xA000, 0xA4CF),
    (0xA960, 0xA97F), (0xAC00, 0xD7A3), (0xF900, 0xFAFF), (0xFE10, 0xFE19), (0xFE30, 0xFE6F),
    (0xFF00, 0xFF60), (0xFFE0, 0xFFE6), (0x16FE0, 0x16FE4), (0x17000, 0x18AFF), (0x1B000, 0x1B2FF),
    (0x1F004, 0x1F004), (0x1F0CF, 0x1F0CF), (0x1F18E, 0x1F18E), (0x1F191, 0x1F19A), (0x1F200, 0x1F202),
    (0x1F210, 0x1F23B), (0x1F240, 0x1F248), (0x1F250, 0x1F251), (0x1F260, 0x1F265), (0x1F300, 0x1F320),
    (0x1F32D, 0x1F335), (0x1F337, 0x1F37C), (0x1F37E, 0x1F393), (0x1F3A0, 0x1F3CA), (0x1F3CF, 0x1F3D3),
    (0x1F3E0, 0x1F3F0), (0x1F3F4, 0x1F3F4), (0x1F3F8, 0x1F3FA), (0x1F400, 0x1F43E), (0x1F440, 0x1F440),
    (0x1F442, 0x1F4FC), (0x1F4FF, 0x1F53D), (0x1F54B, 0x1F54E), (0x1F550, 0x1F567), (0x1F57A, 0x1F57A),
    (0x1F595, 0x1F596), (0x1F5A4, 0x1F5A4), (0x1F5FB, 0x1F64F), (0x1F680, 0x1F6C5), (0x1F6CC, 0x1F6CC),
    (0x1F6D0, 0x1F6D2), (0x1F6D5, 0x1F6D7), (0x1F6DC, 0x1F6DF), (0x1F6EB, 0x1F6EC), (0x1F6F4, 0x1F6FC),
    (0x1F7E0, 0x1F7EB), (0x1F7F0, 0x1F7F0), (0x1F90C, 0x1F93A), (0x1F93C, 0x1F945), (0x1F947, 0x1F9FF),
    (0x1FA70, 0x1FAFF), (0x20000, 0x2FFFD), (0x30000, 0x3FFFD),
];

/// Code points that take no column of their own: combining marks, joiners,
/// variation selectors, skin-tone modifiers. Sorted, inclusive.
const ZERO: &[(u32, u32)] = &[
    (0x0300, 0x036F), (0x0483, 0x0489), (0x0591, 0x05BD), (0x0610, 0x061A), (0x064B, 0x065F),
    (0x0E31, 0x0E31), (0x0E34, 0x0E3A), (0x0E47, 0x0E4E), (0x1AB0, 0x1AFF), (0x1DC0, 0x1DFF),
    (0x200B, 0x200F), (0x2028, 0x202E), (0x2060, 0x2064), (0x20D0, 0x20FF), (0xFE00, 0xFE0F),
    (0xFE20, 0xFE2F), (0xFEFF, 0xFEFF), (0x1F3FB, 0x1F3FF), (0xE0000, 0xE007F), (0xE0100, 0xE01EF),
];

fn in_table(t: &[(u32, u32)], c: u32) -> bool {
    t.binary_search_by(|&(a, z)| if z < c { std::cmp::Ordering::Less } else if a > c { std::cmp::Ordering::Greater } else { std::cmp::Ordering::Equal }).is_ok()
}

/// Columns a character takes in the terminal: 0, 1 or 2. Control characters
/// count as one: the screen writer shows them as a space.
pub fn cw(c: char) -> usize {
    let u = c as u32;
    if u < 0x300 { return 1; }
    if in_table(ZERO, u) { 0 } else if in_table(WIDE, u) { 2 } else { 1 }
}

/// Visible width in terminal columns (escape sequences take none).
pub fn vlen(s: &str) -> usize { strip(s).chars().map(cw).sum() }

/// Pad or truncate a possibly colored string to exactly `w` visible columns.
pub fn fit(s: &str, w: usize) -> String {
    if w == 0 { return String::new(); }
    let n = vlen(s);
    if n <= w { return format!("{s}{}", " ".repeat(w - n)); }
    let mut res = String::new();
    let mut count = 0;
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' && it.peek() == Some(&'[') {
            res.push(c);
            res.push(it.next().unwrap());
            for d in it.by_ref() {
                res.push(d);
                if d.is_ascii_alphabetic() || d == '~' { break; }
            }
            continue;
        }
        // Leave one column for the "…".
        if count + cw(c) > w - 1 { break; }
        res.push(c);
        count += cw(c);
    }
    res.push_str("\x1b[0m…");
    // A wide character that didn't fit leaves a gap: pad it.
    res.push_str(&" ".repeat(w - 1 - count));
    res
}

/// Hard-wrap plain text to `width` columns, keeping blank lines.
pub fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        if line.is_empty() { out.push(String::new()); continue; }
        let mut cur = String::new();
        let mut n = 0;
        for c in line.chars() {
            let k = cw(c);
            if n + k > width && n > 0 { out.push(std::mem::take(&mut cur)); n = 0; }
            cur.push(c);
            n += k;
        }
        if !cur.is_empty() { out.push(cur); }
    }
    out
}

/// Left and right text on one line, the gap filled with `fill`.
pub fn join_lr(l: &str, r: &str, w: usize, fill: char) -> String {
    let used = vlen(l) + vlen(r);
    if used + 1 > w { return fit(l, w); }
    let gap: String = std::iter::repeat(fill).take(w - used).collect();
    let gap = if fill == ' ' { gap } else { edge(&gap) };
    format!("{l}{gap}{r}")
}

pub fn hints_line(hints: &[(&str, &str)], w: usize) -> String {
    let mut s = String::new();
    let mut n = 0;
    for (k, l) in hints {
        let piece = format!("{}{} {}", if n > 0 { "   " } else { " " }, bold(&cyan(k)), gray(l));
        let len = vlen(&piece);
        if n + len > w { break; }
        s.push_str(&piece);
        n += len;
    }
    s
}

/// Highlight {{placeholders}} in yellow.
// The agent's commands and skills, so a /name in a prompt can stand out.
#[cfg(not(test))]
static COMMANDS: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

// Tests run in parallel, one thread each: give each its own list, so a test
// that renders a screen (and reloads the commands) can't clear another's.
#[cfg(test)]
thread_local! { static COMMANDS: std::sync::RwLock<Vec<String>> = const { std::sync::RwLock::new(Vec::new()) }; }

fn with_commands<R>(f: impl FnOnce(&std::sync::RwLock<Vec<String>>) -> R) -> R {
    #[cfg(not(test))] { f(&COMMANDS) }
    #[cfg(test)] { COMMANDS.with(|c| f(c)) }
}

pub fn set_commands(names: Vec<String>) {
    with_commands(|c| if let Ok(mut g) = c.write() { *g = names.into_iter().map(|n| n.to_lowercase()).collect(); });
}

/// Cyan on a dark chip. Same width as the text, so cursors and wrapping stay put.
pub fn chip(s: &str) -> String { format!("\x1b[36;48;5;236m{s}\x1b[39;49m") }

/// Where each known /command or /skill sits in `t`: byte ranges, slash included.
pub fn command_spans(t: &str) -> Vec<(usize, usize)> {
    with_commands(|c| match c.read() { Ok(known) => spans_of(t, &known), Err(_) => vec![] })
}

fn spans_of(t: &str, known: &[String]) -> Vec<(usize, usize)> {
    if known.is_empty() { return vec![]; }
    let b = t.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let starts = b[i] == b'/' && (i == 0 || b[i - 1].is_ascii_whitespace() || b[i - 1] == b'(');
        if starts {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || matches!(b[j], b':' | b'_' | b'-')) { j += 1; }
            // "/usr/bin" is a path, not a command.
            let ends = j == b.len() || !(b[j] == b'/' || b[j].is_ascii_alphanumeric());
            let name = t[i + 1..j].trim_end_matches([':', '-']).to_lowercase();
            if j > i + 1 && ends && known.contains(&name) { out.push((i, i + 1 + name.len())); i = j; continue; }
        }
        i += 1;
    }
    out
}

fn mark_commands(t: &str) -> String {
    let spans = command_spans(t);
    if spans.is_empty() { return t.to_string(); }
    let mut out = String::new();
    let mut at = 0;
    for (a, z) in spans { out.push_str(&t[at..a]); out.push_str(&chip(&t[a..z])); at = z; }
    out.push_str(&t[at..]);
    out
}

pub fn hl(t: &str) -> String {
    let marked = mark_commands(t);
    let mut out = String::new();
    let mut rest = marked.as_str();
    while let Some(i) = rest.find("{{") {
        match rest[i + 2..].find("}}") {
            Some(j) if rest[i + 2..i + 2 + j].trim().chars().all(|c| c.is_alphanumeric() || c == '_') && j > 0 => {
                out.push_str(&rest[..i]);
                out.push_str(&yellow(&rest[i..i + 4 + j]));
                rest = &rest[i + 4 + j..];
            }
            _ => {
                out.push_str(&rest[..i + 2]);
                rest = &rest[i + 2..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn short_path(p: &str, max: usize) -> String {
    let home = crate::store::home_dir().to_string_lossy().into_owned();
    let mut s = p.to_string();
    let starts = if cfg!(windows) { s.to_lowercase().starts_with(&home.to_lowercase()) } else { s.starts_with(&home) };
    if !home.is_empty() && starts { s = format!("~{}", &s[home.len()..]); }
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max && max > 1 {
        let tail: String = chars[chars.len() - (max - 1)..].iter().collect();
        s = format!("…{tail}");
    }
    s
}

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in s.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    let out = out.trim_matches('-').to_string();
    out.chars().take(40).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fit_pads_and_truncates() {
        assert_eq!(fit("ab", 4), "ab  ");
        assert_eq!(vlen(&fit(&red("abcdef"), 4)), 4);
    }
    #[test]
    fn wide_characters_take_two_columns() {
        assert_eq!(vlen("abc"), 3);
        assert_eq!(vlen("日本"), 4);
        assert_eq!(vlen("✅ done 🚀"), 10);
        assert_eq!(vlen("e\u{301}"), 1, "combining accent");
        assert_eq!(vlen("─│…●◆›↑✓⏺"), 9, "the UI's own symbols stay narrow");
        // Cut in the middle of a wide character: padded, never wider.
        for w in 1..12 {
            assert_eq!(vlen(&fit("日本語のテキスト", w)), w, "w={w}");
            assert_eq!(vlen(&fit("ab🚀🚀🚀🚀", w)), w, "w={w}");
        }
        assert_eq!(vlen(&join_lr("日本語", "右", 20, '─')), 20);
    }
    #[test]
    fn wrap_plain_measures_columns() {
        assert_eq!(wrap_plain("abcdef", 4), ["abcd", "ef"]);
        assert_eq!(wrap_plain("a\n\nb", 4), ["a", "", "b"]);
        let l = wrap_plain("日本語のテキストです", 5);
        assert!(l.iter().all(|x| vlen(x) <= 5), "{l:?}");
        assert_eq!(l.concat(), "日本語のテキストです");
        assert_eq!(wrap_plain("日本", 1), ["日", "本"], "a wide char in a 1-column wrap still moves on");
    }
    #[test]
    fn slug_works() {
        assert_eq!(slug("  My Cool Thing! "), "my-cool-thing");
    }
    #[test]
    fn commands_stand_out() {
        set_commands(vec!["dataviz".into(), "team:check".into()]);
        let t = "use /dataviz, then /team:check. Not /usr/bin or a/dataviz or /unknown";
        let spans: Vec<&str> = command_spans(t).iter().map(|&(a, z)| &t[a..z]).collect();
        assert_eq!(spans, ["/dataviz", "/team:check"]);
        assert_eq!(strip(&hl(t)), t, "same text, same width");
        set_commands(vec![]);
    }

    #[test]
    fn hl_marks_placeholders() {
        assert_eq!(strip(&hl("a {{prompt}} b {{ x")), "a {{prompt}} b {{ x");
        assert!(hl("{{prompt}}").contains("\x1b[33m"));
    }
}

/// A removed line of a diff: red on a dark red band as wide as `w`.
pub fn diff_del(s: &str, w: usize) -> String { format!("\x1b[91;48;5;52m{}\x1b[39;49m", pad(s, w)) }
/// An added line of a diff: green on a dark green band as wide as `w`.
pub fn diff_add(s: &str, w: usize) -> String { format!("\x1b[92;48;5;22m{}\x1b[39;49m", pad(s, w)) }
fn pad(s: &str, w: usize) -> String { let n = vlen(s); if n >= w { s.to_string() } else { format!("{s}{}", " ".repeat(w - n)) } }

// ---- the border colour ---------------------------------------------------------------

thread_local! {
    /// The colour promptpad's borders take while the editor or a chat is drawn: it shows
    /// the access mode (0: plain gray, 1: red, 2: magenta, 3: cyan).
    static EDGE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// A border piece, in the current border colour.
pub fn edge(s: &str) -> String {
    match edge_code() { 1 => red(s), 2 => magenta(s), 3 => cyan(s), _ => gray(s) }
}

/// The border colour now: 0 while it's the usual gray.
pub fn edge_code() -> u8 { EDGE.with(|e| e.get()) }

/// Borders take colour `code` until this is dropped.
pub struct EdgeGuard;
impl EdgeGuard {
    pub fn new(code: u8) -> EdgeGuard { EDGE.with(|e| e.set(code)); EdgeGuard }
}
impl Drop for EdgeGuard {
    fn drop(&mut self) { EDGE.with(|e| e.set(0)); }
}

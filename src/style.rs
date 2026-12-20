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

/// Visible width (one column per char).
pub fn vlen(s: &str) -> usize { strip(s).chars().count() }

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
        if count >= w - 1 { break; }
        res.push(c);
        count += 1;
    }
    res.push_str("\x1b[0m…");
    res
}

/// Hard-wrap plain text to `width` columns, keeping blank lines.
pub fn wrap_plain(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() { out.push(String::new()); continue; }
        for chunk in chars.chunks(width) { out.push(chunk.iter().collect()); }
    }
    out
}

/// Left and right text on one line, the gap filled with `fill`.
pub fn join_lr(l: &str, r: &str, w: usize, fill: char) -> String {
    let used = vlen(l) + vlen(r);
    if used + 1 > w { return fit(l, w); }
    let gap: String = std::iter::repeat(fill).take(w - used).collect();
    let gap = if fill == ' ' { gap } else { gray(&gap) };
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
static COMMANDS: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

/// Tests that change the known commands take this first: they share one list.
#[cfg(test)]
pub static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn set_commands(names: Vec<String>) {
    if let Ok(mut g) = COMMANDS.write() { *g = names.into_iter().map(|n| n.to_lowercase()).collect(); }
}

/// Cyan on a dark chip. Same width as the text, so cursors and wrapping stay put.
pub fn chip(s: &str) -> String { format!("\x1b[36;48;5;236m{s}\x1b[39;49m") }

/// Where each known /command or /skill sits in `t`: byte ranges, slash included.
pub fn command_spans(t: &str) -> Vec<(usize, usize)> {
    let Ok(known) = COMMANDS.read() else { return vec![] };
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
    fn slug_works() {
        assert_eq!(slug("  My Cool Thing! "), "my-cool-thing");
    }
    #[test]
    fn commands_stand_out() {
        let _g = TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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

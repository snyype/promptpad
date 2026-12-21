//! Markdown in replies: headings, **bold**, `code`, lists, quotes, rules,
//! code blocks and tables, wrapped to the chat width on what is shown (the
//! markers take no room).

use super::table::{self, inline, paint, wrap};
use crate::style::{cyan, gray, wrap_plain};

/// A list item's marker: ("• " or "3. ", the text after it), for "- x", "* x", "+ x", "3. x", "3) x".
fn list_item(t: &str) -> Option<(String, &str)> {
    for b in ["- ", "* ", "+ "] {
        if let Some(rest) = t.strip_prefix(b) { return Some(("• ".into(), rest)); }
    }
    let digits = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if (1..=3).contains(&digits) {
        let rest = &t[digits..];
        if let Some(r) = rest.strip_prefix(". ").or_else(|| rest.strip_prefix(") ")) { return Some((format!("{}. ", &t[..digits]), r)); }
    }
    None
}

fn is_rule(t: &str) -> bool {
    let t = t.trim();
    t.len() >= 3 && ["-", "*", "_"].iter().any(|m| t.chars().all(|c| c.to_string() == *m || c == ' ') && t.contains(m))
}

/// Wrap `text` (inline markdown) to `w` columns behind `first` on the first
/// line and `rest` on the others. `strong` makes all of it bold.
fn block(out: &mut Vec<String>, text: &str, w: usize, first: &str, rest: &str, strong: bool) {
    let lead = crate::style::vlen(first);
    let cells = inline(text);
    for (i, line) in wrap(&cells, w.saturating_sub(lead).max(8)).iter().enumerate() {
        out.push(format!("{}{}", if i == 0 { first } else { rest }, paint(line, strong)));
    }
}

/// A finished task's text, grayed.
fn reply_lines_plain(text: &str, w: usize, first: &str, rest: &str) -> Vec<String> {
    let lead = crate::style::vlen(first);
    wrap_plain(text, w.saturating_sub(lead).max(8)).iter().enumerate().map(|(i, l)| format!("{}{}", if i == 0 { first } else { rest }, gray(l))).collect()
}

/// What a reply row holds, so a mouse copy can give back what was written:
/// a code block's "┌ lang" and "└" rows are left out, its "│ " gutter is
/// dropped, and a code line wrapped onto more rows comes back as one line.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Row { Text, Fence, Code, CodeCont }

/// A reply as styled lines, each at most `w` columns wide, with what each holds.
pub fn reply_rows(text: &str, w: usize) -> Vec<(String, Row)> {
    let lines: Vec<&str> = text.trim_end().split('\n').collect();
    let mut out = vec![];
    let mut kinds = vec![];
    let mut code = false;
    // A ```diff block: removed lines red, added lines green, like a file change.
    let mut diff = false;
    let mut i = 0;
    while i < lines.len() {
        let raw = lines[i];
        let t = raw.trim_start();
        if t.starts_with("```") {
            code = !code;
            let lang = t.trim_start_matches('`').trim();
            diff = code && matches!(lang.to_lowercase().as_str(), "diff" | "patch");
            out.push(gray(&if code && !lang.is_empty() { format!("┌ {lang}") } else if code { "┌".to_string() } else { "└".to_string() }));
            kinds.resize(out.len() - 1, Row::Text);
            kinds.push(Row::Fence);
            i += 1;
            continue;
        }
        if code {
            for (j, l) in wrap_plain(raw, w.saturating_sub(2)).into_iter().enumerate() {
                let cw = w.saturating_sub(2);
                let body = if !diff { cyan(&l) }
                    else if raw.starts_with('+') && !raw.starts_with("+++") { crate::style::diff_add(&l, cw) }
                    else if raw.starts_with('-') && !raw.starts_with("---") { crate::style::diff_del(&l, cw) }
                    else if raw.starts_with("@@") { cyan(&l) }
                    else { gray(&l) };
                out.push(format!("{}{body}", gray("│ ")));
                kinds.resize(out.len() - 1, Row::Text);
                kinds.push(if j == 0 { Row::Code } else { Row::CodeCont });
            }
            i += 1;
            continue;
        }
        if let Some((rows, used)) = table::at(&lines[i..], w) {
            out.extend(rows);
            i += used;
            continue;
        }
        i += 1;
        if t.is_empty() { out.push(String::new()); continue; }
        let indent = " ".repeat((raw.len() - t.len()).min(8));
        let hashes = t.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
            block(&mut out, t[hashes..].trim(), w, "", "", true);
        } else if is_rule(t) {
            out.push(gray(&"─".repeat(w.min(40))));
        } else if let Some(q) = t.strip_prefix('>') {
            let bar = gray("│ ");
            block(&mut out, q.trim_start(), w, &bar, &bar, false);
        } else if let Some((done, rest)) = list_item(t).map(|(_, r)| r).or(Some(t)).filter(|c| c.starts_with('[')).and_then(crate::tasks::checkbox) {
            // A task list: "- [x] done", "[ ] to do".
            let mark = if done { crate::style::green("☑ ") } else { "☐ ".to_string() };
            let first = format!("{indent}{mark}");
            let hang = " ".repeat(indent.len() + 2);
            if done { out.extend(reply_lines_plain(rest, w, &first, &hang)); } else { block(&mut out, rest, w, &first, &hang, false); }
        } else if let Some((mark, rest)) = list_item(t) {
            let first = format!("{indent}{}", cyan(&mark));
            let hang = " ".repeat(indent.len() + mark.chars().count());
            block(&mut out, rest, w, &first, &hang, false);
        } else {
            block(&mut out, t, w, &indent, &indent, false);
        }
    }
    // A reply still streaming in may stop inside a code block: nothing to close yet.
    kinds.resize(out.len(), Row::Text);
    out.into_iter().zip(kinds).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{strip, vlen};

    fn reply_lines(t: &str, w: usize) -> Vec<String> { reply_rows(t, w).into_iter().map(|(l, _)| l).collect() }

    fn show(t: &str, w: usize) -> Vec<String> { reply_lines(t, w).iter().map(|l| strip(l)).collect() }

    #[test]
    fn inline_markers_are_hidden() {
        let src = "**Status**\n- `GET /api/example`\n- `Get some exaple.\n\n`is_admin=true`";
        assert_eq!(show(src, 60), vec!["Status", "• GET /api/example", "• `Get some exaple.", "", "is_admin=true"]);
        let styled = reply_lines(src, 60);
        assert!(styled[0].contains("\x1b[1m"), "bold: {:?}", styled[0]);
        assert!(styled[4].contains("\x1b[36;48;5;236mis_admin=true"), "code sits on a chip: {:?}", styled[4]);
    }

    #[test]
    fn headings_lists_quotes_rules() {
        let src = "## Plan\n1. first\n  - nested\n> quoted\n---\nplain";
        assert_eq!(show(src, 60), vec!["Plan", "1. first", "  • nested", "│ quoted", &"─".repeat(40), "plain"]);
    }

    #[test]
    fn list_items_wrap_under_their_text() {
        let lines = show("- one two three four five six seven", 16);
        assert_eq!(lines[0], "• one two three");
        assert!(lines[1..].iter().all(|l| l.starts_with("  ") && !l.starts_with("   ")), "{lines:?}");
        assert!(reply_lines("- one two three four five six seven", 16).iter().all(|l| vlen(l) <= 16));
    }

    #[test]
    fn task_lists() {
        assert_eq!(show("- [x] Add a login page\n[ ] Add signup\n[✓] Write tests", 60), vec!["☑ Add a login page", "☐ Add signup", "☑ Write tests"]);
    }

    #[test]
    fn diff_blocks_are_red_and_green() {
        let rows = reply_rows("```diff\n-**Enter adds a line.**\n+**Enter adds a line. (demo)**\n context\n```", 60);
        assert!(rows[1].0.contains("48;5;52m-**Enter"), "removed: red band {:?}", rows[1].0);
        assert!(rows[2].0.contains("48;5;22m+**Enter"), "added: green band {:?}", rows[2].0);
        assert!(!rows[3].0.contains("48;5;"), "context stays plain");
        let plain = reply_rows("```\n-x\n```", 60);
        assert!(!plain[1].0.contains("48;5;"), "only diff blocks are colored");
    }

    #[test]
    fn code_blocks_are_kept_as_written() {
        let src = "```rust\nlet **x** = 1;\n```";
        assert_eq!(show(src, 60), vec!["┌ rust", "│ let **x** = 1;", "└"]);
    }

    #[test]
    fn rows_say_what_they_hold() {
        let kinds: Vec<Row> = reply_rows("Run:\n```sql\nSELECT 1234567890;\n```\ndone", 12).into_iter().map(|(_, k)| k).collect();
        assert_eq!(kinds, vec![Row::Text, Row::Fence, Row::Code, Row::CodeCont, Row::Fence, Row::Text], "a long code line wraps onto a second row");
    }
}

//! Markdown tables in replies, drawn with box lines that fit the chat width.
//!
//! A table is a header row, a separator row (`|---|:--:|`) and any number of
//! body rows, each starting with `|`. Cells wrap at word boundaries when the
//! table is wider than the screen. `**bold**` and `` `code` `` inside cells are
//! styled and their markers dropped, so columns line up on what is shown.

use crate::style::{bold, chip, cw, gray, hl};

#[derive(Clone, Copy, PartialEq)]
enum Align { Left, Center, Right }

#[derive(Clone, Copy, PartialEq)]
pub(super) enum St { Plain, Bold, Code }

/// One cell's visible text, one style per character.
pub(super) type Cell = Vec<(char, St)>;

/// The cells of a `| a | b |` row, or None if the line isn't a table row.
/// A `|` inside backticks or written `\|` stays part of its cell.
fn cells(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    let inner = t.strip_prefix('|')?;
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    let mut out = vec![];
    let mut cur = String::new();
    let (mut tick, mut esc) = (false, false);
    for c in inner.chars() {
        if esc {
            if c != '|' { cur.push('\\'); }
            cur.push(c);
            esc = false;
            continue;
        }
        match c {
            '\\' => esc = true,
            '`' => { tick = !tick; cur.push(c); }
            '|' if !tick => out.push(std::mem::take(&mut cur).trim().to_string()),
            _ => cur.push(c),
        }
    }
    if esc { cur.push('\\'); }
    out.push(cur.trim().to_string());
    Some(out)
}

/// The column alignments, if `row` is a separator row like `|---|:--:|--:|`.
fn separator(row: &[String]) -> Option<Vec<Align>> {
    row.iter().map(|c| {
        let left = c.starts_with(':');
        let right = c.len() > 1 && c.ends_with(':');
        let dashes = c.trim_start_matches(':').trim_end_matches(':');
        if dashes.is_empty() || !dashes.chars().all(|d| d == '-') { return None; }
        Some(match (left, right) { (true, true) => Align::Center, (false, true) => Align::Right, _ => Align::Left })
    }).collect()
}

/// Inline markdown in a cell: `**bold**`, `__bold__` and `` `code` ``.
pub(super) fn inline(s: &str) -> Cell {
    let ch: Vec<char> = s.chars().collect();
    let mut out = vec![];
    let (mut b, mut code) = (false, false);
    let mut i = 0;
    while i < ch.len() {
        let c = ch[i];
        // A backtick only opens code when another one closes it: "`Get /x" stays as typed.
        if c == '`' && (code || ch[i + 1..].contains(&'`')) { code = !code; i += 1; continue; }
        if !code && (c == '*' || c == '_') && ch.get(i + 1) == Some(&c) {
            // Only a pair that closes later in the cell counts as bold.
            let closes = b || ch[i + 2..].windows(2).any(|w| w[0] == c && w[1] == c);
            if closes { b = !b; i += 2; continue; }
        }
        out.push((c, if code { St::Code } else if b { St::Bold } else { St::Plain }));
        i += 1;
    }
    out
}

pub(super) fn width(c: &[(char, St)]) -> usize { c.iter().map(|&(ch, _)| cw(ch)).sum() }

/// Wrap a cell to `w` columns, breaking after a space when one is on the line.
pub(super) fn wrap(cell: &Cell, w: usize) -> Vec<Cell> {
    let w = w.max(1);
    let mut lines = vec![];
    let mut cur: Cell = vec![];
    let mut n = 0;
    for &(c, st) in cell {
        let k = cw(c);
        if n + k > w && !cur.is_empty() {
            match cur.iter().rposition(|&(x, _)| x == ' ') {
                Some(sp) if sp > 0 => {
                    let rest = cur.split_off(sp + 1);
                    cur.pop();
                    lines.push(std::mem::replace(&mut cur, rest));
                }
                _ => lines.push(std::mem::take(&mut cur)),
            }
            n = width(&cur);
            // What carried over plus a wide character can still overflow.
            if n + k > w && !cur.is_empty() { lines.push(std::mem::take(&mut cur)); n = 0; }
        }
        if cur.is_empty() && c == ' ' { continue; }
        cur.push((c, st));
        n += k;
    }
    if !cur.is_empty() || lines.is_empty() { lines.push(cur); }
    lines
}

pub(super) fn paint(c: &[(char, St)], header: bool) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        let st = c[i].1;
        let mut j = i;
        while j < c.len() && c[j].1 == st { j += 1; }
        let s: String = c[i..j].iter().map(|&(ch, _)| ch).collect();
        out.push_str(&match st {
            St::Code => chip(&s),
            St::Bold => bold(&s),
            St::Plain if header => bold(&s),
            St::Plain => hl(&s),
        });
        i = j;
    }
    out
}

/// If `lines` starts with a markdown table: its drawn rows (at most `w`
/// columns wide) and how many source lines it took. None when it isn't a
/// table, or the screen is too narrow to draw one.
pub fn at(lines: &[&str], w: usize) -> Option<(Vec<String>, usize)> {
    let head = cells(lines.first()?)?;
    let aligns = separator(&cells(lines.get(1)?)?)?;
    if aligns.len() != head.len() { return None; }
    let n = head.len();
    let mut rows = vec![head];
    let mut used = 2;
    while let Some(r) = lines.get(used).and_then(|l| cells(l)) { rows.push(r); used += 1; }
    let rows: Vec<Vec<Cell>> = rows.iter().map(|r| (0..n).map(|i| inline(r.get(i).map_or("", |s| s))).collect()).collect();

    // Natural widths, then shave the widest column until the table fits.
    let mut cols: Vec<usize> = (0..n).map(|i| rows.iter().map(|r| width(&r[i])).max().unwrap_or(0).max(1)).collect();
    let frame = 3 * n + 1;
    if w < frame + 3 * n { return None; }
    while cols.iter().sum::<usize>() + frame > w {
        let i = (0..n).max_by_key(|&i| cols[i]).unwrap();
        cols[i] -= 1;
    }

    let rule = |l: &str, m: &str, r: &str| gray(&format!("{l}{}{r}", cols.iter().map(|&c| "─".repeat(c + 2)).collect::<Vec<_>>().join(m)));
    let mut out = vec![rule("┌", "┬", "┐")];
    for (ri, row) in rows.iter().enumerate() {
        let wrapped: Vec<Vec<Cell>> = row.iter().zip(&cols).map(|(c, &cols_w)| wrap(c, cols_w)).collect();
        let height = wrapped.iter().map(Vec::len).max().unwrap_or(1);
        for li in 0..height {
            let mut s = gray("│");
            for (ci, lines) in wrapped.iter().enumerate() {
                let cell = lines.get(li).map_or(&[][..], |c| &c[..]);
                let gap = cols[ci].saturating_sub(width(cell));
                let (l, r) = match aligns[ci] { Align::Left => (0, gap), Align::Right => (gap, 0), Align::Center => (gap / 2, gap - gap / 2) };
                s.push_str(&format!(" {}{}{} {}", " ".repeat(l), paint(cell, ri == 0), " ".repeat(r), gray("│")));
            }
            out.push(s);
        }
        if ri == 0 { out.push(rule("├", "┼", "┤")); }
    }
    out.push(rule("└", "┴", "┘"));
    Some((out, used))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{strip, vlen};

    #[test]
    fn draws_a_table() {
        let src = ["| Name | Bump |", "|---|--:|", "| **Patch** | `x.y.Z` |", "| Minor | x.Y.0 |", "after"];
        let (rows, used) = at(&src, 80).unwrap();
        assert_eq!(used, 4, "stops at the first line that isn't a row");
        let plain: Vec<String> = rows.iter().map(|r| strip(r)).collect();
        assert_eq!(plain, vec![
            "┌───────┬───────┐",
            "│ Name  │  Bump │",
            "├───────┼───────┤",
            "│ Patch │ x.y.Z │",
            "│ Minor │ x.Y.0 │",
            "└───────┴───────┘",
        ]);
    }

    #[test]
    fn needs_a_separator_row() {
        assert!(at(&["| a | b |", "| c | d |"], 80).is_none());
        assert!(at(&["| a | b |"], 80).is_none(), "a header still streaming in isn't a table yet");
        assert!(at(&["| a | b |", "|---|"], 80).is_none(), "column counts must match");
    }

    #[test]
    fn wraps_cells_to_fit() {
        let src = ["| Key | What it does |", "|-----|------|", "| Ctrl+S | sends the prompt to the agent you picked |"];
        let (rows, _) = at(&src, 30).unwrap();
        assert!(rows.len() > 5, "the long cell wraps onto more lines");
        for r in &rows { assert_eq!(vlen(r), vlen(&rows[0]), "every line is as wide as the frame: {}", strip(r)); assert!(vlen(r) <= 30); }
    }

    #[test]
    fn pipes_in_code_and_escapes_stay_in_the_cell() {
        assert_eq!(cells("| `a|b` | c\\|d |").unwrap(), vec!["`a|b`", "c|d"]);
    }
}

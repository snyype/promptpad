//! Tasks, kept per project in ~/.promptpad/tasks.json. They are written as
//! "[ ] Add a login page"; the agent marks one done by writing
//! "[✓] Add a login page" (or [x]) in a reply.

use crate::store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Task {
    pub text: String,
    #[serde(default)]
    pub done: bool,
    #[serde(default)]
    pub created: u64,
    /// When it was marked done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<u64>,
}

impl Task {
    pub fn new(text: &str) -> Self { Task { text: text.trim().to_string(), done: false, created: store::now_ms(), done_at: None } }
    pub fn set_done(&mut self, done: bool) {
        self.done = done;
        self.done_at = if done { Some(store::now_ms()) } else { None };
    }
}

#[derive(Serialize, Deserialize, Default)]
struct TasksFile {
    /// Task lists by project id, or by folder for work outside a project.
    #[serde(default)]
    lists: BTreeMap<String, Vec<Task>>,
}

fn file() -> std::path::PathBuf { store::paths().root.join("tasks.json") }

fn load_all() -> TasksFile {
    std::fs::read_to_string(file()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Where a list is kept: the project, else the folder.
pub fn key(project: Option<&str>, dir: &str) -> String {
    match project { Some(p) if !p.is_empty() => format!("project:{p}"), _ => format!("dir:{}", dir.trim_end_matches(['/', '\\'])) }
}

pub fn load(key: &str) -> Vec<Task> { load_all().lists.remove(key).unwrap_or_default() }

pub fn save(key: &str, list: &[Task]) {
    let mut all = load_all();
    if list.is_empty() { all.lists.remove(key); } else { all.lists.insert(key.to_string(), list.to_vec()); }
    if let Ok(s) = serde_json::to_string_pretty(&all) {
        let _ = std::fs::create_dir_all(&store::paths().root);
        let _ = std::fs::write(file(), s);
    }
}

/// (done, total) for a list.
pub fn count(list: &[Task]) -> (usize, usize) { (list.iter().filter(|t| t.done).count(), list.len()) }

/// The header's task chip: "0 tasks" while the list is empty, then "2/5 tasks done", and
/// "✓ 5/5 tasks done" once all are done. No ☑: cmd and PowerShell draw it two cells wide.
pub fn label(done: usize, total: usize) -> String {
    if total == 0 { return "0 tasks".into(); }
    let s = if total == 1 { "" } else { "s" };
    // The check only once every task is done.
    if done == total { format!("✓ {done}/{total} task{s} done") } else { format!("{done}/{total} task{s} done") }
}

/// Strip a list marker ("- ", "* ", "3. ") from the front of a line.
fn unlist(t: &str) -> &str {
    let t = t.trim();
    for b in ["- ", "* ", "+ "] { if let Some(r) = t.strip_prefix(b) { return r.trim_start(); } }
    let d = t.chars().take_while(|c| c.is_ascii_digit()).count();
    if (1..=3).contains(&d) {
        if let Some(r) = t[d..].strip_prefix(". ").or_else(|| t[d..].strip_prefix(") ")) { return r.trim_start(); }
    }
    t
}

/// A checkbox at the front of a line: Some(true) for ticked, Some(false) for
/// "[ ]", and the text after it.
pub fn checkbox(line: &str) -> Option<(bool, &str)> {
    let t = unlist(line);
    for (m, done) in [("[ ]", false), ("[]", false), ("[x]", true), ("[X]", true), ("[✓]", true), ("[✔]", true), ("[✅]", true), ("✅", true), ("☑", true), ("✔", true), ("✓", true), ("☐", false)] {
        if let Some(r) = t.strip_prefix(m) {
            let r = r.trim();
            if !r.is_empty() { return Some((done, r)); }
        }
    }
    None
}

/// Tasks typed in: one per line, with or without "[ ]" in front.
pub fn parse_new(text: &str) -> Vec<Task> {
    text.lines().filter_map(|l| {
        let t = match checkbox(l) { Some((_, r)) => r, None => unlist(l) };
        let t = t.trim();
        (!t.is_empty()).then(|| Task::new(t))
    }).collect()
}

fn norm(s: &str) -> String {
    let s: String = s.chars().filter(|c| *c != '*' && *c != '`').collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").trim_end_matches(['.', '!', ':', ';', ',']).to_lowercase()
}

/// The open tasks a reply ticks off: lines like "[✓] Add a login page", or
/// the same with something after it ("[x] Add a login page: done in app.rs").
/// Returns their indexes in `list`.
pub fn ticked_in(reply: &str, list: &[Task]) -> Vec<usize> {
    let mut hit = vec![];
    for line in reply.lines() {
        let Some((true, rest)) = checkbox(line) else { continue };
        let said = norm(rest);
        let open = |i: &usize| !list[*i].done && !hit.contains(i) && !norm(&list[*i].text).is_empty();
        // The whole line first; else the task with a note after it ("…: done in app.rs").
        let exact = (0..list.len()).filter(open).find(|&i| norm(&list[i].text) == said);
        let noted = || (0..list.len()).filter(open).find(|&i| {
            said.strip_prefix(&norm(&list[i].text)).is_some_and(|r| r.trim_start().starts_with([':', '-', '—', '–', '(', ',', '.']))
        });
        if let Some(i) = exact.or_else(noted) { hit.push(i); }
    }
    hit
}

/// In every task request: how the agent marks the task done.
pub const ASK_TAIL: &str = "When it is finished, end your reply with this line exactly:";

/// What goes to the agent when a task is handed to it.
pub fn ask(t: &Task) -> String {
    format!("Now let's work on this task: {}\n\n{ASK_TAIL}\n[✓] {}", t.text, t.text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_label() {
        assert_eq!(label(0, 0), "0 tasks");
        assert_eq!(label(0, 1), "0/1 task done");
        assert_eq!(label(2, 5), "2/5 tasks done");
        assert_eq!(label(5, 5), "✓ 5/5 tasks done", "the check only once all are done");
    }

    #[test]
    fn typed_tasks() {
        let v = parse_new("[ ] Add a login page\n- [ ] Add signup\n\nwrite tests\n[x] already done");
        let texts: Vec<&str> = v.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["Add a login page", "Add signup", "write tests", "already done"]);
        assert!(v.iter().all(|t| !t.done));
    }

    #[test]
    fn replies_tick_tasks_off() {
        let list = parse_new("[ ] Add a login page\n[ ] Add signup\n[ ] Add a login page footer");
        assert_eq!(ticked_in("All set.\n\n[✓] Add a login page", &list), vec![0]);
        assert_eq!(ticked_in("- [x] **add signup**.", &list), vec![1]);
        assert_eq!(ticked_in("✅ Add a login page: done in app.rs", &list), vec![0]);
        assert_eq!(ticked_in("[✓] Add a login page footer", &list), vec![2], "the whole line counts, not a prefix of it");
        assert!(ticked_in("[ ] Add a login page\nAdd signup", &list).is_empty(), "unticked or no box");
        let mut done = list.clone();
        done[0].set_done(true);
        assert!(ticked_in("[✓] Add a login page", &done).is_empty(), "already done");
    }

    #[test]
    fn keys() {
        assert_eq!(key(Some("shop"), "/x"), "project:shop");
        assert_eq!(key(None, "/a/b/"), "dir:/a/b");
    }
}

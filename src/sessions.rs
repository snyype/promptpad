//! Sessions: every time promptpad opens and a prompt is sent, it starts a
//! session folder in ~/.promptpad/sessions (session-2026-12-21, then
//! session-2026-12-21-2 for the next one that day). Each prompt sent is saved
//! there as its own Markdown file, with who/where/how at the top.

use crate::store;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

// ---- local time --------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub struct Local { pub y: i32, pub mo: u32, pub d: u32, pub h: u32, pub mi: u32 }

impl Local {
    pub fn date(&self) -> String { format!("{:04}-{:02}-{:02}", self.y, self.mo, self.d) }
    pub fn hhmm(&self) -> String { format!("{:02}{:02}", self.h, self.mi) }
    pub fn stamp(&self) -> String { format!("{} {:02}:{:02}", self.date(), self.h, self.mi) }
}

#[cfg(windows)]
pub fn now() -> Local {
    #[repr(C)]
    #[derive(Default)]
    struct SystemTime { year: u16, month: u16, dow: u16, day: u16, hour: u16, minute: u16, second: u16, ms: u16 }
    #[link(name = "kernel32")]
    extern "system" { fn GetLocalTime(st: *mut SystemTime); }
    let mut st = SystemTime::default();
    unsafe { GetLocalTime(&mut st) };
    Local { y: st.year as i32, mo: st.month as u32, d: st.day as u32, h: st.hour as u32, mi: st.minute as u32 }
}

#[cfg(unix)]
pub fn now() -> Local {
    // struct tm as laid out by glibc, musl and macOS on 64-bit systems.
    #[repr(C)]
    struct Tm { sec: i32, min: i32, hour: i32, mday: i32, mon: i32, year: i32, wday: i32, yday: i32, isdst: i32, gmtoff: i64, zone: *const u8 }
    extern "C" {
        fn time(t: *mut i64) -> i64;
        fn localtime_r(t: *const i64, out: *mut Tm) -> *mut Tm;
    }
    let mut tm = Tm { sec: 0, min: 0, hour: 0, mday: 1, mon: 0, year: 70, wday: 0, yday: 0, isdst: 0, gmtoff: 0, zone: std::ptr::null() };
    unsafe {
        let t = time(std::ptr::null_mut());
        if localtime_r(&t, &mut tm).is_null() { return utc_now(); }
    }
    Local { y: tm.year + 1900, mo: (tm.mon + 1) as u32, d: tm.mday as u32, h: tm.hour as u32, mi: tm.min as u32 }
}

#[cfg(not(any(windows, unix)))]
pub fn now() -> Local { utc_now() }

#[allow(dead_code)]
fn utc_now() -> Local {
    let ms = store::now_ms();
    let d = store::date_of(ms);
    let secs = (ms / 1000) % 86_400;
    let p = |i: std::ops::Range<usize>| d[i].parse().unwrap_or(1);
    Local { y: p(0..4) as i32, mo: p(5..7), d: p(8..10), h: (secs / 3600) as u32, mi: ((secs % 3600) / 60) as u32 }
}

// ---- names -------------------------------------------------------------------

/// (date, number) from "session-2026-12-21" or "session-2026-12-21-3".
fn parse_name(name: &str) -> Option<(String, u32)> {
    let rest = name.strip_prefix("session-")?;
    if rest.len() < 10 { return None; }
    let (date, tail) = rest.split_at(10);
    let n = match tail.strip_prefix('-') { Some(x) => x.parse().ok()?, None if tail.is_empty() => 1, None => return None };
    Some((date.to_string(), n))
}

/// The next free session name for `date` among `existing`.
pub fn next_name(existing: &[String], date: &str) -> String {
    let taken: Vec<u32> = existing.iter().filter_map(|n| parse_name(n)).filter(|(d, _)| d == date).map(|(_, n)| n).collect();
    match taken.iter().max() {
        None => format!("session-{date}"),
        Some(m) => format!("session-{date}-{}", m + 1),
    }
}

fn dir_names(root: &Path) -> Vec<String> {
    fs::read_dir(root).map(|rd| rd.flatten().filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default()
}

/// Create a new session folder and return its name.
pub fn start() -> io::Result<String> {
    let root = &store::paths().sessions;
    fs::create_dir_all(root)?;
    let name = next_name(&dir_names(root), &now().date());
    fs::create_dir_all(root.join(&name))?;
    Ok(name)
}

pub fn dir(name: &str) -> PathBuf { store::paths().sessions.join(name) }

// ---- saving prompts ------------------------------------------------------------

pub struct Meta<'a> {
    pub agent: &'a str,
    pub promptlate: Option<&'a str>,
    pub project: Option<&'a str>,
    pub stack: Option<&'a str>,
    pub mode: &'a str,
    pub folder: &'a str,
}

fn first_line(t: &str) -> String { t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string() }

fn file_slug(text: &str) -> String {
    let s = crate::style::slug(&first_line(text));
    let s: String = s.chars().take(40).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "prompt".into() } else { s }
}

/// Save one prompt into `session` as NNN-HHMM-first-words.md.
pub fn save(session: &str, text: &str, m: &Meta) -> io::Result<PathBuf> { save_in(&dir(session), text, m) }

fn save_in(d: &Path, text: &str, m: &Meta) -> io::Result<PathBuf> {
    let d = d.to_path_buf();
    fs::create_dir_all(&d)?;
    let n = prompt_files(&d).iter().filter_map(|p| number_of(p)).max().unwrap_or(0) + 1;
    let t = now();
    let file = d.join(format!("{n:03}-{}-{}.md", t.hhmm(), file_slug(text)));
    let mut head = format!("---\ntime: {}\nagent: {}\nmode: {}\n", t.stamp(), m.agent, m.mode);
    if let Some(x) = m.promptlate { head.push_str(&format!("promptlate: {x}\n")); }
    if let Some(x) = m.project { head.push_str(&format!("project: {x}\n")); }
    if let Some(x) = m.stack { head.push_str(&format!("stack: {x}\n")); }
    head.push_str(&format!("folder: {}\n---\n\n", m.folder));
    fs::write(&file, format!("{head}{}\n", text.trim_end()))?;
    Ok(file)
}

// ---- reading -------------------------------------------------------------------

fn prompt_files(d: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(d).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect()).unwrap_or_default();
    v.sort();
    v
}

fn number_of(p: &Path) -> Option<u32> { p.file_name()?.to_str()?.split('-').next()?.parse().ok() }

pub struct Saved {
    /// "14:32"
    pub time: String,
    pub agent: String,
    pub title: String,
    pub text: String,
}

/// Split a saved prompt into its header fields and the prompt itself.
pub fn parse_saved(raw: &str) -> (Vec<(String, String)>, String) {
    let raw = raw.replace("\r\n", "\n");
    if let Some(rest) = raw.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let fields = rest[..end].lines().filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
            let body = rest[end + 4..].trim_start_matches('\n').trim_end().to_string();
            return (fields, body);
        }
    }
    (vec![], raw.trim_end().to_string())
}

pub fn prompts(session: &str) -> Vec<Saved> {
    prompt_files(&dir(session)).into_iter().filter_map(|file| {
        let raw = fs::read_to_string(&file).ok()?;
        let (fields, text) = parse_saved(&raw);
        let get = |k: &str| fields.iter().find(|(a, _)| a == k).map(|(_, v)| v.clone()).unwrap_or_default();
        let time = get("time");
        let time = time.rsplit(' ').next().unwrap_or("").to_string();
        Some(Saved { time, agent: get("agent"), title: first_line(&text), text })
    }).collect()
}

pub struct Summary { pub name: String, pub count: usize, pub last: String }

/// Every session, newest first.
pub fn list() -> Vec<Summary> {
    let mut names: Vec<(String, u32, String)> = dir_names(&store::paths().sessions).into_iter()
        .filter_map(|n| parse_name(&n).map(|(d, k)| (d, k, n))).collect();
    names.sort_by(|a, b| (&b.0, b.1).cmp(&(&a.0, a.1)));
    names.into_iter().map(|(_, _, name)| {
        let files = prompt_files(&dir(&name));
        let last = files.last().and_then(|f| fs::read_to_string(f).ok()).map(|r| first_line(&parse_saved(&r).1)).unwrap_or_default();
        Summary { count: files.len(), name, last }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(parse_name("session-2026-12-21"), Some(("2026-12-21".into(), 1)));
        assert_eq!(parse_name("session-2026-12-21-3"), Some(("2026-12-21".into(), 3)));
        assert_eq!(parse_name("notes"), None);
        let have = vec!["session-2026-12-20".to_string(), "session-2026-12-21".into(), "session-2026-12-21-2".into()];
        assert_eq!(next_name(&have, "2026-12-21"), "session-2026-12-21-3");
        assert_eq!(next_name(&have, "2026-12-22"), "session-2026-12-22");
    }

    #[test]
    fn saved_prompt_round_trip() {
        let (f, body) = parse_saved("---\ntime: 2026-12-21 14:32\nagent: Claude Code\nfolder: C:\\x\n---\n\nFix it\n- a\n");
        assert_eq!(body, "Fix it\n- a");
        assert!(f.contains(&("folder".into(), "C:\\x".into())), "values may contain colons");
        assert_eq!(file_slug("  Fix the flaky login test: check the session timeout now please"), "fix-the-flaky-login-test-check-the-sessi");
        assert_eq!(file_slug("   "), "prompt");
    }

    #[test]
    fn saves_numbered_prompt_files() {
        let d = std::env::temp_dir().join(format!("pp-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let m = Meta { agent: "Claude Code", promptlate: Some("api"), project: Some("Shop"), stack: Some("api"), mode: "inside", folder: "C:\\shop\\api" };
        let a = save_in(&d, "Add a /health route\n- return 200", &m).unwrap();
        let b = save_in(&d, "Now add tests", &m).unwrap();
        let an = a.file_name().unwrap().to_string_lossy().into_owned();
        let bn = b.file_name().unwrap().to_string_lossy().into_owned();
        assert!(an.starts_with("001-") && an.ends_with("-add-a-health-route.md"), "{an}");
        assert!(bn.starts_with("002-") && bn.ends_with("-now-add-tests.md"), "{bn}");
        let (fields, body) = parse_saved(&fs::read_to_string(&a).unwrap());
        assert_eq!(body, "Add a /health route\n- return 200");
        for k in ["time", "agent", "mode", "promptlate", "project", "stack", "folder"] { assert!(fields.iter().any(|(x, _)| x == k), "missing {k}"); }
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn local_time_is_sane() {
        let t = now();
        assert!(t.y >= 2024 && (1..=12).contains(&t.mo) && (1..=31).contains(&t.d) && t.h < 24 && t.mi < 60);
    }
}

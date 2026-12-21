//! Claude plan usage: how much of the 5-hour and weekly limits is used.
//! Claude reports it in a `rate_limit_event` with each reply; promptpad keeps
//! the latest in cache/usage.json so the bar shows it between chats too.

use crate::store;
use crate::style::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Window {
    /// 0.0 to 1.0.
    pub used: f64,
    /// When the window resets, in Unix seconds.
    pub resets: u64,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Usage {
    pub five_hour: Option<Window>,
    pub week: Option<Window>,
}

impl Usage {
    /// From a `rate_limit_event` line's `rate_limit_info`.
    pub fn from_info(info: &Value) -> Option<Usage> {
        let win = |k: &str| {
            let w = &info["unifiedWindows"][k];
            let used = w["utilization"].as_f64()?;
            Some(Window { used: used.clamp(0.0, 1.0), resets: w["resetsAt"].as_u64().unwrap_or(0) })
        };
        let u = Usage { five_hour: win("five_hour"), week: win("seven_day") };
        (u.five_hour.is_some() || u.week.is_some()).then_some(u)
    }
}

fn file() -> std::path::PathBuf { store::paths().root.join("cache").join("usage.json") }

pub fn load() -> Option<Usage> {
    serde_json::from_str(&std::fs::read_to_string(file()).ok()?).ok()
}

pub fn save(u: &Usage) {
    let f = file();
    if let Some(d) = f.parent() { let _ = std::fs::create_dir_all(d); }
    if let Ok(s) = serde_json::to_string(u) { let _ = std::fs::write(f, s); }
}

/// "3h 12m", "2d 4h", "8m".
fn left(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, (secs % 86_400) / 3600, (secs % 3600) / 60);
    if d > 0 { format!("{d}d {h}h") } else if h > 0 { format!("{h}h {m}m") } else { format!("{}m", m.max(1)) }
}

fn meter(name: &str, w: Option<Window>, now: u64, cells: usize) -> String {
    let Some(w) = w else { return gray(&format!("{name} –")) };
    // Past the reset time the window starts again from nothing.
    let (used, when) = if w.resets > 0 && w.resets <= now { (0.0, "reset".to_string()) } else if w.resets > 0 { (w.used, format!("resets in {}", left(w.resets - now))) } else { (w.used, String::new()) };
    let pct = (used * 100.0).round() as usize;
    let full = ((used * cells as f64).round() as usize).min(cells);
    let bar = format!("{}{}", "█".repeat(full), "░".repeat(cells - full));
    let color = |s: &str| if pct >= 85 { red(s) } else if pct >= 60 { yellow(s) } else { green(s) };
    format!("{} {} {} {}", gray(name), color(&bar), color(&format!("{pct}%")), gray(&when))
}

/// A short form for a footer: "5h ██░░░░ 7% · week ███░░░ 36%".
pub fn compact(u: Option<&Usage>) -> String {
    let Some(u) = u else { return gray("usage after the next reply") };
    let now = store::now_ms() / 1000;
    let m = |n: &str, w: Option<Window>| { let s = meter(n, w, now, 6); s.rsplit_once(' ').map(|(a, _)| a.to_string()).unwrap_or(s) };
    format!("{}{}{}", m("5h", u.five_hour), gray(" · "), m("week", u.week))
}

/// One row for the bottom of the screen, as wide as `w`.
pub fn row(u: Option<&Usage>, w: usize) -> String {
    let lead = gray("  usage  ");
    let Some(u) = u else { return fit(&format!("{lead}{}", gray("shows after Claude's next reply")), w) };
    let now = store::now_ms() / 1000;
    let cells = if w >= 100 { 12 } else { 6 };
    fit(&format!("{lead}{}    {}", meter("5h", u.five_hour, now, cells), meter("week", u.week, now, cells)), w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_claude_rate_limit_event() {
        // Trimmed from a real Claude Code 2.1 line.
        let line = r#"{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797882600,"rateLimitType":"five_hour","unifiedWindows":{"five_hour":{"utilization":0.07,"resetsAt":1797882600,"status":"allowed"},"seven_day":{"utilization":0.36,"resetsAt":1798131600,"status":"allowed"}}}}"#;
        let j: Value = serde_json::from_str(line).unwrap();
        let u = Usage::from_info(&j["rate_limit_info"]).unwrap();
        assert_eq!(u.five_hour, Some(Window { used: 0.07, resets: 1797882600 }));
        assert_eq!(u.week, Some(Window { used: 0.36, resets: 1798131600 }));
        assert_eq!(Usage::from_info(&serde_json::json!({"status":"allowed"})), None);
    }

    #[test]
    fn the_row() {
        let now = store::now_ms() / 1000;
        let u = Usage { five_hour: Some(Window { used: 0.07, resets: now + 3 * 3600 + 60 * 12 + 30 }), week: Some(Window { used: 0.9, resets: now + 2 * 86_400 + 4 * 3600 + 30 }) };
        let r = strip(&row(Some(&u), 120));
        assert!(r.contains("5h █░░░░░░░░░░░ 7% resets in 3h 12m"), "{r}");
        assert!(r.contains("week ███████████░ 90% resets in 2d 4h"), "{r}");
        assert!(row(Some(&u), 120).contains("\x1b[31m"), "90% is red");
        let old = Usage { five_hour: Some(Window { used: 0.5, resets: now - 10 }), week: None };
        assert!(strip(&row(Some(&old), 120)).contains("5h ░░░░░░░░░░░░ 0% reset"), "a window past its reset starts again");
        assert!(strip(&row(None, 80)).contains("shows after Claude's next reply"));
        assert_eq!(vlen(&row(Some(&u), 60)), 60);
    }
}

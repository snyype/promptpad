//! Settings (Ctrl+O): the choices pp remembers between sends, in one place.
//! Every change is saved as soon as it's made.

use super::*;

#[derive(Clone, Copy, PartialEq)]
enum Row { Agent, Mode, Access, Template, Project, Start, Usage }

const ROWS: [Row; 7] = [Row::Agent, Row::Mode, Row::Access, Row::Template, Row::Project, Row::Start, Row::Usage];
const MODES: [&str; 3] = ["inside", "interactive", "headless"];

fn mode_label(m: &str) -> &'static str {
    match m { "inside" => "inside promptpad", "interactive" => "interactive", _ => "headless" }
}

fn mode_help(m: &str) -> &'static str {
    match m {
        "inside" => "The agent runs inside promptpad. Its replies and tool calls show here, and you write follow-ups in the promptpad editor.",
        "interactive" => "promptpad hands the terminal to the agent's own interface with your prompt. You come back when you exit it.",
        _ => "The agent answers once in the terminal, then you come back to promptpad.",
    }
}

/// Step through `n` choices; `dir` is -1 or +1.
fn step(i: usize, n: usize, dir: isize) -> usize { ((i as isize + dir).rem_euclid(n.max(1) as isize)) as usize }

/// MCP lists already fetched or being fetched, by agent and folder: None while running.
static MCP: std::sync::Mutex<Vec<(String, Option<Result<String, String>>)>> = std::sync::Mutex::new(Vec::new());

/// The tab row of Settings: General | MCP servers.
fn settings_tabs(active: usize) -> String {
    let tab = |i: usize, name: &str| if i == active { inv(&bold(&format!(" {name} "))) } else { gray(&format!(" {name} ")) };
    format!("  {}  {}   {}", tab(0, "General"), tab(1, "MCP servers"), gray("Tab switches"))
}

/// The MCP list of `a` in `dir`: fetched in the background the first time (and on `fresh`).
fn mcp_state(a: &Agent, dir: &str, fresh: bool) -> Option<Result<String, String>> {
    let key = format!("{}|{dir}", a.id);
    let mut m = MCP.lock().ok()?;
    if let Some(i) = m.iter().position(|e| e.0 == key) {
        if !fresh || m[i].1.is_none() { return m[i].1.clone(); }
        m.remove(i);
    }
    m.push((key.clone(), None));
    let (a, d) = (a.clone(), dir.to_string());
    std::thread::spawn(move || {
        let r = crate::agents::mcp_list(&a, Path::new(&d));
        if let Ok(mut m) = MCP.lock() { if let Some(e) = m.iter_mut().find(|e| e.0 == key) { e.1 = Some(r); } }
    });
    None
}

/// One line of `mcp list` output, coloured by what it says.
fn mcp_line(l: &str) -> String {
    let low = l.to_lowercase();
    if l.contains('✔') || l.contains('✓') || low.contains("connected") && !low.contains("not connected") && !low.contains("disconnected") { green(l) }
    else if l.contains('✗') || l.contains('✘') || low.contains("failed") || low.contains("error") || low.contains("disconnected") { red(l) }
    else if low.contains("needs") || low.contains("auth") || low.contains("pending") { yellow(l) }
    else { l.to_string() }
}

impl App {
    /// The MCP servers tab, also opened by /mcp.
    pub(super) fn open_mcp(&mut self) -> io::Result<()> { self.settings_at(1) }

    pub(super) fn open_settings(&mut self) -> io::Result<()> { self.settings_at(0) }

    fn settings_at(&mut self, mut tab: usize) -> io::Result<()> {
        let mut sel = 0usize;
        loop {
            let (w, h) = term::size();
            let ww = w.saturating_sub(1);
            let mut rows = vec![header(&bold("Settings"), &gray("saved as you change them"), ww), rule(ww), settings_tabs(tab), String::new()];
            if tab == 1 {
                let dir = self.work_dir(self.project.as_deref());
                match self.agent().cloned() {
                    None => rows.push(gray("  No agent is set up. Add one with Ctrl+G.")),
                    Some(a) => {
                        rows.push(format!("  {} {}  {}", bold("MCP servers of"), cyan(&a.label), gray(&format!("in {}", short_path(&dir, 50)))));
                        rows.push(String::new());
                        match mcp_state(&a, &dir, false) {
                            None => rows.push(gray(&format!("  Asking {} which MCP servers it has…", a.label))),
                            Some(Err(e)) => rows.push(red(&format!("  {e}"))),
                            Some(Ok(t)) => {
                                let lines: Vec<&str> = t.lines().filter(|l| !l.trim().is_empty() && !l.contains("Checking MCP server health")).collect();
                                if lines.is_empty() { rows.push(gray("  No MCP servers.")); }
                                for l in lines { for p in wrap_plain(l.trim_end(), ww.saturating_sub(4)) { rows.push(format!("  {}", mcp_line(&p))); } }
                            }
                        }
                        rows.push(String::new());
                        rows.push(gray(&format!("  This is what \"{} mcp list\" reports. Add or remove servers with the agent's own mcp commands.", a.command.rsplit(['/', '\\']).next().unwrap_or(&a.command).trim_end_matches(".exe"))));
                    }
                }
                rows.resize(h.saturating_sub(2), String::new());
                rows.extend(footer(&self.st(), ww, &[("Tab", "general"), ("r", "check again"), ("Esc", "back")], ""));
                draw(&Screen { rows, cursor: None })?;
                for k in self.keys()? {
                    match k.k {
                        K::Esc => return Ok(()),
                        K::Char('q') if k.ctrl => return Ok(()),
                        K::Char('o') if k.ctrl => return Ok(()),
                        K::Tab | K::BackTab => tab = 0,
                        K::Char('r') => if let Some(a) = self.agent().cloned() { let d = self.work_dir(self.project.as_deref()); mcp_state(&a, &d, true); },
                        _ => {}
                    }
                }
                continue;
            }
            for (i, r) in ROWS.iter().enumerate() {
                let (name, value, note) = self.setting(*r);
                let on = i == sel;
                let val = if on { format!("{} {} {}", cyan("‹"), bold(&value), cyan("›")) } else { format!("  {value}  ") };
                rows.push(format!("{}{}{val}{}", if on { cyan(" › ") } else { "   ".into() }, gray(&format!("{name:<16}")), gray(&format!("  {note}"))));
            }
            rows.push(String::new());
            rows.push(rule(ww));
            for l in wrap_plain(&self.setting_help(ROWS[sel]), ww.saturating_sub(4)) { rows.push(format!("  {l}")); }
            rows.push(String::new());
            rows.push(gray(&format!("  Data folder: {}", store::paths().root.display())));
            rows.push(gray(&format!("  promptpad {}. Run promptpad update in a terminal to get the latest version.", env!("CARGO_PKG_VERSION"))));
            rows.resize(h.saturating_sub(2), String::new());
            rows.extend(footer(&self.st(), ww, &[("↑/↓", "choose"), ("←/→ or Enter", "change"), ("Tab", "MCP servers"), ("Esc", "back")], ""));
            draw(&Screen { rows, cursor: None })?;

            for k in self.keys()? {
                match k.k {
                    K::Esc => return Ok(()),
                    K::Char('q') if k.ctrl => return Ok(()),
                    K::Char('o') if k.ctrl => return Ok(()),
                    K::Up => sel = step(sel, ROWS.len(), -1),
                    K::Down => sel = step(sel, ROWS.len(), 1),
                    K::Tab | K::BackTab => tab = 1,
                    K::Left => self.change(ROWS[sel], -1),
                    K::Right | K::Enter | K::Char(' ') => self.change(ROWS[sel], 1),
                    _ => {}
                }
            }
        }
    }

    /// (name, current value, short note) for one row.
    fn setting(&self, r: Row) -> (&'static str, String, String) {
        match r {
            Row::Agent => ("Agent", self.agent().map(|a| a.label.clone()).unwrap_or_else(|| "none".into()),
                if self.db.agents.is_empty() { "add one with Ctrl+G".into() } else { format!("{} set up", self.db.agents.len()) }),
            Row::Mode => ("Mode", mode_label(&self.cfg.mode).into(), String::new()),
            Row::Access => {
                let a = Access::parse(&self.cfg.access);
                ("Access", a.label().into(), if self.cfg.mode == "inside" { String::new() } else { "applies when mode is inside promptpad".into() })
            }
            Row::Template => ("Promptlate", self.cfg.active_template.clone().unwrap_or_else(|| "none".into()), format!("{} available", self.templates.len())),
            Row::Project => ("Project", self.project_by(self.project.as_deref()).map(|p| p.name.clone()).unwrap_or_else(|| "current folder".into()),
                if self.projects.is_empty() { "add folders with Ctrl+P".into() } else { format!("{} saved", self.projects.len()) }),
            Row::Start => ("Each start", if self.cfg.fresh_start { "no promptlate, full access".into() } else { "keep last choices".into() }, String::new()),
            Row::Usage => ("Usage bar", if self.cfg.usage_bar { "on".into() } else { "off".into() }, "Claude only".into()),
        }
    }

    fn setting_help(&self, r: Row) -> String {
        match r {
            Row::Agent => "Which agent your prompts go to. Add agents, logins and accounts in Ctrl+G.".into(),
            Row::Mode => mode_help(&self.cfg.mode).into(),
            Row::Access => {
                let a = Access::parse(&self.cfg.access);
                let warn = if a == Access::Full { " Only use this in projects where you trust the agent to run anything." } else { "" };
                format!("What an agent running inside promptpad may do: {}.{warn} You can also change it during a chat with Ctrl+O.", a.blurb())
            }
            Row::Template => "The promptlate wrapped around your prompt when you send. Create and edit promptlates in Ctrl+T.".into(),
            Row::Project => "The folder the agent starts in. Save folders as projects with Ctrl+P.".into(),
            Row::Start => "With \"no promptlate, full access\", every promptpad start resets to those, whatever you picked last time. Choose \"keep last choices\" to start where you left off.".into(),
            Row::Usage => "The bar at the bottom of the editor and chat showing how much of your Claude plan's 5-hour and weekly limits you've used. It updates each time Claude replies.".into(),
        }
    }

    fn change(&mut self, r: Row, dir: isize) {
        match r {
            Row::Agent => {
                let n = self.db.agents.len();
                if n == 0 { self.set_status("No agents yet. Add one with Ctrl+G.", true); return; }
                let i = self.db.agents.iter().position(|a| Some(&a.id) == self.cfg.default_agent.as_ref()).unwrap_or(0);
                self.cfg.default_agent = Some(self.db.agents[step(i, n, dir)].id.clone());
            }
            Row::Mode => {
                let i = MODES.iter().position(|m| *m == self.cfg.mode).unwrap_or(0);
                self.cfg.mode = MODES[step(i, MODES.len(), dir)].into();
            }
            Row::Access => {
                let all = [Access::Ask, Access::Edits, Access::Full];
                let i = all.iter().position(|a| *a == Access::parse(&self.cfg.access)).unwrap_or(1);
                self.cfg.access = all[step(i, all.len(), dir)].as_str().into();
            }
            Row::Template => {
                let names: Vec<Option<String>> = std::iter::once(None).chain(self.templates.iter().map(|t| Some(t.name.clone()))).collect();
                let i = names.iter().position(|x| *x == self.cfg.active_template).unwrap_or(0);
                self.cfg.active_template = names[step(i, names.len(), dir)].clone();
            }
            Row::Start => self.cfg.fresh_start = !self.cfg.fresh_start,
            Row::Usage => self.cfg.usage_bar = !self.cfg.usage_bar,
            Row::Project => {
                let ids: Vec<Option<String>> = std::iter::once(None).chain(self.projects.iter().map(|p| Some(p.id.clone()))).collect();
                let i = ids.iter().position(|x| *x == self.project).unwrap_or(0);
                self.set_project(ids[step(i, ids.len(), dir)].clone());
                return;
            }
        }
        store::save_config(&self.cfg);
    }
}

#[cfg(test)]
mod tests {
    use super::step;
    #[test]
    fn stepping_wraps_both_ways() {
        assert_eq!(step(0, 3, -1), 2);
        assert_eq!(step(2, 3, 1), 0);
        assert_eq!(step(1, 3, 1), 2);
        assert_eq!(step(0, 0, 1), 0);
    }
}

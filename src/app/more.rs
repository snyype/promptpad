//! The Stacks tab of the Projects screen, and the Sessions screen.

use super::*;
use crate::store::Stack;

/// Where a tab of the Projects screen goes next.
pub(super) enum Nav { Close, Next, Prev }

/// A promptlate that fits a stack's name, if one does.
fn suggest_promptlate(name: &str) -> Option<&'static str> {
    let n = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| n.contains(w));
    if has(&["service", "svc", "worker", "queue"]) { Some("microservice") }
    else if has(&["api", "server", "backend", "back-end"]) { Some("api") }
    else if has(&["ui", "web", "front", "client", "app", "mobile", "site"]) { Some("ui") }
    else { None }
}

impl App {
    // ---- stacks ----------------------------------------------------------------

    pub(super) fn project_stacks(&mut self, proj: Option<String>, name: &str) -> io::Result<Nav> {
        let mut st = LS::default();
        loop {
            let Some(p) = proj.as_deref().and_then(|id| self.project_by(Some(id))).cloned() else {
                let spec = ListSpec {
                    title: project_tabs(1),
                    subtitle: Some(format!("Stacks belong to a saved project, and {name} isn't one yet. Go back with Tab and press a to add it.")),
                    items: vec![], previews: None, preview_title: "",
                    hints: &[("Tab", "skills"), ("Shift+Tab", "projects"), ("Esc", "back")],
                    empty: "Stacks are the parts of a project that live in their own folders, like an API, a UI or a service.",
                };
                match self.list(&spec, &mut st)? {
                    LE::Key(Key { k: K::Tab, .. }) => return Ok(Nav::Next),
                    LE::Key(Key { k: K::BackTab, .. }) => return Ok(Nav::Prev),
                    LE::Cancel => return Ok(Nav::Close),
                    _ => continue,
                }
            };
            let active_here = self.project.as_deref() == Some(p.id.as_str());
            let mut items = vec![Item::new("Whole project", short_path(&p.path, 70)).tagged(active_here && self.stack.is_none())];
            for s in &p.stacks {
                let rel = Path::new(&s.path).strip_prefix(&p.path).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| s.path.clone());
                let rel = if rel.is_empty() { ".".into() } else { rel };
                let tpl = s.promptlate.as_deref().map(|t| format!("promptlate {t}")).unwrap_or_else(|| "no promptlate".into());
                let missing = if is_dir(&s.path) { String::new() } else { red("  folder missing") };
                items.push(Item { label: s.name.clone(), tag: String::new(), detail: format!("{rel}   {tpl}{missing}") }.tagged(active_here && self.stack.as_deref() == Some(s.id.as_str())));
            }
            items.push(Item { label: cyan("+ Add a stack…"), tag: " ".into(), detail: if p.stacks.is_empty() { "For example: api, ui, auth-service".into() } else { String::new() } });
            let add_idx = items.len() - 1;
            let spec = ListSpec {
                title: project_tabs(1),
                subtitle: Some(format!("Stacks are the parts of {} that live in their own folders, like an API, a UI or a service. Pick one and the agent starts in its folder, with its promptlate.", p.name)),
                items, previews: None, preview_title: "",
                hints: &[("Enter", "select"), ("a", "add stack"), ("t", "promptlate"), ("r", "rename"), ("d", "remove"), ("Tab", "skills"), ("Esc", "back")],
                empty: "",
            };
            let ev = self.list(&spec, &mut st)?;
            let cur: Option<Stack> = if st.sel >= 1 && st.sel < add_idx { p.stacks.get(st.sel - 1).cloned() } else { None };
            match ev {
                LE::Cancel => return Ok(Nav::Close),
                LE::Key(Key { k: K::Tab, .. }) => return Ok(Nav::Next),
                LE::Key(Key { k: K::BackTab, .. }) => return Ok(Nav::Prev),
                LE::Select(0) => {
                    self.set_project(Some(p.id.clone()));
                    self.set_stack(None);
                    self.set_status(format!("Project: {} (whole project)", p.name), false);
                    return Ok(Nav::Close);
                }
                LE::Select(i) if i == add_idx => self.add_stack(&p.id)?,
                LE::Select(_) => {
                    let Some(s) = cur else { continue };
                    if !is_dir(&s.path) { self.set_status(format!("That folder doesn't exist anymore: {}", s.path), true); continue; }
                    self.set_project(Some(p.id.clone()));
                    self.set_stack(Some(s.id.clone()));
                    let mut msg = format!("Stack: {} › {}", p.name, s.name);
                    if let Some(t) = s.promptlate.as_ref().filter(|t| self.templates.iter().any(|x| &x.name == *t)) {
                        self.cfg.active_template = Some(t.clone());
                        store::save_config(&self.cfg);
                        msg.push_str(&format!(", promptlate {t}"));
                    }
                    self.set_status(msg, false);
                    return Ok(Nav::Close);
                }
                LE::Key(k) => match (k.plain(), cur) {
                    (Some('a'), _) => self.add_stack(&p.id)?,
                    (Some('t'), Some(s)) => {
                        if let Some(t) = self.pick_promptlate(&format!("Promptlate for {}", s.name), suggest_promptlate(&s.name))? {
                            self.edit_stack(&p.id, &s.id, |x| x.promptlate = t);
                        }
                    }
                    (Some('r'), Some(s)) => {
                        if let Some(n) = self.ask_text("Rename stack", "New name:", &s.name, false, "")? {
                            if !n.trim().is_empty() { self.edit_stack(&p.id, &s.id, |x| x.name = n.trim().into()); }
                        }
                    }
                    (Some('d'), Some(s)) => {
                        let msg = format!("Remove the stack \"{}\" from {}? The folder itself is not touched.", s.name, p.name);
                        if self.ask_yes_no("Remove stack", &msg, false)? == Some(true) {
                            if let Some(x) = self.projects.iter_mut().find(|x| x.id == p.id) { x.stacks.retain(|y| y.id != s.id); }
                            store::save_projects(&self.projects);
                            if active_here && self.stack.as_deref() == Some(s.id.as_str()) { self.set_stack(None); }
                            self.set_status(format!("Removed the {} stack", s.name), false);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    fn edit_stack(&mut self, pid: &str, sid: &str, f: impl FnOnce(&mut Stack)) {
        if let Some(s) = self.projects.iter_mut().find(|p| p.id == pid).and_then(|p| p.stacks.iter_mut().find(|s| s.id == sid)) { f(s); }
        store::save_projects(&self.projects);
    }

    /// Ask for a promptlate. Outer None: cancelled; Some(None): no promptlate.
    fn pick_promptlate(&mut self, title: &str, suggested: Option<&str>) -> io::Result<Option<Option<String>>> {
        let names: Vec<String> = self.templates.iter().map(|t| t.name.clone()).collect();
        let mut items = vec![Item::new("(none)", "send prompts as written")];
        for t in &self.templates {
            let tip = if Some(t.name.as_str()) == suggested { green("suggested  ") } else { String::new() };
            items.push(Item::new(t.name.clone(), format!("{tip}{}", t.description)));
        }
        let sub = "Picking this stack makes this its promptlate. Change or edit promptlates any time with Ctrl+T.";
        Ok(self.ask_pick(title, sub, items)?.map(|i| if i == 0 { None } else { names.get(i - 1).cloned() }))
    }

    fn add_stack(&mut self, pid: &str) -> io::Result<()> {
        let Some(p) = self.project_by(Some(pid)).cloned() else { return Ok(()) };
        let start = if is_dir(&p.path) { p.path.clone() } else { cwd() };
        let Some(dir) = self.browse_folder(&start)? else { return Ok(()) };
        let default = Path::new(&dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "stack".into());
        let Some(name) = self.ask_text("New stack", &format!("Name for this part of {} (the folder is {}):", p.name, short_path(&dir, 50)), &default, false, "")? else { return Ok(()) };
        let name = if name.trim().is_empty() { default } else { name.trim().to_string() };
        let Some(promptlate) = self.pick_promptlate(&format!("Promptlate for {name}"), suggest_promptlate(&name))? else { return Ok(()) };
        let base = { let s = slug(&name); if s.is_empty() { "stack".to_string() } else { s } };
        let mut id = base.clone();
        let mut n = 2;
        while p.stacks.iter().any(|s| s.id == id) { id = format!("{base}-{n}"); n += 1; }
        if let Some(x) = self.projects.iter_mut().find(|x| x.id == p.id) {
            x.stacks.push(Stack { id, name: name.clone(), path: dir, promptlate });
        }
        store::save_projects(&self.projects);
        self.set_status(format!("Added the {name} stack to {}", p.name), false);
        Ok(())
    }

    // ---- sessions ----------------------------------------------------------------

    /// Every session, newest first. Picking a prompt loads it into the editor
    /// and continues that session.
    pub(super) fn open_sessions(&mut self) -> io::Result<()> {
        let mut st = LS::default();
        loop {
            let all = sessions::list();
            let has_old = !store::load_history(1).is_empty();
            let mut items: Vec<Item> = all.iter().map(|s| {
                let count = if s.count == 1 { "1 prompt ".to_string() } else { format!("{} prompts", s.count) };
                Item::new(s.name.clone(), format!("{count:<11} {}", s.last)).tagged(self.session.as_deref() == Some(s.name.as_str()))
            }).collect();
            let mut previews: Vec<String> = all.iter().map(|s| {
                sessions::prompts(&s.name).iter().map(|p| format!("{}  {}", p.time, p.title)).collect::<Vec<_>>().join("\n")
            }).collect();
            if has_old {
                items.push(Item::new(gray("Older history"), "prompts sent before sessions were added"));
                previews.push(String::new());
            }
            let now = match &self.session { Some(s) => format!("This run's session is {s} (●)."), None => "This run starts a new session with the first prompt you send.".into() };
            let spec = ListSpec {
                title: "Sessions".into(),
                subtitle: Some(format!("Every prompt you send is saved, one Markdown file per prompt, in {}. {now}", short_path(&store::paths().sessions.to_string_lossy(), 50))),
                items, previews: Some(previews), preview_title: "prompts",
                hints: &[("Enter", "open"), ("c", "continue this session"), ("Esc", "back")],
                empty: "No sessions yet. Send a prompt and it's saved here.",
            };
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(()),
                LE::Select(i) if i >= all.len() => self.open_history()?,
                LE::Select(i) => {
                    if self.session_prompts(&all[i].name)? { return Ok(()); }
                }
                LE::Key(k) if k.plain() == Some('c') && st.sel < all.len() => {
                    let name = all[st.sel].name.clone();
                    self.set_status(format!("Continuing {name}: new prompts are saved there."), false);
                    self.session = Some(name);
                    return Ok(());
                }
                _ => {}
            }
        }
    }

    /// Chats run inside promptpad, newest first. Picking one reopens it.
    pub(super) fn open_resume(&mut self) -> io::Result<()> {
        let mut st = LS::default();
        loop {
            let chats = store::load_chats();
            let label = |id: &str| self.db.agents.iter().find(|a| a.id == id).map(|a| a.label.clone()).unwrap_or_else(|| id.to_string());
            let items: Vec<Item> = chats.iter().map(|c| {
                let title = if c.title.is_empty() { "(untitled)".to_string() } else { c.title.clone() };
                Item::new(title, gray(&format!("{:<9} {}  {}", store::ago(c.updated), label(&c.agent), c.place)))
            }).collect();
            let previews: Vec<String> = chats.iter().map(|c| {
                let missing = if is_dir(&c.dir) { "" } else { "  (missing)" };
                let msgs = if c.messages == 1 { "1 message".to_string() } else { format!("{} messages", c.messages) };
                format!("{}\n\nAgent:    {}\nFolder:   {}{missing}\nWhere:    {}\nSent:     {msgs}\nStarted:  {}\nLast:     {}",
                    c.title, label(&c.agent), c.dir, c.place, store::ago(c.created), store::ago(c.updated))
            }).collect();
            let spec = ListSpec {
                title: "Resume a chat".into(),
                subtitle: Some("Chats you had with an agent inside promptpad. Pick one to see the conversation again and carry on: nothing is sent until you write a message.".into()),
                items, previews: Some(previews), preview_title: "chat",
                hints: &[("Enter", "reopen"), ("Esc", "to the editor")],
                empty: "No chats yet. Send a prompt in \"inside promptpad\" mode and it shows up here.",
            };
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(()),
                LE::Select(i) => {
                    let rec = chats[i].clone();
                    let Some(agent) = self.db.agents.iter().find(|a| a.id == rec.agent).cloned() else {
                        self.set_status(format!("The agent \"{}\" isn't set up in promptpad anymore, so this chat can't be reopened.", rec.agent), true);
                        continue;
                    };
                    if !is_dir(&rec.dir) {
                        self.set_status(format!("The chat's folder doesn't exist anymore: {}", rec.dir), true);
                        continue;
                    }
                    // Back in the project and stack the chat ran in, when they still exist.
                    let proj = rec.project.clone().filter(|p| self.projects.iter().any(|x| &x.id == p));
                    let stk = rec.stack.clone().filter(|s| self.project_by(proj.as_deref()).and_then(|p| p.stack(Some(s))).is_some());
                    self.set_project(proj);
                    self.set_stack(stk);
                    return self.resume_chat(agent, rec);
                }
                LE::Key(_) => {}
            }
        }
    }

    /// The prompts of one session. Returns true when one was picked.
    fn session_prompts(&mut self, name: &str) -> io::Result<bool> {
        let ps = sessions::prompts(name);
        let mut st = LS { sel: ps.len().saturating_sub(1), scroll: 0 };
        loop {
            let items = ps.iter().enumerate().map(|(i, p)| {
                let agent = if p.agent.is_empty() { String::new() } else { gray(&format!("  {}", p.agent)) };
                Item::new(format!("{:>3}  {}", i + 1, p.time), format!("{}{agent}", p.title))
            }).collect();
            let spec = ListSpec {
                title: name.to_string(),
                subtitle: Some(format!("{} saved in {}", match ps.len() { 1 => "1 prompt".to_string(), n => format!("{n} prompts") }, short_path(&sessions::dir(name).to_string_lossy(), 60))),
                items, previews: Some(ps.iter().map(|p| p.text.clone()).collect()), preview_title: "prompt",
                hints: &[("Enter", "load into the editor"), ("c", "continue this session"), ("Esc", "back to sessions")],
                empty: "This session has no prompts.",
            };
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(false),
                LE::Select(i) => {
                    let had_draft = !self.ed.is_empty();
                    self.ed.set_text(&ps[i].text);
                    self.save_draft();
                    self.session = Some(name.to_string());
                    let undo = if had_draft { " Ctrl+Z brings back your draft." } else { "" };
                    self.set_status(format!("Loaded prompt {} of {name}. New prompts go into this session.{undo}", i + 1), false);
                    return Ok(true);
                }
                LE::Key(k) if k.plain() == Some('c') => {
                    self.set_status(format!("Continuing {name}: new prompts are saved there."), false);
                    self.session = Some(name.to_string());
                    return Ok(true);
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::suggest_promptlate;
    #[test]
    fn suggestions() {
        assert_eq!(suggest_promptlate("api"), Some("api"));
        assert_eq!(suggest_promptlate("Web UI"), Some("ui"));
        assert_eq!(suggest_promptlate("auth-service"), Some("microservice"));
        assert_eq!(suggest_promptlate("docs"), None);
    }
}

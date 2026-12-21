//! The Stacks tab of the Projects screen, and the Sessions screen.

use super::*;
use crate::store::{Stack, StackApp, ROLES};

/// Where a tab of the Projects screen goes next.
pub(super) enum Nav { Close, Next, Prev }

/// What was picked in a list of threads.
pub(super) enum ThreadPick { New, Open(store::ChatRecord) }

/// Which threads a list shows.
#[derive(Clone)]
pub(super) enum Threads {
    All,
    /// A project's, by id and name.
    Project(String, String),
    /// A stack's, by id and name.
    Stack(String, String),
    /// Those run in a folder outside any project or stack.
    Folder(String),
}

impl Threads {
    pub(super) fn holds(&self, c: &store::ChatRecord) -> bool {
        match self {
            Threads::All => true,
            Threads::Project(id, _) => c.stack.is_none() && c.project.as_deref() == Some(id),
            Threads::Stack(id, _) => c.stack.as_deref() == Some(id),
            Threads::Folder(d) => c.project.is_none() && c.stack.is_none() && same_path(&c.dir, d),
        }
    }
    fn title(&self) -> String {
        match self {
            Threads::All => "Resume a chat".into(),
            Threads::Project(_, n) => format!("Threads in project {}", bold(n)),
            Threads::Stack(_, n) => format!("Threads in stack {}", bold(n)),
            Threads::Folder(d) => format!("Threads in {}", bold(&short_path(d, 50))),
        }
    }
}

/// The promptlate that fits a role, if one does.
fn role_promptlate(role: &str) -> Option<&'static str> {
    match role { "service" => Some("microservice"), "api" => Some("api"), "ui" => Some("ui"), _ => None }
}

/// "web (UI), api (API), billing (microservice)".
fn app_list(s: &Stack) -> String {
    if s.apps.is_empty() { return "no folders yet".into(); }
    s.apps.iter().map(|a| format!("{} ({})", a.name, store::role_label(&a.role))).collect::<Vec<_>>().join(", ")
}

impl App {
    // ---- stacks ----------------------------------------------------------------

    /// The Stacks tab: every stack. A stack is a group of app folders that work together.
    pub(super) fn project_stacks(&mut self, _proj: Option<String>, _name: &str) -> io::Result<Nav> {
        let mut st = LS::default();
        loop {
            let stacks = self.stacks.clone();
            let chats = store::load_chats();
            let mut items = vec![Item::new("No stack", "the agent works in the project or current folder").tagged(self.stack.is_none())];
            let mut previews = vec!["No stack: prompts go as written, in the project or current folder.".to_string()];
            for s in &stacks {
                let missing = s.apps.iter().filter(|a| !is_dir(&a.path)).count();
                let warn = if missing > 0 { red(&format!("  {missing} folder{} missing", if missing == 1 { "" } else { "s" })) } else { String::new() };
                let n = chats.iter().filter(|c| c.stack.as_deref() == Some(s.id.as_str())).count();
                let threads = if n == 0 { String::new() } else { gray(&format!("  {n} thread{}", if n == 1 { "" } else { "s" })) };
                items.push(Item::new(s.name.clone(), format!("{}{warn}{threads}", app_list(s))).tagged(self.stack.as_deref() == Some(s.id.as_str())));
                previews.push(if s.apps.is_empty() { "Add the stack's folders with e.".into() } else { s.prompt() });
            }
            items.push(Item { label: cyan("+ New stack…"), tag: " ".into(), detail: if stacks.is_empty() { "For example: shop = web (UI) + api (API) + billing (microservice)".into() } else { String::new() } });
            previews.push(String::new());
            let add_idx = items.len() - 1;
            let spec = ListSpec {
                title: project_tabs(1),
                subtitle: Some("A stack is a group of apps in their own folders that work together: a UI, APIs, microservices. Pick one and the agent works across all of them, told what each app is and how they connect (shown on the right).".into()),
                items, previews: Some(previews), preview_title: "what the agent is told",
                hints: &[("Enter", "open latest thread"), ("u", "use, new prompt"), ("h", "threads"), ("e", "edit folders"), ("n", "new stack"), ("r", "rename"), ("t", "promptlate"), ("d", "delete"), ("Tab", "threads"), ("Esc", "back")],
                empty: "",
            };
            let ev = self.list(&spec, &mut st)?;
            let cur: Option<Stack> = if st.sel >= 1 && st.sel < add_idx { stacks.get(st.sel - 1).cloned() } else { None };
            match ev {
                LE::Cancel => return Ok(Nav::Close),
                LE::Key(Key { k: K::Tab, .. }) => return Ok(Nav::Next),
                LE::Key(Key { k: K::BackTab, .. }) => return Ok(Nav::Prev),
                LE::Select(i) if i == add_idx => { if let Some(id) = self.new_stack()? { st.sel = self.stacks.iter().position(|s| s.id == id).map(|i| i + 1).unwrap_or(0); } }
                LE::Select(0) => {
                    self.set_stack(None);
                    self.set_status("No stack: the agent works in the project or current folder.", false);
                    return Ok(Nav::Close);
                }
                LE::Select(_) => {
                    let Some(s) = cur else { continue };
                    if s.apps.is_empty() { self.edit_stack_apps(&s.id)?; continue; }
                    if let Some(a) = s.apps.iter().find(|a| !is_dir(&a.path)) { self.set_status(format!("{}'s folder doesn't exist anymore: {}", a.name, a.path), true); continue; }
                    self.use_stack(&s);
                    if let Some(rec) = self.latest_thread(&Threads::Stack(s.id.clone(), String::new())) { self.reopen(rec)?; }
                    return Ok(Nav::Close);
                }
                LE::Key(k) => match (k.plain(), cur) {
                    (Some('n' | 'a'), _) => { if let Some(id) = self.new_stack()? { st.sel = self.stacks.iter().position(|s| s.id == id).map(|i| i + 1).unwrap_or(0); } }
                    (Some('h'), Some(s)) => self.open_threads(Threads::Stack(s.id.clone(), s.name.clone()))?,
                    (Some('u'), Some(s)) if !s.apps.is_empty() => { self.use_stack(&s); return Ok(Nav::Close); }
                    (Some('e'), Some(s)) => self.edit_stack_apps(&s.id)?,
                    (Some('t'), Some(s)) => {
                        let hint = s.apps.first().and_then(|a| role_promptlate(&a.role));
                        if let Some(t) = self.pick_promptlate(&format!("Promptlate for {}", s.name), hint)? { self.edit_stack(&s.id, |x| x.promptlate = t); }
                    }
                    (Some('r'), Some(s)) => {
                        if let Some(n) = self.ask_text("Rename stack", "New name:", &s.name, false, "")? {
                            if !n.trim().is_empty() { self.edit_stack(&s.id, |x| x.name = n.trim().into()); }
                        }
                    }
                    (Some('d'), Some(s)) => {
                        let msg = format!("Delete the stack \"{}\"? Its folders are not touched.", s.name);
                        if self.ask_yes_no("Delete stack", &msg, false)? == Some(true) {
                            self.stacks.retain(|y| y.id != s.id);
                            store::save_stacks(&self.stacks);
                            if self.stack.as_deref() == Some(s.id.as_str()) { self.set_stack(None); }
                            self.set_status(format!("Deleted the {} stack", s.name), false);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    /// Make `s` the active stack, with its promptlate if it has one.
    fn use_stack(&mut self, s: &Stack) {
        self.set_stack(Some(s.id.clone()));
        let mut msg = format!("Stack: {} ({})", s.name, app_list(s));
        if let Some(t) = s.promptlate.as_ref().filter(|t| self.templates.iter().any(|x| &x.name == *t)) {
            self.cfg.active_template = Some(t.clone());
            store::save_config(&self.cfg);
            msg.push_str(&format!(", promptlate {t}"));
        }
        self.set_status(msg, false);
    }

    fn edit_stack(&mut self, id: &str, f: impl FnOnce(&mut Stack)) {
        if let Some(s) = self.stacks.iter_mut().find(|s| s.id == id) { f(s); }
        store::save_stacks(&self.stacks);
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

    /// Ask for a role. None: cancelled.
    fn pick_role(&mut self, app: &str, current: &str) -> io::Result<Option<String>> {
        let items = ROLES.iter().map(|r| {
            let what = match *r { "ui" => "what people see and click: web, mobile, desktop", "api" => "serves requests from the UI or other apps", "service" => "a smaller service the APIs and other services call", _ => "a library, worker, database or anything else" };
            Item::new(store::role_label(r), what).tagged(*r == current)
        }).collect();
        Ok(self.ask_pick(&format!("What is {app}?"), "The agent is told each app's role and works out how they connect from it.", items)?.map(|i| ROLES[i].to_string()))
    }

    /// Ask for a folder, then its name and role, and add it to the stack.
    fn add_stack_app(&mut self, id: &str) -> io::Result<bool> {
        let start = self.stack_by(Some(id)).and_then(|s| s.apps.last()).and_then(|a| Path::new(&a.path).parent().map(|p| p.to_string_lossy().into_owned())).unwrap_or_else(cwd);
        let Some(dir) = self.browse_folder(&start)? else { return Ok(false) };
        if self.stack_by(Some(id)).is_some_and(|s| s.apps.iter().any(|a| same_path(&a.path, &dir))) {
            self.set_status("That folder is already in this stack.", true);
            return Ok(false);
        }
        let default = Path::new(&dir).file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "app".into());
        let Some(name) = self.ask_text("Add a folder", &format!("Name for this app (the folder is {}):", short_path(&dir, 50)), &default, false, "")? else { return Ok(false) };
        let name = if name.trim().is_empty() { default } else { name.trim().to_string() };
        let Some(role) = self.pick_role(&name, store::guess_role(&name))? else { return Ok(false) };
        self.edit_stack(id, |s| s.apps.push(StackApp { name: name.clone(), path: dir, role }));
        Ok(true)
    }

    /// Name a new stack and add its folders. Returns its id.
    fn new_stack(&mut self) -> io::Result<Option<String>> {
        let Some(name) = self.ask_text("New stack", "Name for the stack (the system its apps make up, like shop or payments):", "", false, "")? else { return Ok(None) };
        let name = name.trim().to_string();
        if name.is_empty() { return Ok(None); }
        let base = { let s = slug(&name); if s.is_empty() { "stack".to_string() } else { s } };
        let mut id = base.clone();
        let mut n = 2;
        while self.stacks.iter().any(|s| s.id == id) { id = format!("{base}-{n}"); n += 1; }
        self.stacks.push(Stack { id: id.clone(), name: name.clone(), ..Default::default() });
        store::save_stacks(&self.stacks);
        // Folders one after another, until the user says that's all.
        while self.add_stack_app(&id)? {
            let have = self.stack_by(Some(&id)).map(app_list).unwrap_or_default();
            if self.ask_yes_no("Add a folder", &format!("{name} has: {have}. Add another folder?"), true)? != Some(true) { break; }
        }
        self.edit_stack_apps(&id)?;
        Ok(Some(id))
    }

    /// One stack's folders: add, rename, change roles, remove; and how they connect.
    fn edit_stack_apps(&mut self, id: &str) -> io::Result<()> {
        let mut st = LS::default();
        loop {
            let Some(s) = self.stack_by(Some(id)).cloned() else { return Ok(()) };
            let mut items: Vec<Item> = s.apps.iter().map(|a| {
                let missing = if is_dir(&a.path) { String::new() } else { red("  folder missing") };
                Item::new(a.name.clone(), format!("{:<13}{}{missing}", store::role_label(&a.role), short_path(&a.path, 60)))
            }).collect();
            items.push(Item { label: cyan("+ Add a folder…"), tag: " ".into(), detail: if s.apps.is_empty() { "Each app of the stack: its UI, APIs, services".into() } else { String::new() } });
            let add_idx = items.len() - 1;
            items.push(Item { label: cyan("How they connect…"), tag: " ".into(), detail: if s.links.trim().is_empty() { gray("worked out from the roles; c to write your own") } else { s.links.lines().next().unwrap_or("").to_string() } });
            let links_idx = items.len() - 1;
            let n = items.len();
            let spec = ListSpec {
                title: format!("Stack {}", bold(&s.name)),
                subtitle: Some(format!("The apps of {} and their roles. The agent starts in {} and can work in every folder.", s.name, s.dir().map(|d| short_path(&d, 50)).unwrap_or_else(|| "the first folder".into()))),
                items, previews: Some(vec![s.prompt(); n]), preview_title: "what the agent is told",
                hints: &[("Enter", "change role"), ("a", "add folder"), ("r", "rename"), ("d", "remove"), ("c", "how they connect"), ("Esc", "done")],
                empty: "",
            };
            let ev = self.list(&spec, &mut st)?;
            let cur = s.apps.get(st.sel).cloned().filter(|_| st.sel < add_idx);
            match ev {
                LE::Cancel => return Ok(()),
                LE::Select(i) if i == add_idx => { self.add_stack_app(id)?; }
                LE::Select(i) if i == links_idx => self.edit_links(id)?,
                LE::Select(i) => {
                    let Some(a) = cur else { continue };
                    if let Some(r) = self.pick_role(&a.name, &a.role)? { self.edit_stack(id, |x| x.apps[i].role = r); }
                }
                LE::Key(k) => match (k.plain(), cur) {
                    (Some('a'), _) => { self.add_stack_app(id)?; }
                    (Some('c'), _) => self.edit_links(id)?,
                    (Some('r'), Some(a)) => {
                        if let Some(nm) = self.ask_text("Rename app", "New name:", &a.name, false, "")? {
                            if !nm.trim().is_empty() { let i = st.sel; self.edit_stack(id, |x| x.apps[i].name = nm.trim().into()); }
                        }
                    }
                    (Some('d'), Some(a)) => {
                        if self.ask_yes_no("Remove folder", &format!("Remove {} from {}? The folder itself is not touched.", a.name, s.name), false)? == Some(true) {
                            let i = st.sel;
                            self.edit_stack(id, |x| { x.apps.remove(i); });
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    fn edit_links(&mut self, id: &str) -> io::Result<()> {
        let Some(s) = self.stack_by(Some(id)).cloned() else { return Ok(()) };
        let now = if s.links.trim().is_empty() { String::new() } else { s.links.lines().collect::<Vec<_>>().join("; ") };
        let hint = format!("Worked out from the roles: {}", s.connections().join(" "));
        let Some(t) = self.ask_text("How they connect", "In your words, separated by ; (for example: web calls orders-api; orders-api sends events to billing). Empty: work it out from the roles.", &now, false, &hint)? else { return Ok(()) };
        let links = t.split(';').map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n");
        self.edit_stack(id, |x| x.links = links);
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
    pub(super) fn open_resume(&mut self) -> io::Result<()> { self.open_threads(Threads::All) }

    /// Rows and previews for a list of threads.
    fn thread_rows(&self, chats: &[store::ChatRecord]) -> (Vec<Item>, Vec<String>) {
        let label = |id: &str| self.db.agents.iter().find(|a| a.id == id).map(|a| a.label.clone()).unwrap_or_else(|| id.to_string());
        let items = chats.iter().map(|c| {
            let title = if c.title.is_empty() { "(untitled)".to_string() } else { c.title.clone() };
            let place = match (&c.stack, &c.project) { (Some(_), _) | (None, Some(_)) => c.place.clone(), _ => format!("folder {}", short_path(&c.dir, 30)) };
            Item::new(title, gray(&format!("{:<9} {:<28} {}", store::ago(c.updated), place, label(&c.agent))))
        }).collect();
        let previews = chats.iter().map(|c| {
            let missing = if is_dir(&c.dir) { "" } else { "  (missing)" };
            let msgs = if c.messages == 1 { "1 message".to_string() } else { format!("{} messages", c.messages) };
            let said = if c.thread.is_empty() { String::new() } else { chat::thread_preview(&c.thread, 200) };
            format!("{}\n\nAgent:    {}\nFolder:   {}{missing}\nWhere:    {}\nSent:     {msgs}\nStarted:  {}\nLast:     {}\n{said}",
                c.title, label(&c.agent), c.dir, c.place, store::ago(c.created), store::ago(c.updated))
        }).collect();
        (items, previews)
    }

    /// Choose a thread of `of`, newest first. With `offer_new`, the first row starts a new one.
    pub(super) fn pick_thread(&mut self, of: Threads, offer_new: bool) -> io::Result<Option<ThreadPick>> {
        let chats: Vec<store::ChatRecord> = store::load_chats().into_iter().filter(|c| of.holds(c)).collect();
        let (mut items, mut previews) = self.thread_rows(&chats);
        if offer_new {
            items.insert(0, Item { label: cyan("+ New thread"), tag: " ".into(), detail: gray("start a fresh conversation here") });
            previews.insert(0, String::new());
        }
        let skip = usize::from(offer_new);
        let mut st = LS { sel: if offer_new && !chats.is_empty() { 1 } else { 0 }, scroll: 0 };
        let spec = ListSpec {
            title: of.title(),
            subtitle: Some("Conversations you had with an agent inside promptpad, newest first. Pick one to read it again and carry on: nothing is sent until you write a message.".into()),
            items, previews: Some(previews), preview_title: "thread",
            hints: &[("Enter", "open"), ("Esc", "back")],
            empty: "No threads here yet. Send a prompt in \"inside promptpad\" mode and the conversation is kept here.",
        };
        loop {
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(None),
                LE::Select(0) if offer_new => return Ok(Some(ThreadPick::New)),
                LE::Select(i) => return Ok(chats.get(i - skip).cloned().map(ThreadPick::Open)),
                LE::Key(_) => {}
            }
        }
    }

    /// Threads, newest first: all of them, or one project's or stack's. Picking one reopens it.
    pub(super) fn open_threads(&mut self, of: Threads) -> io::Result<()> {
        loop {
            match self.pick_thread(of.clone(), false)? {
                Some(ThreadPick::Open(rec)) => { if self.reopen(rec)? { return Ok(()); } }
                _ => return Ok(()),
            }
        }
    }

    /// The Threads tab of Ctrl+P: every thread, with where it belongs.
    pub(super) fn threads_tab(&mut self) -> io::Result<Nav> {
        let mut st = LS::default();
        loop {
            let chats = store::load_chats();
            let (items, previews) = self.thread_rows(&chats);
            let spec = ListSpec {
                title: project_tabs(2),
                subtitle: Some("Every conversation you had inside promptpad, newest first: its title, when it was last updated, and the project, stack or folder it belongs to. Enter reopens it there.".into()),
                items, previews: Some(previews), preview_title: "thread",
                hints: &[("Enter", "open"), ("Tab", "skills"), ("Shift+Tab", "stacks"), ("Esc", "back")],
                empty: "No threads yet. Send a prompt in \"inside promptpad\" mode and the conversation is kept here.",
            };
            match self.list(&spec, &mut st)? {
                LE::Cancel => return Ok(Nav::Close),
                LE::Key(Key { k: K::Tab, .. }) => return Ok(Nav::Next),
                LE::Key(Key { k: K::BackTab, .. }) => return Ok(Nav::Prev),
                LE::Select(i) => { if let Some(rec) = chats.get(i).cloned() { if self.reopen(rec)? { return Ok(Nav::Close); } } }
                LE::Key(_) => {}
            }
        }
    }

    /// The newest thread of `of`, if it has any.
    pub(super) fn latest_thread(&self, of: &Threads) -> Option<store::ChatRecord> {
        store::load_chats().into_iter().find(|c| of.holds(c))
    }

    /// Reopen a thread in the project or stack it ran in. False (with a status
    /// message) when it can't be.
    pub(super) fn reopen(&mut self, rec: store::ChatRecord) -> io::Result<bool> {
        let Some(agent) = self.db.agents.iter().find(|a| a.id == rec.agent).cloned() else {
            self.set_status(format!("The agent \"{}\" isn't set up in promptpad anymore, so this thread can't be reopened.", rec.agent), true);
            return Ok(false);
        };
        if !is_dir(&rec.dir) {
            self.set_status(format!("The thread's folder doesn't exist anymore: {}", rec.dir), true);
            return Ok(false);
        }
        // Back in the project and stack the thread ran in, when they still exist.
        let proj = rec.project.clone().filter(|p| self.projects.iter().any(|x| &x.id == p));
        let stk = rec.stack.clone().filter(|s| self.stack_by(Some(s)).is_some());
        self.set_project(proj);
        self.set_stack(stk);
        self.resume_chat(agent, rec)?;
        Ok(true)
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
    use super::role_promptlate;
    use super::Threads;
    use crate::store::ChatRecord;

    #[test]
    fn threads_belong_to_their_place() {
        let rec = |p: Option<&str>, s: Option<&str>, dir: &str| ChatRecord { project: p.map(String::from), stack: s.map(String::from), dir: dir.into(), ..Default::default() };
        let (proj, stk, here) = (rec(Some("shop"), None, "/x"), rec(None, Some("pay"), "/y"), rec(None, None, "/z"));
        let p = Threads::Project("shop".into(), String::new());
        let s = Threads::Stack("pay".into(), String::new());
        let f = Threads::Folder("/z".into());
        assert!(p.holds(&proj) && !p.holds(&stk) && !p.holds(&here));
        assert!(s.holds(&stk) && !s.holds(&proj));
        assert!(f.holds(&here) && !f.holds(&proj) && !f.holds(&stk));
        assert!(Threads::All.holds(&proj));
    }
    use crate::store::guess_role;
    #[test]
    fn suggestions() {
        let s = |n: &str| role_promptlate(guess_role(n));
        assert_eq!(s("api"), Some("api"));
        assert_eq!(s("Web UI"), Some("ui"));
        assert_eq!(s("auth-service"), Some("microservice"));
        assert_eq!(s("docs"), None);
    }
}

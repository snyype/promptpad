//! Finding skills inside a project folder: every SKILL.md / skills.md /
//! SKILLS.md (any case), such as Claude Code's .claude/skills/<name>/SKILL.md.

use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    /// The path relative to the project folder, for display.
    pub rel: String,
}

/// Folders that never hold a project's own skills, and are slow to walk.
const SKIP: &[&str] = &[".git", "node_modules", "target", "dist", "build", "vendor", ".venv", "venv", "__pycache__", ".next", ".cache", ".idea", ".vs"];
const MAX_DEPTH: usize = 8;
const MAX_ENTRIES: usize = 40_000;

fn is_skill_file(name: &str) -> bool {
    let n = name.to_lowercase();
    n == "skill.md" || n == "skills.md"
}

/// All skills under `root`, sorted by name.
pub fn find(root: &Path) -> Vec<Skill> {
    let mut out = vec![];
    let mut seen = 0usize;
    walk(root, root, 0, &mut seen, &mut out);
    out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.rel.cmp(&b.rel)));
    out
}

fn walk(root: &Path, dir: &Path, depth: usize, seen: &mut usize, out: &mut Vec<Skill>) {
    if depth > MAX_DEPTH || *seen > MAX_ENTRIES { return; }
    let Ok(rd) = fs::read_dir(dir) else { return };
    let mut dirs = vec![];
    for e in rd.flatten() {
        *seen += 1;
        let name = e.file_name().to_string_lossy().into_owned();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if !SKIP.contains(&name.as_str()) { dirs.push(e.path()); }
        } else if ft.is_file() && is_skill_file(&name) {
            if let Some(s) = read(root, &e.path()) { out.push(s); }
        }
    }
    dirs.sort();
    for d in dirs { walk(root, &d, depth + 1, seen, out); }
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    let s = s.strip_prefix('"').and_then(|x| x.strip_suffix('"'))
        .or_else(|| s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
        .unwrap_or(s);
    s.trim().to_string()
}

/// Name and description from YAML frontmatter, else from the folder name and
/// the first line of text.
pub fn parse(text: &str, path: &Path) -> (String, String) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text).replace("\r\n", "\n");
    let (mut name, mut desc) = (String::new(), String::new());
    let mut body = text.as_str();
    if let Some(rest) = text.strip_prefix("---\n") {
        if let Some(end) = rest.find("\n---") {
            let fm = &rest[..end];
            let lines: Vec<&str> = fm.lines().collect();
            let mut i = 0;
            while i < lines.len() {
                let l = lines[i];
                if let Some(v) = l.strip_prefix("name:") { name = unquote(v); }
                if let Some(v) = l.strip_prefix("description:") {
                    let v = v.trim();
                    if v.is_empty() || v == ">" || v == "|" || v == ">-" || v == "|-" {
                        // A folded block: the indented lines that follow.
                        let mut parts = vec![];
                        while i + 1 < lines.len() && lines[i + 1].starts_with([' ', '\t']) { i += 1; parts.push(lines[i].trim()); }
                        desc = parts.join(" ");
                    } else {
                        desc = unquote(v);
                    }
                }
                i += 1;
            }
            body = &rest[(end + 4).min(rest.len())..];
        }
    }
    if name.is_empty() {
        let file = path.file_name().map(|f| f.to_string_lossy().to_lowercase()).unwrap_or_default();
        let parent = path.parent().and_then(|p| p.file_name()).map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
        let heading = body.lines().find_map(|l| l.strip_prefix("# ")).map(|h| h.trim().to_string());
        name = if file == "skill.md" && !parent.is_empty() { parent } else { heading.clone().unwrap_or(parent) };
    }
    if desc.is_empty() {
        desc = body.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("---")).unwrap_or("").to_string();
    }
    (name, desc)
}

fn read(root: &Path, path: &Path) -> Option<Skill> {
    let text = fs::read_to_string(path).ok()?;
    let (name, description) = parse(&text, path);
    let rel = path.strip_prefix(root).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string_lossy().into_owned());
    Some(Skill { name, description, path: path.to_path_buf(), rel })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter() {
        let t = "---\nname: pdf-tools\ndescription: \"Fill and merge PDF files\"\n---\n# PDF\nbody";
        assert_eq!(parse(t, Path::new("x/SKILL.md")), ("pdf-tools".into(), "Fill and merge PDF files".into()));
        let folded = "---\nname: review\ndescription: >\n  Reviews code\n  for bugs.\nallowed-tools: Read\n---\n";
        assert_eq!(parse(folded, Path::new("SKILL.md")).1, "Reviews code for bugs.");
    }

    #[test]
    fn without_frontmatter() {
        assert_eq!(parse("# Deploy\n\nShip it to prod.", Path::new("a/deploy/SKILL.md")), ("deploy".into(), "Ship it to prod.".into()));
        assert_eq!(parse("# Team skills\n\nHow we work.", Path::new("docs/SKILLS.md")), ("Team skills".into(), "How we work.".into()));
    }

    #[test]
    fn finds_skill_files_and_skips_heavy_folders() {
        let root = std::env::temp_dir().join(format!("pp-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mk = |rel: &str, body: &str| {
            let p = root.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        };
        mk(".claude/skills/release/SKILL.md", "---\nname: release\ndescription: Cut a release\n---\n");
        mk("docs/skills.md", "# Writing\n\nHow to write docs.");
        mk("SKILLS.md", "# Root skills\n\nTop level.");
        mk("node_modules/pkg/SKILL.md", "# ignored");
        mk("src/notes.md", "# not a skill");
        let found = find(&root);
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, vec!["release", "Root skills", "Writing"]);
        assert!(found[0].rel.ends_with("SKILL.md") && found[0].rel.contains("release"));
        let _ = fs::remove_dir_all(&root);
    }
}

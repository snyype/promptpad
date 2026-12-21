//! `promptpad update` (also `pp update`): fetch the latest GitHub release for this platform, verify its
//! SHA-256, and replace the running binary. Downloads go through the system
//! `curl` (built into Windows 10+, macOS and most Linux), which keeps TLS out of
//! the binary.

use sha2::{Digest, Sha256};
use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

pub const REPO: &str = "snyype/promptpad";
pub const SITE: &str = "https://snyype.github.io/promptpad";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn changelog_url(version: &str) -> String { format!("{SITE}/changelog.html#v{version}") }

/// The release asset built for this OS and CPU (see .github/workflows/release.yml).
fn asset_name() -> Option<&'static str> {
    Some(match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => "pp-x86_64-pc-windows-msvc.zip",
        ("windows", "aarch64") => "pp-aarch64-pc-windows-msvc.zip",
        ("linux", "x86_64") => "pp-x86_64-unknown-linux-musl.tar.gz",
        ("linux", "aarch64") => "pp-aarch64-unknown-linux-musl.tar.gz",
        ("macos", "x86_64") => "pp-x86_64-apple-darwin.tar.gz",
        ("macos", "aarch64") => "pp-aarch64-apple-darwin.tar.gz",
        _ => return None,
    })
}

fn curl(args: &[&str]) -> io::Result<Vec<u8>> {
    let out = Command::new("curl")
        .args(["-fsSL", "--retry", "2", "-H", "User-Agent: promptpad-updater"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| io::Error::new(e.kind(), format!("couldn't run curl ({e}). Install curl, or download promptpad from https://github.com/{REPO}/releases")))?;
    if !out.status.success() {
        return Err(io::Error::other(format!("download failed: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(out.stdout)
}

fn parse_version(v: &str) -> (u64, u64, u64) {
    let mut it = v.trim().trim_start_matches('v').split(['.', '-']).map(|p| p.parse::<u64>().unwrap_or(0));
    (it.next().unwrap_or(0), it.next().unwrap_or(0), it.next().unwrap_or(0))
}

pub fn is_newer(latest: &str, current: &str) -> bool { parse_version(latest) > parse_version(current) }

/// The tag at the end of a ".../releases/tag/<tag>" URL.
fn tag_from_url(url: &str) -> Option<String> {
    let tag = url.trim().split("/releases/tag/").nth(1)?.split(['?', '#']).next()?.trim_end_matches('/');
    (!tag.is_empty()).then(|| tag.to_string())
}

/// Follows github.com/<repo>/releases/latest, which redirects to the newest
/// release's page. Unlike api.github.com this isn't rate-limited per IP.
fn latest_tag() -> io::Result<String> {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let url = curl(&["-I", "-o", null, "-w", "%{url_effective}", &format!("https://github.com/{REPO}/releases/latest")])?;
    tag_from_url(&String::from_utf8_lossy(&url)).ok_or_else(|| io::Error::other("no release found on GitHub yet"))
}

fn sha256_hex(p: &Path) -> io::Result<String> {
    let bytes = fs::read(p)?;
    Ok(Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect())
}

/// The running executable, with links resolved.
fn current_exe() -> io::Result<PathBuf> {
    let exe = env::current_exe()?.canonicalize()?;
    Ok(PathBuf::from(exe.to_string_lossy().trim_start_matches(r"\\?\")))
}

/// promptpad installs under two names, `pp` and `promptpad`. Given one, the other.
fn other_name(exe: &Path) -> Option<&'static str> {
    match exe.file_stem()?.to_str()? { "pp" => Some("promptpad"), "promptpad" => Some("pp"), _ => None }
}

fn exe_name(stem: &str) -> String { if cfg!(windows) { format!("{stem}.exe") } else { stem.to_string() } }

/// Put `new_bin` at `target`, even while `target` is running.
fn swap_in(new_bin: &Path, target: &Path) -> io::Result<()> {
    let dir = target.parent().ok_or_else(|| io::Error::other("can't find promptpad's folder"))?;
    let stem = target.file_stem().and_then(|s| s.to_str()).unwrap_or("pp");
    if cfg!(windows) {
        // A running .exe can't be overwritten, but it can be renamed. Copy
        // first, so promptpad closing mid-update never leaves half a binary.
        let new = dir.join(format!("{stem}.new.exe"));
        fs::copy(new_bin, &new)?;
        let old = dir.join(format!("{stem}.old.exe"));
        let _ = fs::remove_file(&old);
        let moved = target.exists() && fs::rename(target, &old).is_ok();
        if let Err(e) = fs::rename(&new, target) {
            if moved { let _ = fs::rename(&old, target); }
            let _ = fs::remove_file(&new);
            return Err(e);
        }
    } else {
        let tmp = dir.join(format!(".{stem}.new"));
        fs::copy(new_bin, &tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o755))?;
        }
        fs::rename(&tmp, target)?;
    }
    Ok(())
}

/// Swap `new_bin` in for the running executable, and for its twin under the
/// other name when that's a separate file (a link follows by itself).
fn replace_exe(new_bin: &Path) -> io::Result<PathBuf> {
    let exe = current_exe()?;
    swap_in(new_bin, &exe)?;
    if let (Some(other), Some(dir)) = (other_name(&exe), exe.parent()) {
        let twin = dir.join(exe_name(other));
        if fs::symlink_metadata(&twin).map(|m| m.is_file()).unwrap_or(false) { swap_in(new_bin, &twin)?; }
    }
    Ok(exe)
}

/// Make sure promptpad answers to both `pp` and `promptpad` when it lives in
/// its own install folder (~/.promptpad/bin). Installs from before 1.1 only had `pp`.
pub fn ensure_both_names() {
    let _ = (|| -> io::Result<()> {
        let exe = current_exe()?;
        let dir = exe.parent().ok_or_else(|| io::Error::other("no folder"))?;
        let home_bin = crate::store::home_dir().join(".promptpad").join("bin");
        let same = |a: &Path, b: &Path| a.canonicalize().ok().zip(b.canonicalize().ok()).is_some_and(|(x, y)| x == y);
        if !same(dir, &home_bin) { return Ok(()); }
        let Some(other) = other_name(&exe) else { return Ok(()) };
        let twin = dir.join(exe_name(other));
        if fs::symlink_metadata(&twin).is_ok() { return Ok(()); }
        #[cfg(unix)]
        { std::os::unix::fs::symlink(exe.file_name().unwrap_or_default(), &twin)?; }
        #[cfg(not(unix))]
        { fs::copy(&exe, &twin)?; }
        Ok(())
    })();
}

/// Remove the previous binaries left behind by an update on Windows.
pub fn cleanup_old() {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            for stem in ["pp", "promptpad"] { let _ = fs::remove_file(dir.join(format!("{stem}.old.exe"))); }
        }
    }
}

/// Download release `tag` for this system, check it, and put it in place of
/// the running binary. `say` hears each step. Prints nothing itself, so it can
/// run behind promptpad's screen.
fn install(tag: &str, latest: &str, say: &dyn Fn(String)) -> io::Result<PathBuf> {
    let asset = asset_name().ok_or_else(|| {
        io::Error::other(format!("there is no prebuilt promptpad for this system. Build it with: cargo install --git https://github.com/{REPO}"))
    })?;
    let tmp = env::temp_dir().join(format!("pp-update-{}", std::process::id()));
    fs::create_dir_all(&tmp)?;
    let result = (|| -> io::Result<PathBuf> {
        let base = format!("https://github.com/{REPO}/releases/download/{tag}/{asset}");
        let archive = tmp.join(asset);
        let archive_s = archive.to_string_lossy().into_owned();
        say(format!("Downloading promptpad {latest} ({asset})…"));
        curl(&["-o", &archive_s, &base])?;
        let sums = String::from_utf8_lossy(&curl(&[&format!("{base}.sha256")])?).to_string();
        let expected = sums.split_whitespace().next().unwrap_or("").to_lowercase();
        let actual = sha256_hex(&archive)?;
        if expected.len() != 64 || expected != actual {
            return Err(io::Error::other("the download's checksum doesn't match, so nothing was installed. Try again later."));
        }
        // bsdtar ships with Windows 10+ and reads .zip as well as .tar.gz.
        let out = Command::new("tar").arg("-xf").arg(&archive).arg("-C").arg(&tmp).stdin(Stdio::null()).output()?;
        if !out.status.success() { return Err(io::Error::other("couldn't unpack the download")); }
        let bin = tmp.join(if cfg!(windows) { "pp.exe" } else { "pp" });
        if !bin.is_file() { return Err(io::Error::other("the download didn't contain promptpad")); }
        replace_exe(&bin).map_err(|e| io::Error::new(e.kind(), format!("couldn't replace promptpad ({e}). If it is installed in a protected folder, run the update from an elevated terminal.")))
    })();
    let _ = fs::remove_dir_all(&tmp);
    result
}

pub fn run(check_only: bool) -> io::Result<()> {
    println!("Checking for a newer promptpad…");
    let tag = latest_tag()?;
    let latest = tag.trim_start_matches('v').to_string();
    if !is_newer(&latest, VERSION) {
        println!("promptpad {VERSION} is the latest version.");
        return Ok(());
    }
    if check_only {
        println!("promptpad {latest} is available (you have {VERSION}). Run `promptpad update` to install it.");
        println!("What's new: {}", changelog_url(&latest));
        return Ok(());
    }
    let exe = install(&tag, &latest, &|m| println!("{m}"))?;
    let out = Command::new(&exe).arg("--version").output().map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default();
    println!("\nUpdated promptpad {VERSION} → {}.", if out.is_empty() { latest.clone() } else { out });
    println!("See what's new: {}", changelog_url(&latest));
    Ok(())
}

/// What the background check found, for the header: set once it has finished.
static NOTICE: Mutex<Option<String>> = Mutex::new(None);

pub fn notice() -> Option<String> { NOTICE.lock().ok()?.clone() }

/// A binary that cargo built (in a target/debug or target/release folder).
/// Updating would overwrite someone's own build, so it is only told.
fn cargo_build(exe: &Path) -> bool {
    let dir = exe.parent();
    let name = dir.and_then(|d| d.file_name()).and_then(|n| n.to_str());
    let up = dir.and_then(|d| d.parent()).and_then(|d| d.file_name()).and_then(|n| n.to_str());
    matches!(name, Some("debug" | "release")) && up == Some("target")
}

/// Look for a newer release while promptpad runs. An installed promptpad
/// updates itself and the header says to restart; a cargo build, or one that
/// can't update, says a new version is out. PP_NO_AUTO_UPDATE=1 turns it off.
pub fn check_in_background() {
    if env::var_os("PP_NO_AUTO_UPDATE").is_some_and(|v| !v.is_empty() && v != "0") { return; }
    std::thread::spawn(|| {
        let Ok(tag) = latest_tag() else { return };
        let latest = tag.trim_start_matches('v').to_string();
        if !is_newer(&latest, VERSION) { return; }
        let own_build = current_exe().map(|e| cargo_build(&e)).unwrap_or(true);
        let msg = match own_build || asset_name().is_none() {
            false if install(&tag, &latest, &|_| {}).is_ok() => format!("updated to {latest} · restart promptpad to apply"),
            _ => format!("promptpad {latest} is out · run pp update"),
        };
        if let Ok(mut n) = NOTICE.lock() { *n = Some(msg); }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn version_compare() {
        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(is_newer("1.10.0", "1.9.9"));
        assert!(!is_newer("v1.0.0", "1.0.0"));
        assert!(!is_newer("0.9.0", "1.0.0"));
    }
    #[test]
    fn every_supported_platform_has_an_asset() {
        assert!(asset_name().is_some());
    }
    #[test]
    fn tag_from_redirect() {
        assert_eq!(tag_from_url("https://github.com/snyype/promptpad/releases/tag/v1.0.0\n").as_deref(), Some("v1.0.0"));
        assert_eq!(tag_from_url("https://github.com/snyype/promptpad/releases/tag/v2.1.0/").as_deref(), Some("v2.1.0"));
        // No release yet: GitHub sends you to the releases list instead.
        assert_eq!(tag_from_url("https://github.com/snyype/promptpad/releases"), None);
    }
    #[test]
    fn cargo_builds_are_left_alone() {
        assert!(cargo_build(Path::new("/src/promptpad/target/release/pp")));
        assert!(cargo_build(Path::new("/src/promptpad/target/debug/pp")));
        assert!(!cargo_build(Path::new("/home/me/.promptpad/bin/pp")));
        assert!(!cargo_build(Path::new("/usr/local/release/pp")));
    }
    #[test]
    fn changelog_link() {
        assert_eq!(changelog_url("1.0.0"), "https://snyype.github.io/promptpad/changelog.html#v1.0.0");
    }
}

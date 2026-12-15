//! Removing files safely: validation, Trash (or permanent delete), admin escalation.

use crate::env::Env;
use crate::leftovers::strip_tails;
use crate::orphans::is_protected;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Move to `~/.Trash` (recoverable).
    Trash,
    /// Delete immediately.
    Permanent,
}

/// Which allowlist applies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    /// App bundles and their leftovers ([`check_removable`]).
    Uninstall,
    /// System junk locations ([`crate::junk::check_junk_removable`]).
    Junk,
}

#[derive(Debug, Default)]
pub struct Report {
    pub removed: Vec<PathBuf>,
    pub failed: Vec<(PathBuf, String)>,
    pub freed: u64,
    pub used_admin: bool,
}

const HOME_DOT_BLOCKLIST: &[&str] = &[
    ".ssh", ".gnupg", ".trash", ".config", ".local", ".zshrc", ".zprofile", ".zshenv", ".bashrc",
    ".bash_profile", ".profile", ".zsh_history", ".bash_history", ".gitconfig", ".cfusertextencoding",
    ".ds_store", ".cache", ".docker", ".aws", ".kube", ".npm", ".cargo", ".rustup", ".pyenv", ".nvm",
];

/// Refuse anything that is not a plain leftover location. This is the last line of defence
/// against a bug (or a malicious path) turning "uninstall" into "delete my files".
pub fn check_removable(env: &Env, path: &Path) -> Result<(), String> {
    if !path.is_absolute() {
        return Err("path is not absolute".into());
    }
    if path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err("path contains . or ..".into());
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if name.is_empty() {
        return Err("path has no name".into());
    }

    // Applications: only whole `.app` bundles.
    for apps in [env.root.join("Applications"), env.home.join("Applications")] {
        if path.starts_with(&apps) && path != apps {
            // An app's own folder (`/Applications/DaVinci Resolve`): a direct child that holds an app.
            let own_folder = path.parent() == Some(apps.as_path())
                && !name.eq_ignore_ascii_case("Utilities")
                && fs::read_dir(path).is_ok_and(|rd| {
                    rd.flatten().any(|e| e.path().extension().is_some_and(|x| x == "app"))
                });
            return if name.ends_with(".app") || own_folder {
                Ok(())
            } else {
                Err("only apps and app folders may be removed from Applications".into())
            };
        }
    }

    // Home directory dotfiles (`~/.foo`): direct children only, minus a blocklist.
    if path.parent() == Some(env.home.as_path()) {
        if !name.starts_with('.') || HOME_DOT_BLOCKLIST.contains(&name.to_lowercase().as_str()) {
            return Err("not a removable dotfile".into());
        }
        return Ok(());
    }

    for root in env.removable_roots() {
        if root == env.home {
            continue; // handled above, never a blanket allow
        }
        if path.starts_with(&root) && path != root {
            if is_protected(strip_tails(&name)) {
                return Err("belongs to macOS".into());
            }
            return Ok(());
        }
    }
    Err("outside the folders AppSweep is allowed to clean".into())
}

/// Quote for /bin/sh.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Escape for inside an AppleScript string literal.
pub fn applescript_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn osascript(script: &str) -> io::Result<std::process::Output> {
    Command::new("osascript").arg("-e").arg(script).output()
}

fn unique_dest(dir: &Path, name: &str, taken: &[PathBuf]) -> PathBuf {
    let mut cand = dir.join(name);
    let mut n = 2;
    while cand.symlink_metadata().is_ok() || taken.contains(&cand) {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() && e.len() <= 8 => (s.to_string(), format!(".{e}")),
            _ => (name.to_string(), String::new()),
        };
        cand = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    cand
}

fn is_cross_device(e: &io::Error) -> bool {
    e.raw_os_error() == Some(18) // EXDEV
}

fn finder_trash(path: &Path) -> Result<(), String> {
    let script = format!(
        "tell application \"Finder\" to delete POSIX file \"{}\"",
        applescript_escape(&path.to_string_lossy())
    );
    match osascript(&script) {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

enum Outcome {
    Done,
    NeedsAdmin,
    Failed(String),
}

fn remove_permanent(path: &Path) -> io::Result<()> {
    let md = fs::symlink_metadata(path)?;
    if md.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn remove_one(env: &Env, path: &Path, mode: Mode, taken: &mut Vec<PathBuf>) -> Outcome {
    if path.symlink_metadata().is_err() {
        return Outcome::Done; // already gone
    }
    // Moving something that is already in the Trash into the Trash would free nothing.
    let mode = if path.starts_with(env.home.join(".Trash")) { Mode::Permanent } else { mode };
    let res = match mode {
        Mode::Permanent => remove_permanent(path),
        Mode::Trash => {
            let trash = env.home.join(".Trash");
            let _ = fs::create_dir_all(&trash);
            let name = path.file_name().unwrap().to_string_lossy().to_string();
            let dest = unique_dest(&trash, &name, taken);
            let r = fs::rename(path, &dest);
            if r.is_ok() {
                taken.push(dest);
            }
            r
        }
    };
    match res {
        Ok(()) => Outcome::Done,
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Outcome::NeedsAdmin,
        Err(e) if mode == Mode::Trash && (is_cross_device(&e) || e.kind() == io::ErrorKind::Other) => {
            match finder_trash(path) {
                Ok(()) => Outcome::Done,
                Err(m) => Outcome::Failed(format!("{e}; Finder: {m}")),
            }
        }
        Err(e) => Outcome::Failed(e.to_string()),
    }
}

/// Build the shell script run as root for the paths we could not touch ourselves.
pub fn admin_script(env: &Env, paths: &[PathBuf], mode: Mode, uid: Option<u32>) -> String {
    let mut lines = vec![];
    let trash = env.home.join(".Trash");
    let mut taken = vec![];
    for p in paths {
        let q = shell_quote(&p.to_string_lossy());
        // Stop launchd jobs before deleting their plists.
        if p.extension().is_some_and(|e| e == "plist")
            && p.parent()
                .and_then(|d| d.file_name())
                .is_some_and(|d| d == "LaunchDaemons" || d == "LaunchAgents")
        {
            lines.push(format!("/bin/launchctl unload {q} 2>/dev/null || true"));
        }
        match mode {
            Mode::Permanent => lines.push(format!("/bin/rm -rf -- {q}")),
            Mode::Trash => {
                let name = p.file_name().unwrap().to_string_lossy().to_string();
                let dest = unique_dest(&trash, &name, &taken);
                let d = shell_quote(&dest.to_string_lossy());
                lines.push(format!("/bin/mv -f -- {q} {d}"));
                if let Some(uid) = uid {
                    lines.push(format!("/usr/sbin/chown -R {uid} {d}"));
                }
                taken.push(dest);
            }
        }
    }
    lines.join("\n")
}

fn run_admin(script: &str) -> Result<(), String> {
    let apple = format!(
        "do shell script \"{}\" with administrator privileges",
        applescript_escape(script)
    );
    match osascript(&apple) {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(String::from_utf8_lossy(&o.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

fn home_uid(env: &Env) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(&env.home).ok().map(|m| m.uid())
}

/// Ask a running app to quit (best effort, macOS only).
pub fn quit_app(bundle_id: &str) {
    if cfg!(target_os = "macos") {
        let script = format!("tell application id \"{}\" to quit", applescript_escape(bundle_id));
        let _ = osascript(&script);
        std::thread::sleep(std::time::Duration::from_millis(800));
    }
}

/// Remove `items` (path, size). Unloads user launch agents first. Asks for an administrator
/// password once, only if something is not ours to delete.
pub fn remove_items(
    env: &Env,
    items: &[(PathBuf, u64)],
    mode: Mode,
    policy: Policy,
    mut progress: impl FnMut(&str),
) -> Report {
    let mut rep = Report::default();
    let mut taken = vec![];
    let mut admin: Vec<(PathBuf, u64)> = vec![];

    for (path, size) in items {
        let allowed = match policy {
            Policy::Uninstall => check_removable(env, path),
            Policy::Junk => crate::junk::check_junk_removable(env, path),
        };
        if let Err(why) = allowed {
            rep.failed.push((path.clone(), format!("refused: {why}")));
            continue;
        }
        progress(&format!("Removing {}", path.display()));
        // Stop user-level launchd jobs so they don't respawn.
        if cfg!(target_os = "macos")
            && path.extension().is_some_and(|e| e == "plist")
            && path.starts_with(env.user_lib().join("LaunchAgents"))
        {
            let _ = Command::new("/bin/launchctl").arg("unload").arg(path).output();
        }
        match remove_one(env, path, mode, &mut taken) {
            Outcome::Done => {
                rep.removed.push(path.clone());
                rep.freed += size;
            }
            Outcome::NeedsAdmin => admin.push((path.clone(), *size)),
            Outcome::Failed(m) => rep.failed.push((path.clone(), m)),
        }
    }

    if !admin.is_empty() {
        progress("Administrator permission needed for system files…");
        rep.used_admin = true;
        let paths: Vec<PathBuf> = admin.iter().map(|(p, _)| p.clone()).collect();
        let script = admin_script(env, &paths, mode, home_uid(env));
        let res = run_admin(&script);
        for (p, size) in admin {
            if p.symlink_metadata().is_err() {
                rep.removed.push(p);
                rep.freed += size;
            } else {
                let why = res.clone().err().unwrap_or_else(|| "still present".into());
                rep.failed.push((p, format!("administrator removal failed: {why}")));
            }
        }
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    #[test]
    fn refuses_dangerous_paths() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let lib = env.user_lib();
        let bad = [
            env.home.clone(),
            env.home.join("Documents"),
            env.home.join("Documents/x.txt"),
            env.home.join(".ssh"),
            env.home.join(".zshrc"),
            env.home.join("Library"),
            lib.join("Preferences"),
            lib.join("Preferences/com.apple.finder.plist"),
            lib.join("Application Support/com.apple.sharedfilelist"),
            lib.join("Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments/com.apple.Safari.sfl4"),
            lib.join("Preferences/../../Documents"),
            t.path().join("Applications"),
            t.path().join("Applications/Utilities"),
            t.path().join("System/Applications/Mail.app"),
            t.path().join("usr/bin/ls"),
            PathBuf::from("relative/path"),
        ];
        for p in bad {
            assert!(check_removable(&env, &p).is_err(), "should refuse {}", p.display());
        }
        let good = [
            t.path().join("Applications/Foo.app"),
            t.path().join("Applications/Utilities/Foo.app"),
            lib.join("Preferences/com.foo.bar.plist"),
            lib.join("Application Support/Foo"),
            lib.join("Application Support/Vendor/Foo"),
            lib.join("Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments/com.foo.bar.sfl4"),
            env.sys_lib().join("LaunchDaemons/com.foo.plist"),
            env.home.join(".foo"),
            env.home.join(".config/foo"),
        ];
        for p in good {
            assert!(check_removable(&env, &p).is_ok(), "should allow {}", p.display());
        }
    }

    #[test]
    fn trash_and_delete() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let lib = env.user_lib();
        touch(&lib.join("Application Support/Foo/a.txt"));
        touch(&lib.join("Caches/Foo/b.txt"));
        touch(&lib.join("Preferences/com.foo.plist"));
        let items = vec![
            (lib.join("Application Support/Foo"), 1),
            (lib.join("Caches/Foo"), 1), // same basename -> must not collide in Trash
            (lib.join("Preferences/com.foo.plist"), 1),
            (env.home.join("Documents"), 1), // refused
        ];
        let r = remove_items(&env, &items, Mode::Trash, Policy::Uninstall, |_| {});
        assert_eq!(r.removed.len(), 3, "{r:?}");
        assert_eq!(r.failed.len(), 1);
        assert!(r.failed[0].1.starts_with("refused"));
        assert!(!lib.join("Application Support/Foo").exists());
        let trash: Vec<_> = fs::read_dir(env.home.join(".Trash")).unwrap().flatten().collect();
        assert_eq!(trash.len(), 3);

        touch(&lib.join("Caches/Bar/c"));
        let r = remove_items(&env, &[(lib.join("Caches/Bar"), 1)], Mode::Permanent, Policy::Uninstall, |_| {});
        assert_eq!(r.removed.len(), 1);
        assert!(!lib.join("Caches/Bar").exists());
        assert_eq!(fs::read_dir(env.home.join(".Trash")).unwrap().count(), 3);
    }

    #[test]
    fn symlinks_are_not_followed() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let lib = env.user_lib();
        let precious = t.path().join("precious");
        touch(&precious.join("keep.txt"));
        fs::create_dir_all(lib.join("Application Support")).unwrap();
        std::os::unix::fs::symlink(&precious, lib.join("Application Support/Foo")).unwrap();
        let r = remove_items(&env, &[(lib.join("Application Support/Foo"), 0)], Mode::Permanent, Policy::Uninstall, |_| {});
        assert_eq!(r.removed.len(), 1);
        assert!(precious.join("keep.txt").exists(), "target of the symlink must survive");
    }

    #[test]
    fn junk_policy_and_trash_contents() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        touch(&env.home.join(".Trash/old.zip"));
        touch(&env.user_lib().join("Caches/com.foo/x"));
        touch(&env.home.join("Documents/keep.txt"));
        let items = vec![
            (env.home.join(".Trash/old.zip"), 1),
            (env.user_lib().join("Caches/com.foo"), 1),
            (env.home.join("Documents/keep.txt"), 1),
        ];
        let r = remove_items(&env, &items, Mode::Trash, Policy::Junk, |_| {});
        assert_eq!(r.removed.len(), 2, "{r:?}");
        assert!(env.home.join("Documents/keep.txt").exists());
        let trash: Vec<String> = fs::read_dir(env.home.join(".Trash")).unwrap().flatten()
            .map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(trash, vec!["com.foo"], "Trash items are deleted for real, not re-trashed");
        // The uninstall policy must not accept junk-only paths like Trash contents.
        touch(&env.home.join(".Trash/again"));
        let r = remove_items(&env, &[(env.home.join(".Trash/again"), 1)], Mode::Permanent, Policy::Uninstall, |_| {});
        assert_eq!(r.removed.len(), 0);
    }

    #[test]
    fn quoting() {
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(applescript_escape(r#"a"b\c"#), r#"a\"b\\c"#);
    }

    #[test]
    fn admin_script_contents() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let p = env.sys_lib().join("LaunchDaemons/com.foo.plist");
        let s = admin_script(&env, &[p.clone()], Mode::Trash, Some(501));
        assert!(s.contains("launchctl unload"));
        assert!(s.contains("/bin/mv -f --"));
        assert!(s.contains("chown -R 501"));
        let s = admin_script(&env, &[p], Mode::Permanent, None);
        assert!(s.contains("/bin/rm -rf --"));
    }
}

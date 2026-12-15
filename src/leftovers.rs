//! Finding everything an app leaves behind.

use crate::apps::AppInfo;
use crate::env::{Env, Kind};
use crate::util::{dir_size, normalize};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Confidence {
    /// Name-based or fuzzy guess. Never selected automatically.
    Low,
    /// Related to the identifier, but not an exact match.
    Medium,
    /// Exact identifier match, or file that provably belongs to the app.
    High,
}

impl Confidence {
    pub fn label(self) -> &'static str {
        match self {
            Confidence::High => "certain",
            Confidence::Medium => "likely",
            Confidence::Low => "possible",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Leftover {
    pub path: PathBuf,
    pub kind: Kind,
    pub confidence: Confidence,
    pub size: u64,
    pub is_dir: bool,
    pub reason: String,
}

impl Leftover {
    pub fn default_selected(&self) -> bool {
        self.confidence >= Confidence::Medium
    }
}

/// What we know about the thing we're looking for.
#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub display: String,
    /// Reverse-DNS identifiers, lowercase (bundle id, helper ids, ...).
    pub ids: Vec<String>,
    /// Normalised names the app's folders might use ("googlechrome").
    pub names: Vec<String>,
    /// Extra names used only for one-level-deep lookups (`Application Support/Google/Chrome`).
    pub deep_names: Vec<String>,
    pub app_path: Option<PathBuf>,
    /// Identifiers of *other* installed apps, to avoid claiming their files.
    pub other_ids: Vec<String>,
    /// Executable names, lowercase ("resolve"), for crash reports named `Resolve_<UUID>.plist`.
    pub executables: Vec<String>,
    /// Executable names of other installed apps ("electron" is shared by many).
    pub other_executables: Vec<String>,
}

const KNOWN_TAILS: &[&str] = &[
    ".plist", ".savedstate", ".binarycookies", ".lockfile", ".plist.lockfile", ".sfl", ".sfl2",
    ".sfl3", ".sfl4", ".log", ".ips", ".crash", ".diag", ".bom", ".helper", ".shipit", ".tmp", ".db",
    ".sqlite", ".pkg",
];

const TLDS: &[&str] = &[
    "com", "org", "net", "io", "app", "co", "me", "dev", "ai", "de", "fr", "uk", "nl", "ru", "jp",
    "cn", "it", "es", "ch", "se", "no", "fi", "us", "ca", "au", "tv", "info", "biz", "eu", "in",
    "edu", "gov", "xyz", "im", "so", "sh", "pl", "cz", "br", "kr", "tw",
];

/// Looks like `com.vendor.thing`.
pub fn is_reverse_dns(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|p| !p.is_empty())
        && TLDS.contains(&parts[0].to_lowercase().as_str())
        && !s.contains(' ')
}

pub fn is_team_id(s: &str) -> bool {
    s.len() == 10 && s.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Strip a trailing known extension (".plist", ".savedState", ...), repeatedly.
pub fn strip_tails(name: &str) -> &str {
    let mut cur = name;
    loop {
        let lower = cur.to_lowercase();
        match KNOWN_TAILS.iter().find(|t| lower.ends_with(**t) && cur.len() > t.len()) {
            Some(t) => cur = &cur[..cur.len() - t.len()],
            None => return cur,
        }
    }
}

/// Strip `group.` or a `TEAMID.` prefix from container names.
pub fn strip_container_prefix(name: &str) -> &str {
    if let Some(r) = name.strip_prefix("group.") {
        return r;
    }
    if let Some((first, rest)) = name.split_once('.') {
        if is_team_id(first) {
            return rest;
        }
    }
    name
}

impl Identity {
    pub fn from_app(app: &AppInfo, all: &[AppInfo]) -> Identity {
        let ids: Vec<String> = app.all_ids().iter().map(|s| s.to_lowercase()).collect();
        let mut names = vec![normalize(&app.name)];
        if let Some(e) = &app.executable {
            names.push(normalize(e));
        }
        if let Some(stem) = app.path.file_stem() {
            names.push(normalize(&stem.to_string_lossy()));
        }
        names.retain(|n| n.chars().count() >= 3);
        names.sort();
        names.dedup();

        let mut deep_names = names.clone();
        if let Some(last) = app.bundle_id.as_ref().and_then(|b| b.rsplit('.').next()) {
            let n = normalize(last);
            if n.chars().count() >= 4 {
                deep_names.push(n);
            }
        }
        deep_names.sort();
        deep_names.dedup();

        let other_ids = all
            .iter()
            .filter(|a| a.path != app.path)
            .flat_map(|a| a.all_ids())
            .map(|s| s.to_lowercase())
            .filter(|o| !ids.contains(o))
            .collect();

        let executables: Vec<String> = app
            .executable
            .iter()
            .map(|e| e.to_lowercase())
            .filter(|e| e.chars().count() >= 3)
            .collect();
        let other_executables = all
            .iter()
            .filter(|a| a.path != app.path)
            .filter_map(|a| a.executable.as_ref().map(|e| e.to_lowercase()))
            .collect();

        Identity {
            display: app.name.clone(),
            ids,
            names,
            deep_names,
            app_path: Some(app.path.clone()),
            other_ids,
            executables,
            other_executables,
        }
    }

    /// For apps that are already gone: the user types a name ("Slack") or an identifier
    /// ("com.tinyspeck.slackmacgap").
    pub fn from_query(q: &str, installed: &[AppInfo]) -> Identity {
        let q = q.trim();
        let mut id = Identity { display: q.to_string(), ..Default::default() };
        if is_reverse_dns(q) {
            id.ids.push(q.to_lowercase());
            if let Some(last) = q.rsplit('.').next() {
                let n = normalize(last);
                if n.chars().count() >= 4 {
                    id.names.push(n.clone());
                    id.deep_names.push(n);
                }
            }
        } else {
            let n = normalize(q);
            if n.chars().count() >= 3 {
                id.names.push(n.clone());
                id.deep_names.push(n);
            }
        }
        id.other_ids = installed
            .iter()
            .flat_map(|a| a.all_ids())
            .map(|s| s.to_lowercase())
            .filter(|o| !id.ids.contains(o))
            .collect();
        id
    }
}

/// Decide whether a directory entry belongs to the identity.
pub fn match_entry(entry: &str, kind: Kind, who: &Identity) -> Option<(Confidence, String)> {
    let lower = entry.to_lowercase();

    // Another installed app has a more specific claim on this entry.
    for o in &who.other_ids {
        if who.ids.iter().all(|i| o.len() > i.len())
            || who.ids.iter().any(|i| o.len() > i.len() && o.starts_with(i.as_str()))
        {
            if lower == *o || lower.starts_with(&format!("{o}.")) {
                return None;
            }
        }
    }

    for id in &who.ids {
        if let Some(rest) = lower.strip_prefix(id.as_str()) {
            if rest.is_empty() || KNOWN_TAILS.contains(&rest) {
                return Some((Confidence::High, format!("exact match for {id}")));
            }
            if rest.starts_with('.') {
                return Some((Confidence::Medium, format!("related to {id}")));
            }
        }
        // group.<id> / TEAMID.<id>
        if lower.len() > id.len() && lower.ends_with(id.as_str()) {
            let prefix = &entry[..entry.len() - id.len() - 1];
            if entry.as_bytes()[entry.len() - id.len() - 1] == b'.'
                && (prefix == "group" || is_team_id(prefix))
            {
                return Some((Confidence::High, format!("shared container of {id}")));
            }
        }
    }

    // `group.coconut-flavour.coconutBattery` for bundle id `com.coconut-flavour.coconutBattery`:
    // app-group ids often drop the TLD.
    let unprefixed = strip_container_prefix(entry);
    if unprefixed.len() < entry.len() {
        let u = strip_tails(unprefixed).to_lowercase();
        for id in &who.ids {
            if let Some((_, no_tld)) = id.split_once('.') {
                if no_tld.contains('.') && (u == no_tld || u.starts_with(&format!("{no_tld}."))) {
                    return Some((Confidence::Medium, format!("app group of {id}")));
                }
            }
        }
    }

    // Quick Actions are named for people: `PeaZip, add to archive.workflow`, `PeaZip.workflow`.
    if kind == Kind::Services && !who.names.is_empty() {
        let stem = entry.strip_suffix(".workflow").unwrap_or(entry);
        let head = stem.split([',', ':', '(']).next().unwrap_or(stem);
        let head = head.split(" - ").next().unwrap_or(head);
        let n = normalize(head);
        if n.chars().count() >= 3 && who.names.contains(&n) {
            return Some((Confidence::Medium, "Quick Action named after the app".into()));
        }
        return None;
    }

    if kind.name_based() && !who.names.is_empty() {
        let stem = strip_tails(entry).trim_start_matches('.');
        let n = normalize(stem);
        if n.chars().count() >= 3 {
            if who.names.contains(&n) {
                let c = if kind == Kind::Dotfile { Confidence::Low } else { Confidence::Medium };
                return Some((c, "folder named after the app".into()));
            }
            if kind != Kind::Dotfile
                && who.names.iter().any(|w| w.chars().count() >= 6 && n.contains(w.as_str()))
            {
                return Some((Confidence::Low, "name resembles the app".into()));
            }
        }
    }
    None
}

/// For `/Applications/DaVinci Resolve/DaVinci Resolve.app`, return `/Applications/DaVinci Resolve`
/// when that folder is the app's own: named like the app, or holding only apps from the same vendor.
pub fn app_folder(env: &Env, app: &Path, who: &Identity) -> Option<PathBuf> {
    let parent = app.parent()?;
    let roots = [env.root.join("Applications"), env.home.join("Applications")];
    if !roots.iter().any(|r| parent.parent() == Some(r.as_path())) {
        return None;
    }
    let pname = normalize(&parent.file_name()?.to_string_lossy());
    if pname == "utilities" {
        return None;
    }
    if who.names.contains(&pname) {
        return Some(parent.to_path_buf());
    }
    let vendor = |id: &str| {
        let p: Vec<&str> = id.split('.').collect();
        (p.len() >= 3).then(|| format!("{}.{}", p[0], p[1]).to_lowercase())
    };
    let mine = vendor(who.ids.first()?)?;
    let mut n = 0;
    for e in fs::read_dir(parent).ok()?.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x == "app") {
            let id = crate::apps::read_app(&p, false)?.bundle_id?;
            if vendor(&id)? != mine {
                return None;
            }
            n += 1;
        }
    }
    (n > 0).then(|| parent.to_path_buf())
}

/// Does this launchd plist run something inside the app bundle?
fn launchd_points_into(plist_path: &Path, app: &Path) -> bool {
    let Ok(v) = plist::Value::from_file(plist_path) else { return false };
    let Some(d) = v.as_dictionary() else { return false };
    let prog = d
        .get("Program")
        .and_then(|v| v.as_string())
        .or_else(|| {
            d.get("ProgramArguments")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_string())
        });
    prog.is_some_and(|p| Path::new(p).starts_with(app))
}

/// Find all leftovers for `who`. Includes the app bundle itself when `who.app_path` is set.
pub fn find_leftovers(env: &Env, who: &Identity) -> Vec<Leftover> {
    let mut found: Vec<Leftover> = Vec::new();
    let mk = |path: PathBuf, kind, confidence, reason: String| Leftover { path, kind, confidence, size: 0, is_dir: false, reason };

    if let Some(app) = &who.app_path {
        if let Some(folder) = app_folder(env, app, who) {
            found.push(mk(folder, Kind::Application, Confidence::High, "the application's folder in Applications".into()));
        } else if app.exists() {
            found.push(mk(app.clone(), Kind::Application, Confidence::High, "the application".into()));
        }
    }

    for dir in env.search_dirs() {
        let Ok(rd) = fs::read_dir(&dir.path) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if dir.dot_only && !name.starts_with('.') {
                continue;
            }
            let path = e.path();
            if dir.exec_prefix {
                let lower = name.to_lowercase();
                if let Some(x) = who.executables.iter().find(|x| {
                    !who.other_executables.contains(x)
                        && ["_", "-", "."].iter().any(|sep| lower.starts_with(&format!("{x}{sep}")))
                }) {
                    found.push(mk(path, dir.kind, Confidence::Medium, format!("crash report of {x}")));
                }
                continue;
            }
            if let Some((c, why)) = match_entry(&name, dir.kind, who) {
                found.push(mk(path, dir.kind, c, why));
                continue;
            }
            if matches!(dir.kind, Kind::LaunchAgent | Kind::LaunchDaemon) {
                if let Some(app) = &who.app_path {
                    if launchd_points_into(&path, app) {
                        found.push(mk(path, dir.kind, Confidence::High, "launches the app".into()));
                        continue;
                    }
                }
            }
            // `Application Support/Vendor/AppName`, `Caches/Vendor/AppName`, ...
            if matches!(dir.kind, Kind::AppSupport | Kind::Caches | Kind::Logs)
                && !who.deep_names.is_empty()
                && e.file_type().map(|t| t.is_dir()).unwrap_or(false)
            {
                if let Ok(inner) = fs::read_dir(&path) {
                    for ie in inner.flatten() {
                        let n = normalize(&ie.file_name().to_string_lossy());
                        if who.deep_names.contains(&n) {
                            // Exact app name inside a vendor folder is a strong hint; a bundle-id
                            // fragment ("Chrome") is weaker.
                            let c = if who.names.contains(&n) { Confidence::Medium } else { Confidence::Low };
                            found.push(mk(ie.path(), dir.kind, c, format!("inside “{name}”")));
                        }
                    }
                }
            }
        }
    }

    finish(found)
}

/// Sort, drop paths nested in other found paths, compute sizes.
pub fn finish(mut found: Vec<Leftover>) -> Vec<Leftover> {
    found.sort_by(|a, b| a.path.cmp(&b.path).then(b.confidence.cmp(&a.confidence)));
    found.dedup_by(|b, a| a.path == b.path);
    let mut kept: Vec<Leftover> = Vec::new();
    for l in found {
        if kept.iter().any(|k| l.path.starts_with(&k.path)) {
            continue;
        }
        kept.push(l);
    }
    for l in &mut kept {
        l.size = dir_size(&l.path);
        l.is_dir = fs::symlink_metadata(&l.path).map(|m| m.is_dir()).unwrap_or(false);
    }
    kept.sort_by(|a, b| a.kind.cmp(&b.kind).then(a.path.cmp(&b.path)));
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::{scan_apps, testutil::make_app};

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"x").unwrap();
    }

    #[test]
    fn matching_rules() {
        let who = Identity {
            ids: vec!["com.acme.foo".into()],
            names: vec!["foo".into()],
            other_ids: vec!["com.acme.foo.pro".into()],
            ..Default::default()
        };
        let m = |n: &str, k| match_entry(n, k, &who).map(|x| x.0);
        assert_eq!(m("com.acme.foo", Kind::Containers), Some(Confidence::High));
        assert_eq!(m("com.acme.foo.plist", Kind::Preferences), Some(Confidence::High));
        assert_eq!(m("com.acme.foo.savedState", Kind::SavedState), Some(Confidence::High));
        assert_eq!(m("COM.ACME.FOO.helper.plist", Kind::Preferences), Some(Confidence::Medium));
        assert_eq!(m("group.com.acme.foo", Kind::GroupContainers), Some(Confidence::High));
        assert_eq!(m("Foo, extract here (new folder).workflow", Kind::Services), Some(Confidence::Medium));
        assert_eq!(m("Foo.workflow", Kind::Services), Some(Confidence::Medium));
        assert_eq!(m("Foo - compress.workflow", Kind::Services), Some(Confidence::Medium));
        assert_eq!(m("Foobar, open.workflow", Kind::Services), None);
        assert_eq!(m("Resize with Foo.workflow", Kind::Services), None);
        assert_eq!(m("ABCDE12345.com.acme.foo", Kind::GroupContainers), Some(Confidence::High));
        assert_eq!(m("com.acme.foobar", Kind::Preferences), None);
        assert_eq!(m("com.acme.foo.pro.plist", Kind::Preferences), None, "belongs to another app");
        assert_eq!(m("Foo", Kind::AppSupport), Some(Confidence::Medium));
        assert_eq!(m("Foo", Kind::Preferences), None, "names only count in name-based dirs");
        assert_eq!(m(".foo", Kind::Dotfile), Some(Confidence::Low));
        assert_eq!(m("Unrelated", Kind::AppSupport), None);
    }

    #[test]
    fn finds_leftovers_in_a_fake_library() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let lib = env.user_lib();
        let app = make_app(&t.path().join("Applications"), "Foo", "com.acme.foo");
        make_app(&t.path().join("Applications"), "Foo Pro", "com.acme.foo.pro");

        touch(&lib.join("Application Support/Foo/data.db"));
        touch(&lib.join("Application Support/Google/Foo/x"));
        touch(&lib.join("Caches/com.acme.foo/cache"));
        touch(&lib.join("Preferences/com.acme.foo.plist"));
        touch(&lib.join("Preferences/ByHost/com.acme.foo.ABCD-1234.plist"));
        touch(&lib.join("Saved Application State/com.acme.foo.savedState/windows.plist"));
        touch(&lib.join("Containers/com.acme.foo/Data/x"));
        touch(&lib.join("Group Containers/ABCDE12345.com.acme.foo/x"));
        touch(&env.sys_lib().join("LaunchDaemons/com.acme.foo.helper.plist"));
        touch(&env.sys_lib().join("PrivilegedHelperTools/com.acme.foo.helper"));
        touch(&env.home.join(".foo/config"));
        touch(&lib.join("Application Support/CrashReporter/Foo_8F2013F7-9324.plist"));
        touch(&lib.join("Logs/DiagnosticReports/Foo-2026-01-01-120000.ips"));
        touch(&lib.join("Logs/DiagnosticReports/Foobar-2026-01-01-120000.ips"));
        touch(&lib.join("Group Containers/group.acme.foo/x"));
        touch(&lib.join("Application Scripts/group.acme.foo/x"));
        touch(&lib.join("Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments/com.acme.foo.sfl4"));
        // must NOT be claimed:
        touch(&lib.join("Preferences/com.acme.foo.pro.plist"));
        touch(&lib.join("Preferences/com.other.thing.plist"));
        touch(&lib.join("Application Support/Other/x"));
        // launchd job with an unrelated name that runs the app's binary:
        let prog = app.join("Contents/MacOS/Foo");
        fs::create_dir_all(lib.join("LaunchAgents")).unwrap();
        fs::write(
            lib.join("LaunchAgents/updater.plist"),
            format!(
                r#"<plist version="1.0"><dict><key>Label</key><string>up</string>
<key>ProgramArguments</key><array><string>{}</string></array></dict></plist>"#,
                prog.display()
            ),
        )
        .unwrap();

        let apps = scan_apps(&env, false);
        let foo = apps.iter().find(|a| a.name == "Foo").unwrap();
        let who = Identity::from_app(foo, &apps);
        let found = find_leftovers(&env, &who);
        let rel: Vec<String> = found
            .iter()
            .map(|l| l.path.strip_prefix(t.path()).unwrap().display().to_string())
            .collect();

        for expect in [
            "Applications/Foo.app",
            "Users/tester/Library/Application Support/Foo",
            "Users/tester/Library/Application Support/Google/Foo",
            "Users/tester/Library/Caches/com.acme.foo",
            "Users/tester/Library/Preferences/com.acme.foo.plist",
            "Users/tester/Library/Preferences/ByHost/com.acme.foo.ABCD-1234.plist",
            "Users/tester/Library/Saved Application State/com.acme.foo.savedState",
            "Users/tester/Library/Containers/com.acme.foo",
            "Users/tester/Library/Group Containers/ABCDE12345.com.acme.foo",
            "Library/LaunchDaemons/com.acme.foo.helper.plist",
            "Library/PrivilegedHelperTools/com.acme.foo.helper",
            "Users/tester/Library/LaunchAgents/updater.plist",
            "Users/tester/.foo",
            "Users/tester/Library/Application Support/CrashReporter/Foo_8F2013F7-9324.plist",
            "Users/tester/Library/Logs/DiagnosticReports/Foo-2026-01-01-120000.ips",
            "Users/tester/Library/Group Containers/group.acme.foo",
            "Users/tester/Library/Application Scripts/group.acme.foo",
            "Users/tester/Library/Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments/com.acme.foo.sfl4",
        ] {
            assert!(rel.iter().any(|r| r == expect), "missing {expect}\nfound: {rel:#?}");
        }
        assert_eq!(rel.len(), 18, "extra matches: {rel:#?}");
        assert!(found.iter().all(|l| l.size > 0));
        let dot = found.iter().find(|l| l.kind == Kind::Dotfile).unwrap();
        assert!(!dot.default_selected());
        let vendor = found.iter().find(|l| l.path.ends_with("Google/Foo")).unwrap();
        assert_eq!(vendor.confidence, Confidence::Medium, "exact app name inside a vendor folder");
    }

    #[test]
    fn whole_vendor_folder_in_applications() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let apps_dir = t.path().join("Applications");
        // Folder named like the app.
        let dv = apps_dir.join("DaVinci Resolve");
        fs::create_dir_all(&dv).unwrap();
        make_app(&dv, "DaVinci Resolve", "com.blackmagic-design.DaVinciResolve");
        make_app(&dv, "Uninstall Resolve", "com.blackmagic-design.UninstallResolve");
        // Folder with an app from another vendor: only the .app may go.
        let mixed = apps_dir.join("Tools");
        fs::create_dir_all(&mixed).unwrap();
        make_app(&mixed, "Bar", "com.acme.bar");
        make_app(&mixed, "Other", "com.other.thing");
        // Utilities is never claimed.
        let util = apps_dir.join("Utilities");
        fs::create_dir_all(&util).unwrap();
        make_app(&util, "Baz", "com.acme.baz");

        let apps = scan_apps(&env, false);
        let first = |name: &str| {
            let a = apps.iter().find(|a| a.name == name).unwrap();
            find_leftovers(&env, &Identity::from_app(a, &apps))[0].path.clone()
        };
        assert_eq!(first("DaVinci Resolve"), dv);
        assert_eq!(first("Bar"), mixed.join("Bar.app"));
        assert_eq!(first("Baz"), util.join("Baz.app"));
        assert!(crate::remove::check_removable(&env, &dv).is_ok());
        assert!(crate::remove::check_removable(&env, &util).is_err());
    }
}

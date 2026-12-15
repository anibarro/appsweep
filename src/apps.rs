//! Discovering installed applications and reading their identity from Info.plist.

use crate::env::Env;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct AppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub version: Option<String>,
    pub executable: Option<String>,
    pub path: PathBuf,
    /// Path of the .icns file inside the bundle, if there is a plain one.
    pub icon: Option<PathBuf>,
    /// Identifiers of helpers, login items, extensions and privileged tools shipped inside the bundle.
    pub extra_ids: Vec<String>,
    /// Part of macOS itself (lives under /System).
    pub system: bool,
    /// Installed from the Mac App Store.
    pub mas: bool,
}

impl AppInfo {
    /// Every identifier this app is known by (bundle id first).
    pub fn all_ids(&self) -> Vec<String> {
        self.bundle_id.iter().chain(self.extra_ids.iter()).cloned().collect()
    }
}

fn s(dict: &plist::Dictionary, key: &str) -> Option<String> {
    dict.get(key)
        .and_then(|v| v.as_string())
        .map(|x| x.trim().to_string())
        .filter(|x| !x.is_empty())
}

/// Read one `.app` bundle. Returns `None` if it has no readable Info.plist.
pub fn read_app(path: &Path, system: bool) -> Option<AppInfo> {
    let info = plist::Value::from_file(path.join("Contents/Info.plist")).ok()?;
    let d = info.as_dictionary()?;

    let stem = path.file_stem()?.to_string_lossy().to_string();
    let name = s(d, "CFBundleDisplayName")
        .or_else(|| s(d, "CFBundleName"))
        .unwrap_or_else(|| stem.clone());

    let bundle_id = s(d, "CFBundleIdentifier");
    let mut extra_ids: Vec<String> = Vec::new();

    // Bundles nested in the app: login items, XPC services, extensions, helper apps.
    for sub in [
        "Contents/Library/LoginItems",
        "Contents/XPCServices",
        "Contents/PlugIns",
        "Contents/Library/SystemExtensions",
        "Contents/Frameworks",
    ] {
        let Ok(rd) = fs::read_dir(path.join(sub)) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if let Ok(v) = plist::Value::from_file(p.join("Contents/Info.plist")) {
                if let Some(id) = v.as_dictionary().and_then(|d| s(d, "CFBundleIdentifier")) {
                    extra_ids.push(id);
                }
            }
        }
    }
    // Privileged helpers / launchd jobs: the *file names* are the identifiers.
    for sub in [
        "Contents/Library/LaunchServices",
        "Contents/Library/LaunchDaemons",
        "Contents/Library/LaunchAgents",
    ] {
        let Ok(rd) = fs::read_dir(path.join(sub)) else { continue };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            extra_ids.push(n.strip_suffix(".plist").unwrap_or(&n).to_string());
        }
    }
    if let Some(helpers) = d.get("SMPrivilegedExecutables").and_then(|v| v.as_dictionary()) {
        extra_ids.extend(helpers.keys().cloned());
    }
    extra_ids.sort();
    extra_ids.dedup();
    if let Some(b) = &bundle_id {
        extra_ids.retain(|x| !x.eq_ignore_ascii_case(b));
    }

    let res = path.join("Contents/Resources");
    let icon = s(d, "CFBundleIconFile")
        .map(|f| if f.ends_with(".icns") { f } else { format!("{f}.icns") })
        .map(|f| res.join(f))
        .filter(|p| p.is_file())
        .or_else(|| {
            let p = res.join("AppIcon.icns");
            p.is_file().then_some(p)
        });

    Some(AppInfo {
        name,
        bundle_id,
        version: s(d, "CFBundleShortVersionString").or_else(|| s(d, "CFBundleVersion")),
        executable: s(d, "CFBundleExecutable"),
        icon,
        extra_ids,
        system,
        mas: path.join("Contents/_MASReceipt").exists(),
        path: path.to_path_buf(),
    })
}

fn walk(dir: &Path, depth: u32, system: bool, sys_root: &Path, out: &mut Vec<AppInfo>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("app")) {
            // `/Applications/Safari.app` is a link into the sealed system volume on recent macOS.
            let in_system = fs::canonicalize(&p).is_ok_and(|c| c.starts_with(sys_root));
            if let Some(app) = read_app(&p, system || in_system) {
                out.push(app);
            }
        } else if depth > 0 && fs::symlink_metadata(&p).map(|m| m.is_dir()).unwrap_or(false) {
            // Vendor folders like /Applications/Utilities or /Applications/Adobe Foo/Foo.app
            walk(&p, depth - 1, system, sys_root, out);
        }
    }
}

/// Find installed apps. With `include_system`, also returns the apps that ship with macOS
/// (needed to tell "belongs to a system app" apart from "belongs to a removed app").
pub fn scan_apps(env: &Env, include_system: bool) -> Vec<AppInfo> {
    let mut out = Vec::new();
    let sys_root = fs::canonicalize(env.root.join("System")).unwrap_or_else(|_| env.root.join("System"));
    for (root, system) in env.app_roots() {
        if system && !include_system {
            continue;
        }
        walk(&root, if system { 1 } else { 2 }, system, &sys_root, &mut out);
    }
    if !include_system {
        out.retain(|a| !a.system);
    }
    // The same bundle can be reached by several paths (a link in /Applications and its target).
    let mut seen = std::collections::HashSet::new();
    out.retain(|a| seen.insert(fs::canonicalize(&a.path).unwrap_or_else(|_| a.path.clone())));
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::fs;
    use std::path::{Path, PathBuf};

    /// Create `<dir>/<name>.app` with a minimal Info.plist.
    pub fn make_app(dir: &Path, name: &str, bundle_id: &str) -> PathBuf {
        let app = dir.join(format!("{name}.app"));
        fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        let plist = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleName</key><string>{name}</string>
<key>CFBundleIdentifier</key><string>{bundle_id}</string>
<key>CFBundleExecutable</key><string>{name}</string>
<key>CFBundleShortVersionString</key><string>1.2.3</string>
</dict></plist>"#
        );
        fs::write(app.join("Contents/Info.plist"), plist).unwrap();
        fs::write(app.join("Contents/MacOS").join(name), b"bin").unwrap();
        app
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use testutil::make_app;

    #[test]
    fn scans_nested_and_reads_identity() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        fs::create_dir_all(t.path().join("Applications/Utilities")).unwrap();
        make_app(&t.path().join("Applications"), "Foo", "com.acme.foo");
        make_app(&t.path().join("Applications/Utilities"), "Bar", "com.acme.bar");
        make_app(&t.path().join("System/Applications"), "Calc", "com.apple.calc");

        let apps = scan_apps(&env, false);
        assert_eq!(apps.len(), 2);
        assert_eq!(apps[0].name, "Bar");
        assert_eq!(apps[1].bundle_id.as_deref(), Some("com.acme.foo"));
        assert_eq!(apps[1].version.as_deref(), Some("1.2.3"));
        assert_eq!(scan_apps(&env, true).len(), 3);
    }

    #[test]
    fn linked_system_apps_count_as_system_and_appear_once() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let cryptex = t.path().join("System/Cryptexes/App/System/Applications");
        fs::create_dir_all(&cryptex).unwrap();
        fs::create_dir_all(t.path().join("Applications")).unwrap();
        let safari = make_app(&cryptex, "Safari", "com.apple.Safari");
        std::os::unix::fs::symlink(&safari, t.path().join("Applications/Safari.app")).unwrap();
        make_app(&t.path().join("Applications"), "Foo", "com.acme.foo");

        let user_apps = scan_apps(&env, false);
        assert_eq!(user_apps.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), vec!["Foo"]);
        let all = scan_apps(&env, true);
        let safaris: Vec<_> = all.iter().filter(|a| a.name == "Safari").collect();
        assert_eq!(safaris.len(), 1, "listed once");
        assert!(safaris[0].system);
    }

    #[test]
    fn collects_helper_ids() {
        let t = tempfile::tempdir().unwrap();
        let app = make_app(t.path(), "Foo", "com.acme.foo");
        fs::create_dir_all(app.join("Contents/Library/LaunchServices")).unwrap();
        fs::write(app.join("Contents/Library/LaunchServices/com.acme.foo.helper"), b"").unwrap();
        let info = read_app(&app, false).unwrap();
        assert_eq!(info.extra_ids, vec!["com.acme.foo.helper"]);
    }
}

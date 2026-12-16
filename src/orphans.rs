//! Finding leftovers of apps that were uninstalled earlier.
//!
//! Strategy: list every entry in the usual Library folders, work out which application it
//! would belong to from its name, and keep the ones that no installed app (or macOS itself)
//! accounts for. Everything is grouped per presumed app so the user can review and tick.

use crate::apps::{scan_apps, AppInfo};
use crate::env::{Env, Kind};
use crate::leftovers::{
    finish, is_reverse_dns, strip_container_prefix, strip_tails, Confidence, Leftover,
};
use crate::util::normalize;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct OrphanGroup {
    /// Grouping key: first three identifier components, or the normalised folder name.
    pub key: String,
    /// Best human-readable guess ("slackmacgap" / "Slack").
    pub title: String,
    pub items: Vec<Leftover>,
    /// Highest confidence among the items.
    pub confidence: Confidence,
}

impl OrphanGroup {
    pub fn total_size(&self) -> u64 {
        self.items.iter().map(|i| i.size).sum()
    }
}

#[derive(Debug, Default)]
pub struct OrphanReport {
    pub groups: Vec<OrphanGroup>,
    /// Folders we could not list (usually missing Full Disk Access).
    pub unreadable: Vec<PathBuf>,
    pub installed_count: usize,
}

/// Ids that are never reported: macOS itself.
pub fn is_protected(entry_stem: &str) -> bool {
    let l = entry_stem.to_lowercase();
    l.starts_with("com.apple.")
        || l == "com.apple"
        || l.starts_with("apple.")
        || l.starts_with("systemgroup.")
        || l.starts_with("group.com.apple.")
        || l.starts_with(".globalpreferences")
        // Parts of macOS that do not use Apple's prefix.
        || l.starts_with("org.cups.")
        || l.starts_with("org.openssh.")
        || l.starts_with("org.ntp.")
        || l.starts_with("org.postfix.")
}

/// Folder names (normalised) that belong to macOS or to common tooling and must not be
/// suggested as "name-based" leftovers.
const NAME_DENYLIST: &[&str] = &[
    "addressbook", "clouddocs", "knowledge", "mobilesync", "dock", "icloud", "crashreporter",
    "syncservices", "quicklook", "appstore", "homebrew", "pip", "yarn", "npm", "cargo", "composer",
    "cocoapods", "fontcollections", "diskimages", "differentialprivacy", "fileprovider",
    "callhistorydb", "callhistorytransactions", "networkserviceproxy", "identityservicesd",
    "cfmaccountd", "accounts", "calendars", "colorsync", "keychains", "mail", "messages", "safari",
    "sharedfilelist", "spotlight", "suggestions", "videos", "weather", "assistant", "biome",
    "coreparsec", "familycircle", "facetime", "icdd", "metadata", "pkgextract", "containers",
    "groupcontainers", "diagnosticreports", "sandbox", "preferences", "cache", "caches", "logs",
    "tmp", "temp", "node", "python", "ruby", "go", "rust", "java", "docker", "git", "ssh", "zsh",
    "bash", "gnupg", "vim", "nvim", "emacs", "tmux", "pnpm", "bun", "deno", "gem", "gradle", "m2",
    "pypoetry", "pipx", "uv", "mamba", "conda", "miniconda", "anaconda",
];

struct Installed {
    ids: HashSet<String>,
    names: HashSet<String>,
    /// `tld.vendor` pairs, e.g. "com.google".
    vendors: HashSet<String>,
}

impl Installed {
    fn new(apps: &[AppInfo]) -> Self {
        let mut ids = HashSet::new();
        let mut names = HashSet::new();
        let mut vendors = HashSet::new();
        for a in apps {
            names.insert(normalize(&a.name));
            if let Some(e) = &a.executable {
                names.insert(normalize(e));
            }
            if let Some(stem) = a.path.file_stem() {
                names.insert(normalize(&stem.to_string_lossy()));
            }
            for id in a.all_ids() {
                let id = id.to_lowercase();
                let parts: Vec<&str> = id.split('.').collect();
                if parts.len() >= 3 {
                    vendors.insert(format!("{}.{}", parts[0], parts[1]));
                    names.insert(normalize(parts[parts.len() - 1]));
                }
                ids.insert(id);
            }
        }
        names.retain(|n| n.chars().count() >= 3);
        Installed { ids, names, vendors }
    }

    fn owns_id(&self, stem: &str) -> bool {
        self.ids.iter().any(|i| {
            stem == i
                || stem.starts_with(&format!("{i}."))
                || i.starts_with(&format!("{stem}."))
        })
    }

    /// App-group ids without the TLD: `coconut-flavour.coconutbattery`.
    fn owns_tldless(&self, stem: &str) -> bool {
        self.ids.iter().any(|i| {
            i.split_once('.').is_some_and(|(_, rest)| {
                stem == rest || stem.starts_with(&format!("{rest}.")) || rest.starts_with(&format!("{stem}."))
            })
        })
    }

    fn vendor_installed(&self, stem: &str) -> bool {
        let parts: Vec<&str> = stem.split('.').collect();
        parts.len() >= 2 && self.vendors.contains(&format!("{}.{}", parts[0], parts[1]))
    }

    fn owns_name(&self, norm: &str) -> bool {
        self.names.contains(norm)
            || (norm.chars().count() >= 4
                && self
                    .names
                    .iter()
                    .any(|n| n.chars().count() >= 4 && (n.contains(norm) || norm.contains(n.as_str()))))
    }
}

fn launchd_program(plist_path: &Path) -> Option<PathBuf> {
    let v = plist::Value::from_file(plist_path).ok()?;
    let d = v.as_dictionary()?;
    d.get("Program")
        .and_then(|v| v.as_string())
        .or_else(|| {
            d.get("ProgramArguments")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_string())
        })
        .map(PathBuf::from)
}

fn group_key(stem: &str) -> (String, String) {
    let parts: Vec<&str> = stem.split('.').collect();
    let n = parts.len().min(3);
    let key = parts[..n].join(".").to_lowercase();
    // Title: last meaningful component of the key.
    let title = parts[..n].join(".");
    (key, title)
}

/// Scan for leftovers of apps that are no longer installed.
pub fn find_orphans(env: &Env, mut progress: impl FnMut(&str)) -> OrphanReport {
    progress("Reading installed applications…");
    let apps: Vec<AppInfo> = scan_apps(env, true);
    let inst = Installed::new(&apps);
    let deny: HashSet<&str> = NAME_DENYLIST.iter().copied().collect();

    let mut report = OrphanReport { installed_count: apps.len(), ..Default::default() };
    let mut groups: BTreeMap<String, OrphanGroup> = BTreeMap::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();

    for dir in env.search_dirs() {
        if !dir.orphan_scan {
            continue;
        }
        progress(&format!("Scanning {}…", dir.path.display()));
        let rd = match fs::read_dir(&dir.path) {
            Ok(rd) => rd,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::PermissionDenied {
                    report.unreadable.push(dir.path.clone());
                }
                continue;
            }
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || !seen_paths.insert(e.path()) {
                continue;
            }
            let path = e.path();
            let stem0 = strip_tails(&name);
            if is_protected(stem0) {
                continue;
            }
            let stem = strip_container_prefix(stem0);
            let mut push = |key: String, title: String, conf: Confidence, why: String| {
                let g = groups.entry(key.clone()).or_insert_with(|| OrphanGroup {
                    key,
                    title,
                    items: vec![],
                    confidence: Confidence::Low,
                });
                g.confidence = g.confidence.max(conf);
                g.items.push(Leftover { path: path.clone(), kind: dir.kind, confidence: conf, size: 0, is_dir: false, reason: why });
            };

            // launchd jobs: the program they run is the strongest evidence either way.
            if matches!(dir.kind, Kind::LaunchAgent | Kind::LaunchDaemon) {
                if let Some(prog) = launchd_program(&path) {
                    if prog.exists() {
                        continue; // still in use
                    }
                    let (key, title) = if is_reverse_dns(stem) {
                        group_key(stem)
                    } else {
                        (normalize(stem), stem.to_string())
                    };
                    push(key, title, Confidence::High, format!("runs {} which no longer exists", prog.display()));
                    continue;
                }
            }

            if is_reverse_dns(stem) {
                if inst.owns_id(&stem.to_lowercase()) {
                    continue;
                }
                let (key, title) = group_key(stem);
                if inst.vendor_installed(&stem.to_lowercase()) {
                    push(key, title, Confidence::Low, "another app from the same vendor is installed".into());
                } else {
                    push(key, title, Confidence::High, "no installed app uses this identifier".into());
                }
            } else if stem.len() < stem0.len() && stem.contains('.') && !stem.contains(' ') {
                // `group.vendor.app` (no TLD). Group ids often differ from bundle ids, so these are
                // weak evidence: never pre-selected.
                let l = stem.to_lowercase();
                if inst.owns_tldless(&l) || inst.owns_id(&l) {
                    continue;
                }
                let (key, title) = group_key(stem);
                push(key, title, Confidence::Low, "app group no installed app seems to use".into());
            } else if dir.kind.name_based() {
                let norm = normalize(stem);
                if norm.chars().count() < 3 || deny.contains(norm.as_str()) || inst.owns_name(&norm) {
                    continue;
                }
                push(norm, stem.to_string(), Confidence::Low, "folder name matches no installed app".into());
            }
        }
    }

    let mut out: Vec<OrphanGroup> = groups
        .into_values()
        .map(|mut g| {
            let items = std::mem::take(&mut g.items);
            g.items = finish(items);
            g
        })
        .collect();
    // Nested duplicates can empty a group; also hide groups that are all vendor-level noise? No: keep.
    out.retain(|g| !g.items.is_empty());
    out.sort_by(|a, b| {
        b.confidence
            .cmp(&a.confidence)
            .then(b.total_size().cmp(&a.total_size()))
    });
    report.groups = out;
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::testutil::make_app;

    fn touch(p: &Path) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"data").unwrap();
    }

    #[test]
    fn finds_only_orphans() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let lib = env.user_lib();
        make_app(&t.path().join("Applications"), "Alive", "com.acme.alive");
        make_app(&t.path().join("Applications"), "Google Chrome", "com.google.Chrome");

        // belongs to installed apps
        touch(&lib.join("Preferences/com.acme.alive.plist"));
        touch(&lib.join("Caches/com.acme.alive/x"));
        touch(&lib.join("Application Support/Alive/x"));
        touch(&lib.join("Application Support/Google/Chrome/x"));
        // macOS
        touch(&lib.join("Preferences/com.apple.finder.plist"));
        touch(&lib.join("Application Support/AddressBook/x"));
        // orphans: id based, several locations
        touch(&lib.join("Preferences/com.gone.app.plist"));
        touch(&lib.join("Caches/com.gone.app/x"));
        touch(&lib.join("Saved Application State/com.gone.app.savedState/w"));
        touch(&lib.join("Group Containers/ABCDE12345.com.gone.app/x"));
        touch(&lib.join("Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments/com.gone.app.sfl4"));
        touch(&lib.join("Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments/com.acme.alive.sfl4"));
        // crash reports are never orphan candidates (names are junk like Foo-2026-01-01)
        touch(&lib.join("Logs/DiagnosticReports/Gone-2026-01-01-120000.ips"));
        // TLD-less app groups: owned by Alive -> hidden; unknown -> low
        touch(&lib.join("Group Containers/group.acme.alive/x"));
        touch(&lib.join("Group Containers/group.oldvendor.thing/x"));
        // vendor still installed -> low confidence
        touch(&lib.join("Preferences/com.google.keystone.plist"));
        // name based -> low confidence
        touch(&lib.join("Application Support/OldEditor/x"));
        // launchd job whose program is gone
        touch(&lib.join("LaunchAgents/com.dead.agent.plist"));
        fs::write(
            lib.join("LaunchAgents/com.dead.agent.plist"),
            r#"<plist version="1.0"><dict><key>Label</key><string>x</string>
<key>ProgramArguments</key><array><string>/Applications/Dead.app/Contents/MacOS/dead</string></array></dict></plist>"#,
        )
        .unwrap();
        // launchd job whose program exists
        let prog = t.path().join("Applications/Alive.app/Contents/MacOS/Alive");
        fs::write(
            lib.join("LaunchAgents/com.acme.other.plist"),
            format!(
                r#"<plist version="1.0"><dict><key>ProgramArguments</key><array><string>{}</string></array></dict></plist>"#,
                prog.display()
            ),
        )
        .unwrap();

        let r = find_orphans(&env, |_| {});
        let keys: Vec<(&str, Confidence, usize)> =
            r.groups.iter().map(|g| (g.key.as_str(), g.confidence, g.items.len())).collect();

        assert!(keys.contains(&("com.gone.app", Confidence::High, 5)), "{keys:?}");
        assert!(keys.contains(&("com.dead.agent", Confidence::High, 1)), "{keys:?}");
        assert!(keys.contains(&("com.google.keystone", Confidence::Low, 1)), "{keys:?}");
        assert!(keys.contains(&("oldeditor", Confidence::Low, 1)), "{keys:?}");
        assert!(keys.contains(&("oldvendor.thing", Confidence::Low, 1)), "{keys:?}");
        assert_eq!(r.groups.len(), 5, "{keys:?}");
        assert_eq!(r.groups[0].confidence, Confidence::High);
    }

    #[test]
    fn protects_apple() {
        assert!(is_protected("org.cups.printers"));
        assert!(is_protected("org.cups.PrintingPrefs"));
        assert!(!is_protected("org.cupsfoo.app"));
        assert!(is_protected("com.apple.dock"));
        assert!(is_protected("group.com.apple.notes"));
        assert!(!is_protected("com.applesauce.thing"));
    }
}

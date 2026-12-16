//! Where things live on disk. Parameterised so tests can use a fake root.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Env {
    /// The user's home directory (`/Users/me`).
    pub home: PathBuf,
    /// The filesystem root (`/`). Tests point this at a temp dir.
    pub root: PathBuf,
    /// Per-user temp/cache dirs under /private/var/folders (`getconf DARWIN_USER_*`).
    pub darwin_dirs: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Application,
    AppSupport,
    Preferences,
    Caches,
    Containers,
    GroupContainers,
    Logs,
    SavedState,
    WebData,
    LaunchAgent,
    LaunchDaemon,
    HelperTool,
    Plugins,
    Services,
    Scripts,
    Receipts,
    Temp,
    RecentDocs,
    Dotfile,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Application => "Application",
            Kind::AppSupport => "Application Support",
            Kind::Preferences => "Preferences",
            Kind::Caches => "Caches",
            Kind::Containers => "Container",
            Kind::GroupContainers => "Group Container",
            Kind::Logs => "Logs",
            Kind::SavedState => "Saved State",
            Kind::WebData => "Web Data / Cookies",
            Kind::LaunchAgent => "Launch Agent",
            Kind::LaunchDaemon => "Launch Daemon",
            Kind::HelperTool => "Privileged Helper",
            Kind::Plugins => "Plug-in / Extension",
            Kind::Services => "Quick Action / Service",
            Kind::Scripts => "Scripts",
            Kind::Receipts => "Install Receipt",
            Kind::Temp => "Temporary Files",
            Kind::RecentDocs => "Recent Documents list",
            Kind::Dotfile => "Config (dotfile)",
        }
    }

    /// Kinds where folders are commonly named after the app ("Application Support/Slack")
    /// rather than after its bundle identifier.
    pub fn name_based(self) -> bool {
        matches!(
            self,
            Kind::AppSupport | Kind::Caches | Kind::Logs | Kind::Dotfile
        )
    }
}

#[derive(Clone, Debug)]
pub struct SearchDir {
    pub path: PathBuf,
    pub kind: Kind,
    /// Only consider entries whose name starts with '.' (used for `~`).
    pub dot_only: bool,
    /// Include in the "removed apps" orphan scan (false for `~`, `~/.config`, crash reports).
    pub orphan_scan: bool,
    /// Entries are named `<Executable>_…` / `<Executable>-…` (crash reports), not by bundle id.
    pub exec_prefix: bool,
}

impl Env {
    /// Whether this process holds full "Full Disk Access".
    ///
    /// macOS 27 moved the user's TCC.db out of reach and lets every app open the system one, so
    /// neither tells anything any more. Instead, open folders that macOS guards for Full Disk
    /// Access only. Since macOS 27.3 a user may grant just some protected folders, so every
    /// probe that exists has to open. `None`: none of them exist (not macOS, or a bare account).
    pub fn full_disk_access(&self) -> Option<bool> {
        let probes = [
            self.home.join("Library/Safari"),
            self.home.join("Library/Containers/com.apple.Safari"),
            self.home.join("Library/Mail"),
            self.home.join("Library/Messages"),
        ];
        let mut seen = false;
        for p in probes {
            match std::fs::read_dir(&p) {
                Ok(_) => seen = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Some(false),
            }
        }
        seen.then_some(true)
    }

    /// The real machine.
    pub fn system() -> Self {
        // Developer aid: point the whole app at a fake filesystem tree.
        if let Some(root) = std::env::var_os("APPSWEEP_FAKE_ROOT") {
            return Env::fake(Path::new(&root));
        }
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        #[allow(unused_mut)]
        let mut darwin_dirs = Vec::new();
        #[cfg(target_os = "macos")]
        for key in ["DARWIN_USER_CACHE_DIR", "DARWIN_USER_TEMP_DIR"] {
            if let Ok(out) = std::process::Command::new("getconf").arg(key).output() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    darwin_dirs.push(PathBuf::from(s));
                }
            }
        }
        Env { home, root: PathBuf::from("/"), darwin_dirs }
    }

    /// A fake machine rooted at `root` (home = `root/Users/tester`). For tests.
    pub fn fake(root: &Path) -> Self {
        Env {
            home: root.join("Users/tester"),
            root: root.to_path_buf(),
            darwin_dirs: vec![],
        }
    }

    pub fn user_lib(&self) -> PathBuf {
        self.home.join("Library")
    }
    pub fn sys_lib(&self) -> PathBuf {
        self.root.join("Library")
    }

    /// Directories where apps live. `(path, is_system)`.
    pub fn app_roots(&self) -> Vec<(PathBuf, bool)> {
        vec![
            (self.root.join("Applications"), false),
            (self.home.join("Applications"), false),
            (self.root.join("System/Applications"), true),
            (self.root.join("System/Cryptexes/App/System/Applications"), true),
            (self.root.join("System/Library/CoreServices"), true),
            (self.root.join("System/Library/CoreServices/Applications"), true),
        ]
    }

    /// Every directory we look into for leftovers.
    pub fn search_dirs(&self) -> Vec<SearchDir> {
        let ul = self.user_lib();
        let sl = self.sys_lib();
        let d = |path: PathBuf, kind: Kind| SearchDir { path, kind, dot_only: false, orphan_scan: true, exec_prefix: false };
        let crash = |path: PathBuf| SearchDir { path, kind: Kind::Logs, dot_only: false, orphan_scan: false, exec_prefix: true };

        let mut v = vec![
            // ---- per-user ----
            d(ul.join("Application Support"), Kind::AppSupport),
            d(ul.join("Caches"), Kind::Caches),
            d(ul.join("Preferences"), Kind::Preferences),
            d(ul.join("Preferences/ByHost"), Kind::Preferences),
            d(ul.join("Containers"), Kind::Containers),
            d(ul.join("Group Containers"), Kind::GroupContainers),
            d(ul.join("Application Scripts"), Kind::Scripts),
            // macOS's per-app "Open Recent" lists (`com.vendor.app.sfl2/3/4`).
            d(
                ul.join("Application Support/com.apple.sharedfilelist/com.apple.LSSharedFileList.ApplicationRecentDocuments"),
                Kind::RecentDocs,
            ),
            d(ul.join("Logs"), Kind::Logs),
            crash(ul.join("Logs/DiagnosticReports")),
            crash(ul.join("Application Support/CrashReporter")),
            d(ul.join("Saved Application State"), Kind::SavedState),
            d(ul.join("Autosave Information"), Kind::SavedState),
            d(ul.join("WebKit"), Kind::WebData),
            d(ul.join("HTTPStorages"), Kind::WebData),
            d(ul.join("Cookies"), Kind::WebData),
            d(ul.join("LaunchAgents"), Kind::LaunchAgent),
            d(ul.join("Internet Plug-Ins"), Kind::Plugins),
            d(ul.join("PreferencePanes"), Kind::Plugins),
            // Automator Quick Actions (`PeaZip, extract here.workflow`): matched by name only, and
            // never offered as orphans, since people make their own.
            SearchDir { path: ul.join("Services"), kind: Kind::Services, dot_only: false, orphan_scan: false, exec_prefix: false },
            d(ul.join("QuickLook"), Kind::Plugins),
            d(ul.join("Screen Savers"), Kind::Plugins),
            // ---- system-wide (usually need admin to delete) ----
            d(sl.join("Application Support"), Kind::AppSupport),
            d(sl.join("Caches"), Kind::Caches),
            d(sl.join("Preferences"), Kind::Preferences),
            d(sl.join("Logs"), Kind::Logs),
            crash(sl.join("Logs/DiagnosticReports")),
            d(sl.join("LaunchAgents"), Kind::LaunchAgent),
            d(sl.join("LaunchDaemons"), Kind::LaunchDaemon),
            d(sl.join("PrivilegedHelperTools"), Kind::HelperTool),
            d(sl.join("Internet Plug-Ins"), Kind::Plugins),
            d(sl.join("PreferencePanes"), Kind::Plugins),
            d(sl.join("Screen Savers"), Kind::Plugins),
            SearchDir { path: sl.join("Services"), kind: Kind::Services, dot_only: false, orphan_scan: false, exec_prefix: false },
            d(self.root.join("private/var/db/receipts"), Kind::Receipts),
        ];
        for p in &self.darwin_dirs {
            v.push(d(p.clone(), Kind::Temp));
        }
        // Name-based only: `~/.foo` and `~/.config/foo`.
        v.push(SearchDir { path: self.home.clone(), kind: Kind::Dotfile, dot_only: true, orphan_scan: false, exec_prefix: false });
        v.push(SearchDir { path: self.home.join(".config"), kind: Kind::Dotfile, dot_only: false, orphan_scan: false, exec_prefix: false });
        v
    }

    /// Roots under which removal is permitted at all. Anything else is refused.
    pub fn removable_roots(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self
            .search_dirs()
            .into_iter()
            .map(|s| s.path)
            .collect();
        v.push(self.root.join("Applications"));
        v.push(self.home.join("Applications"));
        v
    }
}

#[cfg(test)]
mod fda_tests {
    use super::*;

    #[test]
    fn full_disk_access_probe() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        assert_eq!(env.full_disk_access(), None);
        std::fs::create_dir_all(env.home.join("Library/Mail")).unwrap();
        assert_eq!(env.full_disk_access(), Some(true));
    }
}

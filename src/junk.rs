//! System junk: caches, logs, developer leftovers, Trash, old installers, iOS backups/updates…
//!
//! Every location is declared once in [`targets`], which drives both scanning and the removal
//! allowlist ([`check_junk_removable`]), so nothing outside these places can ever be cleaned.

use crate::env::Env;
use crate::util::dir_size;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    UserCaches,
    AppCaches,
    SystemCaches,
    Logs,
    Xcode,
    DevCaches,
    IosUpdates,
    MailDownloads,
    Trash,
    Installers,
    SavedState,
    IosBackups,
}

/// How safe it is to delete. Only `Safe` is pre-selected.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Safety {
    Caution,
    Review,
    Safe,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Category::UserCaches => "User caches",
            Category::AppCaches => "App Store & sandboxed app caches",
            Category::SystemCaches => "System caches",
            Category::Logs => "Logs & crash reports",
            Category::Xcode => "Xcode & simulators",
            Category::DevCaches => "Developer tool caches",
            Category::IosUpdates => "Downloaded iOS / iPadOS updates",
            Category::MailDownloads => "Mail attachment downloads",
            Category::Trash => "Trash",
            Category::Installers => "Old installers in Downloads",
            Category::SavedState => "Saved window states",
            Category::IosBackups => "iPhone & iPad backups",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Category::UserCaches => "Temporary data apps keep to load faster. They are rebuilt automatically.",
            Category::AppCaches => "Caches inside the containers of sandboxed apps such as Safari and Mail.",
            Category::SystemCaches => "Machine-wide caches in /Library/Caches. Needs your password.",
            Category::Logs => "Diagnostic logs and crash reports. Only useful when debugging a problem.",
            Category::Xcode => "Build products, device symbols and simulator caches. Xcode recreates them when needed.",
            Category::DevCaches => "Download caches of Homebrew, npm, pip, Cargo, Gradle, CocoaPods and friends.",
            Category::IosUpdates => "Firmware files Finder downloaded to update a device. Downloaded again if needed.",
            Category::MailDownloads => "Copies of attachments you opened from Mail. The originals stay in your mail.",
            Category::Trash => "Files you already threw away. Cleaning deletes them permanently.",
            Category::Installers => ".dmg / .pkg files older than 30 days. Usually no longer needed once installed.",
            Category::SavedState => "Window positions macOS restores when an app reopens.",
            Category::IosBackups => "Local device backups. A backup may be the only copy of a device's data.",
        }
    }

    pub fn safety(self) -> Safety {
        match self {
            Category::UserCaches
            | Category::AppCaches
            | Category::SystemCaches
            | Category::Logs
            | Category::Xcode
            | Category::DevCaches
            | Category::IosUpdates
            | Category::MailDownloads => Safety::Safe,
            Category::Trash | Category::Installers | Category::SavedState => Safety::Review,
            Category::IosBackups => Safety::Caution,
        }
    }
}

#[derive(Clone, Debug)]
pub struct JunkItem {
    pub path: PathBuf,
    pub category: Category,
    pub title: String,
    pub detail: String,
    pub size: u64,
    pub is_dir: bool,
    pub safety: Safety,
    /// Remove the folder's contents, keep the folder itself (e.g. a sandboxed app's Caches).
    pub contents_only: bool,
}

impl JunkItem {
    pub fn default_selected(&self) -> bool {
        self.safety == Safety::Safe
    }
}

#[derive(Debug, Default)]
pub struct JunkReport {
    pub groups: Vec<(Category, Vec<JunkItem>)>,
    /// Folders macOS would not let us read (usually: Full Disk Access missing).
    pub unreadable: Vec<PathBuf>,
}

impl JunkReport {
    pub fn total(&self) -> u64 {
        self.groups.iter().flat_map(|g| g.1.iter()).map(|i| i.size).sum()
    }
}

/// How a target folder is cleaned.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Take {
    /// Every direct child is an item.
    Children,
    /// The folder itself is one item.
    Whole,
}

struct Target {
    path: PathBuf,
    category: Category,
    take: Take,
}

/// Caches in `~/Library/Caches` that belong to developer tools.
const DEV_CACHE_NAMES: &[&str] = &[
    "homebrew", "pip", "pip-tools", "yarn", "cocoapods", "go-build", "pypoetry", "pipenv", "uv",
    "node-gyp", "ms-playwright", "jetbrains", "carthage", "org.carthage.carthagekit", "bazel",
    "deno", "pnpm", "typescript", "electron", "electron-builder", "com.apple.dt.xcode",
];

const INSTALLER_EXTS: &[&str] = &["dmg", "pkg", "mpkg", "xip"];
const INSTALLER_AGE: Duration = Duration::from_secs(30 * 24 * 3600);

fn targets(env: &Env) -> Vec<Target> {
    let ul = env.user_lib();
    let sl = env.sys_lib();
    let h = &env.home;
    let t = |path: PathBuf, category, take| Target { path, category, take };
    let dev = ul.join("Developer");
    vec![
        t(ul.join("Caches"), Category::UserCaches, Take::Children),
        t(sl.join("Caches"), Category::SystemCaches, Take::Children),
        t(ul.join("Logs"), Category::Logs, Take::Children),
        t(sl.join("Logs"), Category::Logs, Take::Children),
        t(dev.join("Xcode/DerivedData"), Category::Xcode, Take::Children),
        t(dev.join("Xcode/iOS DeviceSupport"), Category::Xcode, Take::Children),
        t(dev.join("Xcode/watchOS DeviceSupport"), Category::Xcode, Take::Children),
        t(dev.join("Xcode/tvOS DeviceSupport"), Category::Xcode, Take::Children),
        t(dev.join("Xcode/macOS DeviceSupport"), Category::Xcode, Take::Children),
        t(dev.join("Xcode/visionOS DeviceSupport"), Category::Xcode, Take::Children),
        t(dev.join("CoreSimulator/Caches"), Category::Xcode, Take::Children),
        t(h.join(".npm/_cacache"), Category::DevCaches, Take::Whole),
        t(h.join(".cargo/registry/cache"), Category::DevCaches, Take::Whole),
        t(h.join(".gradle/caches"), Category::DevCaches, Take::Whole),
        t(h.join(".m2/repository"), Category::DevCaches, Take::Whole),
        t(h.join("Library/pnpm/store"), Category::DevCaches, Take::Whole),
        t(ul.join("iTunes/iPhone Software Updates"), Category::IosUpdates, Take::Children),
        t(ul.join("iTunes/iPad Software Updates"), Category::IosUpdates, Take::Children),
        t(ul.join("Containers/com.apple.mail/Data/Library/Mail Downloads"), Category::MailDownloads, Take::Children),
        t(h.join(".Trash"), Category::Trash, Take::Children),
        t(h.join("Downloads"), Category::Installers, Take::Children),
        t(ul.join("Saved Application State"), Category::SavedState, Take::Children),
        t(ul.join("Application Support/MobileSync/Backup"), Category::IosBackups, Take::Children),
    ]
}

fn is_installer(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|e| INSTALLER_EXTS.contains(&e.as_str()))
}

fn old_enough(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age >= INSTALLER_AGE)
}

/// `~/Library/Containers/<id>/Data/Library/Caches`
fn container_caches_dir(env: &Env, dir: &Path) -> bool {
    let root = env.user_lib().join("Containers");
    let Ok(rest) = dir.strip_prefix(&root) else { return false };
    let parts: Vec<_> = rest.components().collect();
    parts.len() == 4
        && matches!(parts[0], Component::Normal(_))
        && parts[1].as_os_str() == "Data"
        && parts[2].as_os_str() == "Library"
        && parts[3].as_os_str() == "Caches"
}

/// The removal allowlist for junk cleaning.
pub fn check_junk_removable(env: &Env, path: &Path) -> Result<(), String> {
    if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) {
        return Err("invalid path".into());
    }
    let parent = path.parent().ok_or("no parent")?;
    if container_caches_dir(env, parent) {
        return Ok(());
    }
    for t in targets(env) {
        let ok = match t.take {
            Take::Whole => path == t.path,
            Take::Children => parent == t.path,
        };
        if ok {
            if t.category == Category::Installers && !is_installer(path) {
                return Err("only installers may be cleaned from Downloads".into());
            }
            return Ok(());
        }
    }
    Err("not a junk location".into())
}

/// The concrete paths to remove for an item (its children when `contents_only`).
pub fn removal_paths(item: &JunkItem) -> Vec<(PathBuf, u64)> {
    if !item.contents_only {
        return vec![(item.path.clone(), item.size)];
    }
    fs::read_dir(&item.path)
        .map(|rd| rd.flatten().map(|e| (e.path(), dir_size(&e.path()))).collect())
        .unwrap_or_default()
}

fn backup_label(dir: &Path) -> (String, String) {
    let fallback = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let Ok(v) = plist::Value::from_file(dir.join("Info.plist")) else {
        return ("Device backup".into(), fallback);
    };
    let d = v.as_dictionary();
    let name = d
        .and_then(|d| d.get("Device Name").or_else(|| d.get("Display Name")))
        .and_then(|v| v.as_string())
        .unwrap_or("Device backup")
        .to_string();
    let date = d
        .and_then(|d| d.get("Last Backup Date"))
        .and_then(|v| v.as_date())
        .map(|d| d.to_xml_format().chars().take(10).collect::<String>())
        .map(|d| format!("last backed up {d}"))
        .unwrap_or(fallback);
    (name, date)
}

fn read_dir_or_note(dir: &Path, unreadable: &mut Vec<PathBuf>) -> Vec<fs::DirEntry> {
    match fs::read_dir(dir) {
        Ok(rd) => rd.flatten().collect(),
        Err(e) => {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                unreadable.push(dir.to_path_buf());
            }
            vec![]
        }
    }
}

pub fn scan_junk(env: &Env, mut progress: impl FnMut(&str)) -> JunkReport {
    let mut items: Vec<JunkItem> = vec![];
    let mut unreadable = vec![];
    let name_of = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();

    let mut push = |path: PathBuf, category: Category, title: String, detail: String, contents_only: bool| {
        let size = dir_size(&path);
        if size == 0 {
            return;
        }
        let is_dir = fs::symlink_metadata(&path).map(|m| m.is_dir()).unwrap_or(false);
        let mut safety = category.safety();
        // macOS's own caches are usually fine to drop, but let the user opt in.
        if matches!(category, Category::UserCaches | Category::SystemCaches)
            && title.to_lowercase().starts_with("com.apple.")
        {
            safety = Safety::Review;
        }
        items.push(JunkItem { path, category, title, detail, size, is_dir, safety, contents_only });
    };

    for t in targets(env) {
        progress(&format!("Measuring {}…", t.path.display()));
        match t.take {
            Take::Whole => {
                if t.path.exists() {
                    let title = t.path.strip_prefix(&env.home).map(|p| format!("~/{}", p.display())).unwrap_or_default();
                    push(t.path.clone(), t.category, title, String::new(), false);
                }
            }
            Take::Children => {
                for e in read_dir_or_note(&t.path, &mut unreadable) {
                    let p = e.path();
                    let name = name_of(&p);
                    if name == ".DS_Store" || name == ".localized" {
                        continue;
                    }
                    match t.category {
                        Category::Installers => {
                            if is_installer(&p) && old_enough(&p) {
                                push(p, t.category, name, String::new(), false);
                            }
                        }
                        Category::IosBackups => {
                            let (title, detail) = backup_label(&p);
                            push(p, t.category, title, detail, false);
                        }
                        Category::UserCaches if DEV_CACHE_NAMES.contains(&name.to_lowercase().as_str()) => {
                            push(p, Category::DevCaches, name, String::new(), false);
                        }
                        _ => push(p, t.category, name, String::new(), false),
                    }
                }
            }
        }
    }

    // Caches of sandboxed apps live inside each app's container.
    progress("Measuring app container caches…");
    let containers = env.user_lib().join("Containers");
    for e in read_dir_or_note(&containers, &mut unreadable) {
        let caches = e.path().join("Data/Library/Caches");
        if caches.is_dir() {
            push(caches, Category::AppCaches, name_of(&e.path()), String::new(), true);
        }
    }

    let mut groups: std::collections::BTreeMap<Category, Vec<JunkItem>> = Default::default();
    for i in items {
        groups.entry(i.category).or_default().push(i);
    }
    let mut groups: Vec<(Category, Vec<JunkItem>)> = groups
        .into_iter()
        .map(|(c, mut v)| {
            v.sort_by(|a, b| b.size.cmp(&a.size));
            (c, v)
        })
        .collect();
    // Safest first, then biggest.
    groups.sort_by(|a, b| {
        b.0.safety()
            .cmp(&a.0.safety())
            .then(b.1.iter().map(|i| i.size).sum::<u64>().cmp(&a.1.iter().map(|i| i.size).sum::<u64>()))
    });
    JunkReport { groups, unreadable }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(p: &Path, n: usize) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, vec![b'x'; n]).unwrap();
    }

    fn age(p: &Path, days: u64) {
        let f = fs::File::options().write(true).open(p).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(days * 24 * 3600)).unwrap();
    }

    #[test]
    fn scans_and_classifies() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let ul = env.user_lib();
        let h = env.home.clone();
        touch(&ul.join("Caches/com.spotify.client/data"), 500);
        touch(&ul.join("Caches/com.apple.Safari/x"), 300);
        touch(&ul.join("Caches/Homebrew/downloads/x.tar.gz"), 900);
        touch(&ul.join("Caches/empty/.keep"), 0);
        touch(&ul.join("Logs/Slack/main.log"), 40);
        touch(&ul.join("Developer/Xcode/DerivedData/MyApp-abc/Build/x"), 800);
        touch(&ul.join("Containers/com.apple.Safari/Data/Library/Caches/WebKit/x"), 700);
        touch(&ul.join("Containers/com.apple.Safari/Data/Library/Preferences/p.plist"), 10);
        touch(&ul.join("Application Support/MobileSync/Backup/00008-ABC/Manifest.db"), 2000);
        touch(&h.join(".npm/_cacache/index/x"), 60);
        touch(&h.join(".Trash/old.zip"), 70);
        touch(&h.join("Downloads/Old.dmg"), 80);
        touch(&h.join("Downloads/New.dmg"), 80);
        touch(&h.join("Downloads/report.pdf"), 80);
        age(&h.join("Downloads/Old.dmg"), 60);
        age(&h.join("Downloads/report.pdf"), 60);

        let r = scan_junk(&env, |_| {});
        let get = |c: Category| r.groups.iter().find(|g| g.0 == c).map(|g| g.1.clone()).unwrap_or_default();
        let titles = |c: Category| get(c).iter().map(|i| i.title.clone()).collect::<Vec<_>>();

        assert_eq!(titles(Category::UserCaches), vec!["com.spotify.client", "com.apple.Safari"]);
        assert_eq!(titles(Category::DevCaches), vec!["Homebrew", "~/.npm/_cacache"]);
        assert_eq!(titles(Category::Installers), vec!["Old.dmg"], "only old installers, never other files");
        assert_eq!(titles(Category::AppCaches), vec!["com.apple.Safari"]);
        assert!(get(Category::AppCaches)[0].contents_only);
        assert_eq!(get(Category::Trash).len(), 1);
        assert_eq!(get(Category::Xcode).len(), 1);
        assert_eq!(get(Category::Logs).len(), 1);

        let caches = get(Category::UserCaches);
        assert!(caches[0].default_selected());
        assert!(!caches[1].default_selected(), "Apple's caches are opt-in");
        assert!(!get(Category::IosBackups)[0].default_selected());
        assert!(!get(Category::Trash)[0].default_selected());
        assert_eq!(r.groups[0].0.safety(), Safety::Safe, "safe groups come first");
    }

    #[test]
    fn removal_allowlist() {
        let t = tempfile::tempdir().unwrap();
        let env = Env::fake(t.path());
        let ul = env.user_lib();
        let h = env.home.clone();
        for ok in [
            ul.join("Caches/com.foo"),
            env.sys_lib().join("Caches/com.foo"),
            ul.join("Logs/Foo"),
            ul.join("Containers/com.apple.Safari/Data/Library/Caches/WebKit"),
            ul.join("Developer/Xcode/DerivedData/App-abc"),
            h.join(".npm/_cacache"),
            h.join(".Trash/x"),
            h.join("Downloads/Setup.dmg"),
            ul.join("Application Support/MobileSync/Backup/0000-ABC"),
        ] {
            assert!(check_junk_removable(&env, &ok).is_ok(), "should allow {}", ok.display());
        }
        for bad in [
            ul.join("Caches"),
            ul.join("Caches/com.foo/inner"),
            h.join("Downloads/thesis.pdf"),
            h.join("Downloads"),
            h.join("Documents/x"),
            h.join(".npm"),
            ul.join("Containers/com.apple.Safari/Data/Library/Preferences/x"),
            ul.join("Containers/com.apple.Safari/Data/Library/Caches"),
            ul.join("Caches/../Documents"),
            env.sys_lib().join("Preferences/x"),
        ] {
            assert!(check_junk_removable(&env, &bad).is_err(), "should refuse {}", bad.display());
        }
    }

    #[test]
    fn contents_only_expands_to_children() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("Caches");
        touch(&dir.join("a/x"), 10);
        touch(&dir.join("b"), 5);
        let item = JunkItem {
            path: dir.clone(),
            category: Category::AppCaches,
            title: "x".into(),
            detail: String::new(),
            size: 15,
            is_dir: true,
            safety: Safety::Safe,
            contents_only: true,
        };
        let mut p = removal_paths(&item);
        p.sort();
        assert_eq!(p, vec![(dir.join("a"), 10), (dir.join("b"), 5)]);
    }
}

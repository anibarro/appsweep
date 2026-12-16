<p align="center">
  <img src="assets/icon/icon-1024.png" width="128" alt="AppSweep icon">
</p>

<h1 align="center">AppSweep</h1>

<p align="center">
  An AppCleaner-style uninstaller and cleaner for macOS, written in Rust.<br>
  <a href="https://github.com/anibarro/appsweep/releases/latest"><b>Download the latest .dmg</b></a>
</p>

<p align="center">
  <img src="docs/screenshots/appsweep.png" alt="AppSweep showing Visual Studio Code and the six places its files live">
</p>

It does three jobs:

1. **Uninstall an app + everything it left behind.** Pick an app from the list, drop an `.app` on the
   window, or use *Open…*. AppSweep reads its `Info.plist` (bundle id, helpers, login items, privileged
   helpers) and lists matching files in ~40 locations: `~/Library/{Application Support, Caches,
   Preferences(+ByHost), Containers, Group Containers, Logs, Saved Application State, WebKit,
   HTTPStorages, Cookies, LaunchAgents, Application Scripts, …}`, `/Library/{…, LaunchDaemons,
   PrivilegedHelperTools}`, install receipts, per-user temp dirs, and `~/.name` / `~/.config/name`.
2. **Clean up after apps you already deleted.** *Leftovers of removed apps* compares every entry in
   those folders with what is installed now (including built-in macOS apps) and groups what nothing
   owns. You can also type an app name or bundle id to search for its leftovers directly.
3. **Clean system junk.** *System Junk* measures what macOS and your apps can recreate or no longer
   need: user, system and sandboxed-app caches, logs and crash reports, Xcode DerivedData / device
   support / simulator caches, Homebrew / npm / pip / Cargo / Gradle caches, downloaded iOS updates,
   Mail attachment downloads, the Trash, `.dmg`/`.pkg` installers older than 30 days in Downloads,
   saved window states, and iPhone/iPad backups. Items are tagged **Safe** (pre-selected),
   **Review** or **Caution** (never pre-selected: Trash, installers, window states, device backups).
   Only these exact locations can be cleaned; the allowlist lives in `src/junk.rs`.

## Safety model
* Every match carries a confidence: **certain** (exact bundle-id match / launchd job that runs the app),
  **likely** (id-related), **possible** (folder-name guesses, same-vendor files, dotfiles). Possible
  items are never pre-ticked and weaker orphan guesses are hidden until you ask.
* You always confirm. Default is *Move to Trash*; permanent delete is opt-in.
* Removal is whitelisted to the known leftover folders; Apple (`com.apple.*`) entries, `~/.ssh`, shell
  rc files, etc. are refused, symlinks are never followed.
* System-wide files (`/Library/...`) trigger **one** administrator-password prompt.
* The orphan scan is a heuristic: things installed outside `/Applications` (CLI tools, daemons) can look
  orphaned. Read the list.

## Build
```bash
cargo test --lib            # core logic is tested against a fake ~/Library
cargo run --release         # on a Mac
./scripts/bundle.sh         # universal AppSweep.app + AppSweep.dmg in dist/
```

**Releasing:** bump `version` in `Cargo.toml`, add `packaging/release-notes/vX.Y.Z.md`, and push to
`main`. CI builds the app and, if `vX.Y.Z` has no release yet, publishes one (tag included) with the
`.dmg` attached.
Add `packaging/AppIcon.icns` before bundling for a custom icon. For other Macs to open a downloaded copy
without a Gatekeeper warning, sign with a Developer ID (`CODESIGN_IDENTITY=...`) and notarise.

**Full Disk Access:** macOS hides protected folders (Mail, Safari, other developers' app containers
and app-group containers since macOS 27) from apps without it. Grant it in System Settings →
Privacy & Security → Full Disk Access for a complete scan. On macOS 27.3 and later, turning it on
may offer to allow only specific protected folders; for a complete scan choose **Bypass System
Protections**, confirm, and enter your password. Because AppSweep is ad-hoc signed, each update
needs the permission granted again. AppSweep tells you when folders were unreadable and lists them.

Some folders stay closed even with Full Disk Access: since macOS 27 the data of Chrome, Firefox,
Brave, Edge, Discord and a few crypto wallets under `~/Library/Application Support` can only be
opened by those apps themselves.

The UI uses the [Inter](https://rsms.me/inter/) typeface (SIL Open Font License, see `assets/fonts/Inter-LICENSE.txt`).

Dev aid: `APPSWEEP_FAKE_ROOT=/some/dir` runs the whole app against a fake filesystem tree.

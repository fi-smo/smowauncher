# Smowauncher

A fast, low-memory, keyboard-first launcher for Windows 11, in the spirit of Raycast and Flow Launcher. Tap the **Windows key** and it opens instead of the Start menu.

- **Apps**, including Store apps and Steam/Epic games, with fuzzy search that learns what you pick
- **Files & folders** via [Everything](https://www.voidtools.com/), falling back to the Windows Search index, with a **preview panel** (thumbnails, text, folder contents)
- **Calculator, units and currency**: `(12+8)*2.5`, `10 m to ft`, `72 f to c`, `100 eur to pln` (ECB rates, cached offline)
- **System commands** (lock, sleep, shut down…) and Windows Settings pages
- **Web search** with keywords (`yt lofi`, `gh slint`) and URL detection
- **Window switcher** (`<`), **clipboard history** with images (`clip` or Ctrl+Alt+V), **emoji picker** (`:heart` or `emoji heart`)
- **Snippets**: saved texts with `{date}`, `{time}`, `{clipboard}` placeholders, pasted from the launcher (`snip`) or expanded as you type their keyword anywhere (optional)
- **Ask Claude** (`ask …` or `? …`, with follow-ups) and **AI commands** on the copied text (fix grammar, summarize, translate, explain — or your own). Needs an Anthropic API key, stored in Windows Credential Manager
- **Extensions**: add your own results with a small script — examples for qBittorrent (download progress), Jenkins (build status, start builds) and 2FA codes from an Ente Auth export. See [docs/extensions.md](docs/extensions.md)
- **Aliases and pins**: Ctrl+K on an app → "Add alias…" (type `ff` for Firefox) or "Pin to top"
- **Win key** opens it on a tap, or on a double tap if you'd rather keep Start on a single tap
- **Ctrl+K action panel**: open with, show in folder (respects your default file manager), properties, copy path, run as admin…

Built in Rust with [Slint](https://slint.dev/) (software renderer) and the Win32 API. Idle memory is about 15 MB once the launcher has been opened (7 MB before), and the window shows about 5 ms after the key press.

## Install

Download `smowauncher.exe` from the [latest release](https://github.com/fi-smo/smowauncher/releases/latest) and double-click it: the welcome page has a **Start at sign-in** button that installs it. Or run:

```
smowauncher.exe --install
```

or build it yourself with `cargo build --release`.

Installing copies the exe to `%LOCALAPPDATA%\Programs\Smowauncher`, registers a logon task that starts it when you sign in, and adds a Start menu shortcut and an entry in Settings → Apps → Installed apps. It needs no admin rights.

Smowauncher runs as a normal program. Windows keeps normal programs out of apps that run as administrator, so while one of those has focus, the Windows key opens Start and pasting from the launcher doesn't reach it. If you need those to work too, turn on **Work over admin windows** in Settings → General (`[general] run_as_admin`). After one UAC prompt, Smowauncher moves to `C:\Program Files\Smowauncher` and the logon task starts it with admin rights. It lives in Program Files then because only administrators can change files there, so no other program can swap the exe and get those rights. Apps you launch still start without admin rights, through Explorer, and starting the installed copy any other way hands over to the logon task. Snippet keywords don't expand in apps running as administrator; paste those snippets from the launcher (`snip`) instead. (Installs before 0.11 always ran with admin rights; they switch to running as a normal program on their next start, unless `run_as_admin` is on.)

`--update` refreshes the installed copy from a newer exe (with a UAC prompt in admin mode). `--uninstall` (also what "Uninstall" in Settings → Apps runs) stops Smowauncher and removes the task, the shortcut and the program folder; your settings in `%APPDATA%\Smowauncher` stay.

If Smowauncher stops responding, use **Restart** in its tray menu. It also restarts itself after a crash (unless it crashes within 30 seconds of starting). The log is `%LOCALAPPDATA%\Smowauncher\smowauncher.log`; the previous one is kept as `smowauncher.old.log`.

Open **Settings** from the tray icon, by typing "settings" in the launcher, or with Ctrl+, while it's open. Everything is stored in `%APPDATA%\Smowauncher\config.toml` (edits there reload on save, and the settings window keeps your comments).

## Updates and releases

The installed copy checks GitHub Releases a minute after startup and every 12 hours, plus on demand from the tray ("Check for updates"). When it finds a newer version, it downloads it, verifies it against the published SHA-256, and swaps it in the next time the launcher and Settings are closed. The new version starts with the same privileges; if it exits or its window doesn't come up within 30 seconds, the previous version is put back and started again, and automatic checks skip that release. Turn this off with `[updates] enabled = false`.

To try the update path with a local build before releasing it, run `smowauncher.exe --stage-update path\to\new\smowauncher.exe` while the installed copy runs (from an admin terminal in admin mode).

To publish a release, bump `version` in `Cargo.toml`, commit, and push a matching tag:

```
git tag v0.3.0
git push origin v0.3.0
```

The Release workflow tests, builds, and attaches `smowauncher.exe` and `smowauncher.exe.sha256` to the release.

See [PLAN.md](PLAN.md) for the design, the performance budgets and the measurements.

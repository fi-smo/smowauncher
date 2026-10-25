#![windows_subsystem = "windows"]

mod ai;
mod app;
mod calc;
mod clip;
mod commands;
mod emoji;
mod extensions;
mod apps;
mod config;
mod files;
mod imaging;
mod logging;
mod paths;
mod platform;
mod search;
mod snippets;
mod update;
mod usage;
mod web;

slint::include_modules!();

use platform::{autostart, input, instance};

pub fn message_box(text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    let text = platform::wide(text);
    let title = platform::wide("Smowauncher");
    unsafe {
        MessageBoxW(None, platform::pcwstr(&text), platform::pcwstr(&title), MB_OK | MB_ICONINFORMATION);
    }
}

/// Yes/No question with No as the default button. Returns true for Yes.
pub fn confirm(text: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_SETFOREGROUND, MB_YESNO, MessageBoxW,
    };
    let text = platform::wide(text);
    let title = platform::wide("Smowauncher");
    unsafe {
        MessageBoxW(None, platform::pcwstr(&text), platform::pcwstr(&title), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | MB_SETFOREGROUND)
            == IDYES
    }
}

fn exit_code(r: Result<(), String>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            log::error!("{e}");
            1
        }
    }
}

fn main() {
    // DLLs only from System32 and our own folder, never the working folder or PATH: we
    // usually run with admin rights, and those folders aren't always admin-only.
    unsafe {
        use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories};
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    }
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(String::as_str).unwrap_or("");

    match cmd {
        "--index" => {
            logging::init("indexer");
            std::process::exit(apps::indexer::run(&args[2..]));
        }
        "--install" | "--uninstall" => {
            logging::init("setup");
            let r = if cmd == "--install" { autostart::install(config::load().general.run_as_admin) } else { autostart::uninstall() };
            message_box(&r.unwrap_or_else(|e| format!("Failed:\n{e}")));
            return;
        }
        "--install-elevated" => {
            logging::init("setup");
            // `--install-elevated --normal`: a normal install replacing an admin-mode one.
            let admin = args.get(2).is_none_or(|a| a != "--normal");
            std::process::exit(exit_code(autostart::install_as(admin)));
        }
        "--uninstall-elevated" => {
            logging::init("setup");
            let parent = args.get(2).and_then(|p| p.parse().ok());
            std::process::exit(exit_code(autostart::uninstall_elevated(parent)));
        }
        "--icon-debug" => {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
            }
            apps::icons::debug(args.get(2).map(String::as_str).unwrap_or(""));
            return;
        }
        "--files-debug" => {
            // Developer aid: run a file search through Everything and print the ranked hits.
            logging::init("setup");
            log::set_max_level(log::LevelFilter::Debug);
            let no_exclude = args.get(2).is_some_and(|a| a == "--no-exclude");
            let q = args[if no_exclude { 3 } else { 2 }..].join(" ");
            let mut cfg = config::load();
            if no_exclude {
                cfg.files.exclude.clear();
            }
            let (tx, rx) = std::sync::mpsc::channel();
            files::everything::spawn(move |ev| {
                let _ = tx.send(ev);
            });
            std::thread::sleep(std::time::Duration::from_millis(50));
            let t = std::time::Instant::now();
            files::everything::query(1, files::search_string(&q, &cfg.files.exclude), 60);
            match rx.recv_timeout(std::time::Duration::from_secs(3)) {
                Ok(files::everything::Event::Results { hits, .. }) => {
                    println!("{} hits in {:?}", hits.len(), t.elapsed());
                    for h in files::rank(&q, hits, cfg.files.max_mixed) {
                        println!("  {:<40} {:<8} runs={} {}", h.name, files::badge(&h), h.run_count, files::display_parent(&h.path));
                    }
                }
                Ok(files::everything::Event::Unavailable { .. }) => println!("Everything unavailable"),
                Err(_) => println!("timed out"),
            }
            return;
        }
        "--calc-debug" => {
            // Developer aid: evaluate expressions exactly like the launcher (and raw through fend).
            calc::rates::refresh_blocking();
            let mut c = calc::Calculator::new(&config::load().calc.default_currency);
            for q in &args[2..] {
                let raw = fend_core::evaluate(q, &mut fend_core::Context::new()).map(|r| r.get_main_result().to_owned());
                println!("{q:<24} => {:?}   (raw fend: {raw:?})", c.evaluate(q).map(|r| (r.expression, r.result, r.kind)));
            }
            return;
        }
        "--uninstall-debug" => {
            // Developer aid: show which uninstaller each indexed app (optionally filtered) would get.
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let filter = args[2..].join(" ").to_lowercase();
            let exe = std::env::current_exe().unwrap_or_default();
            let out = std::process::Command::new(exe).args(["--index", "16"]).output().map(|o| o.stdout).unwrap_or_default();
            let text = String::from_utf8_lossy(&out);
            let json = text.lines().find_map(|l| l.strip_prefix("APPS ")).unwrap_or("[]");
            let list: Vec<apps::AppEntry> = serde_json::from_str(json).unwrap_or_default();
            for app in list.iter().filter(|a| a.name.to_lowercase().contains(&filter)) {
                println!("{:<40} {:?}", app.name, apps::uninstall::find(app));
            }
            return;
        }
        "--preview" => {
            // Developer aid: render the launcher for a query (no hooks, no focus) and save a BMP.
            logging::init("preview");
            let preview = app::Preview {
                query: args.get(2).cloned().unwrap_or_default(),
                out: args.get(3).map(Into::into).unwrap_or_else(|| "preview.bmp".into()),
            };
            if let Err(e) = app::run_preview(config::load(), preview) {
                println!("preview failed: {e}");
            }
            return;
        }
        "--wsearch" => {
            logging::init("wsearch");
            std::process::exit(files::wsearch::serve());
        }
        "--wsearch-debug" => {
            // Developer aid: query the Windows Search index directly and print ranked hits.
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let q = args[2..].join(" ");
            let t = std::time::Instant::now();
            match files::wsearch::Connection::open() {
                Ok(conn) => {
                    println!("connected in {:?}", t.elapsed());
                    for _ in 0..2 {
                        let t = std::time::Instant::now();
                        match conn.search(&q, 60) {
                            Ok(hits) => {
                                println!("{} hits in {:?}", hits.len(), t.elapsed());
                                for h in files::rank(&q, hits, 8) {
                                    println!("  {:<40} {:<8} {}", h.name, files::badge(&h), files::display_parent(&h.path));
                                }
                            }
                            Err(e) => println!("query failed: {e}"),
                        }
                    }
                }
                Err(e) => println!("connect failed: {e}"),
            }
            return;
        }
        "--via-explorer" => {
            // Developer aid: run a command outside any package context / elevation.
            let file = args.get(2).cloned().unwrap_or_default();
            let rest = args[3.min(args.len())..].join(" ");
            if let Err(e) = platform::shell::run_via_explorer(&file, &rest) {
                println!("failed: {e}");
            }
            return;
        }
        "--check-update" => {
            // Developer aid: ask GitHub for a newer release (downloads it only for the installed copy).
            logging::init("setup");
            if update::is_installed_copy() {
                match update::check_and_stage(true) {
                    Ok(update::Outcome::UpToDate(v)) => println!("up to date ({v})"),
                    Ok(update::Outcome::Staged(v)) => println!("staged v{v}"),
                    Err(e) => println!("failed: {e}"),
                }
            } else {
                println!("not the installed copy; current version {}", update::current_version());
            }
            return;
        }
        "--stage-update" => {
            // Developer aid: have the running installed copy update to a local build, through
            // the same handover and rollback as a downloaded release. An admin-mode install is
            // in Program Files, and takes the message only from elevated senders.
            let Some(exe) = args.get(2) else {
                println!("usage: smowauncher --stage-update <path to smowauncher.exe>");
                return;
            };
            if autostart::install_dir() == autostart::admin_dir() && !platform::shell::is_elevated() {
                println!("Smowauncher runs with admin rights: run this from an elevated (admin) terminal");
                return;
            }
            match update::stage_local(std::path::Path::new(exe)) {
                Ok(()) if instance::signal(input::update_staged_message()) => {
                    println!("staged; it installs when the launcher is idle (see smowauncher.log)")
                }
                Ok(()) => println!("staged, but Smowauncher isn't running to install it"),
                Err(e) => println!("failed: {e}"),
            }
            return;
        }
        "--update" => {
            logging::init("setup");
            if let Err(e) = autostart::update(config::load().general.run_as_admin) {
                message_box(&format!("Update failed:\n{e}"));
                std::process::exit(1);
            }
            return;
        }
        "--settings" => {
            // Opens the settings window of the running instance.
            if !instance::signal(input::settings_message()) {
                println!("Smowauncher isn't running.");
            }
            return;
        }
        "--quit" => {
            instance::signal(input::quit_message());
            return;
        }
        _ => {}
    }

    // `<mode> <pid>`: started by a previous copy of us.
    let previous_pid: Option<u32> = args.get(2).and_then(|p| p.parse().ok());
    if matches!(cmd, "--restart" | "--after-update")
        && let Some(pid) = previous_pid
    {
        // Crash restart, or an update by a version before 0.9: let it exit before taking over.
        update::wait_for_previous(pid);
    }
    if !instance::acquire() {
        // Already running: just open it. (`attach` never rotates the log the other one writes.)
        logging::attach("smowauncher");
        log::info!("second launch: asking the running instance to show itself");
        instance::signal(input::show_message());
        return;
    }
    logging::init("smowauncher");
    // Only a plain launch: a successor (`--updated` …) is awaited by the process that started it.
    if cmd.is_empty() && autostart::should_hand_off() && hand_off_to_task() {
        return;
    }
    let cfg = config::load();
    if matches!(cmd, "" | "--restart") && fix_install(&cfg) {
        return;
    }
    log::info!(
        "starting Smowauncher {} (elevated: {})",
        env!("CARGO_PKG_VERSION"),
        platform::shell::is_elevated()
    );
    match cmd {
        "--updated" | "--after-update" => {
            log::info!("updated to {}", update::current_version());
            if cmd == "--updated"
                && let Some(pid) = previous_pid
            {
                update::expect_ready_signal(pid);
            }
            if let Ok(exe) = std::env::current_exe() {
                // Gives existing installs the Start menu entry; keeps the version shown current.
                std::thread::spawn(move || autostart::register(&exe));
            }
        }
        "--restart" => log::info!("restarted by the previous instance"),
        _ => {}
    }
    update::remove_stale_download();
    if update::is_installed_copy() {
        // Left behind when the install moved to Program Files.
        std::thread::spawn(autostart::remove_user_copy);
    }
    install_crash_handlers();
    match app::run(cfg) {
        Ok(app::Exit::Quit) => {}
        Ok(app::Exit::Restart) => {
            instance::release();
            // It waits for us to exit (we may be running from a folder it's about to delete).
            if let Err(e) = spawn_self(&["--restart", &std::process::id().to_string()]) {
                log::error!("restart failed: {e}");
                message_box(&format!("Smowauncher could not restart:\n{e}"));
            }
        }
        Ok(app::Exit::Update) => {
            instance::release();
            update::hand_over();
        }
        Err(e) => {
            log::error!("fatal: {e}");
            message_box(&format!("Smowauncher could not start:\n{e}"));
        }
    }
}

/// Started without admin rights although the logon task could start us elevated: let it.
/// Returns true when this process should exit: the task took over (or something else did).
/// Returns false (keep running as we are) if the task doesn't come up.
fn hand_off_to_task() -> bool {
    log::info!("started without admin rights; handing over to the logon task");
    instance::release();
    match autostart::run_task() {
        Ok(()) if instance::wait_until_running(std::time::Duration::from_secs(5)) => return true,
        Ok(()) => log::warn!("the logon task didn't start Smowauncher; running without admin rights"),
        Err(e) => log::warn!("starting the logon task failed ({e}); running without admin rights"),
    }
    // Someone else may have become the instance meanwhile; then leave it to them.
    !instance::acquire()
}

/// An elevated installed copy whose install doesn't match `run_as_admin` (see
/// `autostart::Fix`) changes it and restarts. Returns true when the new copy took over.
fn fix_install(cfg: &config::Config) -> bool {
    let fix = autostart::needed_fix(cfg.general.run_as_admin);
    if fix == autostart::Fix::None {
        return false;
    }
    let (exe, admin) = match autostart::apply_fix(&fix) {
        Ok(r) => r,
        Err(e) => {
            log::error!("install: could not change the install ({fix:?}): {e}; running as is");
            return false;
        }
    };
    instance::release();
    // With admin rights, we start it (it gets ours). Without, the task does: it now starts
    // Smowauncher as a normal program.
    let started = if admin {
        std::process::Command::new(&exe).arg("--restart").arg(std::process::id().to_string()).spawn().map(drop).map_err(|e| e.to_string())
    } else {
        autostart::run_task()
    };
    match started {
        Ok(()) => true,
        Err(e) => {
            log::error!("install: could not start {}: {e}", exe.display());
            !instance::acquire()
        }
    }
}

fn spawn_self(args: &[&str]) -> std::io::Result<()> {
    std::process::Command::new(std::env::current_exe()?).args(args).spawn().map(drop)
}

/// A crash this soon after starting is probably a crash on startup: don't loop.
const CRASH_RESTART_AFTER: std::time::Duration = std::time::Duration::from_secs(30);

static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// Logs a crash and starts a fresh copy that takes over once this one is gone. Without it,
/// the keyboard hook dies with the process and the Win key opens Start until the next sign-in.
fn restart_after_crash(what: &str) {
    log::error!("{what}");
    let up = STARTED.get().map(|t| t.elapsed()).unwrap_or_default();
    if up < CRASH_RESTART_AFTER {
        log::error!("crashed {:.0} s after starting; not restarting", up.as_secs_f64());
    } else {
        match spawn_self(&["--restart", &std::process::id().to_string()]) {
            Ok(()) => log::info!("restarting after the crash"),
            Err(e) => log::error!("could not restart after the crash: {e}"),
        }
    }
    log::logger().flush();
}

fn install_crash_handlers() {
    use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
    let _ = STARTED.set(std::time::Instant::now());
    // Release builds abort on panic, so a panic on any thread ends the process.
    std::panic::set_hook(Box::new(|info| {
        let what = format!("panic: {info}\n{}", std::backtrace::Backtrace::force_capture());
        if cfg!(panic = "abort") {
            restart_after_crash(&what);
        } else {
            // Debug builds unwind: only that thread dies, the launcher keeps running.
            log::error!("{what}");
        }
    }));
    unsafe extern "system" fn on_crash(info: *const EXCEPTION_POINTERS) -> i32 {
        let code = unsafe { info.as_ref().and_then(|i| i.ExceptionRecord.as_ref()).map(|r| r.ExceptionCode.0).unwrap_or(0) };
        restart_after_crash(&format!("crash: unhandled exception {code:#010x}"));
        0 // EXCEPTION_CONTINUE_SEARCH: let Windows end the process as usual
    }
    unsafe {
        SetUnhandledExceptionFilter(Some(on_crash));
    }
}

#![windows_subsystem = "windows"]

mod app;
mod cli;
mod diag;
mod edit;
mod event;
mod intent;
mod modules;
mod platform;
mod render;
mod store;
mod worker;

fn run() -> i32 {
    let opts = cli::parse(std::env::args().skip(1));
    // Local wall-clock time, so a session can be matched with Windows' own records (the
    // Application log's hang and crash reports carry local times).
    let t = platform::time::now();
    log!(
        "pilox start pid={} demo={:?} offset_x={} local={:04}-{:02}-{:02} {:02}:{:02}:{:02} version={}",
        std::process::id(),
        opts.demo,
        opts.offset_x_dip,
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        env!("CARGO_PKG_VERSION")
    );

    // A scripted run never puts a dialog on screen or opens the owner's island.
    let scripted = opts.demo.is_some() || platform::instance::test();
    if platform::instance::test() {
        if let Some(w) = opts.film {
            platform::wgc::film(w);
        }
        if let Some(dpi) = opts.dpi {
            platform::monitor::draw_at(dpi);
        }
    }
    let failed = || {
        if !scripted {
            platform::start_failed_box();
        }
        1
    };
    let _instance = match platform::SingleInstance::acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            log!("another instance is running; exiting");
            // Started again by hand: whoever did it looks for the island.
            if opts.demo.is_none() {
                platform::window::ask_to_open();
            }
            return 0;
        }
        Err(e) => {
            log!("single-instance mutex failed: {:?}", e.code());
            return failed();
        }
    };
    if opts == cli::Options::default() && !platform::instance::test() {
        platform::guard::restart_after_crash();
        if std::env::args().any(|a| a == platform::guard::RESTARTED) {
            log!("started by Windows after a crash");
        }
    }
    platform::ensure_per_monitor_v2();
    platform::disable_ime_for_thread();
    let _ole = match platform::OleApartment::init() {
        Ok(o) => o,
        Err(e) => {
            log!("OleInitialize failed: {:?}", e.code());
            return failed();
        }
    };
    let app = match app::App::create(opts) {
        Ok(a) => a,
        Err(e) => {
            log!("startup failed: {:?} {}", e.code(), e.message());
            return failed();
        }
    };
    let code = app.run();
    log!("pilox exit code={code}");
    code
}

fn main() {
    // `--icon` is the shell-lookup child of the badge (platform/appicon.rs): no log, no
    // window, no instance guard.
    let args: Vec<String> = std::env::args().skip(1).collect();
    platform::instance::init(&args);
    // `--hook` and `--version` first: no window, no COM, no log (the hook must return fast).
    if let Some(code) = cli::fast_path(&args) {
        std::process::exit(code);
    }
    if let Some(code) = platform::appicon::helper_main(&args) {
        std::process::exit(code);
    }
    // The Store installs and removes its version of Pilox.
    if !platform::package::packaged() {
        if let Some(code) = platform::setup::main(&args) {
            std::process::exit(code);
        }
    }
    platform::package::move_in();
    let log_guard = diag::log::init();
    let watchdog = diag::watchdog::init();
    let code = run();
    drop(watchdog);
    drop(log_guard);
    std::process::exit(code);
}

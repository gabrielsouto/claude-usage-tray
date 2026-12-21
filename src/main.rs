#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod backoff;
mod config;
mod history;
mod i18n;
mod icon;
mod notify;
mod pace;
mod state;
mod usage;

#[cfg(windows)]
mod app;

#[cfg(windows)]
fn main() {
    // `--dashboard`: build the usage charts page, open it (unless
    // `--no-open` is also given) and exit.
    if std::env::args().any(|a| a == "--dashboard") {
        return open_dashboard_and_exit();
    }
    app::run();
}

fn open_dashboard_and_exit() {
    let lang = match config::Config::load().lang() {
        i18n::Lang::Pt => "pt",
        i18n::Lang::En => "en",
    };
    match history::write_dashboard(lang) {
        Ok(path) => {
            println!("{}", path.display());
            if !std::env::args().any(|a| a == "--no-open") {
                let _ = open::that(path);
            }
        }
        Err(e) => eprintln!("{e}"),
    }
}

/// Console fallback for non-Windows platforms (useful for development):
/// prints one usage snapshot and exits.
#[cfg(not(windows))]
fn main() {
    if std::env::args().any(|a| a == "--dashboard") {
        return open_dashboard_and_exit();
    }
    let cfg = config::Config::load();
    let mut st = state::AppState::new(cfg.clone());
    let out = st.apply(usage::Fetcher::new(cfg).fetch());
    println!("{}", out.tooltip);
}

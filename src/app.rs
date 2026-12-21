use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

use crate::config::Config;
use crate::i18n::tr;
use crate::state::AppState;
use crate::i18n::Lang;
use crate::{history, icon, notify, usage};

enum UserEvent {
    Menu(MenuEvent),
    Usage(Result<usage::Snapshot, usage::FetchError>),
}

pub fn run() {
    let cfg = Config::load();
    let lang = cfg.lang();

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();

    // Forward menu events into the event loop so it wakes up.
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |e| {
        let _ = proxy.send_event(UserEvent::Menu(e));
    }));

    let menu = Menu::new();
    let mi_refresh = MenuItem::new(tr(lang, "refresh"), true, None);
    let mi_dash = MenuItem::new(tr(lang, "open_dashboard"), true, None);
    let mi_page = MenuItem::new(tr(lang, "open_usage"), true, None);
    let mi_cfg = MenuItem::new(tr(lang, "open_config"), true, None);
    let mi_quit = MenuItem::new(tr(lang, "quit"), true, None);
    menu.append_items(&[
        &mi_refresh,
        &mi_dash,
        &mi_page,
        &mi_cfg,
        &PredefinedMenuItem::separator(),
        &mi_quit,
    ])
    .expect("failed to build tray menu");

    // Background polling thread; sending on `wake_tx` forces an immediate
    // refresh, dropping it ends the thread at the next tick.
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    {
        let mut fetcher = usage::Fetcher::new(cfg.clone());
        let proxy = event_loop.create_proxy();
        std::thread::spawn(move || loop {
            let res = fetcher.fetch();
            let wait = fetcher.next_wait(&res);
            if proxy.send_event(UserEvent::Usage(res)).is_err() {
                break; // event loop is gone
            }
            // Refresh clicks made during the fetch were served by it; without
            // this, each one would trigger another request right away.
            while wake_rx.try_recv().is_ok() {}
            let _ = wake_rx.recv_timeout(wait);
        });
    }

    let dash_busy = Arc::new(AtomicBool::new(false));
    let mut tray: Option<TrayIcon> = None;
    let mut app = AppState::new(cfg.clone());

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            // Create the tray icon once the event loop is actually running
            // (see https://github.com/tauri-apps/tray-icon/issues/90).
            Event::NewEvents(StartCause::Init) => {
                tray = Some(
                    TrayIconBuilder::new()
                        .with_menu(Box::new(menu.clone()))
                        .with_tooltip(tr(lang, "loading"))
                        .with_icon(icon::make(None, None, &cfg))
                        .build()
                        .expect("failed to create tray icon"),
                );
            }
            Event::UserEvent(UserEvent::Menu(e)) => {
                if e.id == mi_quit.id() {
                    tray.take();
                    *control_flow = ControlFlow::Exit;
                } else if e.id == mi_refresh.id() {
                    let _ = wake_tx.send(());
                } else if e.id == mi_dash.id() {
                    open_dashboard(lang, &dash_busy);
                } else if e.id == mi_page.id() {
                    let _ = open::that("https://claude.ai/new#settings/usage");
                } else if e.id == mi_cfg.id() {
                    let _ = open::that(Config::path());
                }
            }
            Event::UserEvent(UserEvent::Usage(res)) => {
                let out = app.apply(res);
                if let Some(t) = &tray {
                    let _ = t.set_tooltip(Some(&out.tooltip));
                    let _ = t.set_icon(Some(icon::make(out.utilization, out.pace, &cfg)));
                }
                for (title, body) in out.notifications {
                    notify::toast(&title, &body);
                }
            }
            _ => {}
        }
    });
}

/// Builds the usage dashboard off the UI thread (the first scan of the
/// transcripts can take a few seconds) and opens it in the browser.
fn open_dashboard(lang: Lang, busy: &Arc<AtomicBool>) {
    if busy.swap(true, Ordering::SeqCst) {
        return; // already building
    }
    let busy = Arc::clone(busy);
    std::thread::spawn(move || {
        let code = if lang == Lang::Pt { "pt" } else { "en" };
        match history::write_dashboard(code) {
            Ok(path) => {
                let _ = open::that(path);
            }
            Err(e) => notify::toast(tr(lang, "dashboard_error"), &e.to_string()),
        }
        busy.store(false, Ordering::SeqCst);
    });
}

//! Tray icon, background mode and exit.
//!
//! The scheduler is a Rust thread, so jobs keep firing as long as the process lives. With
//! "Run in background" on, closing the window only hides it. Exit (tray menu, or closing the
//! window with background mode off) warns when runs are active, cancels them, then exits.

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter as _, Manager, Window, WindowEvent, Wry};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::AppState;

const TRAY_ID: &str = "main";
const MENU_OPEN: &str = "open";
const MENU_PAUSE: &str = "pause";
const MENU_EXIT: &str = "exit";
/// Longest wait for cancelled runs to record themselves before the process exits.
const EXIT_GRACE: Duration = Duration::from_secs(15);

struct TrayItems {
    pause: CheckMenuItem<Wry>,
}

pub fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Builds the tray. Call after `AppState` is managed.
pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, MENU_OPEN, "Open Syncdeck", true, None::<&str>)?;
    let pause = CheckMenuItem::with_id(app, MENU_PAUSE, "Pause schedules", true, false, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let exit = MenuItem::with_id(app, MENU_EXIT, "Exit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &pause, &sep, &exit])?;

    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("Syncdeck")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, ev| match ev.id().as_ref() {
            MENU_OPEN => show_main(app),
            MENU_PAUSE => {
                let paused = app.state::<AppState>().paused.load(Ordering::Relaxed);
                set_paused(app, !paused);
            }
            MENU_EXIT => request_exit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, ev| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    app.manage(TrayItems { pause });
    Ok(())
}

/// One place for pause state: scheduler flag, tray check mark and tooltip, and the UI event.
pub fn set_paused(app: &AppHandle, paused: bool) {
    app.state::<AppState>().paused.store(paused, Ordering::Relaxed);
    if let Some(items) = app.try_state::<TrayItems>() {
        let _ = items.pause.set_checked(paused);
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(if paused { "Syncdeck (schedules paused)" } else { "Syncdeck" }));
    }
    log::info!("schedules {}", if paused { "paused" } else { "resumed" });
    let _ = app.emit("schedules-paused", paused);
}

/// Window close: hide to the tray in background mode, otherwise exit the app.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else { return };
    if window.label() != "main" {
        return;
    }
    api.prevent_close();
    let app = window.app_handle();
    if app.state::<AppState>().store.settings().run_in_background {
        let _ = window.hide();
    } else {
        request_exit(app);
    }
}

/// Exits now when idle; with active runs, asks first, then cancels them and exits.
pub fn request_exit(app: &AppHandle) {
    let active = app.state::<AppState>().runs.active_count();
    if active == 0 {
        app.exit(0);
        return;
    }
    show_main(app);
    let what = if active == 1 { "A sync is running".to_string() } else { format!("{active} syncs are running") };
    let mut dialog = app
        .dialog()
        .message(format!("{what}. Exiting cancels it and stops scheduled jobs until Syncdeck is started again."))
        .title("Exit Syncdeck?")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom("Cancel sync and exit".into(), "Keep running".into()));
    if let Some(w) = app.get_webview_window("main") {
        dialog = dialog.parent(&w);
    }
    let app = app.clone();
    dialog.show(move |confirmed| {
        if confirmed {
            std::thread::spawn(move || cancel_and_exit(app));
        }
    });
}

fn cancel_and_exit(app: AppHandle) {
    let runs = app.state::<AppState>().runs.clone();
    runs.cancel_all();
    let start = Instant::now();
    while runs.active_count() > 0 && start.elapsed() < EXIT_GRACE {
        std::thread::sleep(Duration::from_millis(200));
    }
    if runs.active_count() > 0 {
        log::warn!("exit: runs still active after {EXIT_GRACE:?}; they are marked failed on next start");
    }
    app.exit(0);
}

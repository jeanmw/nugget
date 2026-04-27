pub mod audio;
pub mod audit;
pub mod coach;
pub mod commands;
pub mod meeting_detector;
pub mod share;
pub mod store;
pub mod transcribe;

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::Manager;

pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,discovery_lib=debug".into()),
        )
        .init();

    tauri::Builder::default()
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .setup(|app| {
            let handle = app.handle();

            // ── SQLite store ─────────────────────────────────────────
            let data_dir = handle.path().app_data_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let db_store = store::Store::new(data_dir.join("discovery.db"))?;
            db_store.init_schema()?;
            app.manage(Arc::new(db_store));

            // ── Tray ─────────────────────────────────────────────────
            let start = MenuItem::with_id(handle, "start", "Start session", true, None::<&str>)?;
            let stop = MenuItem::with_id(handle, "stop", "Stop session", true, None::<&str>)?;
            let open = MenuItem::with_id(handle, "open", "Open Discovery", true, None::<&str>)?;
            let quit = MenuItem::with_id(handle, "quit", "Quit", true, None::<&str>)?;

            let menu = Menu::with_items(handle, &[&start, &stop, &open, &quit])?;

            let _tray = TrayIconBuilder::with_id("main")
                .menu(&menu)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "start" => {
                        tracing::info!("tray: start session");
                    }
                    "stop" => {
                        tracing::info!("tray: stop session");
                    }
                    "open" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => {
                        app.exit(0);
                    }
                    _ => {}
                })
                .build(app)?;

            // ── Notifications + meeting detector ─────────────────────
            // Watches for Zoom / Teams and emits `meeting:detected` so
            // the frontend can surface the "want to record this call?"
            // prompt. Gated on settings.meeting_detection.enabled.
            let settings = store::settings::load_or_default(data_dir.clone())
                .unwrap_or_default();
            // Request notification permission up front if EITHER the
            // meeting detector or coach notifications can fire — the
            // plugin's `show()` is a silent no-op without permission.
            if settings.meeting_detection.enabled || settings.coach.coach_notifications {
                meeting_detector::ensure_notification_permission(&handle);
            }
            if settings.meeting_detection.enabled {
                let app_handle = handle.clone();
                // Screen Recording (macOS) — required to read window
                // titles of other apps' windows (Chrome, Arc, etc.)
                // since macOS 15. Without it, Google Meet detection
                // silently no-ops because kCGWindowName comes back empty.
                meeting_detector::ensure_os_prerequisites();
                // Long-running detector: cold-start scan runs inline at
                // loop entry, then polls for joins after launch.
                let app_for_loop = Arc::new(app_handle);
                tauri::async_runtime::spawn(async move {
                    meeting_detector::run_meeting_detector(app_for_loop).await;
                });
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::start_session,
            commands::stop_session,
            commands::get_session,
            commands::list_sessions,
            commands::update_session_title,
            commands::dismiss_guidance_card,
            commands::ask_session,
            commands::delete_session,
            commands::export_session,
            commands::copy_session_export,
            commands::share_session,
            commands::get_audit,
            commands::get_settings,
            commands::update_settings,
            commands::save_api_key,
            commands::get_api_key_status,
            commands::start_file_session,
            commands::stop_file_session,
            commands::start_live_session,
            commands::stop_live_session,
            commands::suggest_call_plan,
            commands::draft_followup_email,
            commands::create_planned_session,
            commands::update_planned_session,
            commands::delete_planned_session,
            commands::list_planned_sessions,
            commands::start_recording_from_plan,
            commands::attach_file_to_session,
            commands::attach_url_to_session,
            commands::remove_attachment,
            commands::list_attachments,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

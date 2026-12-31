pub mod audio;
pub mod audit;
pub mod backend;
pub mod calendar;
pub mod coach;
pub mod commands;
pub mod logging;
pub mod meeting_detector;
#[cfg(target_os = "macos")]
pub mod pill_panel;
pub mod practice;
pub mod share;
pub mod store;
pub mod telemetry;
pub mod transcribe;

use std::sync::Arc;

use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::Manager;
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};

/// Compute the platform-specific log directory before Tauri initializes,
/// matching the path Tauri would return from `app_data_dir()`.
fn app_log_dir() -> std::path::PathBuf {
    const APP_ID: &str = "com.nugget.app";
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    #[cfg(target_os = "macos")]
    let base = std::env::var_os("HOME")
        .map(|h| {
            std::path::PathBuf::from(h)
                .join("Library")
                .join("Application Support")
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("HOME")
        .map(|h| std::path::PathBuf::from(h).join(".local").join("share"))
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    base.join(APP_ID).join("logs")
}

pub fn run() {
    let log_dir = app_log_dir();
    std::fs::create_dir_all(&log_dir).ok();

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,nugget_lib=debug".into());

    // Local-date daily files (see `logging`): tracing-appender's UTC-date
    // naming put every evening session in "tomorrow's" file.
    let file_writer = logging::LocalDailyFiles::new(log_dir);

    // Keep the WorkerGuard alive for the lifetime of run() so the file
    // writer thread is not torn down while the app is running.
    let (non_blocking, _file_guard) = tracing_appender::non_blocking(file_writer);
    tracing_subscriber::registry()
        .with(tracing_subscriber::fmt::layer())
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(non_blocking)
                .with_ansi(false),
        )
        .with(env_filter)
        .init();

    // Register the AppUserModelID with Windows BEFORE Tauri starts the
    // webview. tauri-winrt-notification (used by tauri-plugin-notification)
    // falls back to spawning a hidden PowerShell process to deliver toasts
    // when the calling process has no AUMID — and that PowerShell window
    // briefly flashes on screen on each notification. Setting the AUMID
    // explicitly tells Windows "this is com.nugget.app" so the WinRT path
    // is used directly with no shell-out.
    #[cfg(target_os = "windows")]
    {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
        let aumid = HSTRING::from("com.nugget.app");
        // SAFETY: SetCurrentProcessExplicitAppUserModelID is safe to call
        // before any other Shell API or window creation, which is what we're
        // doing here (before tauri::Builder runs). It must be called only
        // once per process; calling it later would error or be ignored.
        unsafe {
            if let Err(e) = SetCurrentProcessExplicitAppUserModelID(&aumid) {
                tracing::warn!("SetCurrentProcessExplicitAppUserModelID failed: {e}");
            }
        }
    }

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_store::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        // Launch-at-login. A login launch is tagged with `--minimized`
        // so setup() can boot straight to the tray with no window (the
        // pollers still run; reminders survive a reboot). macOS uses a
        // LaunchAgent, Windows a per-user registry Run key — neither
        // needs elevated permission. Driven entirely from Rust
        // (`set_launch_at_login` command + setup reconciliation), so no
        // JS-facing capability is required.
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec!["--minimized"]),
        ));

    // tauri-nspanel only compiles on macOS; it holds the panel-handle state
    // that `pill_panel::convert_pill_to_panel` registers into during setup.
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_nspanel::init());

    builder
        // Hide-to-tray instead of destroy-on-close. Default Tauri
        // behavior tears down the webview when the user clicks the
        // red X, which leaves the app alive (the tray keeps it
        // running) but with no "main" window to re-show — clicking
        // the dock/tray icon afterward feels like the app is dead.
        // Intercepting CloseRequested + calling hide() preserves the
        // window (and its React state) so reopen is instant via
        // either the tray menu or the Reopen handler in .run() below.
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // The main window hides-to-tray instead of closing; the
                // compact coaching overlay ("pill") is non-dismissible —
                // we only ever hide() it programmatically across the call
                // lifecycle, never let the user close it mid-call.
                if window.label() == "main" || window.label() == "pill" {
                    let _ = window.hide();
                    api.prevent_close();
                }
            }
        })
        // Updates: in-place via tauri-plugin-updater (registered above).
        // The webview's UpdateBanner drives check() → background
        // download() → install() + relaunch(), gated so a relaunch
        // never interrupts a live recording. The manifest is a STATIC
        // latest.json when plugins.updater.endpoints is set (empty by default)
        // that CI composes itself from the .sig files — NOT the dynamic
        // {{target}}/{{arch}} endpoint that R2 couldn't serve and not
        // tauri-action's flaky auto-emitted manifest (the two reasons
        // the first attempt silently failed; see docs/DISTRIBUTION.md).
        // Update bundles carry a minisign signature verified against the
        // pubkey in tauri.conf.json, on top of the OS-level signature
        // (Apple Developer ID / Azure Trusted Signing). The backend
        // min_version floor (MinVersionGate) stays as the force/kill
        // switch; the browser-redirect path remains as a fallback when
        // the manifest can't be fetched.
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let handle = app.handle();

            // ── Pill overlay window flags ────────────────────────────
            // Applied once before the overlay's first show(): the Space
            // bits (canJoinAllSpaces / fullScreenAuxiliary) are more
            // reliable when set while the window is still hidden, and the
            // lifecycle commands re-assert them on every show anyway.
            // The NSPanel conversion must come first so the level +
            // collection behavior land on the converted instance (the
            // swizzle keeps the instance, but set_floating_panel resets
            // the level, which assert_overlay_topmost then re-pins).
            if let Some(pill) = app.get_webview_window("pill") {
                #[cfg(target_os = "macos")]
                pill_panel::convert_pill_to_panel(&pill);
                commands::assert_overlay_topmost(&pill);
            }

            // ── Startup visibility ───────────────────────────────────
            // The main window is created hidden (tauri.conf.json
            // `visible: false`). A normal launch shows it here; a
            // login relaunch (tagged `--minimized` by
            // tauri-plugin-autostart) leaves it hidden so we boot
            // straight to the tray — the calendar / meeting-detector
            // pollers still run, so pre-meeting reminders survive a
            // reboot, but we never steal focus or auto-start a
            // recording. The tray "Open Nugget" item and the dock/
            // Reopen handlers surface the window on demand.
            let launched_minimized = std::env::args().any(|a| a == "--minimized");
            if !launched_minimized {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }

            // ── SQLite store ─────────────────────────────────────────
            let data_dir = handle.path().app_data_dir()?;
            // One-time migration from the pre-rebrand com.discovery.app
            // appdata dir + keychain entry. No-op once it has run.
            if let Err(e) = store::migrate_legacy::run(&data_dir) {
                tracing::warn!(error = %e, "legacy appdata migration failed");
            }
            std::fs::create_dir_all(&data_dir)?;
            let db_store = store::Store::new(data_dir.join("nugget.db"))?;
            db_store.init_schema()?;
            app.manage(Arc::new(db_store));

            // ── Tray ─────────────────────────────────────────────────
            let start = MenuItem::with_id(handle, "start", "Start session", true, None::<&str>)?;
            let stop = MenuItem::with_id(handle, "stop", "Stop session", true, None::<&str>)?;
            let open = MenuItem::with_id(handle, "open", "Open Nugget", true, None::<&str>)?;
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
            let mut settings =
                store::settings::load_or_default(data_dir.clone()).unwrap_or_default();

            // ── Launch-at-login reconciliation ───────────────────────
            // settings.ui.start_at_login is the source of truth; make
            // the OS login-item registration match it on every launch
            // so a reinstall or update that dropped the registration
            // self-heals. Best-effort — a failure here must never block
            // startup.
            {
                use tauri_plugin_autostart::ManagerExt;
                let mgr = app.autolaunch();
                let want = settings.ui.start_at_login;
                match mgr.is_enabled() {
                    Ok(is_on) if is_on != want => {
                        let res = if want { mgr.enable() } else { mgr.disable() };
                        if let Err(e) = res {
                            tracing::warn!(error = %e, "failed to reconcile launch-at-login");
                        }
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!(error = %e, "failed to read launch-at-login state"),
                }
            }

            // ── Install identity reconciliation ──────────────────────
            // The activation install_id lives in the OS keychain and
            // survives reinstall; the backend binds the auth token AND
            // every owned row (custom modes) to it. A fresh install
            // regenerates settings.privacy.install_id to a new random
            // UUID, so on reinstall the two diverge — which silently
            // orphans backend-owned rows under the dead id (share/edit
            // then 404). Pin settings back to the keychain identity
            // whenever a token exists so there is one canonical install
            // id everywhere (request header, telemetry, About panel,
            // backend ownership). Holds across the invite-code → paid
            // transition: both issue a keychain-held activation token.
            if let Ok(Some(stored)) = store::auth_token::read() {
                if !stored.install_id.is_empty()
                    && settings.privacy.install_id.as_deref() != Some(stored.install_id.as_str())
                {
                    tracing::info!("reconciling settings install_id to keychain identity");
                    settings.privacy.install_id = Some(stored.install_id.clone());
                    if let Err(e) = store::settings::save(&data_dir, &settings) {
                        tracing::warn!(error = %e, "failed to persist reconciled install_id");
                    }
                }
            }

            // ── Telemetry ────────────────────────────────────────────
            // Spawned eagerly so app_launched lands even if the user
            // closes the window before opening it. Honours the
            // share_anonymized_metrics toggle; metrics_opt_out always
            // bypasses that flag so the backend learns about flips.
            let install_id = settings.privacy.install_id.clone().unwrap_or_default();
            let telemetry = telemetry::TelemetryClient::new(
                install_id.clone(),
                settings.privacy.share_anonymized_metrics,
            );
            telemetry.emit(telemetry::Event::AppLaunched(
                telemetry::events::AppLaunchedAttrs {
                    first_launch: false,
                },
            ));
            app.manage(telemetry);

            // ── Backend models cache ─────────────────────────────────
            // Holds the latest /v1/models/config snapshot; refreshed at
            // session start so admin edits take effect on the next call.
            app.manage(backend::SurfaceModelsCache::new());

            // ── Min-version kill-switch ──────────────────────────────
            // Polls /v1/version/min on launch (and on demand after a
            // 426 from the proxy) so the desktop knows whether to pop
            // the Update modal. Fail-open if the backend is
            // unreachable: a flaky network shouldn't lock the user out.
            let min_version = backend::MinVersionGate::new();
            app.manage(Arc::clone(&min_version));
            tauri::async_runtime::spawn(async move {
                min_version.refresh().await;
            });

            // Deepgram is backend-managed: each session mints a short-lived
            // grant token at connect time (see run_live_recording), so there's
            // no key to fetch or cache at launch. Older builds cached the key
            // in api_keys.json (plaintext) — proactively delete that stale
            // entry from existing installs.
            let cleanup_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                use tauri_plugin_store::StoreExt;
                if let Ok(store) = cleanup_handle.store("api_keys.json") {
                    if store.delete("api_key_deepgram") {
                        let _ = store.save();
                    }
                }
            });

            // Notification permission is requested during the onboarding
            // Permissions slide (see `request_onboarding_permissions` in
            // commands.rs), not at app launch. Firing the OS prompt before
            // the user has seen TOS / activation gives them an unlabeled
            // permission dialog with zero in-app context, and on macOS the
            // user often dismisses it without realizing what app is asking
            // — leaving the app in a misleading "Granted" state without
            // ever appearing in System Settings → Notifications (the OS
            // only adds an app to that pane after a notification is
            // actually delivered). Keep the ask gated behind onboarding so
            // it's framed with the rest of the permission grants.
            // Shared "user already responded to this meeting" set,
            // written by the acknowledge_meeting command and read by the
            // detector so one "Not now" suppresses re-nags for the call.
            app.manage(meeting_detector::MeetingAckState::default());

            if settings.meeting_detection.enabled {
                let app_handle = handle.clone();
                // Screen Recording (macOS) — required to read window
                // titles of other apps' windows (Chrome, Arc, etc.)
                // since macOS 15. Without it, Google Meet detection
                // silently no-ops because kCGWindowName comes back empty.
                meeting_detector::ensure_os_prerequisites();
                // Authorize the modern notification center (macOS) so the
                // first detected meeting actually surfaces a banner even
                // if the user reaches a call before opening onboarding.
                meeting_detector::request_notification_authorization(&app_handle);
                // Long-running detector: cold-start scan runs inline at
                // loop entry, then polls for joins after launch.
                let app_for_loop = Arc::new(app_handle);
                tauri::async_runtime::spawn(async move {
                    meeting_detector::run_meeting_detector(app_for_loop).await;
                });
            }

            // Google Calendar reminder poller. Always spawned — it gates
            // internally on the settings flag, so connecting the calendar
            // mid-session arms it within one poll interval (no restart).
            let calendar_handle = Arc::new(handle.clone());
            tauri::async_runtime::spawn(async move {
                calendar::run_calendar_poller(calendar_handle).await;
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::start_session,
            commands::stop_session,
            commands::get_session,
            commands::list_sessions,
            commands::update_session_title,
            commands::switch_session_mode,
            commands::clear_session_auto_coach,
            commands::dismiss_guidance_card,
            commands::dismiss_nudge,
            commands::mark_nudge_expanded,
            commands::set_wanted_live,
            commands::ask_session,
            commands::delete_session,
            commands::export_session,
            commands::copy_session_export,
            commands::share_session,
            commands::get_audit,
            commands::regenerate_audit,
            commands::replay_session_nudges,
            commands::get_trends_report,
            commands::get_update_status,
            commands::get_settings,
            commands::update_settings,
            commands::get_activation_status,
            commands::activate_with_code,
            commands::clear_activation,
            commands::google_calendar_start,
            commands::get_google_calendar_status,
            commands::disconnect_google_calendar,
            commands::record_calendar_prompt_dismissed,
            commands::get_upcoming_calendar_events,
            commands::record_upcoming_call_started,
            commands::record_practice_create_mode_clicked,
            commands::save_event_prep,
            commands::get_event_preps,
            commands::get_company_call_history,
            commands::record_onboarding_founder_context,
            commands::record_founder_website_context_toggled,
            commands::mark_onboarding_complete,
            commands::record_report_surface_opened,
            commands::record_update_accepted,
            commands::record_update_downloaded,
            commands::record_update_installed,
            commands::record_update_failed,
            commands::has_active_session,
            commands::active_session_id,
            commands::get_active_session,
            commands::request_onboarding_permissions,
            commands::start_file_session,
            commands::stop_file_session,
            commands::start_live_session,
            commands::stop_live_session,
            commands::resume_live_session,
            commands::list_orphan_sessions,
            commands::close_orphan_session,
            commands::start_practice_session,
            commands::stop_practice_session,
            commands::get_practice_default_arm,
            commands::list_practice_archetypes,
            commands::list_practice_personas,
            commands::compile_practice_persona,
            commands::save_practice_persona,
            commands::update_practice_persona,
            commands::delete_practice_persona,
            commands::list_deleted_practice_personas,
            commands::restore_practice_persona,
            commands::toggle_mic_mute,
            commands::get_mic_mute_state,
            commands::set_session_paused,
            commands::screen_recording_permitted,
            commands::open_screen_recording_settings,
            commands::open_microphone_settings,
            commands::open_notification_settings,
            commands::acknowledge_meeting,
            commands::get_permission_status,
            commands::suggest_call_plan,
            commands::draft_followup_email,
            commands::save_email_draft,
            commands::get_email_draft,
            commands::create_planned_session,
            commands::update_planned_session,
            commands::delete_planned_session,
            commands::list_planned_sessions,
            commands::start_recording_from_plan,
            commands::attach_file_to_session,
            commands::attach_url_to_session,
            commands::remove_attachment,
            commands::list_attachments,
            commands::update_session_agenda,
            commands::compile_custom_mode_preview,
            commands::list_custom_modes,
            commands::get_custom_mode,
            commands::save_custom_mode,
            commands::update_custom_mode,
            commands::delete_custom_mode,
            commands::ingest_url,
            commands::fetch_founder_website_context,
            commands::share_custom_mode,
            commands::revoke_custom_mode_share,
            commands::preview_shared_mode,
            commands::subscribe_to_shared_mode,
            commands::detach_custom_mode,
            commands::open_coaching_overlay,
            commands::close_coaching_overlay,
            commands::expand_to_full,
            commands::resize_overlay,
            commands::collapse_to_overlay,
            commands::set_coaching_overlay_visible,
            commands::set_launch_at_login,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            // macOS-only: dock-icon clicks after the user has X'd
            // the window. AppKit fires NSApplicationDelegate's
            // applicationShouldHandleReopen, which Tauri surfaces
            // as RunEvent::Reopen. Without this handler, clicking
            // the dock icon while the (hidden) window exists is a
            // silent no-op.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                // Dock-icon click: bring the main window back. Always
                // unminimize/show — during a compact-mode call the main
                // window is minimized while the overlay floats, so the
                // has_visible_windows guard would otherwise skip it.
                if let Some(w) = app_handle.get_webview_window("main") {
                    let _ = w.unminimize();
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            #[cfg(not(target_os = "macos"))]
            {
                let _ = app_handle;
                let _ = event;
            }
        });
}

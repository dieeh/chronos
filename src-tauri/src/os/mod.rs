//! Windows OS integration: Tray icon, Mica/Acrylic vibrancy, Close-to-tray, Autostart, and Reminder Worker.

use std::sync::Arc;

use chrono::Utc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Emitter, Manager};
use tauri_plugin_autostart::ManagerExt as AutostartManagerExt;
use tauri_plugin_notification::NotificationExt;

use crate::db::recurrence::{format_utc_rfc3339, parse_utc_datetime};
use crate::db::CalendarRepository;
use crate::models::{AppError, AppResult, EventStatus, EVENT_TRAY_QUICK_ADD};

fn os_err<E: std::fmt::Display>(err: E) -> AppError {
    AppError::Os(err.to_string())
}

pub fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Restricts filesystem ACLs on the Chronos data directory in `%APPDATA%` on Windows by
/// converting inherited permissions into explicit entries and stripping broad built-in groups
/// (`Everyone`, `BUILTIN\Users`, `Authenticated Users`) while keeping the owner, SYSTEM,
/// and Administrators intact.
pub fn restrict_data_dir_permissions(dir: &std::path::Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let canonical = match std::fs::canonicalize(dir) {
            Ok(path) => path,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Could not canonicalize Chronos data directory for ACL hardening"
                );
                return;
            }
        };

        let icacls_path = std::env::var_os("SystemRoot")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from(r"C:\Windows"))
            .join("System32")
            .join("icacls.exe");

        if !icacls_path.is_file() {
            tracing::warn!("icacls.exe not found; skipping ACL hardening");
            return;
        }

        let dir_arg = canonical.to_string_lossy().to_string();
        let dir_arg = dir_arg.strip_prefix(r"\\?\").unwrap_or(&dir_arg);

        match std::process::Command::new(&icacls_path)
            .creation_flags(CREATE_NO_WINDOW)
            .args([
                dir_arg,
                "/inheritance:d",
                "/remove:g",
                "*S-1-1-0",
                "*S-1-5-32-545",
                "*S-1-5-11",
                "/T",
                "/C",
                "/Q",
            ])
            .output()
        {
            Ok(output) if output.status.success() => {}
            Ok(output) => {
                let code = output.status.code().unwrap_or(-1);
                tracing::warn!(
                    exit_code = code,
                    "icacls returned non-zero status while hardening data directory ACLs"
                );
            }
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    "Failed to invoke icacls for data directory ACL hardening"
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = dir;
    }
}

/// Applies native Windows Mica effect with Acrylic fallback; logs warnings on failure without panicking.
pub fn apply_window_effects(window: &tauri::WebviewWindow) {
    #[cfg(windows)]
    {
        if let Err(mica_err) = window_vibrancy::apply_mica(window, None) {
            tracing::warn!(
                error = %mica_err,
                "Failed to apply Windows Mica vibrancy; falling back to Acrylic"
            );
            if let Err(acrylic_err) =
                window_vibrancy::apply_acrylic(window, Some((18, 18, 18, 125)))
            {
                tracing::warn!(
                    error = %acrylic_err,
                    "Failed to apply Windows Acrylic vibrancy fallback"
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

/// Intercepts window close requests so closing hides the window to the system tray instead of exiting.
pub fn setup_close_to_tray(window: &tauri::WebviewWindow) {
    let win = window.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            let _ = win.hide();
        }
    });
}

/// Creates and registers the Chronos system tray icon and context menu.
pub fn setup_system_tray<F>(app: &tauri::AppHandle, on_sync_now: F) -> AppResult<()>
where
    F: Fn() + Send + Sync + 'static,
{
    let open_item =
        MenuItem::with_id(app, "tray_open", "Abrir Chronos", true, None::<&str>).map_err(os_err)?;
    let quick_add_item = MenuItem::with_id(
        app,
        "tray_quick_add",
        "Nuevo evento rápido",
        true,
        None::<&str>,
    )
    .map_err(os_err)?;
    let sync_now_item = MenuItem::with_id(
        app,
        "tray_sync_now",
        "Sincronizar ahora",
        true,
        None::<&str>,
    )
    .map_err(os_err)?;
    let separator = PredefinedMenuItem::separator(app).map_err(os_err)?;
    let quit_item =
        MenuItem::with_id(app, "tray_quit", "Salir", true, None::<&str>).map_err(os_err)?;

    let menu = Menu::with_items(
        app,
        &[
            &open_item,
            &quick_add_item,
            &sync_now_item,
            &separator,
            &quit_item,
        ],
    )
    .map_err(os_err)?;

    let mut builder = TrayIconBuilder::with_id("chronos-tray")
        .tooltip("Chronos")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(move |app_handle, event| match event.id().as_ref() {
            "tray_open" => {
                show_main_window(app_handle);
            }
            "tray_quick_add" => {
                show_main_window(app_handle);
                let _ = app_handle.emit(EVENT_TRAY_QUICK_ADD, ());
            }
            "tray_sync_now" => {
                on_sync_now();
            }
            "tray_quit" => {
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    let tray = builder.build(app).map_err(os_err)?;
    app.manage(tray);
    Ok(())
}

/// Enables or disables launch-at-login autostart using `tauri-plugin-autostart`.
///
/// In debug builds (`debug_assertions`), enabling OS autostart is skipped so the
/// console-subsystem development binary (`target/debug/...`) is never registered
/// in Windows Startup (`HKCU\...\Run`). Disabling still runs so stale entries can
/// be cleared cleanly.
pub fn set_autostart(app: &tauri::AppHandle, enabled: bool) -> AppResult<()> {
    let autolaunch = app.autolaunch();
    if enabled {
        if cfg!(debug_assertions) {
            tracing::info!(
                "Skipping OS autostart registration in debug build to avoid registering console binary"
            );
            return Ok(());
        }
        autolaunch.enable().map_err(os_err)
    } else {
        autolaunch.disable().map_err(os_err)
    }
}

/// Reconciles the OS autostart registration on startup in release builds so the
/// Windows Startup entry always matches `app_settings.autostart_enabled` and points
/// to the currently installed GUI release binary (replacing any stale debug path).
pub fn sync_autostart_on_startup(app: &tauri::AppHandle, enabled: bool) {
    if cfg!(debug_assertions) {
        return;
    }
    if enabled {
        if let Err(err) = set_autostart(app, true) {
            tracing::warn!(
                error = %err,
                "Failed to refresh OS autostart entry on startup"
            );
        }
    } else if app.autolaunch().is_enabled().unwrap_or(false) {
        if let Err(err) = set_autostart(app, false) {
            tracing::warn!(
                error = %err,
                "Failed to remove stale OS autostart entry on startup"
            );
        }
    }
}

/// Spawns a background Tokio task polling upcoming events every 30s and firing native OS notifications.
pub fn spawn_reminder_worker(app: tauri::AppHandle, repo: Arc<CalendarRepository>) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            interval.tick().await;
            process_due_reminders(&app, &repo);
        }
    });
}

fn process_due_reminders(app: &tauri::AppHandle, repo: &CalendarRepository) {
    let now = Utc::now();
    let grace_cutoff = now - chrono::Duration::minutes(2);
    let range_start = format_utc_rfc3339(grace_cutoff);
    let range_end = format_utc_rfc3339(now + chrono::Duration::days(8));

    let events = match repo.list_events_in_range(&range_start, &range_end, None) {
        Ok(events) => events,
        Err(err) => {
            tracing::warn!(error = %err, "Reminder worker failed to query upcoming events");
            return;
        }
    };

    for event in events {
        if event.status == EventStatus::Cancelled || event.reminders.is_empty() {
            continue;
        }
        let Some(occ_start) = parse_utc_datetime(&event.start_utc) else {
            continue;
        };
        if occ_start <= grace_cutoff {
            continue;
        }

        for reminder in &event.reminders {
            let trigger_at = occ_start - chrono::Duration::minutes(i64::from(reminder.minutes_before));
            if now < trigger_at {
                continue;
            }

            let already_fired = match repo.has_fired_reminder(
                &event.id,
                &event.start_utc,
                reminder.minutes_before,
            ) {
                Ok(fired) => fired,
                Err(err) => {
                    tracing::warn!(
                        event_id = %event.id,
                        error = %err,
                        "Failed to check fired_reminders"
                    );
                    continue;
                }
            };
            if already_fired {
                continue;
            }

            let mut body = format_reminder_lead_time(reminder.minutes_before);
            if let Some(loc) = event.location.as_deref().filter(|s| !s.trim().is_empty()) {
                body.push_str(&format!(" • {loc}"));
            }

            if let Err(err) = app
                .notification()
                .builder()
                .title(&event.title)
                .body(&body)
                .show()
            {
                tracing::warn!(
                    event_id = %event.id,
                    error = %err,
                    "Failed to dispatch native OS reminder notification"
                );
                continue;
            }

            if let Err(err) =
                repo.record_fired_reminder(&event.id, &event.start_utc, reminder.minutes_before)
            {
                tracing::warn!(
                    event_id = %event.id,
                    error = %err,
                    "Failed to persist fired_reminder record"
                );
            }
        }
    }
}

/// Formats a reminder lead time (`minutes_before`) into a natural Spanish notification string.
pub(crate) fn format_reminder_lead_time(minutes_before: i32) -> String {
    if minutes_before <= 0 {
        return "Comienza ahora".to_string();
    }
    if minutes_before < 60 {
        return format!("Comienza en {minutes_before} min");
    }
    if minutes_before == 60 {
        return "Comienza en 1 hora".to_string();
    }
    if minutes_before < 1440 {
        let hours = minutes_before / 60;
        let rem_minutes = minutes_before % 60;
        if rem_minutes == 0 {
            return format!("Comienza en {hours} horas");
        }
        return format!("Comienza en {hours} h {rem_minutes} min");
    }
    if minutes_before == 1440 {
        return "Comienza en 1 día".to_string();
    }
    if minutes_before == 10080 {
        return "Comienza en 1 semana".to_string();
    }
    if minutes_before < 10080 && minutes_before % 1440 == 0 {
        return format!("Comienza en {} días", minutes_before / 1440);
    }
    if minutes_before % 10080 == 0 {
        return format!("Comienza en {} semanas", minutes_before / 10080);
    }

    let days = minutes_before / 1440;
    let rem_hours = (minutes_before % 1440) / 60;
    let day_label = if days == 1 {
        "1 día".to_string()
    } else {
        format!("{days} días")
    };
    if rem_hours == 0 {
        format!("Comienza en {day_label}")
    } else {
        format!("Comienza en {day_label} y {rem_hours} h")
    }
}

#[cfg(test)]
mod tests {
    use super::format_reminder_lead_time;

    #[test]
    fn formats_reminder_lead_times_in_spanish() {
        assert_eq!(format_reminder_lead_time(0), "Comienza ahora");
        assert_eq!(format_reminder_lead_time(-5), "Comienza ahora");
        assert_eq!(format_reminder_lead_time(5), "Comienza en 5 min");
        assert_eq!(format_reminder_lead_time(60), "Comienza en 1 hora");
        assert_eq!(format_reminder_lead_time(120), "Comienza en 2 horas");
        assert_eq!(format_reminder_lead_time(90), "Comienza en 1 h 30 min");
        assert_eq!(format_reminder_lead_time(1440), "Comienza en 1 día");
        assert_eq!(format_reminder_lead_time(2880), "Comienza en 2 días");
        assert_eq!(format_reminder_lead_time(10080), "Comienza en 1 semana");
        assert_eq!(format_reminder_lead_time(20160), "Comienza en 2 semanas");
        assert_eq!(format_reminder_lead_time(1500), "Comienza en 1 día y 1 h");
    }
}

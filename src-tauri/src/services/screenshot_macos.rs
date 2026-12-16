//! macOS supplies the selection UI and physical-pixel PNG, including mixed-DPI
//! displays. Do not pre-capture a monitor or scale the selected coordinates.
use super::ScreenshotService;
use crate::models::ScreenshotResult;
use crate::utils::AppResult;
use std::path::Path;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::Manager;
use tauri_plugin_clipboard_manager::ClipboardExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use tracing::{debug, error, info, warn};

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

#[derive(Clone, Copy)]
struct WindowSnapshot {
    visible: bool,
    minimized: bool,
    focused: bool,
}

impl WindowSnapshot {
    fn needs_hiding(self) -> bool {
        self.visible && !self.minimized
    }
}

struct CaptureSession {
    restore: Option<(tauri::WebviewWindow, WindowSnapshot)>,
    capturing: &'static AtomicBool,
}

impl CaptureSession {
    fn hide_visible_window(&mut self, app: &tauri::AppHandle) -> AppResult<()> {
        let Some(window) = app.get_webview_window("main") else {
            return Ok(());
        };
        let snapshot = WindowSnapshot {
            visible: window.is_visible().map_err(|e| e.to_string())?,
            minimized: window.is_minimized().map_err(|e| e.to_string())?,
            focused: window.is_focused().map_err(|e| e.to_string())?,
        };
        if snapshot.needs_hiding() {
            self.restore = Some((window.clone(), snapshot));
            window.hide().map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

impl Drop for CaptureSession {
    fn drop(&mut self) {
        // Hidden and minimized windows are never changed, even after cancel or
        // an error. The closure also owns this guard when thread creation fails.
        if let Some((window, snapshot)) = self.restore.take() {
            if let Err(error) = window.show() {
                warn!(%error, "failed to restore screenshot window");
            }
            if snapshot.focused {
                if let Err(error) = window.set_focus() {
                    warn!(%error, "failed to restore screenshot focus");
                }
            }
        }
        self.capturing.store(false, Ordering::SeqCst);
    }
}

pub(super) fn trigger(
    app: tauri::AppHandle,
    retention_days: u32,
    capturing: &'static AtomicBool,
    mut events: super::super::screenshot_events::ScreenshotEvents,
) {
    let mut session = CaptureSession {
        restore: None,
        capturing,
    };
    if let Err(error) = session.hide_visible_window(&app) {
        events.failed(&error);
        drop(session);
        report_error(&app, error);
        return;
    }
    let worker_app = app.clone();
    if let Err(error) = cc_panes_core::pty::thread::spawn_named("cc-panes-screenshot", move || {
        // Let the compositor remove the app before native selection begins.
        if session.restore.is_some() {
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        let result = capture_region(&ScreenshotService::screenshots_dir(), retention_days)
            .and_then(|result| {
                if let Some(result) = result {
                    events.saved(&result);
                    worker_app
                        .clipboard()
                        .write_text(&result.file_path)
                        .map_err(|e| {
                            format!(
                                "Screenshot saved at {}, but copying its path failed: {e}",
                                result.file_path
                            )
                        })?;
                    info!(path = result.file_path, "screenshot saved and copied");
                } else {
                    debug!("screenshot cancelled or sent to the native clipboard");
                }
                Ok(())
            });
        if let Err(error) = &result {
            events.failed(error);
        }
        drop(session);
        if let Err(error) = result {
            report_error(&worker_app, error);
        }
    }) {
        report_error(&app, format!("Could not start screenshot capture: {error}"));
    }
}

fn report_error(app: &tauri::AppHandle, error: impl std::fmt::Display) {
    error!(%error, "screenshot failed");
    app.dialog()
        .message(error.to_string())
        .title("Screenshot failed")
        .kind(MessageDialogKind::Error)
        .show(|_| {});
}

fn capture_region(save_dir: &Path, retention_days: u32) -> AppResult<Option<ScreenshotResult>> {
    // Only this user-triggered path may show the system permission request.
    // Resolve permission before selection so Escape is never treated as denial.
    let permitted = screen_capture_permitted(
        || unsafe { CGPreflightScreenCaptureAccess() },
        || unsafe { CGRequestScreenCaptureAccess() },
    );
    capture_region_with(save_dir, retention_days, permitted, |path| {
        Command::new("/usr/sbin/screencapture")
            .args(["-i", "-s", "-x", "-t", "png"])
            .arg(path)
            .output()
            .map_err(|e| format!("Could not launch macOS screenshot selection: {e}").into())
    })
}

fn screen_capture_permitted(
    preflight: impl FnOnce() -> bool,
    request: impl FnOnce() -> bool,
) -> bool {
    preflight() || request()
}

fn capture_region_with(
    save_dir: &Path,
    retention_days: u32,
    permitted: bool,
    run: impl FnOnce(&Path) -> AppResult<Output>,
) -> AppResult<Option<ScreenshotResult>> {
    if !permitted {
        return Err("Allow CC-Panes to record the screen in System Settings > Privacy & Security > Screen Recording, then retry the screenshot.".into());
    }
    std::fs::create_dir_all(save_dir)
        .map_err(|e| format!("Failed to create screenshots directory: {e}"))?;
    // A private temporary directory avoids filename races and cleans cancelled
    // or failed captures. Staying on the destination volume permits rename.
    let temp = tempfile::Builder::new()
        .prefix(".capture-")
        .tempdir_in(save_dir)
        .map_err(|e| format!("Failed to prepare screenshot file: {e}"))?;
    let captured = temp.path().join("selection.png");
    let output = run(&captured)?;
    if !capture_completed(&output, captured.exists())? {
        return Ok(None);
    }
    let (width, height) =
        image::image_dimensions(&captured).map_err(|e| format!("Invalid screenshot image: {e}"))?;
    let destination = ScreenshotService::new_screenshot_path(save_dir);
    std::fs::rename(&captured, &destination)
        .map_err(|e| format!("Failed to save screenshot: {e}"))?;
    ScreenshotService::schedule_cleanup(save_dir, retention_days);
    Ok(Some(ScreenshotService::build_result(
        &destination,
        width,
        height,
    )))
}

fn capture_completed(output: &Output, has_file: bool) -> AppResult<bool> {
    let details = String::from_utf8_lossy(&output.stderr);
    let details = details.trim();
    // Escape produces no image; native Control-selection may instead put the
    // image on the clipboard. In either case preserve the existing clipboard.
    if !has_file && details.is_empty() && matches!(output.status.code(), Some(0 | 1)) {
        return Ok(false);
    }
    if !output.status.success() || !has_file {
        return Err(format!(
            "macOS screenshot capture failed ({}): {}",
            output.status,
            if details.is_empty() {
                "no image was produced"
            } else {
                details
            }
        )
        .into());
    }
    Ok(true)
}

#[cfg(test)]
#[path = "screenshot_macos_tests.rs"]
mod tests;

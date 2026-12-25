use abacus_core::application::ThemeMode;
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::composition::IpcError;
use crate::{theme_icons, windows_hooks};

pub const QUICK_ENTRY_WINDOW_LABEL: &str = "quick-entry";

/// Opens the on-demand lightweight quick-entry window (460x560) or focuses it if already open.
/// Never recreates or resets an existing window (prevents W02 mid-entry loss/cross-over).
pub fn open_or_focus_quick_entry_window(
    app: &AppHandle,
    theme: ThemeMode,
    is_locked: bool,
) -> Result<(), IpcError> {
    if let Some(existing) = app.get_webview_window(QUICK_ENTRY_WINDOW_LABEL) {
        let _ = existing.unminimize();
        let _ = existing.show();
        let _ = existing.set_focus();
        windows_hooks::apply_content_protection(&existing, is_locked);
        theme_icons::apply_window_icon(&existing, theme);
        return Ok(());
    }

    let width = 460_u16;
    let height = 560_u16;
    let min_w = 420_u16;
    let min_h = 480_u16;

    let win = WebviewWindowBuilder::new(
        app,
        QUICK_ENTRY_WINDOW_LABEL,
        WebviewUrl::App("index.html?window=quick-entry".into()),
    )
    .title("Abacus 快速记账")
    .inner_size(width.into(), height.into())
    .min_inner_size(min_w.into(), min_h.into())
    .always_on_top(true)
    .resizable(true)
    .center()
    .build()
    .map_err(|e| IpcError {
        code: "STORAGE_ERROR".to_owned(),
        message: format!("无法创建快速记账独立窗口：{e}"),
    })?;

    theme_icons::apply_window_icon(&win, theme);
    windows_hooks::apply_content_protection(&win, is_locked);
    let _ = win.set_focus();
    Ok(())
}

/// Immediately destroys the quick-entry window to release its WebView2 renderer memory.
pub fn destroy_quick_entry_window(app: &AppHandle) {
    if let Some(existing) = app.get_webview_window(QUICK_ENTRY_WINDOW_LABEL) {
        let _ = existing.destroy();
    }
}

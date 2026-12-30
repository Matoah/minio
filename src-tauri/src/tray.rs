//! Menu bar (tray) icon shown while the user selects the "隐藏窗口并显示菜单栏
//! 图标" close behavior (`hideWithTray`).
//!
//! The tray icon is created when the setting is selected, at launch, and when
//! the app opens in tray-only mode (default profile configured +
//! `hideWithTray`). It stays visible while the main window is open rather than
//! being hidden and recreated (which would move it in the menu bar). It
//! exposes two menu items:
//!
//! - 「打开主窗体」: restores the Dock icon and shows/focuses the main window;
//!   the tray icon remains visible.
//! - 「退出」: runs the normal quit flow (respecting the exit behavior for a
//!   running MinIO server via `RunEvent::ExitRequested`).
//!
//! On macOS the icon is a template image (alpha-only) so AppKit recolors it
//! for the light/dark menu bar.

use crate::settings::CloseWindowBehavior;
use std::sync::atomic::{AtomicBool, Ordering};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Runtime};

pub const TRAY_ID: &str = "minio-tray";
pub const MENU_OPEN: &str = "tray-open";
pub const MENU_QUIT: &str = "tray-quit";
/// Stable AppKit autosave key so macOS remembers the icon's menu bar slot.
pub const TRAY_AUTOSAVE_NAME: &str = "com.matoah.minio-desktop.tray";

static TRAY_VISIBLE: AtomicBool = AtomicBool::new(false);
/// True while the Dock icon is hidden by our tray mode. Used so we only call
/// into the macOS Dock visibility APIs when we actually hid it, avoiding
/// unnecessary state churn (and tao's 1s dock-show/dock-hide workaround).
static DOCK_HIDDEN: AtomicBool = AtomicBool::new(false);

/// True while the menu bar icon is being shown (which, under `hideWithTray`,
/// stays visible even when the main window is open).
pub fn is_tray_visible() -> bool {
    TRAY_VISIBLE.load(Ordering::SeqCst)
}

/// True while we have hidden the Dock icon for tray mode.
pub fn is_dock_hidden() -> bool {
    DOCK_HIDDEN.load(Ordering::SeqCst)
}

/// Template icon embedded from the app artwork (black silhouette + alpha).
/// `include_image!` decodes the PNG at compile time into the raw RGBA pixels
/// `Image::new` expects (`Image::new` does NOT accept PNG bytes).
const TRAY_ICON: tauri::image::Image<'static> =
    tauri::include_image!("icons/tray-template.png");

fn tray_image() -> tauri::image::Image<'static> {
    TRAY_ICON
}

/// Toggle the icon's visibility without replacing the underlying macOS status
/// item. `TrayIcon::set_visible` removes the `NSStatusItem` from the menu bar
/// and creates a new one when shown again; AppKit inserts the new item at the
/// leftmost app slot, so the icon jumps position every time the main window is
/// opened and closed. AppKit's own `NSStatusItem.setVisible:` keeps the same
/// status item (and its menu bar slot) alive across hide/show.
fn set_tray_visible<R: Runtime>(tray: &tauri::tray::TrayIcon<R>, visible: bool) {
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = tray.with_inner_tray_icon(move |inner| {
            if let Some(item) = inner.ns_status_item() {
                item.setVisible(visible);
            }
        }) {
            log::warn!("failed to toggle menu bar icon visibility: {e}");
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Err(e) = tray.set_visible(visible) {
            log::warn!("failed to toggle tray icon visibility: {e}");
        }
    }
}

/// Build and show the menu bar icon. Idempotent: calling it while the tray
/// already exists just makes sure it is visible. Returns false when the tray
/// could not be created (callers can fall back to showing the window).
pub fn show<R: Runtime>(app: &AppHandle<R>) -> bool {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        set_tray_visible(&tray, true);
        TRAY_VISIBLE.store(true, Ordering::SeqCst);
        return true;
    }
    if let Err(e) = build_tray(app) {
        log::warn!("failed to create menu bar icon: {e}");
        return false;
    }
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        // The saved AppKit visibility could be `false` if the icon was hidden
        // when the app last quit (autosaveName persists it); force it visible.
        set_tray_visible(&tray, true);
    }
    TRAY_VISIBLE.store(true, Ordering::SeqCst);
    true
}

fn build_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, MENU_OPEN, "打开主窗体", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT, "退出", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let menu = Menu::with_items(app, &[&open_item, &separator, &quit_item])?;

    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(tray_image())
        .autosave_name(TRAY_AUTOSAVE_NAME)
        .tooltip("MinIO")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            MENU_OPEN => show_main_window(app),
            MENU_QUIT => app.exit(0),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

/// Hide the menu bar icon (when present).
pub fn hide<R: Runtime>(app: &AppHandle<R>) {
    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        set_tray_visible(&tray, false);
    }
    TRAY_VISIBLE.store(false, Ordering::SeqCst);
}

/// Restore the Dock icon and show/focus the main window. The tray icon stays
/// visible while the `hideWithTray` behavior is selected so opening the main
/// window never moves it in the menu bar.
pub fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    restore_dock(app);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// Show or hide the tray icon to match the current close-window behavior: the
/// icon stays visible for `hideWithTray` and is removed for all other modes.
pub fn sync_for_settings<R: Runtime>(app: &AppHandle<R>, behavior: CloseWindowBehavior) {
    if uses_tray(behavior) {
        let _ = show(app);
    } else {
        hide(app);
    }
}

/// Enter tray-only mode: show the menu bar icon, hide the main window and
/// hide the Dock icon (macOS). Returns false when the tray icon could not be
/// created, in which case the caller should keep the main window visible.
pub fn enter_tray_mode<R: Runtime>(app: &AppHandle<R>) -> bool {
    if !show(app) {
        return false;
    }
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
    hide_dock(app);
    true
}

/// Hide the main window, hide the Dock icon (macOS) and show the tray icon.
pub fn hide_window_to_tray<R: Runtime>(app: &AppHandle<R>) {
    let _ = enter_tray_mode(app);
}

/// macOS: hide the Dock icon while keeping the app (and menu bar icon) alive.
pub fn hide_dock<R: Runtime>(app: &AppHandle<R>) {
    if is_dock_hidden() {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = app.set_dock_visibility(false) {
            log::warn!("failed to hide dock icon: {e}");
        }
        DOCK_HIDDEN.store(true, Ordering::SeqCst);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
    }
}

/// macOS: restore the Dock icon and bring the app back to the foreground.
/// No-op unless the Dock icon was hidden by tray mode.
pub fn restore_dock<R: Runtime>(app: &AppHandle<R>) {
    if !is_dock_hidden() {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        if let Err(e) = app.set_dock_visibility(true) {
            log::warn!("failed to restore dock icon: {e}");
        }
        DOCK_HIDDEN.store(false, Ordering::SeqCst);
        // Unhide the app if it was hidden (e.g. Cmd+H) and activate it.
        let _ = app.show();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        DOCK_HIDDEN.store(false, Ordering::SeqCst);
    }
}

/// Whether the given close behavior keeps the app alive without the Dock icon.
pub fn uses_tray(behavior: CloseWindowBehavior) -> bool {
    behavior == CloseWindowBehavior::HideWithTray
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRAY_ICON_PNG: &[u8] = include_bytes!("../icons/tray-template.png");
    const TRAY_ICON_SIZE: u32 = 44;

    #[test]
    fn close_behavior_mapping_is_exclusive() {
        assert!(uses_tray(CloseWindowBehavior::HideWithTray));
        assert!(!uses_tray(CloseWindowBehavior::Hide));
        assert!(!uses_tray(CloseWindowBehavior::Quit));
    }

    #[test]
    fn tray_autosave_name_is_stable_and_scoped_to_bundle() {
        // AppKit persists the icon's menu bar slot under this key. Changing it
        // silently loses the user's saved position.
        assert_eq!(TRAY_AUTOSAVE_NAME, "com.matoah.minio-desktop.tray");
        assert!(TRAY_AUTOSAVE_NAME.starts_with("com.matoah.minio-desktop."));
    }

    #[test]
    fn hide_with_tray_keeps_icon_visible_in_every_mode() {
        // The icon visibility follows the setting, not window visibility:
        // `hideWithTray` keeps it visible while the main window is open too.
        for behavior in [
            CloseWindowBehavior::Hide,
            CloseWindowBehavior::Quit,
            CloseWindowBehavior::HideWithTray,
        ] {
            assert_eq!(uses_tray(behavior), behavior == CloseWindowBehavior::HideWithTray);
        }
    }

    #[test]
    fn tray_icon_is_a_44px_black_rgba_template() {
        let decoder = png::Decoder::new(std::io::Cursor::new(TRAY_ICON_PNG));
        let mut reader = decoder.read_info().expect("valid png header");
        assert_eq!(reader.output_color_type().0, png::ColorType::Rgba);
        assert_eq!(reader.info().width, TRAY_ICON_SIZE);
        assert_eq!(reader.info().height, TRAY_ICON_SIZE);
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).expect("valid png data");
        assert_eq!(info.width, TRAY_ICON_SIZE);
        assert_eq!(info.height, TRAY_ICON_SIZE);
        // Template icon: RGB is black, alpha carries the silhouette.
        assert!(buf.iter().step_by(4).all(|&r| r == 0));
        assert!(buf.iter().skip(3).step_by(4).any(|&a| a > 0));
    }

    #[test]
    fn tray_image_is_raw_rgba_matching_dimensions() {
        // Regression: Image::new takes raw RGBA pixels, not PNG bytes. A mismatch
        // here makes tray_icon::Icon::from_rgba fail and the tray icon vanishes.
        let img = tray_image();
        assert_eq!(img.width(), TRAY_ICON_SIZE);
        assert_eq!(img.height(), TRAY_ICON_SIZE);
        assert_eq!(
            img.rgba().len(),
            (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize
        );
        // The icon conversion path used by `TrayIconBuilder::icon_templated`
        // validates byte count vs dimensions; a 745-byte PNG would panic/fail.
        let expected_len = (TRAY_ICON_SIZE * TRAY_ICON_SIZE * 4) as usize;
        assert_eq!(img.rgba().len(), expected_len);
    }

    #[test]
    fn tray_icon_has_transparent_padding() {
        let decoder = png::Decoder::new(std::io::Cursor::new(TRAY_ICON_PNG));
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        let alpha = &buf[3..info.buffer_size()];
        let size = TRAY_ICON_SIZE as usize;
        // Corners are transparent (padding around the silhouette).
        assert_eq!(alpha[0], 0);
        assert_eq!(alpha[size - 1], 0);
        assert_eq!(alpha[(size - 1) * size], 0);
        assert_eq!(alpha[(size - 1) * size + size - 1], 0);
    }
}

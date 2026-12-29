use objc2::MainThreadMarker;
use tauri::{Emitter, Manager};

use super::nspanel::{
    self, CollectionBehavior, EventHandler, PanelExt, PanelLevel, PanelType, StyleMask,
};

/// Convert the main window to NSPanel and configure it.
/// Must be called in the setup closure after the window is created.
pub fn init_platform(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    // Setup runs on the main thread; seed the cache for worker callers.
    platform_menu_bar_height();
    let window = app
        .get_webview_window("main")
        .ok_or("Main window not found")?;

    // Set up event handler to forward focus/blur as Tauri events
    let handler = EventHandler::new();

    let app_handle = app.handle().clone();
    handler.set_on_become_key(move || {
        let _ = app_handle.emit("tauri://focus", ());
    });

    let app_handle = app.handle().clone();
    handler.set_on_resign_key(move || {
        let _ = app_handle.emit("tauri://blur", ());
    });

    // Convert the Tauri window to our custom NSPanel
    let panel = nspanel::convert_to_panel(app.handle(), &window, PanelType::Recopy, Some(handler))?;

    if supports_liquid_glass() {
        panel.clip_corners(window_radius("main"));
    }

    // Float above Dock (level 20), use MainMenu level (24)
    panel.set_level(PanelLevel::MainMenu.value());

    // NonactivatingPanel: clicking the panel does NOT activate the app
    // Keep resizable so the top edge drag handle works for height adjustment.
    // Width is locked via min/max size constraints set in show_main_window().
    panel.set_style_mask(StyleMask::empty().nonactivating_panel().resizable().into());

    panel.set_collection_behavior(nspanel::hidden_main_panel_collection_behavior().into());

    // We control hiding via blur events, not via app deactivation
    panel.set_hides_on_deactivate(false);

    log::info!("NSPanel initialized for main window");
    Ok(())
}

/// Show the panel and make it key window.
/// Safe to call from any thread — dispatches to main thread.
/// `panel_position` controls the window level: "top" uses MainMenu+1 to overlay
/// the macOS menu bar; other positions use MainMenu level (below menu bar).
pub fn platform_show_window(app: &tauri::AppHandle, panel_position: &str) {
    let app_inner = app.clone();
    let is_top = panel_position == "top";
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("main") {
            // Adjust level: top mode overlays menu bar (level 25), others stay below (level 24)
            let level = if is_top {
                PanelLevel::MainMenu.value() + 1
            } else {
                PanelLevel::MainMenu.value()
            };
            panel.set_level(level);

            panel.set_collection_behavior(nspanel::visible_main_panel_collection_behavior().into());

            panel.prepare_fade_in();
            panel.show_and_make_key();
            panel.animate_alpha(1.0, super::motion::MAIN_FADE_IN_SECS);
        }
    });
}

pub fn platform_prepare_main_window_rect(
    _window: &tauri::WebviewWindow,
    _x: i32,
    _y: i32,
    _width: u32,
    _height: u32,
) {
}

/// Hide the panel.
/// Safe to call from any thread — dispatches to main thread.
pub fn platform_hide_window(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("main") {
            panel.hide();

            panel.set_collection_behavior(nspanel::hidden_main_panel_collection_behavior().into());
        }
    });
}

/// Check if the panel is currently visible.
/// Safe to call from any thread — dispatches to main thread if needed.
pub fn platform_is_visible(app: &tauri::AppHandle) -> bool {
    // Fast path: already on main thread, call directly (avoids sync_channel deadlock)
    if MainThreadMarker::new().is_some() {
        return app
            .get_panel("main")
            .map(|panel| panel.is_visible())
            .unwrap_or(false);
    }
    // Off main thread: dispatch synchronously
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        let visible = app_inner
            .get_panel("main")
            .map(|panel| panel.is_visible())
            .unwrap_or(false);
        let _ = tx.send(visible);
    });
    rx.recv().unwrap_or(false)
}

/// Whether this system draws Liquid Glass (macOS 26+). The frontend makes the same
/// decision from the OS version (`hasLiquidGlass()` in src/lib/glass.ts).
pub fn supports_liquid_glass() -> bool {
    objc2::runtime::AnyClass::get(c"NSGlassEffectView").is_some()
}

/// Corner radius of a floating window. Keep in step with `--radius-panel`,
/// `--radius-preview` and `--radius-hud` in index.css, which clip the web content.
fn window_radius(label: &str) -> f64 {
    match (label, supports_liquid_glass()) {
        ("hud", true) => 28.0,
        (_, true) => 24.0,
        ("hud", false) => 20.0,
        ("preview", false) => 16.0,
        (_, false) => 12.0,
    }
}

/// Give the settings window the standard macOS 26+ chrome: an empty unified toolbar
/// brings the toolbar window's corner radius, the matching traffic light position and
/// a draggable strip above the page's own full-height layout.
pub fn style_settings_window(window: &tauri::WebviewWindow) {
    use objc2_app_kit::{NSToolbar, NSWindow, NSWindowToolbarStyle};

    let handle = window.clone();
    let _ = window.run_on_main_thread(move || {
        let (Some(mtm), Ok(ptr)) = (MainThreadMarker::new(), handle.ns_window()) else {
            return;
        };
        // SAFETY: Tauri returns this live window's NSWindow, used here on the main thread.
        let Some(ns_window) = (unsafe { ptr.cast::<NSWindow>().as_ref() }) else {
            return;
        };
        ns_window.setToolbar(Some(&NSToolbar::new(mtm)));
        ns_window.setToolbarStyle(NSWindowToolbarStyle::Unified);
    });
}

/// Sidebar material behind the settings window. The page paints its content pane
/// opaque, so only the sidebar shows it, as in a standard split view.
pub fn settings_effects() -> tauri::utils::config::WindowEffectsConfig {
    tauri::utils::config::WindowEffectsConfig {
        effects: vec![tauri::window::Effect::Sidebar],
        state: Some(tauri::window::EffectState::FollowsWindowActiveState),
        ..Default::default()
    }
}

/// Background for Recopy's floating windows: Liquid Glass (`NSGlassEffectView`)
/// on macOS 26+, and the classic `fallback` material on macOS 15 and below.
/// Tauri tries the glass style first and falls back when AppKit lacks it.
///
/// Apply this only after `nspanel::convert_to_panel()`: `NSGlassEffectView`
/// observes its window's `opaque` via KVO, and the panel conversion's isa-swizzle
/// discards KVO's subclass. Clearing glass attached before the swizzle then
/// throws "Cannot remove an observer ... because it is not registered".
pub fn glass_effects(
    fallback: tauri::window::Effect,
    label: &str,
) -> tauri::utils::config::WindowEffectsConfig {
    use tauri::window::{Effect, EffectState};

    tauri::utils::config::WindowEffectsConfig {
        effects: vec![Effect::LiquidGlassRegular, fallback],
        // Only the fallback material reads `state`; glass ignores it.
        state: Some(EffectState::Active),
        radius: Some(window_radius(label)),
        color: None,
        // Whole-window backgrounds, not controls: no glass press response (macOS 27+).
        interactive: false,
    }
}

/// Initialize the HUD window as NSPanel (non-activating).
pub fn init_hud_panel(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let Some(window) = app.get_webview_window("hud") else {
        log::warn!("HUD window not found, skipping panel init");
        return Ok(());
    };

    let panel = nspanel::convert_to_panel(app.handle(), &window, PanelType::Recopy, None)?;

    if supports_liquid_glass() {
        panel.clip_corners(window_radius("hud"));
    }

    // After the panel conversion (see glass_effects). Dark default;
    // update_window_effects_for_theme() swaps the fallback material for the
    // light theme once settings are loaded.
    let _ = window.set_effects(glass_effects(tauri::window::Effect::HudWindow, "hud"));

    // Float above the main panel
    panel.set_level(PanelLevel::MainMenu.value() + 1);

    // Non-activating: clicking the HUD doesn't activate the app
    panel.set_style_mask(StyleMask::empty().nonactivating_panel().into());

    panel.set_collection_behavior(
        CollectionBehavior::new()
            .stationary()
            .can_join_all_spaces()
            .full_screen_auxiliary()
            .ignores_cycle()
            .into(),
    );

    panel.set_hides_on_deactivate(false);

    log::info!("NSPanel initialized for HUD window");
    Ok(())
}

/// Show the HUD panel without making it key (non-focus-stealing).
/// Safe to call from any thread — dispatches to main thread.
pub fn platform_show_hud(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("hud") {
            panel.prepare_fade_in();
            panel.show();
            panel.animate_alpha(1.0, super::motion::HUD_FADE_IN_SECS);
        }
    });
}

/// Fade the HUD out natively; the caller hides it once the fade has finished.
pub fn platform_fade_out_hud(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("hud") {
            panel.animate_alpha(0.0, super::motion::HUD_FADE_OUT_SECS);
        }
    });
}

/// Hide the HUD panel.
pub fn platform_hide_hud(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("hud") {
            panel.hide();
        }
    });
}

/// Initialize the preview window as NSPanel (non-activating, no key window).
pub fn init_preview_panel(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let Some(window) = app.get_webview_window("preview") else {
        log::warn!("Preview window not found, skipping panel init");
        return Ok(());
    };

    let panel = nspanel::convert_to_panel(app.handle(), &window, PanelType::Preview, None)?;

    if supports_liquid_glass() {
        panel.clip_corners(window_radius("preview"));
    }

    // After the panel conversion (see glass_effects); tauri.conf.json only
    // gives the preview a classic material, which is safe to swizzle under.
    let _ = window.set_effects(glass_effects(tauri::window::Effect::HudWindow, "preview"));

    // Float above the main panel
    panel.set_level(PanelLevel::MainMenu.value() + 1);

    // Non-activating: clicking the preview doesn't activate the app
    panel.set_style_mask(StyleMask::empty().nonactivating_panel().into());

    panel.set_collection_behavior(
        CollectionBehavior::new()
            .stationary()
            .can_join_all_spaces()
            .full_screen_auxiliary()
            .ignores_cycle()
            .into(),
    );

    panel.set_hides_on_deactivate(false);

    log::info!("NSPanel initialized for preview window");
    Ok(())
}

/// Show the preview panel without making it key (non-focus-stealing).
/// Fire-and-forget: dispatches to main thread without blocking.
pub fn platform_show_preview(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("preview") {
            panel.prepare_fade_in();
            panel.show();
            panel.animate_alpha(1.0, super::motion::PREVIEW_FADE_IN_SECS);
        }
    });
}

/// Fade the preview (vibrancy included) alongside its CSS exit animation.
pub fn platform_fade_out_preview(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("preview") {
            panel.animate_alpha(0.0, super::motion::PREVIEW_FADE_OUT_SECS);
        }
    });
}

/// Hide the preview panel.
pub fn platform_hide_preview(app: &tauri::AppHandle) {
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("preview") {
            panel.hide();
        }
    });
}

/// Read the PNG away from async workers, then await the native clipboard write.
/// Focus restoration/paste must only run after this function succeeds.
pub async fn platform_write_image_to_pasteboard(
    app: &tauri::AppHandle,
    path: &str,
) -> Result<(), String> {
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|e| format!("Failed to read image file: {}", e))?;
    let (send, receive) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        // Avoid a queued clipboard mutation after its caller was cancelled.
        if !send.is_closed() {
            let _ = send.send(write_image_bytes_to_pasteboard(&bytes));
        }
    })
    .map_err(|e| e.to_string())?;
    receive.await.map_err(|e| e.to_string())?
}

fn write_image_bytes_to_pasteboard(bytes: &[u8]) -> Result<(), String> {
    let _main_thread = MainThreadMarker::new().ok_or("Pasteboard write requires main thread")?;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypePNG, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSData};

    unsafe {
        let pasteboard = NSPasteboard::generalPasteboard();
        let ns_data = NSData::with_bytes(bytes);
        let item = NSPasteboardItem::new();
        let set_ok = item.setData_forType(&ns_data, NSPasteboardTypePNG);
        if !set_ok {
            return Err("Failed to set pasteboard item data".to_string());
        }

        let proto_item: objc2::rc::Retained<ProtocolObject<dyn NSPasteboardWriting>> =
            ProtocolObject::from_retained(item);
        let items = NSArray::from_retained_slice(&[proto_item]);
        pasteboard.clearContents();
        if !pasteboard.writeObjects(&items) {
            return Err("NSPasteboard writeObjects failed".to_string());
        }
    }

    Ok(())
}

// No-ops on macOS: NSPanel is non-activating, so preview never steals focus.
// Called via `platform::*` re-export in lib.rs; compiler cannot trace glob re-exports.
#[allow(dead_code)]
pub fn is_preview_focus_guard() -> bool {
    false
}
#[allow(dead_code)]
pub fn set_preview_focus_guard(_val: bool) {}
#[allow(dead_code)]
pub fn take_preview_programmatic_hide() -> bool {
    false
}

#[allow(dead_code)]
pub fn on_window_focused() {}

#[allow(dead_code)]
pub fn is_recopy_foreground() -> bool {
    false
}

/// Get the system menu bar height (accounts for notched Mac displays).
/// Uses `[[NSApp mainMenu] menuBarHeight]` via raw objc_msgSend.
pub fn platform_menu_bar_height() -> f64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static HEIGHT: AtomicU64 = AtomicU64::new(25.0_f64.to_bits());
    // Show/position helpers may run on workers. Never enter AppKit from those callers.
    if MainThreadMarker::new().is_none() {
        return f64::from_bits(HEIGHT.load(Ordering::Relaxed));
    }
    use std::ffi::{c_char, c_void};

    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> *mut c_void;
        fn sel_registerName(name: *const c_char) -> *mut c_void;
        fn objc_msgSend();
    }

    unsafe {
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const ());
        let msg_f64: unsafe extern "C" fn(*mut c_void, *mut c_void) -> f64 =
            std::mem::transmute(objc_msgSend as *const ());

        // [NSApplication sharedApplication]
        let cls = objc_getClass(c"NSApplication".as_ptr());
        let sel = sel_registerName(c"sharedApplication".as_ptr());
        let app = msg_ptr(cls, sel);
        if app.is_null() {
            return 25.0;
        }

        // [app mainMenu]
        let sel = sel_registerName(c"mainMenu".as_ptr());
        let menu = msg_ptr(app, sel);
        if menu.is_null() {
            return 25.0;
        }

        // [menu menuBarHeight]
        let sel = sel_registerName(c"menuBarHeight".as_ptr());
        let height = msg_f64(menu, sel);

        if height.is_finite() && height > 0.0 {
            HEIGHT.store(height.to_bits(), Ordering::Relaxed);
            height
        } else {
            25.0
        }
    }
}

/// Resign key window status without hiding.
/// This returns keyboard focus to the previously active app
/// so that simulate_paste() sends Cmd+V to the correct target.
/// Blocks until the main thread completes the operation.
pub fn platform_resign_before_paste(app: &tauri::AppHandle) {
    let (tx, rx) = std::sync::mpsc::sync_channel::<()>(0);
    let app_inner = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = app_inner.get_panel("main") {
            panel.resign_key_window();
        }
        let _ = tx.send(());
    });
    // Wait for main thread to complete — ensures focus is resigned before simulate_paste()
    let _ = rx.recv();
}

#[cfg(test)]
mod paste_thread_tests {
    #[test]
    fn native_image_write_rejects_worker_before_touching_pasteboard() {
        let result = std::thread::spawn(|| super::write_image_bytes_to_pasteboard(b"unused"))
            .join()
            .unwrap();
        assert_eq!(result.unwrap_err(), "Pasteboard write requires main thread");
    }
}

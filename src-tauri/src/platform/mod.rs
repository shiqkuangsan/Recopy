#[cfg(any(target_os = "windows", test))]
mod hook_session;

#[cfg(target_os = "macos")]
pub mod nspanel;

#[cfg(target_os = "macos")]
mod context_menu;
#[cfg(target_os = "macos")]
pub use context_menu::platform_show_context_menu;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use self::windows::*;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod fallback;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub use fallback::*;

pub mod files;

/// GDI hands out premultiplied BGRA, or BGR with the alpha left at zero.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn bgra_to_rgba(pixels: &mut [u8]) {
    let opaque = pixels.iter().skip(3).step_by(4).all(|&alpha| alpha == 0);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
        if opaque {
            pixel[3] = 255;
        } else if pixel[3] > 0 {
            let alpha = u32::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
            }
        }
    }
}

/// Window-level motion timings, kept in step with the CSS animations in index.css.
pub mod motion {
    /// Native window fades (macOS NSPanel alpha; vibrancy can't be faded from CSS).
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub const MAIN_FADE_IN_SECS: f64 = 0.16;
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub const PREVIEW_FADE_IN_SECS: f64 = 0.14;
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub const PREVIEW_FADE_OUT_SECS: f64 = 0.14;
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub const HUD_FADE_IN_SECS: f64 = 0.12;
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub const HUD_FADE_OUT_SECS: f64 = 0.2;

    /// Preview exit: `.preview-exit` (140ms) plus a frame of slack before orderOut.
    pub const PREVIEW_EXIT_MS: u64 = 160;
    /// HUD: visible hold, then fade (native on macOS, `.hud-leave` elsewhere).
    pub const HUD_HOLD_MS: u64 = 750;
    pub const HUD_FADE_OUT_MS: u64 = 220;
}

/// One command of a native context menu.
#[derive(Debug, Clone, serde::Deserialize)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct MenuEntry {
    pub id: String,
    pub label: String,
    /// SF Symbol name.
    pub symbol: String,
    pub enabled: bool,
}

/// Whether the system asks for solid windows (macOS "Reduce transparency"). WebKit has no
/// `prefers-reduced-transparency`, so the pages hear it from here.
/// Safe to call from any thread: AppKit is asked on the main one.
pub fn reduces_transparency(app: &tauri::AppHandle) -> bool {
    #[cfg(target_os = "macos")]
    {
        let read = || {
            objc2_app_kit::NSWorkspace::sharedWorkspace()
                .accessibilityDisplayShouldReduceTransparency()
        };
        // Waiting on the main thread for itself would hang.
        if objc2::MainThreadMarker::new().is_some() {
            return read();
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let _ = app.run_on_main_thread(move || {
            let _ = tx.send(read());
        });
        rx.recv().unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        false // Windows are solid there already.
    }
}

/// Run `f` inside an Objective-C autorelease pool on macOS (no-op elsewhere).
/// Needed for AppKit calls made off the main thread, whose run loop would
/// otherwise be the only thing draining autoreleased objects.
pub fn with_autorelease_pool<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(target_os = "macos")]
    {
        objc2::rc::autoreleasepool(|_| f())
    }
    #[cfg(not(target_os = "macos"))]
    {
        f()
    }
}

pub(crate) fn preview_top_inset_for_target(menu_h: f64, reserve_safe_top: bool) -> f64 {
    if reserve_safe_top {
        if menu_h > 0.0 { menu_h } else { 37.0 }
    } else {
        0.0
    }
}

pub fn platform_preview_top_inset() -> f64 {
    preview_top_inset_for_target(platform_menu_bar_height(), cfg!(target_os = "macos"))
}

pub async fn platform_preview_top_inset_async(app: &tauri::AppHandle) -> Result<f64, String> {
    #[cfg(target_os = "macos")]
    {
        let (send, receive) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = send.send(preview_top_inset_for_target(
                platform_menu_bar_height(),
                true,
            ));
        })
        .map_err(|e| e.to_string())?;
        receive.await.map_err(|e| e.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = app;
        Ok(preview_top_inset_for_target(
            platform_menu_bar_height(),
            false,
        ))
    }
}

#[cfg_attr(target_os = "macos", allow(dead_code))]
pub(crate) fn should_hide_after_recopy_focus_check(
    main_focused: bool,
    preview_focused: bool,
) -> bool {
    !main_focused && !preview_focused
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub(crate) struct RectI32 {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl RectI32 {
    #[allow(dead_code)]
    pub fn width(self) -> i32 {
        self.right - self.left
    }

    #[allow(dead_code)]
    pub fn height(self) -> i32 {
        self.bottom - self.top
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) struct FrameOffsets {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn outer_rect_for_visible_rect(
    desired_visible: RectI32,
    offsets: FrameOffsets,
) -> RectI32 {
    RectI32 {
        left: desired_visible.left - offsets.left,
        top: desired_visible.top - offsets.top,
        right: desired_visible.right + offsets.right,
        bottom: desired_visible.bottom + offsets.bottom,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FrameOffsets, RectI32, outer_rect_for_visible_rect, preview_top_inset_for_target,
        should_hide_after_recopy_focus_check,
    };

    #[test]
    fn gdi_pixels_become_straight_rgba() {
        let mut translucent = [50, 100, 128, 128, 0, 0, 0, 0];
        super::bgra_to_rgba(&mut translucent);
        assert_eq!(translucent, [255, 199, 99, 128, 0, 0, 0, 0]);
        let mut no_alpha = [1, 2, 3, 0, 4, 5, 6, 0];
        super::bgra_to_rgba(&mut no_alpha);
        assert_eq!(no_alpha, [3, 2, 1, 255, 6, 5, 4, 255]);
    }

    #[test]
    fn preview_top_inset_is_zero_when_safe_top_is_not_reserved() {
        assert_eq!(preview_top_inset_for_target(0.0, false), 0.0);
        assert_eq!(preview_top_inset_for_target(28.0, false), 0.0);
    }

    #[test]
    fn preview_top_inset_preserves_macos_fallback() {
        assert_eq!(preview_top_inset_for_target(0.0, true), 37.0);
        assert_eq!(preview_top_inset_for_target(28.0, true), 28.0);
    }

    #[test]
    fn focus_group_stays_open_when_any_recopy_window_is_focused() {
        assert!(!should_hide_after_recopy_focus_check(true, false));
        assert!(!should_hide_after_recopy_focus_check(false, true));
    }

    #[test]
    fn focus_group_hides_when_all_recopy_windows_are_unfocused() {
        assert!(should_hide_after_recopy_focus_check(false, false));
    }

    #[test]
    fn outer_rect_compensates_windows_invisible_frame() {
        let desired_visible = RectI32 {
            left: 0,
            top: 47,
            right: 1280,
            bottom: 427,
        };
        let offsets = FrameOffsets {
            left: 5,
            top: 7,
            right: 5,
            bottom: 5,
        };

        assert_eq!(
            outer_rect_for_visible_rect(desired_visible, offsets),
            RectI32 {
                left: -5,
                top: 40,
                right: 1285,
                bottom: 432,
            },
        );
    }
}

//! Keeps the macOS window buttons where `trafficLightPosition` in
//! `tauri.conf.json` puts them (#950).
//!
//! The window framework applies that inset when the window is created and on a
//! redraw of its own view, which sits under the web view and is rarely redrawn.
//! When AppKit lays the title bar out again without that redraw, the buttons
//! fall back to AppKit's default place, above the wordmark: 1.15.0 came up that
//! way after the restart that followed an in-app update. So the app puts them
//! back itself, once the page has loaded and on every window event that can
//! follow such a layout. Placing them where they already are changes nothing.
//!
//! Any other platform compiles the no-op version below.

use tauri::{Runtime, Window};

/// Whether this window event can come with a fresh title bar layout.
pub fn relayouts(event: &tauri::WindowEvent) -> bool {
    matches!(
        event,
        tauri::WindowEvent::Focused(_)
            | tauri::WindowEvent::Resized(_)
            | tauri::WindowEvent::ScaleFactorChanged { .. }
            | tauri::WindowEvent::ThemeChanged(_)
    )
}

/// Put the buttons of a window back at the configured inset. Must run on the
/// main thread, as window event handlers do.
#[cfg(target_os = "macos")]
pub fn pin<R: Runtime>(window: &Window<R>) {
    use objc2_app_kit::{NSWindow, NSWindowButton};
    use tauri::Manager;

    let Some(inset) = window
        .config()
        .app
        .windows
        .iter()
        .find(|config| config.label == window.label())
        .and_then(|config| config.traffic_light_position.as_ref())
        .map(|position| (position.x, position.y))
    else {
        return;
    };
    let Ok(pointer) = window.ns_window() else {
        return;
    };
    if pointer.is_null() {
        return;
    }
    // SAFETY: the pointer is the live NSWindow of this window, and the caller
    // is on the main thread, where AppKit objects may be touched.
    let ns_window = unsafe { &*(pointer as *const NSWindow) };
    let (x, y) = inset;
    // The same steps the window framework takes for the configured inset: the
    // title bar container gets the height that sets the buttons' vertical
    // place, then the buttons are spaced from the left edge.
    let buttons = [
        NSWindowButton::CloseButton,
        NSWindowButton::MiniaturizeButton,
        NSWindowButton::ZoomButton,
    ]
    .map(|kind| ns_window.standardWindowButton(kind));
    let [Some(close), Some(miniaturize), Some(zoom)] = buttons else {
        return;
    };
    // SAFETY: plain view hierarchy reads on the main thread.
    let Some(container) = (unsafe { close.superview().and_then(|view| view.superview()) }) else {
        return;
    };
    let close_frame = close.frame();
    let height = close_frame.size.height + y;
    let mut bar = container.frame();
    bar.size.height = height;
    bar.origin.y = ns_window.frame().size.height - height;
    container.setFrame(bar);
    let spacing = miniaturize.frame().origin.x - close_frame.origin.x;
    for (index, button) in [close, miniaturize, zoom].iter().enumerate() {
        let mut origin = button.frame().origin;
        origin.x = x + index as f64 * spacing;
        button.setFrameOrigin(origin);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn pin<R: Runtime>(_window: &Window<R>) {}

/// [`pin`] from anywhere: hops to the main thread first.
pub fn pin_soon<R: Runtime>(window: &Window<R>) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || pin(&target));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_events_that_can_lay_the_title_bar_out_again_pin_the_buttons() {
        assert!(relayouts(&tauri::WindowEvent::Focused(true)));
        assert!(relayouts(&tauri::WindowEvent::Focused(false)));
        assert!(relayouts(&tauri::WindowEvent::Resized(
            tauri::PhysicalSize::new(1, 1)
        )));
        assert!(relayouts(&tauri::WindowEvent::ThemeChanged(
            tauri::Theme::Dark
        )));
        assert!(!relayouts(&tauri::WindowEvent::Moved(
            tauri::PhysicalPosition::new(0, 0)
        )));
        assert!(!relayouts(&tauri::WindowEvent::Destroyed));
    }
}

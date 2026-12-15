//! Ends the process once its window is gone.
//!
//! A host app can show the viewer inside its own panel by making our window a
//! child of one of its windows. When the host closes or crashes, Windows destroys our window
//! with its parent, but the process would carry on without one: invisible,
//! holding its share of video memory until the card is full and new viewers
//! can't start. So a thread checks the window and exits when it's destroyed.

#[cfg(windows)]
use std::time::Duration;

#[cfg(windows)]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

#[cfg(windows)]
const CHECK_EVERY: Duration = Duration::from_millis(500);

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindow(hwnd: isize) -> i32;
}

/// Linux: X11 or Wayland destroy the window with the connection, and the
/// event loop ends with it, so there is nothing to watch.
#[cfg(not(windows))]
pub fn start(_frame: &eframe::Frame) {}

#[cfg(windows)]
pub fn start(frame: &eframe::Frame) {
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(win) = handle.as_raw() else { return };
    let hwnd = win.hwnd.get();
    let spawned = std::thread::Builder::new().name("usdview-rs window watch".into()).spawn(move || loop {
        std::thread::sleep(CHECK_EVERY);
        if unsafe { IsWindow(hwnd) } == 0 {
            eprintln!("The window was destroyed (its host closed?): exiting.");
            std::process::exit(0);
        }
    });
    if let Err(e) = spawned {
        eprintln!("window watch: {e}");
    }
}

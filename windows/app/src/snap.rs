//! `--screenshot <dir>` (demo only): PNGs of the windows, for checking the UI.
//! macOS only: `screencapture -l <window number>`. Not implemented on Windows.

use std::path::Path;
use tauri::WebviewWindow;

#[cfg(target_os = "macos")]
pub fn capture(window: &WebviewWindow, path: &Path) -> Result<(), String> {
    use objc2::msg_send;
    use objc2::runtime::AnyObject;

    // The window number has to be read on the main thread.
    let (tx, rx) = std::sync::mpsc::channel();
    let w = window.clone();
    window
        .run_on_main_thread(move || {
            let n = w.ns_window().ok().map(|p| {
                let obj = p as *mut AnyObject;
                let n: isize = unsafe { msg_send![&*obj, windowNumber] };
                n
            });
            let _ = tx.send(n);
        })
        .map_err(|e| e.to_string())?;
    let n = rx.recv().map_err(|e| e.to_string())?.ok_or("no NSWindow")?;
    let status = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-o", &format!("-l{n}")])
        .arg(path)
        .status()
        .map_err(|e| e.to_string())?;
    if status.success() { Ok(()) } else { Err(format!("screencapture failed: {status}")) }
}

#[cfg(not(target_os = "macos"))]
pub fn capture(window: &WebviewWindow, path: &Path) -> Result<(), String> {
    let _ = (window, path);
    Err("--screenshot is only implemented on macOS".into())
}

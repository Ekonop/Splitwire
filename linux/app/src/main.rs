//! Linux tray app. It is a thin Tauri shell over the same daemon the CLI drives, so the tray
//! and external supervisors can never fight over `ciadpi`, the PAC port or the proxy snapshot.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::{json, Value};
use splitwire_linux_core::byedpi;
use splitwire_linux_core::engine::daemon_running;
use splitwire_linux_core::platform::XdgAutostart;
use splitwire_linux_core::{Autostart, LinuxPaths};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

#[cfg(target_os = "linux")]
extern "C" {
    // GTK3 (via Tauri's tao backend) initialises its GtkApplication with the
    // configured identifier, but GDK still derives the Wayland `app_id` and
    // X11 `WM_CLASS` from the program name ("splitwire-tray"). Set both before
    // GTK starts so KDE/GNOME match the window to io.splitwire.linux.desktop
    // and show its icon in the taskbar, alt-tab and app switcher.
    fn g_set_prgname(prgname: *const libc::c_char);
    fn gdk_set_program_class(program_class: *const libc::c_char);
}

#[cfg(target_os = "linux")]
fn set_linux_app_id() {
    let id = b"io.splitwire.linux\0";
    unsafe {
        g_set_prgname(id.as_ptr() as *const libc::c_char);
        gdk_set_program_class(id.as_ptr() as *const libc::c_char);
    }
}

#[derive(Clone)]
struct TrayHandles {
    status: MenuItem<tauri::Wry>,
    warp: MenuItem<tauri::Wry>,
    bypass: MenuItem<tauri::Wry>,
    stop_all: MenuItem<tauri::Wry>,
    health: MenuItem<tauri::Wry>,
    logs: MenuItem<tauri::Wry>,
    diagnostics: MenuItem<tauri::Wry>,
}

struct AppState {
    paths: LinuxPaths,
    tray: Mutex<Option<TrayHandles>>,
}

type CmdResult = Result<Value, String>;

fn call(paths: &LinuxPaths, req: Value) -> CmdResult {
    let mut stream =
        UnixStream::connect(paths.socket()).map_err(|e| format!("daemon unavailable: {e}"))?;
    // WARP endpoint hunting can legitimately take several minutes; all other calls return
    // promptly. A long cap only matters for an awaiting `start` from the CLI or a worker.
    stream.set_read_timeout(Some(Duration::from_secs(900))).ok();
    writeln!(stream, "{req}").map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let resp: Value = serde_json::from_str(&line).map_err(|e| format!("{e}: {line}"))?;
    if resp["ok"].as_bool() == Some(true) {
        Ok(resp["data"].clone())
    } else {
        Err(resp["error"].to_string())
    }
}

fn which(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| p.join(name))
            .find(|p| p.is_file())
    })
}

fn ensure_daemon(paths: &LinuxPaths) -> Result<(), String> {
    if daemon_running(paths) {
        return Ok(());
    }
    paths.ensure().map_err(|e| e.to_string())?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Prefer the packaged CLI; fall back to sibling search.
    let cli = which("splitwire-cli").unwrap_or_else(|| exe.with_file_name("splitwire-cli"));
    if !cli.exists() {
        return Err(format!(
            "splitwire-cli not found next to {} or on PATH",
            exe.display()
        ));
    }
    let log = paths.log_file();
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(|e| e.to_string())?;
    let err = out.try_clone().map_err(|e| e.to_string())?;
    let mut c = Command::new(cli);
    c.arg("daemon")
        .arg("--foreground")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    c.spawn().map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if daemon_running(paths) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err("daemon did not start".into())
}

/// Runs a daemon request off the UI thread, then wakes every window. Long operations (WARP
/// endpoint hunting, health checks, stopping a tunnel) must never freeze the panel.
fn run_bg(app: AppHandle, paths: LinuxPaths, req: Value, spawn_daemon: bool) {
    std::thread::spawn(move || {
        if spawn_daemon {
            if let Err(e) = ensure_daemon(&paths) {
                let _ = app.emit("splitwire://error", e);
                let _ = app.emit("splitwire://changed", ());
                return;
            }
        }
        let res = call(&paths, req);
        if let Err(e) = &res {
            let _ = app.emit("splitwire://error", e.clone());
        }
        let _ = app.emit("splitwire://changed", ());
    });
}

// ---------------------------------------------------------------- commands

#[tauri::command]
async fn status(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    call(&state.paths, json!({ "cmd": "status" }))
}

#[tauri::command]
async fn start(app: AppHandle, state: State<'_, Arc<AppState>>, mode: String) -> CmdResult {
    run_bg(
        app,
        state.paths.clone(),
        json!({ "cmd": "start", "mode": mode }),
        true,
    );
    Ok(json!({ "accepted": true, "mode": mode }))
}

#[tauri::command]
async fn stop(app: AppHandle, state: State<'_, Arc<AppState>>, mode: Option<String>) -> CmdResult {
    let req = match mode {
        Some(m) => json!({ "cmd": "stop", "mode": m }),
        None => json!({ "cmd": "stop" }),
    };
    run_bg(app, state.paths.clone(), req, true);
    Ok(json!({ "accepted": true }))
}

#[tauri::command]
async fn health(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult {
    let paths = state.paths.clone();
    std::thread::spawn(move || {
        if ensure_daemon(&paths).is_err() {
            return;
        }
        let res = call(&paths, json!({ "cmd": "health" }));
        if let Err(e) = &res {
            let _ = app.emit("splitwire://error", e.clone());
        }
        let _ = app.emit("splitwire://changed", ());
    });
    Ok(json!({ "accepted": true }))
}

#[tauri::command]
async fn register(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult {
    run_bg(app, state.paths.clone(), json!({ "cmd": "register" }), true);
    Ok(json!({ "accepted": true }))
}

#[tauri::command]
async fn set(state: State<'_, Arc<AppState>>, key: String, value: Value) -> CmdResult {
    ensure_daemon(&state.paths)?;
    call(
        &state.paths,
        json!({ "cmd": "set", "key": key, "value": value }),
    )?;
    call(&state.paths, json!({ "cmd": "status" }))
}

#[tauri::command]
async fn dismiss(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult {
    run_bg(app, state.paths.clone(), json!({ "cmd": "dismiss" }), true);
    Ok(json!({ "accepted": true }))
}

#[tauri::command]
async fn cleanup(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult {
    run_bg(app, state.paths.clone(), json!({ "cmd": "cleanup" }), true);
    Ok(json!({ "accepted": true }))
}

#[tauri::command]
async fn reset_settings(app: AppHandle, state: State<'_, Arc<AppState>>) -> CmdResult {
    run_bg(
        app,
        state.paths.clone(),
        json!({ "cmd": "reset_settings" }),
        true,
    );
    Ok(json!({ "accepted": true }))
}

#[tauri::command]
async fn probe(state: State<'_, Arc<AppState>>, limit: Option<usize>) -> CmdResult {
    call(
        &state.paths,
        json!({ "cmd": "probe", "limit": limit.unwrap_or(16) }),
    )
}

/// The panel's live progress line; kept for compatibility with older panel builds.
#[tauri::command]
async fn progress(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    let st = call(&state.paths, json!({ "cmd": "status" }))?;
    Ok(st["state"]["warp_progress"].clone())
}

#[tauri::command]
async fn settings(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    let mut st = call(&state.paths, json!({ "cmd": "status" }))?;
    st["desktop_backend"] = st["proxy"]["backend"].clone();
    st["version"] = json!(env!("CARGO_PKG_VERSION"));
    Ok(st)
}

#[tauri::command]
async fn dismiss_update(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    call(&state.paths, json!({ "cmd": "dismiss_update" }))
}

#[tauri::command]
async fn check_update(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    call(&state.paths, json!({ "cmd": "check_update" }))
}

#[tauri::command]
async fn logs(state: State<'_, Arc<AppState>>, tail: Option<u32>) -> CmdResult {
    ensure_daemon(&state.paths)?;
    call(
        &state.paths,
        json!({ "cmd": "logs", "tail": tail.unwrap_or(250) }),
    )
}

#[tauri::command]
async fn diagnostics(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let v = call(&state.paths, json!({ "cmd": "diagnostics" }))?;
    Ok(v["text"].as_str().unwrap_or("").to_string())
}

#[tauri::command]
async fn export_diagnostics(state: State<'_, Arc<AppState>>) -> Result<String, String> {
    let v = call(&state.paths, json!({ "cmd": "export_diagnostics" }))?;
    Ok(v["path"].as_str().unwrap_or("").to_string())
}

#[tauri::command]
fn set_autostart(state: State<'_, Arc<AppState>>, enabled: bool) -> Result<bool, String> {
    let auto = XdgAutostart::new(state.paths.clone());
    if enabled {
        auto.install().map(|_| true)
    } else {
        auto.remove().map(|_| false)
    }
}

/// The brand icon, embedded in the executable so every window (panel, settings,
/// logs) carries it even when started from a bare binary or a symlink.
fn app_icon() -> Option<tauri::image::Image<'static>> {
    tauri::image::Image::from_bytes(include_bytes!("../icons/icon.png")).ok()
}

#[tauri::command]
fn open_url(url: String) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("file://")) {
        return Err("refusing to open a non-web URL".into());
    }
    Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_settings(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let builder =
        WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App("settings.html".into()))
            .title("Splitwire Settings")
            .inner_size(580.0, 720.0)
            .min_inner_size(500.0, 560.0)
            .center();
    let builder = match app_icon() {
        Some(icon) => builder.icon(icon).map_err(|e| e.to_string())?,
        None => builder,
    };
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
async fn open_logs(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("logs") {
        let _ = w.show();
        let _ = w.set_focus();
        return Ok(());
    }
    let builder = WebviewWindowBuilder::new(&app, "logs", WebviewUrl::App("logs.html".into()))
        .title("Splitwire Diagnostics")
        .inner_size(780.0, 680.0)
        .min_inner_size(560.0, 480.0)
        .center();
    let builder = match app_icon() {
        Some(icon) => builder.icon(icon).map_err(|e| e.to_string())?,
        None => builder,
    };
    builder.build().map(|_| ()).map_err(|e| e.to_string())
}

#[tauri::command]
fn close_window(app: AppHandle, label: String) {
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.close();
    }
}

#[tauri::command]
fn close_settings(app: AppHandle) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.close();
    }
}

#[tauri::command]
fn log_tail(state: State<'_, Arc<AppState>>) -> String {
    byedpi::tail_log(&state.paths.ciadpi_log(), 200)
}

#[tauri::command]
fn open_log_dir(state: State<'_, Arc<AppState>>) {
    let dir = state.paths.logs_dir();
    let _ = Command::new("xdg-open").arg(dir).spawn();
}

#[tauri::command]
async fn quit(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<(), String> {
    // Stop everything and ask the daemon to exit, so quitting from the tray never leaves a
    // hidden process holding proxy settings or routes. Bounded: don't trap the user if the
    // daemon is wedged.
    let paths = state.paths.clone();
    let _ = std::thread::spawn(move || {
        if daemon_running(&paths) {
            let _ = call(&paths, json!({ "cmd": "shutdown" }));
        }
        app.exit(0);
    });
    Ok(())
}

#[tauri::command]
fn resize_panel(app: AppHandle, height: f64) {
    if let Some(w) = app.get_webview_window("panel") {
        let _ = w.set_size(LogicalSize::new(380.0, height.clamp(300.0, 1100.0)));
    }
}

#[tauri::command]
fn hide(app: AppHandle) {
    if let Some(w) = app.get_webview_window("panel") {
        let _ = w.hide();
    }
}

// ---------------------------------------------------------------- tray

fn show_panel(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("panel") {
        let _ = w.show();
        let _ = w.set_focus();
    }
}

fn tray_actions(app: &AppHandle, id: &str) {
    let state = app.state::<Arc<AppState>>();
    let paths = state.paths.clone();
    match id {
        "quit" => {
            let app2 = app.clone();
            let paths2 = paths.clone();
            std::thread::spawn(move || {
                if daemon_running(&paths2) {
                    let _ = call(&paths2, json!({ "cmd": "shutdown" }));
                }
                app2.exit(0);
            });
        }
        "show" => show_panel(app),
        "settings" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = open_settings(app).await;
            });
        }
        "logs" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = open_logs(app).await;
            });
        }
        "diagnostics" => {
            let app = app.clone();
            let paths = paths.clone();
            std::thread::spawn(move || {
                if ensure_daemon(&paths).is_ok() {
                    let _ = call(&paths, json!({ "cmd": "export_diagnostics" }));
                }
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = open_logs(app).await;
                });
            });
        }
        "health" => run_bg(app.clone(), paths.clone(), json!({ "cmd": "health" }), true),
        mode @ ("warp" | "bypass") => {
            // Toggle: if this subsystem is already on (or starting), stop it; else start it.
            let app = app.clone();
            let paths = paths.clone();
            let mode = mode.to_string();
            std::thread::spawn(move || {
                if ensure_daemon(&paths).is_err() {
                    return;
                }
                let status = call(&paths, json!({ "cmd": "status" })).ok();
                let st = status
                    .as_ref()
                    .map(|s| &s["state"])
                    .cloned()
                    .unwrap_or(Value::Null);
                let active = match mode.as_str() {
                    "warp" => matches!(st["warp_phase"].as_str(), Some("on") | Some("starting")),
                    _ => matches!(st["bypass_phase"].as_str(), Some("on") | Some("starting")),
                };
                let req = if active {
                    json!({ "cmd": "stop", "mode": mode })
                } else {
                    json!({ "cmd": "start", "mode": mode })
                };
                let res = call(&paths, req);
                if let Err(e) = &res {
                    let _ = app.emit("splitwire://error", e.clone());
                }
                let _ = app.emit("splitwire://changed", ());
            });
        }
        "stop" => run_bg(app.clone(), paths.clone(), json!({ "cmd": "stop" }), true),
        _ => {}
    }
}

fn tray_summary(s: &Value) -> (String, &'static str) {
    let st = &s["state"];
    let w = &s["warp"];
    let phase = st["phase"].as_str().unwrap_or("off");
    let wp = st["warp_phase"].as_str().unwrap_or("off");
    let bp = st["bypass_phase"].as_str().unwrap_or("off");
    let progress = &st["warp_progress"];
    let endpoint = st["endpoint"]
        .as_str()
        .or_else(|| w["endpoint"].as_str())
        .unwrap_or("");
    let problem = &s["problem"];

    if phase == "stopping" || wp == "stopping" || bp == "stopping" {
        return ("Stopping…".into(), "tray-working.png");
    }
    if wp == "starting" {
        let msg = progress["message"].as_str().unwrap_or("");
        if !msg.is_empty() {
            return (msg.to_string(), "tray-working.png");
        }
        let tried = progress["tried"].as_u64().unwrap_or(0);
        let total = progress["total"].as_u64().unwrap_or(16);
        return (
            format!("Trying other addresses: {tried} of {total}"),
            "tray-working.png",
        );
    }
    if bp == "starting" {
        return ("Starting bypass…".into(), "tray-working.png");
    }
    let warp_on = wp == "on";
    let bypass_on = bp == "on";
    if warp_on {
        let conn = w["connected"].as_bool().unwrap_or(false);
        let full = w["full_tunnel"].as_bool().unwrap_or(false);
        let mut line = if conn && full {
            "WARP on".to_string()
        } else if conn {
            "WARP connected (partial)".to_string()
        } else {
            "WARP is starting".to_string()
        };
        if !endpoint.is_empty() {
            line.push_str(&format!(" · {endpoint}"));
        }
        if bypass_on {
            line.push_str(" · bypass on");
        }
        let icon = if conn && full {
            "tray-on.png"
        } else if conn {
            "tray-partial.png"
        } else {
            "tray-working.png"
        };
        return (line, icon);
    }
    if bypass_on {
        let port = st["socks_port"].as_u64().unwrap_or(1080);
        let bind = st["bind"].as_str().unwrap_or("127.0.0.1");
        return (format!("SNI bypass on · {bind}:{port}"), "tray-partial.png");
    }
    if wp == "failed" {
        let msg = problem["message"].as_str().unwrap_or("WARP failed");
        return (msg.to_string(), "tray-error.png");
    }
    if bp == "failed" {
        let msg = s["bypass_problem"]["message"]
            .as_str()
            .unwrap_or("Bypass failed");
        return (msg.to_string(), "tray-error.png");
    }
    // Not installed is informational for a bypass-only host; keep the idle icon until the
    // user turns WARP on and sees the guidance in the panel.
    ("Idle".into(), "tray-off.png")
}

fn icon_bytes(name: &str) -> &'static [u8] {
    match name {
        "tray-on.png" => include_bytes!("../icons/tray-on.png"),
        "tray-partial.png" => include_bytes!("../icons/tray-partial.png"),
        "tray-working.png" => include_bytes!("../icons/tray-working.png"),
        "tray-error.png" => include_bytes!("../icons/tray-error.png"),
        _ => include_bytes!("../icons/tray-off.png"),
    }
}

fn update_tray(app: &AppHandle, status: Option<&Value>) {
    let state = app.state::<Arc<AppState>>();
    let (summary, icon_name) = match status {
        Some(s) => tray_summary(s),
        None => ("Daemon unavailable".into(), "tray-error.png"),
    };
    if let Some(tray) = app.tray_by_id("splitwire") {
        let _ = tray.set_tooltip(Some(format!("Splitwire — {summary}")));
        if let Ok(img) = tauri::image::Image::from_bytes(icon_bytes(icon_name)) {
            let _ = tray.set_icon(Some(img));
        }
    }
    let guard = state.tray.lock().unwrap_or_else(|e| e.into_inner());
    let Some(t) = guard.as_ref() else { return };
    let _ = t.status.set_text(&summary);
    let st = status.map(|s| &s["state"]);
    let phase = st.and_then(|s| s["phase"].as_str()).unwrap_or("off");
    let wp = st.and_then(|s| s["warp_phase"].as_str()).unwrap_or("off");
    let bp = st.and_then(|s| s["bypass_phase"].as_str()).unwrap_or("off");
    let has_daemon = status.is_some();
    let warp_active = matches!(wp, "on" | "starting");
    let bypass_active = matches!(bp, "on" | "starting");
    let stopping = phase == "stopping" || wp == "stopping" || bp == "stopping";
    let warp_label = if warp_active {
        "Turn WARP off"
    } else {
        "Turn WARP on (Unblocker)"
    };
    let bypass_label = if bypass_active {
        "Turn SNI bypass off"
    } else {
        "Turn SNI bypass on (ByeDPI)"
    };
    let _ = t.status.set_enabled(false);
    let _ = t.warp.set_text(warp_label);
    let _ = t.warp.set_enabled(has_daemon && !stopping);
    let _ = t.bypass.set_text(bypass_label);
    let _ = t.bypass.set_enabled(has_daemon && !stopping);
    let _ = t
        .stop_all
        .set_enabled(has_daemon && (warp_active || bypass_active));
    let _ = t
        .health
        .set_enabled(has_daemon && (wp == "on" || bp == "on"));
    let _ = t.logs.set_enabled(true);
    let _ = t.diagnostics.set_enabled(true);
}

fn spawn_tray_updater(app: AppHandle, paths: LinuxPaths) {
    std::thread::Builder::new()
        .name("splitwire-tray".into())
        .spawn(move || {
            let _ = ensure_daemon(&paths);
            loop {
                let st = call(&paths, json!({ "cmd": "status" })).ok();
                update_tray(&app, st.as_ref());
                std::thread::sleep(Duration::from_secs(2));
            }
        })
        .ok();
}

fn main() {
    #[cfg(target_os = "linux")]
    set_linux_app_id();

    tauri::Builder::default()
        .setup(|app| {
            let paths = LinuxPaths::discover();
            paths.ensure().map_err(Box::<dyn std::error::Error>::from)?;
            app.manage(Arc::new(AppState {
                paths: paths.clone(),
                tray: Mutex::new(None),
            }));

            // A window launched from a bare binary has no .desktop association on X11;
            // stamp every window with the embedded brand icon too.
            if let Some(icon) = app_icon() {
                for window in app.webview_windows().into_values() {
                    let _ = window.set_icon(icon.clone());
                }
            }

            let show = MenuItem::with_id(app, "show", "Open Splitwire", true, None::<&str>)?;
            let status = MenuItem::with_id(app, "status", "Checking status…", false, None::<&str>)?;
            let sep1 = PredefinedMenuItem::separator(app)?;
            let warp =
                MenuItem::with_id(app, "warp", "Turn WARP on (Unblocker)", true, None::<&str>)?;
            let bypass = MenuItem::with_id(
                app,
                "bypass",
                "Turn SNI bypass on (ByeDPI)",
                true,
                None::<&str>,
            )?;
            let stop = MenuItem::with_id(app, "stop", "Stop everything", false, None::<&str>)?;
            let sep2 = PredefinedMenuItem::separator(app)?;
            let health =
                MenuItem::with_id(app, "health", "Check test sites now", false, None::<&str>)?;
            let logs = MenuItem::with_id(app, "logs", "Logs & diagnostics…", true, None::<&str>)?;
            let diagnostics = MenuItem::with_id(
                app,
                "diagnostics",
                "Export diagnostics…",
                true,
                None::<&str>,
            )?;
            let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let sep3 = PredefinedMenuItem::separator(app)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Splitwire", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &show,
                    &status,
                    &sep1,
                    &warp,
                    &bypass,
                    &stop,
                    &sep2,
                    &health,
                    &logs,
                    &diagnostics,
                    &settings,
                    &sep3,
                    &quit,
                ],
            )?;

            {
                let state = app.state::<Arc<AppState>>();
                let mut guard = state.tray.lock().unwrap_or_else(|e| e.into_inner());
                *guard = Some(TrayHandles {
                    status: status.clone(),
                    warp: warp.clone(),
                    bypass: bypass.clone(),
                    stop_all: stop.clone(),
                    health: health.clone(),
                    logs: logs.clone(),
                    diagnostics: diagnostics.clone(),
                });
            }

            let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray-off.png"))
                .map_err(|e| Box::<dyn std::error::Error>::from(e.to_string()))?;
            TrayIconBuilder::with_id("splitwire")
                .tooltip("Splitwire")
                .icon(icon)
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| tray_actions(app, event.id.as_ref()))
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_panel(tray.app_handle());
                    }
                })
                .build(app)?;
            spawn_tray_updater(app.handle().clone(), paths.clone());
            // Launched from the desktop menu (not the login autostart): show the panel.
            if std::env::args().any(|a| a == "--show") {
                show_panel(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the panel hides it; Splitwire keeps running in the tray.
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "panel" {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            status,
            start,
            stop,
            health,
            register,
            set,
            dismiss,
            cleanup,
            reset_settings,
            progress,
            settings,
            set_autostart,
            open_settings,
            open_logs,
            close_window,
            close_settings,
            open_url,
            resize_panel,
            probe,
            log_tail,
            open_log_dir,
            hide,
            quit,
            logs,
            diagnostics,
            export_diagnostics,
            dismiss_update,
            check_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running Splitwire");
}

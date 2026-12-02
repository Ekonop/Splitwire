//! Linux tray app. It is a thin Tauri shell over the same daemon the CLI drives, so the tray
//! and external supervisors can never fight over `ciadpi`, the PAC port or the proxy snapshot.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use serde_json::{json, Value};
use splitwire_linux_core::byedpi;
use splitwire_linux_core::config;
use splitwire_linux_core::engine::daemon_running;
use splitwire_linux_core::platform::XdgAutostart;
use splitwire_linux_core::{Autostart, LinuxPaths};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, State, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};

struct AppState {
    paths: LinuxPaths,
}

type CmdResult = Result<Value, String>;

fn call(paths: &LinuxPaths, req: Value) -> CmdResult {
    let mut stream =
        UnixStream::connect(paths.socket()).map_err(|e| format!("daemon unavailable: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(300))).ok();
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

fn which(name: &str) -> Option<std::path::PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|p| p.join(name))
            .find(|p| p.is_file())
    })
}

// ---------------------------------------------------------------- commands

#[tauri::command]
async fn status(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    call(&state.paths, json!({"cmd":"status"}))
}

#[tauri::command]
async fn start(state: State<'_, Arc<AppState>>, mode: String) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    call(&state.paths, json!({"cmd":"start","mode":mode}))
}

#[tauri::command]
async fn stop(state: State<'_, Arc<AppState>>, mode: Option<String>) -> Result<Value, String> {
    match mode {
        Some(m) => call(&state.paths, json!({"cmd":"stop","mode":m})),
        None => call(&state.paths, json!({"cmd":"stop"})),
    }
}

#[tauri::command]
async fn health(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    call(&state.paths, json!({"cmd":"health"}))
}

#[tauri::command]
async fn register(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    call(&state.paths, json!({"cmd":"register"}))
}

#[tauri::command]
async fn set(state: State<'_, Arc<AppState>>, key: String, value: Value) -> Result<Value, String> {
    call(&state.paths, json!({"cmd":"set","key":key,"value":value}))
}

#[tauri::command]
async fn probe(state: State<'_, Arc<AppState>>, limit: Option<usize>) -> Result<Value, String> {
    call(
        &state.paths,
        json!({"cmd":"probe","limit":limit.unwrap_or(16)}),
    )
}

#[tauri::command]
async fn progress(state: State<'_, Arc<AppState>>) -> Result<Option<String>, String> {
    let events = call(&state.paths, json!({"cmd":"events","limit":50}))?;
    let arr = events.as_array().cloned().unwrap_or_default();
    Ok(arr
        .iter()
        .rev()
        .find(|e| e["kind"] == "warp_progress")
        .and_then(|e| e["message"].as_str().map(str::to_string)))
}

#[tauri::command]
async fn settings(state: State<'_, Arc<AppState>>) -> Result<Value, String> {
    ensure_daemon(&state.paths)?;
    let status = call(&state.paths, json!({"cmd":"status"}))?;
    let mut s = status["settings"].clone();
    s["default_flags"] = json!(config::DEFAULT_FLAGS);
    s["default_sites"] = json!(config::default_sites());
    s["default_routed"] = json!(config::default_routed());
    let auto = XdgAutostart::new(state.paths.clone());
    Ok(json!({
        "settings": s,
        "warp": status["warp"],
        "desktop_backend": status["state"]["desktop_backend"],
        "autostart": auto.installed(),
    }))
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
    WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App("settings.html".into()))
        .title("Splitwire Settings")
        .inner_size(560.0, 640.0)
        .min_inner_size(480.0, 520.0)
        .center()
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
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
async fn quit(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let _ = call(&state.paths, json!({"cmd":"stop"}));
    std::process::exit(0);
}

#[tauri::command]
fn resize_panel(app: AppHandle, height: f64) {
    if let Some(w) = app.get_webview_window("panel") {
        let _ = w.set_size(LogicalSize::new(380.0, height.clamp(300.0, 1000.0)));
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
    let paths = app.state::<Arc<AppState>>().paths.clone();
    match id {
        "quit" => {
            let _ = call(&paths, json!({"cmd":"stop"}));
            app.exit(0);
        }
        "show" => show_panel(app),
        "settings" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = open_settings(app).await;
            });
        }
        "health" => {
            let handle = app.clone();
            let paths = paths.clone();
            std::thread::spawn(move || {
                let _ = call(&paths, json!({"cmd":"health"}));
                let _ = handle.emit("splitwire://changed", ());
            });
            show_panel(app);
        }
        mode @ ("warp" | "bypass") => {
            let app = app.clone();
            let paths = paths.clone();
            let mode = mode.to_string();
            std::thread::spawn(move || {
                let _ = ensure_daemon(&paths);
                let req = json!({"cmd":"start","mode": mode});
                if let Err(e) = call(&paths, req) {
                    eprintln!("start {mode}: {e}");
                }
                let _ = app.emit("splitwire://changed", ());
            });
        }
        "stop" => {
            let app = app.clone();
            let paths = paths.clone();
            std::thread::spawn(move || {
                let _ = call(&paths, json!({"cmd":"stop"}));
                let _ = app.emit("splitwire://changed", ());
            });
        }
        _ => {}
    }
}

fn main() {
    tauri::Builder::default()
        .setup(|app| {
            let paths = LinuxPaths::discover();
            paths.ensure().map_err(Box::<dyn std::error::Error>::from)?;
            app.manage(Arc::new(AppState { paths }));

            let show = MenuItem::with_id(app, "show", "Open Splitwire", true, None::<&str>)?;
            let warp =
                MenuItem::with_id(app, "warp", "Start WARP (Unblocker)", true, None::<&str>)?;
            let bypass = MenuItem::with_id(
                app,
                "bypass",
                "Start SNI Bypass (ByeDPI)",
                true,
                None::<&str>,
            )?;
            let stop = MenuItem::with_id(app, "stop", "Stop", true, None::<&str>)?;
            let health = MenuItem::with_id(app, "health", "Health check now", true, None::<&str>)?;
            let settings = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[&show, &warp, &bypass, &stop, &health, &settings, &quit],
            )?;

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
            progress,
            settings,
            set_autostart,
            open_settings,
            close_settings,
            open_url,
            resize_panel,
            probe,
            log_tail,
            open_log_dir,
            hide,
            quit
        ])
        .run(tauri::generate_context!())
        .expect("error while running Splitwire");
}

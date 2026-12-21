//! The `splitwire-cli daemon`: a Unix socket speaking newline-delimited JSON.
//!
//! Protocol (one request per line, one response per line):
//!   {"cmd":"status"}                      -> {"ok":true,"data":{...}}
//!   {"cmd":"start","mode":"warp"}          -> {"ok":true,"data":{...}}
//!   {"cmd":"stop"} / {"cmd":"health"} / {"cmd":"probe","limit":16}
//!   {"cmd":"register"} / {"cmd":"events"}
//!   {"cmd":"set","key":"lan_bind","value":"10.42.0.1"}
//!   {"cmd":"watch"}                        -> streams event objects until the client disconnects
//!
//! The socket lives in `$XDG_RUNTIME_DIR/splitwire` and is created 0600: same-user only.
//! `SIGINT`/`SIGTERM` trigger the full stop path before the socket is removed.

use crate::engine::{Engine, Error};
use crate::paths::LinuxPaths;
use serde::Deserialize;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::io::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

#[derive(Deserialize)]
struct Request {
    cmd: String,
    #[serde(default)]
    mode: Option<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    value: Option<Value>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    tail: Option<u32>,
}

pub fn run(paths: LinuxPaths, engine: Arc<Engine>) -> Result<(), String> {
    let sock = paths.socket();
    if let Some(parent) = sock.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Two concurrent on-demand launches must not unlink each other's socket. flock is
    // released by the kernel even on SIGKILL, so a crashed daemon never wedges the lockfile.
    let lock_path = paths.runtime.join("daemon.lock");
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&lock_path)
        .map_err(|e| format!("open {}: {e}", lock_path.display()))?;
    let locked = unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if !locked {
        return Err(format!(
            "another daemon already holds {}",
            lock_path.display()
        ));
    }
    // A stale socket from a crashed daemon is fine to replace; a live one means another daemon.
    if sock.exists() {
        if UnixStream::connect(&sock).is_ok() {
            return Err(format!(
                "another daemon is already listening on {}",
                sock.display()
            ));
        }
        let _ = std::fs::remove_file(&sock);
    }
    let listener =
        UnixListener::bind(&sock).map_err(|e| format!("bind {}: {e}", sock.display()))?;
    let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;

    let handler: extern "C" fn(libc::c_int) = on_signal;
    unsafe {
        let h = handler as *const () as libc::sighandler_t;
        libc::signal(libc::SIGINT, h);
        libc::signal(libc::SIGTERM, h);
        libc::signal(libc::SIGHUP, h);
    }
    std::fs::write(paths.pidfile(), std::process::id().to_string()).map_err(|e| e.to_string())?;

    // Ask GitHub once at startup (unless it was checked in the last day) and then every ten
    // minutes; the hourly retry after a failed try is inside check_for_update.
    engine.check_for_update(false);
    let mut last_update_poll = Instant::now();

    while !STOP.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let engine = engine.clone();
                std::thread::Builder::new()
                    .name("splitwire-ipc".into())
                    .spawn(move || {
                        let _ = serve(stream, engine);
                    })
                    .ok();
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                if last_update_poll.elapsed() >= Duration::from_secs(600) {
                    last_update_poll = Instant::now();
                    engine.check_for_update(false);
                }
            }
            Err(e) => return Err(format!("accept: {e}")),
        }
    }

    // Normal shutdown: restore everything before the process disappears.
    let _ = engine.stop();
    let _ = std::fs::remove_file(&sock);
    let _ = std::fs::remove_file(paths.pidfile());
    Ok(())
}

fn serve(stream: UnixStream, engine: Arc<Engine>) -> std::io::Result<()> {
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let req: Request = match serde_json::from_str(&line) {
            Ok(r) => r,
            Err(e) => {
                respond(&mut writer, Err(Error::new("bad_request", e.to_string())))?;
                continue;
            }
        };
        if req.cmd == "watch" {
            // Stream events until the socket closes. The first line replays recent history.
            let rx = engine.bus().subscribe();
            for ev in engine.bus().recent() {
                writeln!(writer, "{}", serde_json::to_string(&ev).unwrap())?;
            }
            writer.flush()?;
            while let Ok(ev) = rx.recv() {
                if writeln!(writer, "{}", serde_json::to_string(&ev).unwrap()).is_err() {
                    break;
                }
                if writer.flush().is_err() {
                    break;
                }
            }
            return Ok(());
        }
        let result = dispatch(&req, &engine);
        respond(&mut writer, result)?;
    }
    Ok(())
}

fn respond(w: &mut UnixStream, result: Result<Value, Error>) -> std::io::Result<()> {
    let body = match result {
        Ok(data) => json!({ "ok": true, "data": data }),
        Err(e) => json!({ "ok": false, "error": e }),
    };
    writeln!(w, "{body}")?;
    w.flush()
}

fn dispatch(req: &Request, engine: &Engine) -> Result<Value, Error> {
    match req.cmd.as_str() {
        "status" => Ok(engine.status()),
        "start" => {
            let mode = req.mode.clone().unwrap_or_else(|| "warp".into());
            engine.start(&mode)
        }
        "stop" => engine.stop_mode(req.mode.as_deref()),
        "shutdown" => {
            // Stop everything, answer the caller, then let the accept loop notice STOP and
            // remove the socket/pidfile. The engine's signal path runs the same restore again,
            // which is idempotent.
            let v = engine.stop_mode(None)?;
            STOP.store(true, Ordering::SeqCst);
            Ok(v)
        }
        "health" => Ok(serde_json::to_value(engine.health()?).unwrap_or(Value::Null)),
        "probe" => Ok(engine.probe(req.limit.unwrap_or(16), 1500)),
        "register" => engine.register(),
        "dismiss" => Ok(engine.dismiss()),
        "dismiss_update" => engine.dismiss_update(),
        "check_update" => {
            engine.check_for_update(true);
            Ok(json!({ "started": true }))
        }
        "reset_settings" => engine.reset_settings(),
        "cleanup" => engine.cleanup(),
        "logs" => Ok(engine.logs(req.tail.unwrap_or(200) as usize)),
        "diagnostics" => Ok(json!({
            "text": engine.diagnostics_text(),
            "status": engine.status(),
        })),
        "export_diagnostics" => engine.export_diagnostics(),
        "events" => Ok(serde_json::to_value(engine.events()).unwrap_or(Value::Null)),
        "set" => {
            let key = req
                .key
                .clone()
                .ok_or_else(|| Error::new("bad_request", "set needs a key"))?;
            let value = req.value.clone().unwrap_or(Value::Null);
            engine.set(&key, value)
        }
        "ping" => Ok(json!({ "pong": true, "pid": std::process::id() })),
        other => Err(Error::new(
            "bad_request",
            format!("unknown command {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signals_are_only_latched() {
        on_signal(libc::SIGTERM);
        assert!(STOP.load(Ordering::SeqCst));
        STOP.store(false, Ordering::SeqCst);
    }
}

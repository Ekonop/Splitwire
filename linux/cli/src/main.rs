//! `splitwire-cli` — headless control surface. Every command has a JSON form so
//! a supervisor (or a shell script) can consume it without screen-scraping.
//!
//! Persistence model: `start`/`stop` go through a per-user daemon. A one-shot CLI process
//! cannot own a `ciadpi` child or a proxy snapshot safely, so the CLI transparently launches
//! `splitwire-cli daemon --foreground` (detached, logged) and talks to its Unix socket.
//! Read-only commands (`status`, `health`, `probe`) use the daemon when present and otherwise
//! a short-lived engine, which never mutates proxy state.

use serde_json::{json, Value};
use splitwire_linux_core::engine::{daemon_running, Error};
use splitwire_linux_core::{Engine, LinuxPaths};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const USAGE: &str = "\
splitwire-cli 0.3.0 — Linux port of Splitwire

USAGE:
  splitwire-cli status [--json]
  splitwire-cli start --mode warp|bypass [--json]
  splitwire-cli stop [--json]
  splitwire-cli probe [--limit N] [--json]
  splitwire-cli health [--json]
  splitwire-cli register
  splitwire-cli set <key> <value>
  splitwire-cli events [--json]
  splitwire-cli daemon [--foreground]
  splitwire-cli watch            # stream events as JSON lines

KEYS: flags, sites, routed, only_routed, socks_port, pac_port, lan_bind, desktop_proxy,
      proxy_mode, exclude_lan, find_endpoint, prefer_wireguard, health_seconds

EXIT: 0 ok, 1 runtime failure (including no tunnel / no daemon), 2 usage.
";

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let code = match run(&argv) {
        Ok(()) => 0,
        Err(Exit::Usage(msg)) => {
            eprintln!("{msg}\n\n{USAGE}");
            2
        }
        Err(Exit::Failed(err)) => {
            print_error(&err, &argv);
            1
        }
    };
    std::process::exit(code);
}

enum Exit {
    Usage(String),
    Failed(Error),
}

impl From<Error> for Exit {
    fn from(e: Error) -> Exit {
        Exit::Failed(e)
    }
}

fn run(argv: &[String]) -> Result<(), Exit> {
    let json_out = argv.iter().any(|a| a == "--json");
    let cmd = argv.first().map(|s| s.as_str()).unwrap_or("help");
    match cmd {
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        "version" | "--version" | "-V" => {
            println!("splitwire-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        "daemon" => run_daemon(argv),
        "watch" => watch(),
        _ => {
            let paths = LinuxPaths::discover();
            if daemon_running(&paths) {
                return via_daemon(&paths, argv, json_out);
            }
            // No daemon: read-only commands work in-process, mutating ones bootstrap one.
            match cmd {
                "status" => {
                    let engine = Engine::new(paths)?;
                    emit(engine.status(), json_out, render_status)
                }
                "health" => {
                    let engine = Engine::new(paths)?;
                    let report = engine.health()?;
                    emit(
                        serde_json::to_value(report).unwrap(),
                        json_out,
                        render_health,
                    )
                }
                "probe" => {
                    let engine = Engine::new(paths)?;
                    let limit = flag_value(argv, "--limit")
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(16);
                    emit(engine.probe(limit, 1500), json_out, |_| {
                        println!("probe results (TCP only) printed as JSON with --json")
                    })
                }
                "set" => {
                    let engine = Engine::new(paths)?;
                    let key = argv
                        .get(1)
                        .ok_or_else(|| Exit::Usage("set needs a key".into()))?;
                    let raw = argv
                        .get(2)
                        .ok_or_else(|| Exit::Usage("set needs a value".into()))?;
                    let value: Value =
                        serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.clone()));
                    let data = engine.set(key, value)?;
                    emit(data, json_out, |_| println!("ok"))
                }
                "events" => {
                    let engine = Engine::new(paths)?;
                    emit(
                        serde_json::to_value(engine.events()).unwrap(),
                        json_out,
                        |_| println!("no events"),
                    )
                }
                "start" | "stop" | "register" => {
                    ensure_daemon(&paths)?;
                    via_daemon(&paths, argv, json_out)
                }
                other => Err(Exit::Usage(format!("unknown command {other}"))),
            }
        }
    }
}

fn emit(v: Value, json_out: bool, human: fn(&Value)) -> Result<(), Exit> {
    if json_out {
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
    } else {
        human(&v);
    }
    Ok(())
}

fn flag_value<'a>(argv: &'a [String], name: &str) -> Option<&'a str> {
    let i = argv.iter().position(|a| a == name)?;
    argv.get(i + 1).map(|s| s.as_str())
}

// ---------------------------------------------------------------- daemon client

fn call(paths: &LinuxPaths, req: Value) -> Result<Value, Exit> {
    let mut stream = UnixStream::connect(paths.socket())
        .map_err(|e| Exit::Failed(Error::new("daemon_unavailable", e.to_string())))?;
    // A WARP endpoint hunt can legitimately take several minutes; status/stop are
    // answered immediately, so a generous cap only matters for `start`.
    stream.set_read_timeout(Some(Duration::from_secs(900))).ok();
    writeln!(stream, "{req}").map_err(io_err)?;
    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(io_err)?;
    let resp: Value = serde_json::from_str(&line)
        .map_err(|e| Exit::Failed(Error::new("bad_response", format!("{e}: {line}"))))?;
    if resp["ok"].as_bool() == Some(true) {
        Ok(resp["data"].clone())
    } else {
        let e = &resp["error"];
        Err(Exit::Failed(Error {
            code: e["code"].as_str().unwrap_or("error").to_string(),
            message: e["message"].as_str().unwrap_or("unknown error").to_string(),
            hint: e["hint"].as_str().map(|s| s.to_string()),
        }))
    }
}

fn via_daemon(paths: &LinuxPaths, argv: &[String], json_out: bool) -> Result<(), Exit> {
    let cmd = argv[0].as_str();
    let req = match cmd {
        "status" => json!({"cmd":"status"}),
        "stop" => match flag_value(argv, "--mode") {
            Some(mode) => json!({"cmd":"stop","mode":mode}),
            None => json!({"cmd":"stop"}),
        },
        "health" => json!({"cmd":"health"}),
        "register" => json!({"cmd":"register"}),
        "events" => json!({"cmd":"events"}),
        "probe" => {
            json!({"cmd":"probe","limit": flag_value(argv, "--limit").and_then(|v| v.parse::<usize>().ok())})
        }
        "start" => {
            let mode = flag_value(argv, "--mode").unwrap_or("warp");
            json!({"cmd":"start","mode":mode})
        }
        "set" => {
            let key = argv
                .get(1)
                .ok_or_else(|| Exit::Usage("set needs a key".into()))?;
            let raw = argv
                .get(2)
                .ok_or_else(|| Exit::Usage("set needs a value".into()))?;
            // Accept JSON scalars/lists, otherwise treat the argument as a string.
            let value: Value =
                serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.clone()));
            json!({"cmd":"set","key":key,"value":value})
        }
        other => return Err(Exit::Usage(format!("unknown command {other}"))),
    };
    let data = call(paths, req)?;
    if cmd == "health" {
        emit(data, json_out, render_health)
    } else if cmd == "status" {
        emit(data, json_out, render_status)
    } else if cmd == "probe" {
        emit(data, json_out, |_| {
            println!("probe results printed as JSON with --json")
        })
    } else if json_out {
        println!("{}", serde_json::to_string_pretty(&data).unwrap());
        Ok(())
    } else {
        println!("ok");
        Ok(())
    }
}

fn watch() -> Result<(), Exit> {
    let paths = LinuxPaths::discover();
    let mut stream = UnixStream::connect(paths.socket())
        .map_err(|e| Exit::Failed(Error::new("daemon_unavailable", e.to_string())))?;
    writeln!(stream, "{{\"cmd\":\"watch\"}}").map_err(io_err)?;
    for line in BufReader::new(stream).lines() {
        println!("{}", line.map_err(io_err)?);
    }
    Ok(())
}

fn io_err(e: std::io::Error) -> Exit {
    Exit::Failed(Error::new("io", e.to_string()))
}

// ---------------------------------------------------------------- daemon boot

fn ensure_daemon(paths: &LinuxPaths) -> Result<(), Exit> {
    if daemon_running(paths) {
        return Ok(());
    }
    paths.ensure().map_err(io_err)?;
    let exe = std::env::current_exe().map_err(io_err)?;
    let log = paths.log_file();
    let out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .map_err(io_err)?;
    let err = out.try_clone().map_err(io_err)?;
    let mut c = Command::new(exe);
    c.arg("daemon")
        .arg("--foreground")
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    // New session: the daemon must outlive the shell that started it.
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    c.spawn().map_err(io_err)?;
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if daemon_running(paths) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(Exit::Failed(Error::with_hint(
        "daemon_start_failed",
        format!(
            "daemon did not open {} within 5 s",
            paths.socket().display()
        ),
        format!("Check {}", log.display()),
    )))
}

fn run_daemon(argv: &[String]) -> Result<(), Exit> {
    let paths = LinuxPaths::discover();
    let engine = std::sync::Arc::new(Engine::new(paths.clone())?);
    if !argv.iter().any(|a| a == "--foreground") {
        // Explicit daemon without --foreground still has to stay alive; explain rather than
        // silently return and leave the caller thinking something is running.
        eprintln!("note: run `splitwire-cli daemon --foreground`; the CLI manages detachment for `start`/`stop`.");
    }
    splitwire_linux_core::daemon::run(paths, engine)
        .map_err(|e| Exit::Failed(Error::new("daemon", e)))
}

// ---------------------------------------------------------------- human output

fn render_status(v: &Value) {
    let s = &v["state"];
    let mode = s["mode"].as_str().unwrap_or("off");
    let phase = s["phase"].as_str().unwrap_or("off");
    println!("Splitwire: {phase} ({mode})");
    if let Some(ep) = s["endpoint"].as_str() {
        println!("  WARP endpoint      {ep}");
    }
    if let Some(p) = s["pac_url"].as_str() {
        println!("  PAC                {p}");
    }
    if let Some(p) = s["socks_proxy"].as_str() {
        println!("  SOCKS              {p}");
    }
    if let Some(b) = s["bind"].as_str() {
        println!("  listening on       {b}");
    }
    let backend = s["desktop_backend"].as_str().unwrap_or("none");
    println!("  desktop proxy      {backend}");
    if let Some(h) = s["health"].as_object() {
        println!(
            "  health             {}/{} open, {} blocked, {} unreachable",
            h["open"],
            h["blocked"],
            h["unreachable"],
            h["sites"].as_array().map(|a| a.len()).unwrap_or(0)
        );
    }
    if let Some(e) = s["error"].as_object() {
        println!("  error              {}: {}", e["code"], e["message"]);
        if let Some(hint) = e["hint"].as_str() {
            println!("                     {hint}");
        }
    }
    let warp = &v["warp"];
    if warp["installed"].as_bool() == Some(false) {
        println!(
            "  note               {}",
            warp["install_hint"]
                .as_str()
                .unwrap_or("WARP not installed")
        );
    } else if warp["daemon_active"].as_bool() == Some(false) {
        println!(
            "  note               warp-svc is {}",
            warp["daemon_state"].as_str().unwrap_or("inactive")
        );
    }
}

fn render_health(v: &Value) {
    let total = v["sites"].as_array().map(|a| a.len()).unwrap_or(0);
    println!(
        "{}/{} open, {} SNI-blocked, {} unreachable (route: {})",
        v["open"],
        total,
        v["blocked"],
        v["unreachable"],
        v["route"].as_str().unwrap_or("?")
    );
    if let Some(sites) = v["sites"].as_array() {
        for site in sites {
            println!(
                "  {:<28} {:<12} {}",
                site["host"].as_str().unwrap_or("?"),
                site["verdict"].as_str().unwrap_or("?"),
                site["detail"].as_str().unwrap_or("")
            );
        }
    }
}

fn print_error(err: &Error, argv: &[String]) {
    if argv.iter().any(|a| a == "--json") {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({"ok": false, "error": err})).unwrap()
        );
    } else {
        eprintln!("error[{}]: {}", err.code, err.message);
        if let Some(h) = &err.hint {
            eprintln!("  hint: {h}");
        }
    }
}

#[allow(dead_code)]
fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
}

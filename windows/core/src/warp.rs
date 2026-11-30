//! Cloudflare WARP through warp-cli.exe (C:\Program Files\Cloudflare\Cloudflare WARP\).
//! Port of `../../Sources/Warp.swift`, including the WireGuard endpoint search.
//!
//! On the network this was built on, WARP's default endpoints are blocked by IP, so WARP sits
//! at "Connecting" forever; some addresses in 188.114.96.0/22 are not, and WARP connects over
//! WireGuard when forced to one of them with `warp-cli tunnel endpoint set`.

use std::path::{Path, PathBuf};
use std::time::Duration;

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

pub fn cli() -> Option<std::path::PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            paths.push(PathBuf::from(pf).join("Cloudflare").join("Cloudflare WARP").join("warp-cli.exe"));
        }
        paths.push(PathBuf::from(r"C:\Program Files\Cloudflare\Cloudflare WARP\warp-cli.exe"));
    } else {
        paths.push(PathBuf::from("/usr/local/bin/warp-cli"));
        paths.push(PathBuf::from("/opt/homebrew/bin/warp-cli"));
    }
    paths.into_iter().find(|p| is_executable(p))
}

pub fn installed() -> bool { cli().is_some() }

/// Runs warp-cli with `args`: (exit code, output); (-1, ..) if it is not installed.
fn cmd(args: &[&str]) -> (i32, String) {
    match cli() {
        Some(path) => crate::run_hidden(&path.to_string_lossy(), args),
        None => (-1, "warp-cli not found".to_string()),
    }
}

/// The "status" field of `warp-cli -j status`. Tolerates text around the JSON object
/// (stderr is mixed into the output).
fn parse_status(out: &str) -> Option<String> {
    let value: serde_json::Value = match serde_json::from_str(out.trim()) {
        Ok(v) => v,
        Err(_) => {
            let start = out.find('{')?;
            let end = out.rfind('}')?;
            if end < start {
                return None;
            }
            serde_json::from_str(&out[start..=end]).ok()?
        }
    };
    value.get("status")?.as_str().map(|s| s.to_string())
}

/// "Connected", "Disconnected", "Connecting"... (None if missing or not answering).
pub fn status() -> Option<String> {
    let (code, out) = cmd(&["-j", "status"]);
    if code != 0 {
        return None;
    }
    parse_status(&out)
}

fn parse_endpoint(out: &str) -> Option<String> {
    const KEY: &str = "Override WARP endpoint:";
    let line = out.lines().find(|l| l.contains(KEY))?;
    let value = line.rsplit(KEY).next()?.trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

pub fn endpoint_override() -> Option<String> {
    parse_endpoint(&cmd(&["settings"]).1)
}

/// The "Mode:" of `warp-cli settings`: "Warp", "WarpWithDnsOverHttps", "DnsOverHttps",
/// "WarpProxy on port 40000", "TunnelOnly"...
fn parse_mode(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.contains("Mode:") && !l.contains("mode:"))?;
    let value = line.split("Mode:").nth(1)?.trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

/// Endpoint override and mode, from one `warp-cli settings`.
pub fn settings() -> (Option<String>, Option<String>) {
    let out = cmd(&["settings"]).1;
    (parse_endpoint(&out), parse_mode(&out))
}

/// True for the modes that carry all of this PC's traffic through the tunnel. Not the
/// DNS-only modes (DnsOverHttps, DnsOverTls) or local proxy mode (WarpProxy), where an app
/// that ignores the proxy (curl) still goes out on the open network. Unknown: false.
pub fn full_tunnel(mode: Option<&str>) -> bool {
    match mode {
        Some(m) => (m.starts_with("Warp") && !m.starts_with("WarpProxy")) || m.starts_with("TunnelOnly"),
        None => false,
    }
}

/// Fresh: connected and in a full-tunnel mode, so a direct request goes through WARP.
pub fn tunnelling() -> bool {
    status().as_deref() == Some("Connected") && full_tunnel(settings().1.as_deref())
}

/// What warp-cli said when it last refused to connect (for example: WARP isn't set up yet).
/// Taken by the controller to show instead of its generic message.
static REFUSAL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Asks WARP to connect. False if warp-cli refused; `take_refusal` then has its words.
pub fn connect() -> bool {
    let (code, out) = cmd(&["connect"]);
    if code == 0 {
        return true;
    }
    let mut why = out.trim().to_string();
    if why.is_empty() {
        why = "warp-cli connect failed".into();
    }
    if !why.ends_with('.') {
        why.push('.');
    }
    crate::log!("warp-cli connect failed: {why}");
    *REFUSAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
    false
}

/// The user-facing message for the last refusal, if any (and clears it).
pub fn take_refusal() -> Option<String> {
    REFUSAL.lock().unwrap_or_else(|e| e.into_inner()).take().map(|why| {
        format!("WARP said: {why} If you haven't yet, open the Cloudflare WARP app once and accept its terms. If its setup can't reach Cloudflare on this network, do that once on your phone's hotspot.")
    })
}
pub fn disconnect() { cmd(&["disconnect"]); }

/// Waits up to `seconds` for "Connected"; gives up early (false) once `stop()` is true.
pub fn wait_connected(seconds: u32, stop: &dyn Fn() -> bool) -> bool {
    for _ in 0..seconds.saturating_mul(2) {
        if stop() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
        if status().as_deref() == Some("Connected") {
            return true;
        }
    }
    false
}

/// Disconnects and waits up to `seconds` for WARP to say so; asks once more if it doesn't.
/// True once it reads "Disconnected" (or WARP isn't answering at all).
pub fn disconnect_and_wait(seconds: u32) -> bool {
    for attempt in 0..2 {
        disconnect();
        for _ in 0..seconds.saturating_mul(2) {
            match status().as_deref() {
                Some("Disconnected") | None => return true,
                _ => std::thread::sleep(Duration::from_millis(500)),
            }
        }
        if attempt == 0 {
            crate::log!("WARP still not disconnected after {seconds} s; asking again");
        }
    }
    false
}

/// Known-good first, then other IP:port pairs Cloudflare serves WireGuard on.
pub fn candidates() -> Vec<String> {
    let mut list: Vec<String> = vec!["188.114.97.1:854".into(), "188.114.98.1:500".into()];
    let ips = ["188.114.97.1", "188.114.98.1", "188.114.99.1", "188.114.96.1"];
    let ports = [854, 500, 2408, 1701, 4500, 880, 894, 908, 939, 987, 1018, 1074, 2371, 3138, 4177, 5279, 7103, 8742];
    for port in ports {
        for ip in ips {
            let ep = format!("{ip}:{port}");
            if !list.contains(&ep) {
                list.push(ep);
            }
        }
    }
    list
}

/// Tries candidates over WireGuard until one connects; leaves WARP connected on it. If none
/// does (or `stop()` turns true), removes the override and disconnects, so WARP is never left
/// trying an address that doesn't answer. `progress(i, endpoint)` before each try.
/// The tunnel protocol stays WireGuard (the endpoints tried are WireGuard ones).
pub fn find_endpoint(max_tries: usize, progress: &mut dyn FnMut(usize, &str), stop: &dyn Fn() -> bool) -> Option<String> {
    cmd(&["tunnel", "protocol", "set", "WireGuard"]);
    for (i, ep) in candidates().iter().take(max_tries).enumerate() {
        if stop() {
            crate::log!("WARP endpoint search stopped");
            break;
        }
        progress(i + 1, ep);
        cmd(&["disconnect"]);
        cmd(&["tunnel", "endpoint", "set", ep]);
        if !connect() {
            // WARP itself refused (not set up, or another problem): no endpoint will help.
            break;
        }
        if wait_connected(14, stop) {
            crate::log!("WARP connected via {ep}");
            return Some(ep.clone());
        }
        crate::log!("WARP endpoint {ep} did not connect");
    }
    cmd(&["disconnect"]);
    cmd(&["tunnel", "endpoint", "reset"]);
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_list() {
        let c = candidates();
        assert_eq!(c[0], "188.114.97.1:854");
        assert_eq!(c[1], "188.114.98.1:500");
        assert_eq!(c[2], "188.114.98.1:854");
        assert_eq!(c.len(), 4 * 18);
        let mut d = c.clone();
        d.sort();
        d.dedup();
        assert_eq!(d.len(), c.len());
    }

    #[test]
    fn parses_status() {
        assert_eq!(parse_status(r#"{"status":"Connected"}"#).as_deref(), Some("Connected"));
        assert_eq!(parse_status("note: x\n{\"status\": \"Disconnected\", \"reason\": \"Manual\"}\n").as_deref(), Some("Disconnected"));
        assert_eq!(parse_status("Error: daemon not running"), None);
        assert_eq!(parse_status(r#"{"other":1}"#), None);
    }

    #[test]
    fn parses_endpoint() {
        let out = "Merged settings:\n(user set)\tOverride WARP endpoint: 188.114.97.1:854\nMode: WarpWithDnsOverHttps\n";
        assert_eq!(parse_endpoint(out).as_deref(), Some("188.114.97.1:854"));
        assert_eq!(parse_endpoint("Mode: Warp\n"), None);
        assert_eq!(parse_endpoint("Override WARP endpoint:   \n"), None);
    }

    #[test]
    fn parses_mode() {
        let out = "Merged settings:\n(user set)\tOverride WARP endpoint: 188.114.97.1:854\n(default)\tMode: WarpWithDnsOverHttps\n";
        assert_eq!(parse_mode(out).as_deref(), Some("WarpWithDnsOverHttps"));
        assert_eq!(parse_mode("Mode: Warp\n").as_deref(), Some("Warp"));
        assert_eq!(parse_mode("Nothing here\n"), None);
        for m in ["Warp", "WarpWithDnsOverHttps", "WarpWithDnsOverTls", "TunnelOnly"] {
            assert!(full_tunnel(Some(m)), "{m}");
        }
        for m in ["DnsOverHttps", "DnsOverTls", "WarpProxy on port 40000"] {
            assert!(!full_tunnel(Some(m)), "{m}");
        }
        assert!(!full_tunnel(None));
    }
}

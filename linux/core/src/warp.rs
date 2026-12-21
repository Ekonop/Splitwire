//! Cloudflare WARP control through the official `warp-svc` / `warp-cli` client.
//!
//! Two things make the Linux integration different from Windows:
//!   * there is a real system daemon, so "is it installed" and "is it usable" are separate
//!     questions (`warp-svc` may be installed but stopped);
//!   * only a full tunnel routes other hosts (LAN clients) through WARP. `WarpProxy` /
//!     `TunnelOnly` would leave LAN clients unprotected, so they are reported, never
//!     silently accepted.
//!
//! The endpoint search is the upstream state machine, unchanged in order and timing, made
//! testable by taking a `WarpRunner` and explicit tick counts.

use crate::platform::WarpService;
pub use splitwire_shared::warp_endpoints::SearchEnd;
use splitwire_shared::warp_endpoints::{
    candidates, full_tunnel, is_connected, parse_endpoint, parse_mode, parse_protocol,
    parse_registration, parse_status, Registration,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const INTERFACE: &str = "CloudflareWARP";

/// Abstracts `warp-cli` so the search state machine can be unit-tested without a tunnel.
pub trait WarpRunner: Send + Sync {
    fn run(&self, args: &[&str]) -> (i32, String);
    fn label(&self) -> String {
        "warp-cli".into()
    }
}

pub struct WarpCli {
    pub bin: PathBuf,
    pub accept_tos: bool,
}

impl WarpCli {
    pub fn new(bin: PathBuf) -> WarpCli {
        WarpCli {
            bin,
            accept_tos: true,
        }
    }
}

impl WarpRunner for WarpCli {
    fn run(&self, args: &[&str]) -> (i32, String) {
        let mut cmd = Command::new(&self.bin);
        if self.accept_tos {
            cmd.arg("--accept-tos");
        }
        cmd.args(args);
        cmd.stdout(std::process::Stdio::piped());
        cmd.stderr(std::process::Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => return (-1, e.to_string()),
        };
        // rotate-keys talks to the Cloudflare API and can stall on a filtered
        // network; every other subcommand should answer immediately.
        let limit = if args.join(" ").contains("rotate-keys") {
            std::time::Duration::from_secs(120)
        } else {
            std::time::Duration::from_secs(30)
        };
        let started = std::time::Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let mut text = String::new();
                    if let Some(mut out) = child.stdout.take() {
                        let _ = std::io::Read::read_to_string(&mut out, &mut text);
                    }
                    if let Some(mut err) = child.stderr.take() {
                        let _ = std::io::Read::read_to_string(&mut err, &mut text);
                    }
                    return (status.code().unwrap_or(-1), text);
                }
                Ok(None) if started.elapsed() > limit => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return (
                        124,
                        format!("{} {} timed out", self.label(), args.join(" ")),
                    );
                }
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(50)),
                Err(e) => return (-1, e.to_string()),
            }
        }
    }

    fn label(&self) -> String {
        self.bin.display().to_string()
    }
}

fn ok(r: &dyn WarpRunner, args: &[&str]) -> Result<String, String> {
    let (code, out) = r.run(args);
    if code == 0 {
        Ok(out)
    } else {
        Err(format!(
            "{} {} failed ({code}): {}",
            r.label(),
            args.join(" "),
            out.trim()
        ))
    }
}

pub fn status(r: &dyn WarpRunner) -> String {
    let (code, out) = r.run(&["-j", "status"]);
    let s = if code == 0 {
        parse_status(&out)
    } else {
        String::new()
    };
    if s.is_empty() {
        let (_, text) = r.run(&["status"]);
        parse_status(&text)
    } else {
        s
    }
}

pub fn settings(r: &dyn WarpRunner) -> String {
    r.run(&["settings"]).1
}

pub fn mode(r: &dyn WarpRunner) -> Option<String> {
    parse_mode(&settings(r))
}

pub fn protocol(r: &dyn WarpRunner) -> Option<String> {
    parse_protocol(&settings(r))
}

pub fn endpoint(r: &dyn WarpRunner) -> Option<String> {
    parse_endpoint(&settings(r))
}

pub fn registration(r: &dyn WarpRunner) -> Registration {
    let (_, out) = r.run(&["registration", "show"]);
    parse_registration(&out)
}

pub fn is_full_tunnel(r: &dyn WarpRunner) -> bool {
    mode(r).as_deref().map(full_tunnel).unwrap_or(false)
}

pub fn connect(r: &dyn WarpRunner) -> Result<(), String> {
    ok(r, &["connect"]).map(|_| ())
}

pub fn disconnect(r: &dyn WarpRunner) -> Result<(), String> {
    // A disconnect when already off is a success, not an error.
    let (code, out) = r.run(&["disconnect"]);
    if code == 0 || out.to_lowercase().contains("not connected") {
        Ok(())
    } else {
        Err(format!("warp-cli disconnect failed: {}", out.trim()))
    }
}

pub fn set_protocol_wireguard(r: &dyn WarpRunner) -> Result<(), String> {
    ok(r, &["tunnel", "protocol", "set", "WireGuard"]).map(|_| ())
}

pub fn set_mode_warp(r: &dyn WarpRunner) -> Result<(), String> {
    ok(r, &["mode", "warp"]).map(|_| ())
}

pub fn set_endpoint(r: &dyn WarpRunner, ep: &str) -> Result<(), String> {
    ok(r, &["tunnel", "endpoint", "set", ep]).map(|_| ())
}

pub fn reset_endpoint(r: &dyn WarpRunner) -> Result<(), String> {
    ok(r, &["tunnel", "endpoint", "reset"]).map(|_| ())
}

/// `warp-cli registration new`. On a filtered network this is exactly the call that hangs or
/// is reset, which is why the caller surfaces `needs_registration` instead of retrying.
pub fn register(r: &dyn WarpRunner) -> Result<Registration, String> {
    ok(r, &["registration", "new"])?;
    let reg = registration(r);
    if reg.registered {
        Ok(reg)
    } else {
        Err("warp-cli registration new reported success but no registration is present".into())
    }
}

/// What `ensure_wireguard_key` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyStep {
    /// The registration already has a WireGuard key (or cannot be read).
    NotNeeded,
    /// WARP replaced its MASQUE key with a WireGuard one.
    Rekeyed,
    /// The key is still a MASQUE one: replacing it failed (usually the API is blocked here).
    Failed(String),
}

/// New installs of WARP register with an ECDSA P-256 key, which only MASQUE uses. Setting the
/// protocol to WireGuard does not change the key: WARP keeps dialing MASQUE, and the WireGuard
/// endpoints Splitwire tries never answer. `tunnel rotate-keys` mints a Curve25519 key, but it
/// needs Cloudflare's API, which the networks this feature exists for usually block.
pub fn ensure_wireguard_key(r: &dyn WarpRunner) -> KeyStep {
    if !registration(r).is_masque {
        return KeyStep::NotNeeded;
    }
    let _ = disconnect(r);
    if let Err(e) = set_protocol_wireguard(r) {
        return KeyStep::Failed(e);
    }
    if !protocol(r)
        .as_deref()
        .is_some_and(|p| p.eq_ignore_ascii_case("WireGuard"))
    {
        return KeyStep::Failed("WARP did not switch its protocol to WireGuard".into());
    }
    let (code, out) = r.run(&["tunnel", "rotate-keys"]);
    // Its exit code is not trusted: read the key itself.
    for _ in 0..5 {
        if !registration(r).is_masque {
            return KeyStep::Rekeyed;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let why = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let why = why
        .trim_start_matches("Error:")
        .trim()
        .trim_end_matches('.');
    let why = if why.is_empty() {
        format!("warp-cli exit code {code}")
    } else {
        why.chars().take(140).collect::<String>()
    };
    KeyStep::Failed(why)
}

/// Where WARP's service log is; overridable for tests.
fn service_log() -> PathBuf {
    std::env::var_os("SPLITWIRE_WARP_LOG")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/log/cloudflare-warp/cfwarp_service_log.txt"))
}

fn service_log_mark() -> Option<u64> {
    std::fs::metadata(service_log()).ok().map(|m| m.len())
}

/// Which protocols WARP dialed in these log lines: (MASQUE, WireGuard). The protocol is a field
/// of the tracing span, under names that change between WARP versions, so the field is matched.
fn dialed_protocols(log: &str) -> (bool, bool) {
    let (mut masque, mut wireguard) = (false, false);
    for field in ["{protocol=\"", "{primary=\""] {
        for (at, _) in log.match_indices(field) {
            let value = log[at + field.len()..].split('"').next().unwrap_or("");
            masque |= value.eq_ignore_ascii_case("masque");
            wireguard |= value.eq_ignore_ascii_case("wireguard");
        }
    }
    (masque, wireguard)
}

/// True if, since `mark`, WARP dialed MASQUE and never WireGuard.
fn dialed_only_masque_since(mark: Option<u64>) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    const MAX: u64 = 2 << 20;
    let Some(mark) = mark else { return false };
    let Ok(mut file) = std::fs::File::open(service_log()) else {
        return false;
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    let start = if mark <= len {
        mark.max(len.saturating_sub(MAX))
    } else {
        len.saturating_sub(MAX)
    };
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(MAX).read_to_end(&mut bytes).is_err()
    {
        return false;
    }
    dialed_protocols(&String::from_utf8_lossy(&bytes)) == (true, false)
}

fn version(r: &dyn WarpRunner) -> Option<String> {
    let (code, out) = r.run(&["--version"]);
    if code != 0 {
        return None;
    }
    out.split_whitespace()
        .find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit()))
        .map(str::to_string)
}

/// Adds a range to WARP's split-tunnel list (i.e. excludes it from the tunnel). Idempotent.
pub fn add_exclusion(r: &dyn WarpRunner, range: &str) -> Result<bool, String> {
    let (_, list) = r.run(&["tunnel", "ip", "list"]);
    if list
        .split_whitespace()
        .any(|w| w.trim_end_matches(',') == range)
    {
        return Ok(false);
    }
    ok(r, &["tunnel", "ip", "add-range", range])?;
    Ok(true)
}

pub fn remove_exclusion(r: &dyn WarpRunner, range: &str) -> Result<bool, String> {
    let (_, list) = r.run(&["tunnel", "ip", "list"]);
    if !list
        .split_whitespace()
        .any(|w| w.trim_end_matches(',') == range)
    {
        return Ok(false);
    }
    ok(r, &["tunnel", "ip", "remove-range", range])?;
    Ok(true)
}

/// Waits for a target status. Returns false on timeout or stop.
fn wait_for(
    r: &dyn WarpRunner,
    want_connected: bool,
    ticks: usize,
    tick_ms: u64,
    stop: &AtomicBool,
) -> bool {
    for _ in 0..ticks {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        let s = status(r);
        if is_connected(&s) == want_connected {
            return true;
        }
        if tick_ms > 0 {
            std::thread::sleep(Duration::from_millis(tick_ms));
        }
    }
    false
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct SearchProgress {
    pub phase: String,
    pub tried: usize,
    pub total: usize,
    pub endpoint: String,
    pub message: String,
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct SearchOutcome {
    pub end: SearchEnd,
    pub endpoint: Option<String>,
    pub tried: usize,
}

// -- The route WARP lands on -------------------------------------------------------------------
//
// Ported from upstream `windows/core/src/warp.rs`: after a connect with an endpoint override,
// time the tunnel, and while the route is slower than one already seen, switch the endpoint
// away and straight back and reconnect. The endpoint the user chose stays.

/// Connects WARP makes at most to find a fast route (the first included).
pub const ROUTE_TRIES: usize = 8;
const ROUTE_SAMPLES: usize = 3;
const ROUTE_BUDGET: Duration = Duration::from_secs(60);
const ROUTE_MEMORY_S: u64 = 24 * 3600;
const NEAR_MS: u32 = 50;
const FORGET_AFTER: usize = 5;

/// The tunnel's round trip and the Cloudflare city it exits in ("SIN").
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
pub struct Route {
    pub ms: u32,
    pub colo: Option<String>,
}

/// The city in a Cloudflare reply: the suffix of its "CF-RAY: ...-SIN" header, else the
/// "colo=" line of /cdn-cgi/trace.
fn parse_colo(reply: &str) -> Option<String> {
    let ray = reply.lines().find_map(|l| {
        let (name, value) = l.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("cf-ray")
            .then(|| value.trim().rsplit_once('-').map(|(_, c)| c.to_string()))?
    });
    ray.or_else(|| {
        reply
            .lines()
            .find_map(|l| l.strip_prefix("colo="))
            .map(|c| c.trim().to_string())
    })
    .filter(|c| !c.is_empty() && c.len() <= 5 && c.chars().all(|ch| ch.is_ascii_alphanumeric()))
}

/// Times the route WARP is on now: None if Cloudflare's edge can't be reached through it.
pub fn measure_route() -> Option<Route> {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};
    let addr: SocketAddr = "1.1.1.1:80".parse().ok()?;
    let timeout = Duration::from_secs(3);
    let mut best: Option<Duration> = None;
    let mut colo = None;
    std::thread::sleep(Duration::from_millis(500));
    for i in 0..6 {
        let started = std::time::Instant::now();
        let Ok(mut s) = TcpStream::connect_timeout(&addr, timeout) else {
            continue;
        };
        let took = started.elapsed();
        best = Some(best.map_or(took, |b| b.min(took)));
        if i == 5 || (colo.is_none() && i >= 1) {
            let _ = s.set_read_timeout(Some(timeout));
            let _ = s.set_write_timeout(Some(timeout));
            let req = b"GET /cdn-cgi/trace HTTP/1.1\r\nHost: 1.1.1.1\r\nConnection: close\r\n\r\n";
            let mut reply = Vec::new();
            if s.write_all(req).is_ok() {
                let mut buf = [0u8; 2048];
                while reply.len() < 8192 {
                    match s.read(&mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => reply.extend_from_slice(&buf[..n]),
                    }
                    if reply.windows(4).any(|w| w == b"\r\n\r\n") {
                        break;
                    }
                }
            }
            colo = parse_colo(&String::from_utf8_lossy(&reply)).or(colo);
        }
    }
    best.map(|b| Route {
        ms: u32::try_from(b.as_millis()).unwrap_or(u32::MAX),
        colo,
    })
}

/// As good as the best route seen: within 15 % (and 10 ms, for noise) of its round trip.
fn as_good(ms: u32, best: u32) -> bool {
    u64::from(ms) <= u64::from(best) * 115 / 100 + 10
}

/// The cities seen, each with its fastest round trip, from this run and remembered ones.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
struct Seen {
    cities: Vec<(String, u32)>,
    unknown: Option<u32>,
    here: Vec<String>,
}

impl Seen {
    fn add(&mut self, r: &Route) {
        let Some(c) = &r.colo else {
            self.unknown = Some(self.unknown.map_or(r.ms, |u| u.min(r.ms)));
            return;
        };
        match self.cities.iter_mut().find(|(k, _)| k == c) {
            Some(e) => e.1 = e.1.min(r.ms),
            None => self.cities.push((c.clone(), r.ms)),
        }
        if !self.here.contains(c) {
            self.here.push(c.clone());
        }
    }

    fn best(&self) -> Option<u32> {
        self.cities.iter().map(|e| e.1).chain(self.unknown).min()
    }

    fn speed(&self, r: &Route) -> u32 {
        r.colo
            .as_ref()
            .and_then(|c| self.cities.iter().find(|(k, _)| k == c))
            .map_or(r.ms, |e| e.1)
    }

    fn drop_unreached(&mut self) {
        let here = self.here.clone();
        self.cities.retain(|(k, _)| here.contains(k));
    }

    fn to_text(&self, now: u64) -> String {
        let mut t = format!("{now}\n");
        for (c, ms) in &self.cities {
            t.push_str(&format!("{c} {ms}\n"));
        }
        t
    }

    fn from_text(text: &str, now: u64) -> Seen {
        let mut lines = text.lines();
        let Some(saved) = lines.next().and_then(|l| l.trim().parse::<u64>().ok()) else {
            return Seen::default();
        };
        if saved > now || now - saved > ROUTE_MEMORY_S {
            return Seen::default();
        }
        let cities = lines.filter_map(|l| {
            let (c, ms) = l.trim().split_once(' ')?;
            let ok =
                !c.is_empty() && c.len() <= 5 && c.chars().all(|ch| ch.is_ascii_alphanumeric());
            ok.then_some((c.to_string(), ms.trim().parse().ok()?))
        });
        Seen {
            cities: cities.collect(),
            ..Seen::default()
        }
    }
}

fn forget_unreached(draws: usize, stopped: bool) -> bool {
    !stopped && draws >= FORGET_AFTER
}

fn route_text(r: &Route) -> String {
    format!(
        "{} ms via {}",
        r.ms,
        r.colo.as_deref().unwrap_or("an unknown city")
    )
}

/// Keep the route of connect `i` (1-based), `r`, already added to `seen`.
fn keep_route(i: usize, r: &Route, seen: &Seen, best_before: Option<u32>) -> bool {
    let best = seen.best().unwrap_or(r.ms);
    let good = as_good(seen.speed(r), best);
    if r.colo.is_none() {
        let clearly = best_before.is_some_and(|b| u64::from(r.ms) * 100 <= u64::from(b) * 80);
        return clearly || (i >= ROUTE_SAMPLES && good);
    }
    good && (seen.cities.len() >= 2 || i >= ROUTE_SAMPLES)
}

/// Like `wait_for`, but takes a plain stop callback so the route code can share it.
fn wait_until(
    r: &dyn WarpRunner,
    want: bool,
    ticks: usize,
    tick_ms: u64,
    stop: &dyn Fn() -> bool,
) -> bool {
    for _ in 0..ticks {
        if stop() {
            return false;
        }
        if is_connected(&status(r)) == want {
            return true;
        }
        std::thread::sleep(Duration::from_millis(tick_ms));
    }
    !stop() && is_connected(&status(r)) == want
}

/// Reconnects WARP on a new route: off, the endpoint changed to another candidate and straight
/// back to `endpoint` (WARP then takes a new local port), on. Err if WARP refused to connect,
/// or its endpoint didn't go back.
fn reroll(r: &dyn WarpRunner, wanted: &str, stop: &dyn Fn() -> bool) -> Result<bool, String> {
    let _ = disconnect(r);
    let _ = wait_until(r, false, 10, 500, stop);
    let away = candidates()
        .into_iter()
        .find(|c| c != wanted)
        .unwrap_or_default();
    let _ = set_endpoint(r, &away);
    let mut back = None;
    for _ in 0..2 {
        let _ = set_endpoint(r, wanted);
        back = endpoint(r);
        if back.as_deref() == Some(wanted) {
            break;
        }
    }
    if back.as_deref() != Some(wanted) {
        return Err(format!(
            "WARP's endpoint reads {back:?} after putting back {wanted}"
        ));
    }
    connect(r)?;
    Ok(wait_until(r, true, 60, 500, stop))
}

/// WARP is connected (in full-tunnel mode): unless its route is near (`NEAR_MS`) or
/// `keep_route` takes it, reroll and look again, at most `ROUTE_TRIES` connects and
/// `ROUTE_BUDGET` in all. `progress(i)` (2-based) before each reconnect.
pub fn settle_route(
    r: &dyn WarpRunner,
    routes_file: &Path,
    progress: &mut dyn FnMut(usize),
    stop: &dyn Fn() -> bool,
) -> Result<Option<Route>, String> {
    if !(is_connected(&status(r)) && is_full_tunnel(r)) {
        return Ok(None);
    }
    // Rerolling sets the endpoint, so only where it is already set (by the search).
    let Some(endpoint) = endpoint(r) else {
        return Ok(None);
    };
    let Some(mut now) = measure_route() else {
        eprintln!("WARP route: Cloudflare's edge didn't answer through the tunnel; not measured");
        return Ok(None);
    };
    if now.ms <= NEAR_MS {
        eprintln!("WARP route: {} (near; keeping it)", route_text(&now));
        return Ok(Some(now));
    }
    let mut seen = Seen::from_text(
        &std::fs::read_to_string(routes_file).unwrap_or_default(),
        crate::now(),
    );
    if !seen.cities.is_empty() {
        let known: Vec<String> = seen
            .cities
            .iter()
            .map(|(c, ms)| format!("{c} {ms} ms"))
            .collect();
        eprintln!("WARP route: remembered {}", known.join(", "));
    }
    let started = std::time::Instant::now();
    let mut kept;
    let mut i = 1;
    loop {
        let before = seen.best();
        seen.add(&now);
        kept = keep_route(i, &now, &seen, before);
        let slower = !as_good(seen.speed(&now), seen.best().unwrap_or(now.ms));
        eprintln!(
            "WARP route: {} (connect {i} of {ROUTE_TRIES}){}",
            route_text(&now),
            if kept {
                "; keeping it"
            } else if slower {
                "; slower than one seen, trying again"
            } else {
                "; trying another"
            }
        );
        if kept || i == ROUTE_TRIES || stop() {
            break;
        }
        if started.elapsed() > ROUTE_BUDGET {
            eprintln!("WARP route: out of time after {i} connects");
            break;
        }
        i += 1;
        progress(i);
        // It was connected a moment ago: a reconnect that doesn't come up gets a second go
        // rather than leaving WARP off.
        let mut up = false;
        for _ in 0..2 {
            up = reroll(r, &endpoint, stop)?;
            if up || stop() {
                break;
            }
            eprintln!(
                "WARP route: reconnect {i} did not come up (last status: {}); once more",
                status(r)
            );
        }
        if stop() {
            break;
        }
        if !up {
            return Err(format!(
                "WARP did not connect again (last status: {})",
                status(r)
            ));
        }
        match measure_route() {
            Some(r) => now = r,
            None => {
                eprintln!("WARP route: not measured on connect {i}; keeping it");
                return Ok(None);
            }
        }
    }
    if !kept {
        eprintln!(
            "WARP route: keeping {} without a faster one",
            route_text(&now)
        );
        if forget_unreached(i, stop()) {
            seen.drop_unreached();
        }
    }
    if let Err(e) = std::fs::write(routes_file, seen.to_text(crate::now())) {
        eprintln!(
            "could not save the WARP routes in {}: {e}",
            routes_file.display()
        );
    }
    Ok(Some(now))
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn route_pieces() {
        let trace = "fl=12f\nh=1.1.1.1\nip=104.28.1.2\nts=1.2\nvisit_scheme=http\ncolo=SIN\nsliver=none\nwarp=on\n";
        assert_eq!(parse_colo(trace).as_deref(), Some("SIN"));
        assert_eq!(parse_colo("HTTP/1.1 403 Forbidden\r\n\r\n"), None);
        assert_eq!(parse_colo("colo=\n"), None);
        let redirect = "HTTP/1.1 301 Moved Permanently\r\nServer: cloudflare\r\nLocation: https://1.1.1.1/cdn-cgi/trace\r\nCF-RAY: a644195988a3dc97-CCU\r\n\r\n<html>";
        assert_eq!(parse_colo(redirect).as_deref(), Some("CCU"));
        assert!(as_good(90, 140));
        assert!(!as_good(140, 90));
        assert!(as_good(100, 92) && as_good(110, 100) && !as_good(130, 100));
        let route = |ms: u32, c: &str| Route {
            ms,
            colo: (!c.is_empty()).then(|| c.to_string()),
        };
        let run = |memory: &Seen, routes: &[Route]| -> Vec<bool> {
            let mut seen = memory.clone();
            routes
                .iter()
                .enumerate()
                .map(|(k, r)| {
                    let before = seen.best();
                    seen.add(r);
                    keep_route(k + 1, r, &seen, before)
                })
                .collect()
        };
        let none = Seen::default();
        assert_eq!(
            run(&none, &[route(133, "MRS"), route(85, "SIN")]),
            [false, true]
        );
        assert_eq!(
            run(
                &none,
                &[route(133, "MRS"), route(134, "MRS"), route(135, "MRS")]
            ),
            [false, false, true]
        );
        assert_eq!(
            run(&none, &[route(177, "MRS"), route(135, "MRS")]),
            [false, false]
        );
        assert_eq!(
            run(
                &none,
                &[route(84, "SIN"), route(160, "MRS"), route(129, "SIN")]
            ),
            [false, false, true]
        );
        assert_eq!(
            run(
                &none,
                &[
                    route(88, "SIN"),
                    route(132, "MRS"),
                    route(140, "MRS"),
                    route(135, "MRS")
                ]
            ),
            [false, false, false, false]
        );
        let text = "1000\nSIN 84\nMRS 133\n";
        let memory = Seen::from_text(text, 1000 + 3600);
        assert_eq!(
            memory.cities,
            [("SIN".to_string(), 84), ("MRS".to_string(), 133)]
        );
        assert_eq!(run(&memory, &[route(97, "SIN")]), [true]);
        assert_eq!(
            run(
                &memory,
                &[route(140, "MRS"), route(150, "MRS"), route(90, "SIN")]
            ),
            [false, false, true]
        );
        assert_eq!(run(&memory, &[route(60, "BOM")]), [true]);
        assert!(Seen::from_text(text, 1000 + ROUTE_MEMORY_S + 1)
            .cities
            .is_empty());
        assert!(Seen::from_text(text, 999).cities.is_empty());
        assert!(Seen::from_text("x\nSIN 84\n", 1000).cities.is_empty());
        assert_eq!(
            Seen::from_text("1000\nSIN 84\nbad line\nA-B 3\n", 1000).cities,
            [("SIN".to_string(), 84)]
        );
        let mut s = memory.clone();
        s.add(&route(81, "SIN"));
        assert_eq!(
            Seen::from_text(&s.to_text(5000), 5000).cities,
            [("SIN".to_string(), 81), ("MRS".to_string(), 133)]
        );
        s.drop_unreached();
        assert_eq!(s.cities, [("SIN".to_string(), 81)]);
        assert!(forget_unreached(FORGET_AFTER, false) && forget_unreached(ROUTE_TRIES, false));
        assert!(!forget_unreached(FORGET_AFTER - 1, false) && !forget_unreached(ROUTE_TRIES, true));
        assert_eq!(
            run(&none, &[route(140, ""), route(145, ""), route(138, "")]),
            [false, false, true]
        );
        assert_eq!(run(&none, &[route(140, ""), route(100, "")]), [false, true]);
        assert_eq!(
            run(&none, &[route(90, ""), route(140, ""), route(150, "")]),
            [false, false, false]
        );
    }
}

/// The upstream endpoint hunt. Saves the old override, forces WireGuard, tries the candidate
/// list in order (18 s each), and restores the old override if nothing connects.
pub fn search(
    r: &dyn WarpRunner,
    limit: usize,
    try_ticks: usize,
    tick_ms: u64,
    stop: &AtomicBool,
    progress: &mut dyn FnMut(SearchProgress),
) -> SearchOutcome {
    let total = limit.min(candidates().len());
    let prior = endpoint(r);
    let mut tried = 0usize;

    let restore = |r: &dyn WarpRunner| match &prior {
        Some(ep) => {
            let _ = set_endpoint(r, ep);
        }
        None => {
            let _ = reset_endpoint(r);
        }
    };

    // WireGuard is required: MASQUE over UDP is exactly what these networks block.
    if !protocol(r)
        .as_deref()
        .map(|p| p.to_lowercase().contains("wireguard"))
        .unwrap_or(false)
    {
        if let Err(e) = set_protocol_wireguard(r) {
            return SearchOutcome {
                end: SearchEnd::Refused(e),
                endpoint: None,
                tried,
            };
        }
        let p = protocol(r).unwrap_or_default();
        if !p.to_lowercase().contains("wireguard") {
            return SearchOutcome {
                end: SearchEnd::DialsMasque(Some(p)),
                endpoint: None,
                tried,
            };
        }
    }

    let mut masque_tries = 0usize;
    for ep in candidates().into_iter().take(total) {
        if stop.load(Ordering::Relaxed) {
            restore(r);
            return SearchOutcome {
                end: SearchEnd::Stopped,
                endpoint: None,
                tried,
            };
        }
        tried += 1;
        progress(SearchProgress {
            phase: "trying".into(),
            tried,
            total,
            endpoint: ep.clone(),
            message: format!("Trying other addresses: {tried} of {total}"),
        });
        let _ = disconnect(r);
        let _ = wait_for(r, false, 10, tick_ms, stop);
        if let Err(e) = set_endpoint(r, &ep) {
            restore(r);
            return SearchOutcome {
                end: SearchEnd::Refused(e),
                endpoint: None,
                tried,
            };
        }
        let mark = service_log_mark();
        if let Err(e) = connect(r) {
            restore(r);
            return SearchOutcome {
                end: SearchEnd::Refused(e),
                endpoint: None,
                tried,
            };
        }
        if wait_for(r, true, try_ticks, tick_ms, stop) {
            progress(SearchProgress {
                phase: "connected".into(),
                tried,
                total,
                endpoint: ep.clone(),
                message: format!("Connected through {ep}"),
            });
            return SearchOutcome {
                end: SearchEnd::Connected,
                endpoint: Some(ep),
                tried,
            };
        }
        if stop.load(Ordering::Relaxed) {
            continue;
        }
        // WARP can accept the WireGuard setting and still dial MASQUE (a MASQUE key). Every
        // other endpoint would fail the same way; two tries in a row settle it.
        if dialed_only_masque_since(mark) {
            masque_tries += 1;
        } else {
            masque_tries = 0;
        }
        if masque_tries == 2 {
            let v = version(r);
            restore(r);
            return SearchOutcome {
                end: SearchEnd::DialsMasque(v),
                endpoint: None,
                tried,
            };
        }
    }
    restore(r);
    SearchOutcome {
        end: SearchEnd::NoneWorked(tried),
        endpoint: None,
        tried,
    }
}

/// The search ends in `Connected` on success; callers can also just check the endpoint.
pub fn succeeded(outcome: &SearchOutcome) -> bool {
    outcome.endpoint.is_some()
}

#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct WarpReport {
    pub installed: bool,
    pub bin: Option<String>,
    pub daemon_active: bool,
    pub daemon_state: String,
    pub status: String,
    pub connected: bool,
    pub mode: Option<String>,
    pub full_tunnel: bool,
    pub protocol: Option<String>,
    pub endpoint: Option<String>,
    pub registration: Registration,
    pub interface: String,
    pub distro: String,
    pub install_hint: String,
}

pub fn distro() -> String {
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("ID=") {
            return v.trim_matches('"').to_string();
        }
    }
    "unknown".into()
}

pub fn install_hint(id: &str) -> String {
    let deb = "curl -fsSL https://pkg.cloudflareclient.com/pubkey.gpg | sudo gpg --yes --dearmor -o /usr/share/keyrings/cloudflare-warp-archive-keyring.gpg\n\
echo \"deb [signed-by=/usr/share/keyrings/cloudflare-warp-archive-keyring.gpg] https://pkg.cloudflareclient.com/ $(. /etc/os-release && echo $VERSION_CODENAME) main\" | sudo tee /etc/apt/sources.list.d/cloudflare-client.list\n\
sudo apt update && sudo apt install cloudflare-warp";
    let dnf = "sudo sh ~/.local/lib/splitwire/get-warp.sh   # adds Cloudflare's repo; on a new Fedora it pins the newest release Cloudflare builds WARP for\n# (or manually: sudo dnf install cloudflare-warp after adding https://pkg.cloudflareclient.com/)";
    let arch = "sudo pacman -S cloudflare-warp-bin   # AUR helper, or build https://aur.archlinux.org/packages/cloudflare-warp-bin";
    match id {
        "ubuntu" | "debian" | "linuxmint" | "pop" | "raspbian" => deb.to_string(),
        "fedora" | "rhel" | "centos" | "rocky" | "almalinux" => dnf.to_string(),
        "arch" | "manjaro" | "endeavouros" | "cachyos" | "garuda" => arch.to_string(),
        _ => "Install Cloudflare WARP: https://developers.cloudflare.com/warp-client/get-started/linux/".to_string(),
    }
}

pub fn daemon_state() -> (bool, String) {
    let out = Command::new("systemctl")
        .args(["is-active", "warp-svc"])
        .output();
    match out {
        Ok(o) => {
            let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
            (
                o.status.success() && s == "active",
                if s.is_empty() { "unknown".into() } else { s },
            )
        }
        Err(e) => (false, e.to_string()),
    }
}

pub fn report(bin: Option<PathBuf>) -> WarpReport {
    let id = distro();
    let (daemon_active, daemon_state) = daemon_state();
    let installed = bin.is_some();
    let (status, mode, protocol, endpoint, registration, connected, full) = if let Some(bin) = &bin
    {
        let cli = WarpCli::new(bin.clone());
        let status = status(&cli);
        let mode = mode(&cli);
        let full = mode.as_deref().map(full_tunnel).unwrap_or(false);
        let connected = is_connected(&status);
        (
            status,
            mode,
            protocol(&cli),
            endpoint(&cli),
            registration(&cli),
            connected,
            full,
        )
    } else {
        (
            String::new(),
            None,
            None,
            None,
            Registration {
                registered: false,
                public_key: None,
                is_masque: false,
                account_type: None,
                device_id: None,
            },
            false,
            false,
        )
    };
    WarpReport {
        installed,
        bin: bin.map(|p| p.display().to_string()),
        daemon_active,
        daemon_state,
        status,
        connected,
        mode,
        full_tunnel: full,
        protocol,
        endpoint,
        registration,
        interface: std::env::var("SPLITWIRE_WARP_IFACE").unwrap_or_else(|_| INTERFACE.to_string()),
        distro: id.clone(),
        install_hint: install_hint(&id),
    }
}

/// `WarpService` is what the engine depends on; `WarpCli` is the production implementation.
impl WarpService for WarpCli {
    fn registered(&self) -> bool {
        registration(self).registered
    }
    fn full_tunnel(&self) -> bool {
        is_full_tunnel(self)
    }
    fn status(&self) -> String {
        status(self)
    }
    fn interface(&self) -> String {
        std::env::var("SPLITWIRE_WARP_IFACE").unwrap_or_else(|_| INTERFACE.to_string())
    }
}

/// Test double: a stateful fake that behaves like a network where only `good` endpoints work.
#[cfg(test)]
pub struct FakeWarp {
    pub good: Vec<String>,
    pub protocol: std::sync::Mutex<String>,
    pub endpoint: std::sync::Mutex<Option<String>>,
    pub connected: std::sync::Mutex<bool>,
    pub prior: Option<String>,
    pub calls: std::sync::Mutex<Vec<String>>,
}

#[cfg(test)]
impl FakeWarp {
    pub fn new(good: &[&str], prior: Option<&str>) -> FakeWarp {
        FakeWarp {
            good: good.iter().map(|s| s.to_string()).collect(),
            protocol: std::sync::Mutex::new("MASQUE".into()),
            endpoint: std::sync::Mutex::new(None),
            connected: std::sync::Mutex::new(false),
            prior: prior.map(|s| s.to_string()),
            calls: std::sync::Mutex::new(Vec::new()),
        }
    }
}

#[cfg(test)]
impl WarpRunner for FakeWarp {
    fn run(&self, args: &[&str]) -> (i32, String) {
        self.calls.lock().unwrap().push(args.join(" "));
        let joined = args.join(" ");
        match joined.as_str() {
            "-j status" => {
                let connected = *self.connected.lock().unwrap();
                let status = if connected { "Connected" } else { "Disconnected" };
                (0, format!("{{\"status\":\"{status}\"}}"))
            }
            "settings" => {
                let p = self.protocol.lock().unwrap().clone();
                let e = self.endpoint.lock().unwrap().clone().or_else(|| self.prior.clone());
                let mut s = format!("Mode: Warp\nWARP tunnel protocol: {p}\n");
                if let Some(e) = e {
                    s.push_str(&format!("Override WARP endpoint: {e}\n"));
                }
                (0, s)
            }
            "registration show" => (0, "Account type: Free\nPublic key: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n".into()),
            "tunnel protocol set WireGuard" => {
                *self.protocol.lock().unwrap() = "WireGuard".into();
                (0, String::new())
            }
            "disconnect" => {
                *self.connected.lock().unwrap() = false;
                (0, String::new())
            }
            "connect" => {
                let ep = self.endpoint.lock().unwrap().clone();
                if let Some(ep) = ep {
                    if self.good.contains(&ep) {
                        *self.connected.lock().unwrap() = true;
                        return (0, String::new());
                    }
                }
                (0, String::new())
            }
            s if s.starts_with("tunnel endpoint set ") => {
                let ep = s.trim_start_matches("tunnel endpoint set ").to_string();
                *self.endpoint.lock().unwrap() = Some(ep);
                (0, String::new())
            }
            "tunnel endpoint reset" => {
                *self.endpoint.lock().unwrap() = None;
                (0, String::new())
            }
            "tunnel ip list" => (0, String::new()),
            _ => (0, String::new()),
        }
    }
    fn label(&self) -> String {
        "fake-warp".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_connects_and_keeps_winner() {
        let fake = FakeWarp::new(&["188.114.97.1:2408"], Some("1.1.1.1:2408"));
        let stop = AtomicBool::new(false);
        let mut seen = Vec::new();
        let out = search(&fake, 16, 2, 0, &stop, &mut |p| seen.push(p));
        assert_eq!(out.endpoint.as_deref(), Some("188.114.97.1:2408"));
        assert!(out.tried >= 3);
        assert!(seen
            .iter()
            .any(|p| p.message.contains("Trying other addresses")));
        assert!(seen.iter().any(|p| p.phase == "connected"));
        assert!(is_full_tunnel(&fake));
        assert!(fake
            .calls
            .lock()
            .unwrap()
            .iter()
            .any(|c| c == "tunnel protocol set WireGuard"));
    }

    #[test]
    fn search_restores_prior_endpoint_when_nothing_works() {
        let fake = FakeWarp::new(&[], Some("1.1.1.1:2408"));
        let stop = AtomicBool::new(false);
        let out = search(&fake, 3, 1, 0, &stop, &mut |_| {});
        assert!(matches!(out.end, SearchEnd::NoneWorked(3)));
        assert_eq!(
            fake.endpoint.lock().unwrap().as_deref(),
            Some("1.1.1.1:2408")
        );
    }

    #[test]
    fn search_stops_promptly() {
        let fake = FakeWarp::new(&[], None);
        let stop = AtomicBool::new(true);
        let out = search(&fake, 16, 1, 0, &stop, &mut |_| {});
        assert!(matches!(out.end, SearchEnd::Stopped));
        assert_eq!(out.tried, 0);
        assert!(fake.endpoint.lock().unwrap().is_none());
    }

    #[test]
    fn masque_registration_is_rekeyed() {
        use std::sync::atomic::AtomicBool as Flag;
        struct R {
            keyed: Flag,
            protocol: std::sync::Mutex<String>,
        }
        impl WarpRunner for R {
            fn run(&self, args: &[&str]) -> (i32, String) {
                match args.join(" ").as_str() {
                    "registration show" => {
                        let key = if self.keyed.load(Ordering::Relaxed) {
                            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
                        } else {
                            "3059301306072a8648ce3d020106082a8648ce3d03010703420004"
                        };
                        (0, format!("Account type: Free\nPublic key: {key}\n"))
                    }
                    "settings" => (
                        0,
                        format!(
                            "Mode: Warp\nWARP tunnel protocol: {}\n",
                            self.protocol.lock().unwrap()
                        ),
                    ),
                    "tunnel protocol set WireGuard" => {
                        *self.protocol.lock().unwrap() = "WireGuard".into();
                        (0, String::new())
                    }
                    "tunnel rotate-keys" => {
                        self.keyed.store(true, Ordering::Relaxed);
                        (0, String::new())
                    }
                    "disconnect" => (0, String::new()),
                    _ => (0, String::new()),
                }
            }
            fn label(&self) -> String {
                "fake".into()
            }
        }
        let fake = R {
            keyed: Flag::new(false),
            protocol: std::sync::Mutex::new("MASQUE".into()),
        };
        assert_eq!(ensure_wireguard_key(&fake), KeyStep::Rekeyed);
        assert!(registration(&fake).public_key.as_deref().unwrap().len() == 64);
    }

    #[test]
    fn masque_key_that_cannot_be_replaced_is_reported() {
        struct R;
        impl WarpRunner for R {
            fn run(&self, args: &[&str]) -> (i32, String) {
                match args.join(" ").as_str() {
                    "registration show" => (
                        0,
                        "Account type: Free\nPublic key: 3059301306072a8648ce3d020106082a8648ce3d03010703420004\n".into(),
                    ),
                    "settings" => (0, "Mode: Warp\nWARP tunnel protocol: WireGuard\n".into()),
                    "tunnel rotate-keys" => (1, "Error: Failed to communicate with the WARP API".into()),
                    _ => (0, String::new()),
                }
            }
            fn label(&self) -> String {
                "fake".into()
            }
        }
        match ensure_wireguard_key(&R) {
            KeyStep::Failed(why) => assert!(why.contains("WARP API")),
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn exclusions_are_idempotent() {
        struct R;
        impl WarpRunner for R {
            fn run(&self, args: &[&str]) -> (i32, String) {
                match args.join(" ").as_str() {
                    "tunnel ip list" => (0, "10.42.0.0/24\n".into()),
                    _ => (0, String::new()),
                }
            }
        }
        assert!(!add_exclusion(&R, "10.42.0.0/24").unwrap());
        assert!(remove_exclusion(&R, "10.42.0.0/24").unwrap());
    }

    #[test]
    fn hint_per_distro() {
        assert!(install_hint("cachyos").contains("cloudflare-warp-bin"));
        assert!(install_hint("ubuntu").contains("apt install"));
        assert!(install_hint("fedora").contains("dnf"));
    }
}

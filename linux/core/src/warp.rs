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
use std::path::PathBuf;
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
    let dnf = "sudo dnf install cloudflare-warp   # or add Cloudflare's repo first: https://pkg.cloudflareclient.com/";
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

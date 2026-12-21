//! The lifecycle engine shared by the CLI, the daemon and the tray.
//!
//! Invariants:
//!   * a start either reaches `On` with a working tunnel/proxy or rolls every side effect back;
//!   * stop is idempotent and is also the crash path, so it never assumes in-memory handles
//!     exist — the pidfile and the proxy snapshot are the sources of truth;
//!   * no health check runs without an explicit tunnel route.

use crate::byedpi::{self, Byedpi};
use crate::config::{self, Settings};
use crate::diagnostics;
use crate::health::{self, HealthReport};
use crate::paths::LinuxPaths;
use crate::platform::{Autostart, DesktopProxy, PlatformProxy, ProxyApply, XdgAutostart};
use crate::state::{ApiError, EventBus, Phase, RuntimeState, WarpProgress};
use crate::update;
use crate::warp::{self, KeyStep, SearchEnd, WarpCli};
use serde::Serialize;
use serde_json::{json, Value};
use splitwire_shared::probe::Route;
use splitwire_shared::warp_endpoints::{candidates, is_connected, MAX_TRIES, TRY_SECONDS};
use std::net::{IpAddr, Ipv4Addr, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub mod codes {
    pub const NEEDS_REGISTRATION: &str = "needs_registration";
    pub const WARP_NOT_INSTALLED: &str = "warp_not_installed";
    pub const WARP_SERVICE_INACTIVE: &str = "warp_service_inactive";
    pub const WARP_REFUSED: &str = "warp_refused";
    pub const WARP_NOT_FULL_TUNNEL: &str = "warp_not_full_tunnel";
    pub const MASQUE_FALLBACK: &str = "masque_fallback";
    pub const NO_ENDPOINT: &str = "no_endpoint";
    pub const CIADPI_NOT_INSTALLED: &str = "ciadpi_not_installed";
    pub const CIADPI_FAILED: &str = "ciadpi_failed";
    pub const PORT_IN_USE: &str = "port_in_use";
    pub const NO_TUNNEL: &str = "no_tunnel";
    pub const INVALID_SETTING: &str = "invalid_setting";
    pub const BUSY: &str = "busy";
    pub const INTERNAL: &str = "internal";
}

#[derive(Clone, Debug, Serialize)]
pub struct Error {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

impl Error {
    pub fn new(code: &str, message: impl Into<String>) -> Error {
        Error {
            code: code.to_string(),
            message: message.into(),
            hint: None,
        }
    }
    pub fn with_hint(code: &str, message: impl Into<String>, hint: impl Into<String>) -> Error {
        Error {
            code: code.to_string(),
            message: message.into(),
            hint: Some(hint.into()),
        }
    }
    pub fn api(&self) -> ApiError {
        ApiError {
            code: self.code.clone(),
            message: self.message.clone(),
            hint: self.hint.clone(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.hint {
            Some(h) => write!(f, "{}: {}\n{}", self.code, self.message, h),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

pub struct Engine {
    pub paths: LinuxPaths,
    settings: Arc<Mutex<Settings>>,
    state: Arc<Mutex<RuntimeState>>,
    bus: Arc<EventBus>,
    pac: Mutex<Option<Arc<splitwire_shared::pac::PacServer>>>,
    ciadpi: Mutex<Option<Byedpi>>,
    warp_bin: Option<PathBuf>,
    proxy: DesktopProxy,
    health_stop: Mutex<Arc<AtomicBool>>,
    health_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// Serializes start/stop/register so two callers cannot race the proxy snapshot or spawn
    /// competing ciadpi processes.
    lifecycle: Mutex<()>,
    /// Set by stop (and daemon shutdown) to abort a running endpoint hunt before teardown.
    cancel: Arc<AtomicBool>,
    /// One update check at a time; the request runs on its own thread.
    update_running: Arc<AtomicBool>,
}

fn map_io(e: impl std::fmt::Display) -> Error {
    Error::new(codes::INTERNAL, e.to_string())
}

impl Engine {
    pub fn new(paths: LinuxPaths) -> Result<Engine> {
        paths.ensure().map_err(map_io)?;
        let mut settings = Settings::load(&paths.settings_file());
        let warp_bin = paths.warp_cli();
        let proxy = DesktopProxy::new(paths.clone());
        let state = Arc::new(Mutex::new(RuntimeState::default()));
        let bus = Arc::new(EventBus::default());

        // A snapshot can only be stale when no daemon is live; otherwise a CLI `status` in a
        // second process would happily restore the proxy the daemon is using.
        let mut recovered = false;
        if !daemon_running(&paths) {
            // A SIGKILLed daemon cannot run its stop path; the next launch is the recovery point.
            if let Some(bin) = paths.ciadpi() {
                byedpi::sweep_orphans(&bin);
                byedpi::stop_from_pidfile(&bin, &paths.ciadpi_pidfile());
            }
            match proxy.recover() {
                Ok(true) => recovered = true,
                Ok(false) => {}
                Err(e) => {
                    bus.publish("proxy_recover_failed", e, RuntimeState::default());
                }
            }
        }

        // A daemon that died mid-start can leave exclusions behind. Only clean them when no
        // daemon is live, so a status query cannot race the running one.
        if !daemon_running(&paths) && !settings.exclude_ranges.is_empty() {
            if let Some(bin) = warp_bin.clone() {
                let cli = WarpCli::new(bin);
                for range in &settings.exclude_ranges {
                    let _ = warp::remove_exclusion(&cli, range);
                }
            }
            settings.exclude_ranges.clear();
            let _ = config::save_to(&paths.settings_file(), &settings);
        }

        let engine = Engine {
            paths,
            settings: Arc::new(Mutex::new(settings)),
            state,
            bus,
            pac: Mutex::new(None),
            ciadpi: Mutex::new(None),
            warp_bin,
            proxy,
            health_stop: Mutex::new(Arc::new(AtomicBool::new(false))),
            health_thread: Mutex::new(None),
            lifecycle: Mutex::new(()),
            cancel: Arc::new(AtomicBool::new(false)),
            update_running: Arc::new(AtomicBool::new(false)),
        };
        if recovered {
            engine.publish(
                "recovered",
                "restored proxy settings left behind by an earlier run",
            );
        }
        Ok(engine)
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn state(&self) -> RuntimeState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn bus(&self) -> Arc<EventBus> {
        self.bus.clone()
    }

    pub fn warp_bin(&self) -> Option<PathBuf> {
        self.warp_bin.clone()
    }

    pub fn warp_cli(&self) -> Option<WarpCli> {
        self.warp_bin.clone().map(WarpCli::new)
    }

    fn publish(&self, kind: &str, message: impl Into<String>) {
        let st = self.state();
        self.bus.publish(kind, message, st);
    }

    fn mutate_state(&self, f: impl FnOnce(&mut RuntimeState)) -> RuntimeState {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut st);
        st.updated_at = crate::now();
        st.clone()
    }

    fn save_state(&self) {
        let st = self.state();
        if let Err(e) = config::save_to(&self.paths.state_file(), &st) {
            self.bus.publish("state_save_failed", e.to_string(), st);
        }
    }

    fn set_subsystem_failed(&self, target: &str, err: &Error) {
        let st = self.mutate_state(|s| {
            if target == "warp" {
                s.warp_phase = Phase::Failed;
            } else {
                s.bypass_phase = Phase::Failed;
            }
            s.recompute_overall();
            let mapped = err.api();
            if target == "warp" {
                s.warp_error = Some(mapped);
            } else {
                s.bypass_error = Some(mapped);
            }
            s.sync_error();
        });
        self.save_state();
        self.bus.publish("failed", err.to_string(), st);
    }

    fn save_settings(&self, s: &Settings) -> Result<()> {
        s.save(&self.paths.settings_file()).map_err(map_io)
    }

    /// Status is a pure read apart from refreshing WARP facts, so `splitwire-cli status` and
    /// the tray can call it at any time.
    pub fn status(&self) -> Value {
        let mut st = self.state();
        let report = warp::report(self.warp_bin.clone());
        if let Some(cli) = self.warp_cli() {
            st.warp_status = warp::status(&cli);
            st.warp_full_tunnel = warp::is_full_tunnel(&cli);
            st.warp_protocol = warp::protocol(&cli);
            if let Some(ep) = warp::endpoint(&cli) {
                st.endpoint = Some(ep);
            }
        }
        let bind = st.bind.as_deref().unwrap_or("127.0.0.1");
        let ciadpi_running = self.ciadpi.lock().map(|c| c.is_some()).unwrap_or(false)
            || (matches!(st.bypass_phase, Phase::On)
                && byedpi::port_listening_on(bind, st.socks_port));
        let settings = self.settings();
        let defaults = Settings::default();
        let lan_range = if settings.exclude_lan {
            lan_range(settings.lan_bind.as_deref())
        } else {
            None
        };
        let stale = self.proxy.stale();
        json!({
            "state": st,
            "settings": settings,
            "defaults": {
                "flags": defaults.flags,
                "sites": defaults.sites,
                "routed": defaults.routed,
                "routed_count": defaults.routed.len(),
                "only_routed": defaults.only_routed,
                "socks_port": defaults.socks_port,
                "pac_port": defaults.pac_port,
                "desktop_proxy": defaults.desktop_proxy,
                "proxy_mode": defaults.proxy_mode,
                "exclude_lan": defaults.exclude_lan,
                "find_endpoint": defaults.find_endpoint,
                "prefer_wireguard": defaults.prefer_wireguard,
                "health_seconds": defaults.health_seconds,
            },
            "warp": report,
            "problem": warp_problem(&st, &report),
            "bypass_problem": bypass_problem(&st),
            "proxy": {
                "backend": self.proxy.backend(),
                "stale": stale,
                "pac_url": st.pac_url,
                "socks_proxy": st.socks_proxy,
            },
            "network": diagnostics::network(&report, lan_range, settings.lan_bind.clone()),
            "endpoint_candidates": candidates().len(),
            "warp_candidates": candidates(),
            "ciadpi_running": ciadpi_running,
            "daemon_running": daemon_running(&self.paths),
            "autostart": XdgAutostart::new(self.paths.clone()).installed(),
            "logs": {
                "dir": self.paths.logs_dir().display().to_string(),
                "daemon": self.paths.log_file().display().to_string(),
                "ciadpi": self.paths.ciadpi_log().display().to_string(),
                "settings": self.paths.settings_file().display().to_string(),
                "state": self.paths.state_file().display().to_string(),
            },
            "version": env!("CARGO_PKG_VERSION"),
            "update_checks": settings.update_checks,
            "update": update::update_to_show(&settings),
            "pid": std::process::id(),
        })
    }

    /// Asks GitHub whether a newer release exists, on a background thread. With `force` false
    /// the daily cadence and the hourly retry after a failed try are respected.
    pub fn check_for_update(&self, force: bool) {
        let settings = self.settings();
        if !settings.update_checks {
            return;
        }
        let now = crate::now();
        if !force
            && (update::recent(now, settings.update_checked_at, update::EVERY_S)
                || update::recent(now, settings.update_tried_at, update::RETRY_S))
        {
            return;
        }
        if self.update_running.swap(true, Ordering::SeqCst) {
            return;
        }
        let settings = self.settings.clone();
        let paths = self.paths.clone();
        let bus = self.bus.clone();
        let state = self.state.clone();
        let running = self.update_running.clone();
        std::thread::spawn(move || {
            {
                let mut s = settings.lock().unwrap_or_else(|e| e.into_inner());
                s.update_tried_at = crate::now();
                let _ = config::save_to(&paths.settings_file(), &*s);
            }
            let latest = update::fetch_latest();
            let message = {
                let mut s = settings.lock().unwrap_or_else(|e| e.into_inner());
                s.update_tried_at = crate::now();
                if let Some(v) = &latest {
                    s.update_checked_at = crate::now();
                    s.latest_version = Some(v.clone());
                }
                let _ = config::save_to(&paths.settings_file(), &*s);
                match latest {
                    Some(v) => format!("newest release is {v}"),
                    None => "could not reach GitHub".to_string(),
                }
            };
            running.store(false, Ordering::SeqCst);
            let st = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
            bus.publish("update", message, st);
        });
    }

    /// Hides the update banner for the version currently known.
    pub fn dismiss_update(&self) -> Result<Value> {
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        s.dismissed_version = s.latest_version.clone();
        let snapshot = s.clone();
        let _ = self.save_settings(&s);
        drop(s);
        self.publish("settings", "dismissed update");
        Ok(json!({ "settings": snapshot }))
    }

    pub fn start(&self, mode: &str) -> Result<Value> {
        if mode != "warp" && mode != "bypass" && mode != "both" {
            return Err(Error::new(
                codes::INVALID_SETTING,
                "mode must be \"warp\", \"bypass\", or \"both\"",
            ));
        }
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        self.cancel.store(false, Ordering::SeqCst);
        let settings = self.settings();
        settings
            .validate()
            .map_err(|e| Error::new(codes::INVALID_SETTING, e))?;

        let want_warp = mode == "warp" || mode == "both";
        let want_bypass = mode == "bypass" || mode == "both";

        if want_warp {
            let st = self.state();
            if matches!(st.warp_phase, Phase::On | Phase::Starting) {
                self.stop_warp_locked();
            }
            self.mutate_state(|s| {
                s.warp_phase = Phase::Starting;
                s.recompute_overall();
                s.warp_error = None;
                s.warp_progress = None;
                s.sync_error();
                s.health = None;
                s.warp_full_tunnel = false;
            });
            self.publish("phase", "starting warp");
            if let Err(e) = self.start_warp(&settings) {
                self.cleanup_warp();
                self.set_subsystem_failed("warp", &e);
                return Err(e);
            }
            let st = self.mutate_state(|s| {
                s.warp_phase = Phase::On;
                s.recompute_overall();
                if s.started_at.is_none() {
                    s.started_at = Some(crate::now());
                }
            });
            self.save_state();
            self.bus.publish("phase", "on (warp)", st);
        }

        if want_bypass {
            let st = self.state();
            if matches!(st.bypass_phase, Phase::On | Phase::Starting) || st.ciadpi_pid.is_some() {
                self.stop_bypass_locked();
            }
            self.mutate_state(|s| {
                s.bypass_phase = Phase::Starting;
                s.recompute_overall();
                s.bypass_error = None;
                s.sync_error();
                s.health = None;
            });
            self.publish("phase", "starting bypass");
            if let Err(e) = self.start_bypass(&settings) {
                self.cleanup_bypass();
                self.set_subsystem_failed("bypass", &e);
                return Err(e);
            }
            let st = self.mutate_state(|s| {
                s.bypass_phase = Phase::On;
                s.recompute_overall();
                if s.started_at.is_none() {
                    s.started_at = Some(crate::now());
                }
            });
            self.save_state();
            self.bus.publish("phase", "on (bypass)", st);
        }

        self.start_health();
        Ok(self.status())
    }

    fn start_warp(&self, settings: &Settings) -> Result<()> {
        let bin = self.warp_bin.clone().ok_or_else(|| {
            Error::with_hint(
                codes::WARP_NOT_INSTALLED,
                "the official Cloudflare WARP client is not installed",
                warp::install_hint(&warp::distro()),
            )
        })?;
        let cli = WarpCli::new(bin);
        let (active, state) = warp::daemon_state();
        if !active {
            return Err(Error::with_hint(
                codes::WARP_SERVICE_INACTIVE,
                format!("warp-svc is {state}, so warp-cli cannot connect"),
                "sudo systemctl enable --now warp-svc",
            ));
        }
        if let Err(e) = warp::set_mode_warp(&cli) {
            return Err(Error::with_hint(
                codes::WARP_REFUSED,
                format!("could not select WARP's full-tunnel mode: {e}"),
                "warp-cli --accept-tos mode warp",
            ));
        }
        let reg = warp::registration(&cli);
        if !reg.registered {
            return Err(Error::with_hint(
                codes::NEEDS_REGISTRATION,
                "Cloudflare WARP has no registration, and the current network appears to block the registration API",
                "Run `splitwire-cli register` once on an unfiltered network (or `warp-cli --accept-tos registration new`).",
            ));
        }
        // New WARP installs register with a MASQUE (P-256) key. Setting the protocol to
        // WireGuard does not change it, and WARP keeps dialing MASQUE against endpoints that
        // only answer WireGuard. Re-key first; that needs Cloudflare's API, which may be
        // blocked on exactly the networks this is for.
        if reg.is_masque {
            self.publish(
                "warp_key",
                "WARP's key is MASQUE-only; requesting a WireGuard key",
            );
            match warp::ensure_wireguard_key(&cli) {
                KeyStep::Rekeyed => self.publish(
                    "warp_key",
                    "WARP now holds a WireGuard key; continuing",
                ),
                KeyStep::Failed(why) => {
                    return Err(Error::with_hint(
                        codes::MASQUE_FALLBACK,
                        format!(
                            "WARP's registration only has a MASQUE key, so WARP keeps dialing MASQUE instead of WireGuard ({why})"
                        ),
                        "Cloudflare's API is blocked here, so the key cannot be replaced. Connect this machine once through an unfiltered network (phone hotspot), then run `splitwire-cli register` (or `warp-cli --accept-tos tunnel rotate-keys`) to mint a WireGuard key.",
                    ))
                }
                KeyStep::NotNeeded => {}
            }
        }
        if settings.prefer_wireguard {
            if let Err(e) = warp::set_protocol_wireguard(&cli) {
                return Err(Error::with_hint(
                    codes::WARP_REFUSED,
                    e,
                    "Check `warp-cli --accept-tos settings`.",
                ));
            }
            if let Some(p) = warp::protocol(&cli) {
                if !p.to_lowercase().contains("wireguard") {
                    return Err(Error::with_hint(
                        codes::MASQUE_FALLBACK,
                        format!("WARP switched to {p}; only a WireGuard full tunnel can carry LAN traffic"),
                        "warp-cli --accept-tos tunnel protocol set WireGuard",
                    ));
                }
            }
        }

        // Exclude the LAN before connecting so clients keep management access.
        if settings.exclude_lan {
            if let Some(range) = lan_range(settings.lan_bind.as_deref()) {
                match warp::add_exclusion(&cli, &range) {
                    Ok(true) => {
                        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
                        if !s.exclude_ranges.contains(&range) {
                            s.exclude_ranges.push(range.clone());
                        }
                        let _ = self.save_settings(&s);
                        self.publish(
                            "warp_route",
                            format!("excluded {range} from the WARP tunnel"),
                        );
                    }
                    Ok(false) => {}
                    Err(e) => self.publish("warp_route", format!("could not exclude {range}: {e}")),
                }
            }
        }

        let ep = if settings.find_endpoint {
            let started = crate::now();
            let mut last_tried = 0usize;
            let mut last_message = String::new();
            let outcome = warp::search(
                &cli,
                MAX_TRIES,
                (TRY_SECONDS * 2) as usize,
                500,
                &self.cancel,
                &mut |p| {
                    // Remaining worst case plus the connect/wait allowance for the current try.
                    let remaining = (p.total.saturating_sub(p.tried) as u64) * TRY_SECONDS;
                    let estimate_s = remaining + TRY_SECONDS;
                    let progress = WarpProgress {
                        phase: p.phase.clone(),
                        tried: p.tried,
                        total: p.total,
                        endpoint: p.endpoint.clone(),
                        message: p.message.clone(),
                        started_at: Some(started),
                        estimate_s,
                    };
                    let changed = p.tried != last_tried || p.message != last_message;
                    let st = self.mutate_state(|s| {
                        s.endpoint = Some(p.endpoint.clone());
                        s.warp_progress = Some(progress);
                    });
                    if changed {
                        last_tried = p.tried;
                        last_message = p.message.clone();
                        self.bus.publish("warp_progress", p.message, st);
                    }
                },
            );
            // Record the terminal state of the hunt even when it failed, for the panel's
            // "tried N of M" copy.
            let outcome_end = match &outcome.end {
                SearchEnd::Connected => (
                    "connected",
                    format!(
                        "Connected through {}",
                        outcome.endpoint.clone().unwrap_or_default()
                    ),
                ),
                SearchEnd::Stopped => ("stopped", "The endpoint search was stopped".into()),
                SearchEnd::Refused(e) => ("failed", format!("Endpoint search refused: {e}")),
                SearchEnd::DialsMasque(p) => (
                    "failed",
                    format!(
                        "WARP asked for {} instead of WireGuard",
                        p.clone().unwrap_or_else(|| "MASQUE".into())
                    ),
                ),
                SearchEnd::NoneWorked(n) => (
                    "failed",
                    format!("None of the {n} candidate endpoints completed a WireGuard handshake"),
                ),
            };
            let _ = self.mutate_state(|s| {
                let (tried, total) = s
                    .warp_progress
                    .as_ref()
                    .map(|p| (p.tried, p.total))
                    .unwrap_or((outcome.tried, MAX_TRIES));
                let mut p = s.warp_progress.take().unwrap_or_default();
                p.phase = outcome_end.0.into();
                p.tried = tried;
                p.total = total;
                p.message = outcome_end.1.clone();
                p.estimate_s = 0;
                if outcome_end.0 == "failed" {
                    p.endpoint.clear();
                }
                s.warp_progress = Some(p);
            });
            match outcome.end {
                SearchEnd::Connected => outcome.endpoint,
                SearchEnd::Stopped => return Err(Error::new(codes::WARP_REFUSED, "endpoint search was stopped")),
                SearchEnd::Refused(e) => return Err(Error::new(codes::WARP_REFUSED, e)),
                SearchEnd::DialsMasque(p) => {
                    return Err(Error::with_hint(
                        codes::MASQUE_FALLBACK,
                        format!("WireGuard is unavailable; WARP wants {}", p.unwrap_or_else(|| "MASQUE".into())),
                        "warp-cli --accept-tos tunnel protocol set WireGuard",
                    ))
                }
                SearchEnd::NoneWorked(n) => {
                    return Err(Error::with_hint(
                        codes::NO_ENDPOINT,
                        format!("none of {n} candidate endpoints completed a WireGuard handshake"),
                        "Retry later, or try `splitwire-cli probe` to see which endpoints are reachable.",
                    ))
                }
            }
        } else {
            warp::connect(&cli).map_err(|e| Error::new(codes::WARP_REFUSED, e))?;
            if !wait_status(&cli, true, 50) {
                return Err(Error::new(
                    codes::WARP_REFUSED,
                    "WARP did not reach Connected within 25 s",
                ));
            }
            warp::endpoint(&cli)
        };

        if !warp::is_full_tunnel(&cli) {
            return Err(Error::with_hint(
                codes::WARP_NOT_FULL_TUNNEL,
                "WARP is running in proxy/tunnel-only mode; LAN clients would bypass it",
                "warp-cli --accept-tos mode warp",
            ));
        }
        self.mutate_state(|s| {
            s.endpoint = ep.clone();
            s.warp_status = warp::status(&cli);
            s.warp_full_tunnel = true;
            s.warp_protocol = warp::protocol(&cli);
            s.bind = None;
            s.pac_url = None;
            s.socks_proxy = None;
            s.http_proxy = None;
            s.https_proxy = None;
            s.desktop_backend = self.proxy.backend().to_string();
        });

        // Upstream's faster-route step: after connecting through an endpoint override, time the
        // tunnel and reconnect (endpoint away and back) while the route is slower than one seen.
        let routes_file = self.paths.state.join("warp_routes.txt");
        let stop = || self.cancel.load(Ordering::SeqCst);
        let started = crate::now();
        let route = warp::settle_route(
            &cli,
            &routes_file,
            &mut |i| {
                let msg = format!(
                    "Checking for a faster route: {i} of {}",
                    warp::ROUTE_TRIES
                );
                let st = self.mutate_state(|s| {
                    if let Some(p) = s.warp_progress.as_mut() {
                        p.phase = "route".into();
                        p.message = msg.clone();
                        p.estimate_s = 0;
                    } else {
                        s.warp_progress = Some(WarpProgress {
                            phase: "route".into(),
                            message: msg.clone(),
                            endpoint: ep.clone().unwrap_or_default(),
                            started_at: Some(started),
                            ..WarpProgress::default()
                        });
                    }
                });
                self.bus.publish("warp_progress", msg, st);
            },
            &stop,
        )
        .map_err(|e| {
            Error::with_hint(
                codes::WARP_REFUSED,
                e,
                "WARP reconnected to find a faster route and did not come back. Turn WARP on again.",
            )
        })?;
        self.mutate_state(|s| {
            s.warp_route = route;
            if let Some(p) = s.warp_progress.as_mut() {
                p.phase = "connected".into();
                p.message = format!(
                    "Connected through {}",
                    ep.clone().unwrap_or_else(|| "WARP".into())
                );
                p.estimate_s = 0;
            }
        });
        Ok(())
    }

    fn start_bypass(&self, settings: &Settings) -> Result<()> {
        let bin = self.paths.ciadpi().ok_or_else(|| {
            Error::with_hint(
                codes::CIADPI_NOT_INSTALLED,
                "ciadpi (ByeDPI) is not installed",
                "Run linux/scripts/build-ciadpi.sh, or install a splitwire package that bundles it.",
            )
        })?;
        // Anything left by a crash is ours; clear it before taking the port.
        byedpi::sweep_orphans(&bin);
        byedpi::stop_from_pidfile(&bin, &self.paths.ciadpi_pidfile());

        let bind_ip: Ipv4Addr = match settings.lan_bind.as_deref() {
            Some(s) => s.parse().map_err(|_| {
                Error::new(codes::INVALID_SETTING, "lan_bind is not an IPv4 address")
            })?,
            None => Ipv4Addr::LOCALHOST,
        };
        if !byedpi::port_free_on(&bind_ip.to_string(), settings.socks_port) {
            return Err(Error::new(
                codes::PORT_IN_USE,
                format!(
                    "{}:{} is already in use; choose another socks_port",
                    bind_ip, settings.socks_port
                ),
            ));
        }
        let engine = Byedpi::start(
            &bin,
            &bind_ip.to_string(),
            settings.socks_port,
            &settings.flags,
            &self.paths.ciadpi_log(),
            &self.paths.ciadpi_pidfile(),
        )
        .map_err(|e| {
            Error::with_hint(
                codes::CIADPI_FAILED,
                e,
                format!("See {}", self.paths.ciadpi_log().display()),
            )
        })?;

        let pac = match crate::pac::start_for(Some(bind_ip), settings.pac_port) {
            Ok(pac) => Arc::new(pac),
            Err(e) => {
                let _ = engine.stop(&self.paths.ciadpi_pidfile());
                return Err(Error::with_hint(
                    codes::PORT_IN_USE,
                    e,
                    format!("Choose another pac_port (currently {})", settings.pac_port),
                ));
            }
        };
        let domains = if settings.only_routed {
            settings.routed.clone()
        } else {
            Vec::new()
        };
        pac.update_for(Some(settings.socks_port), &domains, bind_ip);
        let pac_url = pac.url();
        let proxy_host = bind_ip.to_string();

        let mut applied_proxy = false;
        if settings.desktop_proxy {
            let ignore = vec![
                "localhost".to_string(),
                "127.0.0.0/8".to_string(),
                "10.0.0.0/8".to_string(),
                "172.16.0.0/12".to_string(),
                "192.168.0.0/16".to_string(),
                "::1".to_string(),
            ];
            let apply = if settings.proxy_mode == "socks" {
                ProxyApply::socks(&proxy_host, settings.socks_port, ignore)
            } else {
                ProxyApply::pac(&pac_url, ignore)
            };
            if let Err(e) = self.proxy.snapshot_and_apply(&apply) {
                pac.stop();
                let _ = engine.stop(&self.paths.ciadpi_pidfile());
                return Err(Error::with_hint(
                    codes::INTERNAL,
                    e,
                    "The desktop proxy was left unchanged or restored.",
                ));
            }
            applied_proxy = true;
        }

        let ciadpi_pid = engine.pid;
        *self.pac.lock().unwrap_or_else(|e| e.into_inner()) = Some(pac.clone());
        *self.ciadpi.lock().unwrap_or_else(|e| e.into_inner()) = Some(engine);
        self.mutate_state(|s| {
            s.ciadpi_pid = Some(ciadpi_pid);
            s.bind = Some(bind_ip.to_string());
            s.socks_port = settings.socks_port;
            s.pac_port = pac.port();
            s.pac_url = Some(pac_url.clone());
            s.socks_proxy = Some(format!("socks5h://{proxy_host}:{}", settings.socks_port));
            // ciadpi is SOCKS5-only; advertising it as an HTTP proxy makes HTTP clients fail.
            s.http_proxy = None;
            s.https_proxy = None;
            s.desktop_backend = self.proxy.backend().to_string();
            s.error = None;
        });
        if applied_proxy {
            self.publish("proxy", "desktop proxy configured (snapshot saved)");
        } else {
            self.publish(
                "proxy",
                "headless: desktop proxy untouched; use the PAC/SOCKS URL",
            );
        }
        Ok(())
    }

    /// Idempotent, and safe on a cold start: it only relies on files on disk.
    pub fn stop(&self) -> Result<Value> {
        self.stop_mode(None)
    }

    /// Stops a single subsystem (`"warp"` or `"bypass"`) or everything when `mode` is `None` / `"all"`.
    pub fn stop_mode(&self, mode: Option<&str>) -> Result<Value> {
        let stop_warp = matches!(mode, None | Some("all") | Some("warp"));
        let stop_bypass = matches!(mode, None | Some("all") | Some("bypass"));
        if !stop_warp && !stop_bypass {
            return Err(Error::new(
                codes::INVALID_SETTING,
                "stop mode must be \"warp\", \"bypass\", or \"all\"",
            ));
        }
        // Wake an in-flight endpoint hunt first, then wait for it to release the lifecycle lock.
        if stop_warp {
            self.cancel.store(true, Ordering::SeqCst);
        }
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());

        self.mutate_state(|s| {
            if stop_warp && s.warp_phase != Phase::Off {
                s.warp_phase = Phase::Stopping;
            }
            if stop_bypass && s.bypass_phase != Phase::Off {
                s.bypass_phase = Phase::Stopping;
            }
            s.recompute_overall();
        });
        self.publish("phase", "stopping");

        if stop_bypass {
            self.stop_bypass_locked();
        }
        if stop_warp {
            self.stop_warp_locked();
        }

        let still_active = {
            let s = self.state();
            s.warp_phase == Phase::On || s.bypass_phase == Phase::On
        };
        if !still_active {
            // Join the health loop only after the route is gone: a curl probe may be in flight for
            // up to 10 s and must not delay restoring the proxy or killing ciadpi.
            self.stop_health();
        }

        let st = self.mutate_state(|s| {
            if stop_bypass {
                s.bypass_phase = Phase::Off;
                s.bypass_error = None;
                s.ciadpi_pid = None;
                s.pac_url = None;
                s.socks_proxy = None;
                s.http_proxy = None;
                s.https_proxy = None;
                s.bind = None;
            }
            if stop_warp {
                s.warp_phase = Phase::Off;
                s.warp_error = None;
                s.warp_progress = None;
                s.warp_route = None;
                s.warp_full_tunnel = false;
            }
            s.recompute_overall();
            s.sync_error();
            if s.phase == Phase::Off {
                s.started_at = None;
                s.error = None;
                s.health = None;
            }
        });
        self.save_state();
        self.bus.publish(
            "phase",
            if st.phase == Phase::Off {
                "off"
            } else {
                "updated"
            },
            st,
        );
        Ok(self.status())
    }

    fn stop_bypass_locked(&self) {
        if let Some(pac) = self.pac.lock().unwrap_or_else(|e| e.into_inner()).take() {
            pac.update(None, &[]);
            pac.stop();
        }
        if let Some(engine) = self.ciadpi.lock().unwrap_or_else(|e| e.into_inner()).take() {
            if let Err(e) = engine.stop(&self.paths.ciadpi_pidfile()) {
                self.publish("stop_error", e);
            }
        }
        if let Some(bin) = self.paths.ciadpi() {
            byedpi::sweep_orphans(&bin);
            byedpi::stop_from_pidfile(&bin, &self.paths.ciadpi_pidfile());
        }
        if let Err(e) = self.proxy.restore() {
            self.publish("proxy_restore_failed", e);
        }
    }

    fn stop_warp_locked(&self) {
        let settings = self.settings();
        if let Some(cli) = self.warp_cli() {
            // Remove only the exclusions we added; a user's own split tunnel is untouched.
            for range in &settings.exclude_ranges {
                if let Err(e) = warp::remove_exclusion(&cli, range) {
                    self.publish("route_cleanup_failed", format!("{range}: {e}"));
                }
            }
            if let Err(e) = warp::disconnect(&cli) {
                self.publish("warp_disconnect_failed", e);
            }
        }
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        s.exclude_ranges.clear();
        let _ = self.save_settings(&s);
    }

    fn cleanup_bypass(&self) {
        self.stop_bypass_locked();
        self.mutate_state(|s| {
            s.ciadpi_pid = None;
            s.pac_url = None;
            s.socks_proxy = None;
            s.http_proxy = None;
            s.https_proxy = None;
            s.bind = None;
        });
    }

    fn cleanup_warp(&self) {
        self.stop_warp_locked();
        self.mutate_state(|s| {
            s.warp_full_tunnel = false;
        });
    }

    pub fn register(&self) -> Result<Value> {
        let _lifecycle = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        let cli = self.warp_cli().ok_or_else(|| {
            Error::with_hint(
                codes::WARP_NOT_INSTALLED,
                "Cloudflare WARP is not installed",
                warp::install_hint(&warp::distro()),
            )
        })?;
        self.publish("warp_registration", "requesting a new registration");
        let reg = warp::register(&cli).map_err(|e| {
            Error::with_hint(
                codes::NEEDS_REGISTRATION,
                format!("registration failed: {e}"),
                "Connect this machine to an unfiltered network once, then retry. Hotspot clients can then use the saved registration.",
            )
        })?;
        self.publish("warp_registration", "registered");
        if reg.is_masque {
            match warp::ensure_wireguard_key(&cli) {
                KeyStep::Rekeyed => self.publish("warp_key", "WARP now holds a WireGuard key"),
                KeyStep::NotNeeded => {}
                KeyStep::Failed(why) => {
                    return Err(Error::with_hint(
                        codes::MASQUE_FALLBACK,
                        format!("the new registration still has a MASQUE key ({why})"),
                        "Cloudflare's API must be reachable to mint a WireGuard key. Try again on an unfiltered network.",
                    ))
                }
            }
        }
        Ok(json!({ "registration": warp::registration(&cli) }))
    }

    /// Health checks are only allowed through a real tunnel. `Off` is an error by design: a
    /// direct probe would leak the very domains we are trying to protect.
    pub fn health(&self) -> Result<HealthReport> {
        let st = self.state();
        let bypass_on = st.bypass_phase == Phase::On
            || (st.bypass_phase == Phase::Off && st.mode == "bypass" && st.phase == Phase::On);
        let warp_on = st.warp_phase == Phase::On
            || (st.warp_phase == Phase::Off && st.mode == "warp" && st.phase == Phase::On);

        let route = if bypass_on {
            match st.bind.as_deref() {
                Some(host) if host != "127.0.0.1" => {
                    Route::SocksAt(host.to_string(), st.socks_port)
                }
                _ => Route::Socks(st.socks_port),
            }
        } else if warp_on {
            let ok = st.warp_full_tunnel
                && self
                    .warp_cli()
                    .map(|cli| is_connected(&warp::status(&cli)) && warp::is_full_tunnel(&cli))
                    .unwrap_or(false);
            if !ok {
                return Err(Error::with_hint(
                    codes::NO_TUNNEL,
                    "WARP is not connected as a full tunnel; refusing to leak a direct health check",
                    "warp-cli --accept-tos status",
                ));
            }
            let iface = std::env::var("SPLITWIRE_WARP_IFACE")
                .unwrap_or_else(|_| warp::INTERFACE.to_string());
            Route::Interface(iface)
        } else {
            return Err(Error::new(
                codes::NO_TUNNEL,
                "Splitwire is off; health checks only run through WARP or the local ciadpi proxy",
            ));
        };
        let settings = self.settings();
        let report = health::check(&settings.sites, &route);
        self.mutate_state(|s| s.health = Some(report.clone()));
        self.save_state();
        self.bus.publish("health", report.summary(), self.state());
        Ok(report)
    }

    fn start_health(&self) {
        self.stop_health();
        let stop = Arc::new(AtomicBool::new(false));
        *self.health_stop.lock().unwrap_or_else(|e| e.into_inner()) = stop.clone();
        let settings = self.settings();
        let state = self.state.clone();
        let bus = self.bus.clone();
        let interval = settings.health_seconds.max(10);
        let warp_bin = self.warp_bin.clone();
        let handle = std::thread::Builder::new()
            .name("splitwire-health".into())
            .spawn(move || {
                let mut first = true;
                while !stop.load(Ordering::Relaxed) {
                    let wait = if first { 3 } else { interval };
                    first = false;
                    let deadline = Instant::now() + Duration::from_secs(wait);
                    while Instant::now() < deadline {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                    let st = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    let bypass_on = st.bypass_phase == Phase::On
                        || (st.bypass_phase == Phase::Off
                            && st.mode == "bypass"
                            && st.phase == Phase::On);
                    let warp_on = st.warp_phase == Phase::On
                        || (st.warp_phase == Phase::Off
                            && st.mode == "warp"
                            && st.phase == Phase::On);
                    let route = if bypass_on {
                        match st.bind.as_deref() {
                            Some(host) if host != "127.0.0.1" => {
                                Route::SocksAt(host.to_string(), st.socks_port)
                            }
                            _ => Route::Socks(st.socks_port),
                        }
                    } else if warp_on
                        && st.warp_full_tunnel
                        && warp_bin
                            .as_ref()
                            .map(|bin| {
                                let cli = WarpCli::new(bin.clone());
                                is_connected(&warp::status(&cli)) && warp::is_full_tunnel(&cli)
                            })
                            .unwrap_or(false)
                    {
                        let iface = std::env::var("SPLITWIRE_WARP_IFACE")
                            .unwrap_or_else(|_| warp::INTERFACE.to_string());
                        Route::Interface(iface)
                    } else {
                        continue;
                    };
                    let report = health::check(&settings.sites, &route);
                    {
                        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                        s.health = Some(report.clone());
                        s.updated_at = crate::now();
                    }
                    let snapshot = state.lock().unwrap_or_else(|e| e.into_inner()).clone();
                    bus.publish("health", report.summary(), snapshot);
                }
            })
            .ok();
        *self.health_thread.lock().unwrap_or_else(|e| e.into_inner()) = handle;
    }

    fn stop_health(&self) {
        if let Some(stop) = self.health_stop.lock().ok().map(|g| g.clone()) {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(h) = self
            .health_thread
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            let _ = h.join();
        }
    }

    pub fn set(&self, key: &str, value: Value) -> Result<Value> {
        let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        match key {
            "flags" => {
                let flags = as_str(&value, key)?;
                byedpi::validate_flags(&flags)
                    .map_err(|e| Error::new(codes::INVALID_SETTING, e))?;
                s.flags = flags;
            }
            "sites" => s.sites = as_strings(&value, key)?,
            "routed" => s.routed = as_strings(&value, key)?,
            "only_routed" => s.only_routed = as_bool(&value, key)?,
            "socks_port" => s.socks_port = as_u16(&value, key)?,
            "pac_port" => s.pac_port = as_u16(&value, key)?,
            "lan_bind" => {
                s.lan_bind = match value {
                    Value::Null => None,
                    Value::String(v) if v.is_empty() => None,
                    Value::String(v) => Some(v),
                    _ => {
                        return Err(Error::new(
                            codes::INVALID_SETTING,
                            "lan_bind must be a string or null",
                        ))
                    }
                }
            }
            "desktop_proxy" => s.desktop_proxy = as_bool(&value, key)?,
            "proxy_mode" => s.proxy_mode = as_str(&value, key)?,
            "exclude_lan" => s.exclude_lan = as_bool(&value, key)?,
            "find_endpoint" => s.find_endpoint = as_bool(&value, key)?,
            "prefer_wireguard" => s.prefer_wireguard = as_bool(&value, key)?,
            "health_seconds" => s.health_seconds = as_u64(&value, key)?.max(10),
            "update_checks" => s.update_checks = as_bool(&value, key)?,
            other => {
                return Err(Error::new(
                    codes::INVALID_SETTING,
                    format!("unknown setting {other}"),
                ))
            }
        }
        s.validate()
            .map_err(|e| Error::new(codes::INVALID_SETTING, e))?;
        if self.state().phase == Phase::On && matches!(key, "socks_port" | "pac_port" | "lan_bind")
        {
            return Err(Error::new(
                codes::BUSY,
                format!("{key} can only be changed while Splitwire is stopped"),
            ));
        }
        let snapshot = s.clone();
        let _ = self.save_settings(&s);
        drop(s);
        // Domain/flag changes take effect immediately for the PAC and the next health cycle.
        if key == "flags" || key == "sites" || key == "routed" || key == "only_routed" {
            if let Some(pac) = self.pac.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                let st = self.state();
                let domains = if snapshot.only_routed {
                    snapshot.routed.clone()
                } else {
                    Vec::new()
                };
                let host = st
                    .bind
                    .as_deref()
                    .and_then(|b| b.parse().ok())
                    .unwrap_or(Ipv4Addr::LOCALHOST);
                pac.update_for(Some(st.socks_port), &domains, host);
            }
        }
        self.publish("settings", format!("updated {key}"));
        if key == "update_checks" && snapshot.update_checks {
            self.check_for_update(true);
        }
        Ok(json!({ "settings": snapshot }))
    }

    /// TCP reachability of the Cloudflare candidates. This is not a site health check: it
    /// only touches 188.114.96.0/22 and never sends a blocked domain anywhere.
    pub fn probe(&self, limit: usize, timeout_ms: u64) -> Value {
        let mut results = Vec::new();
        for ep in candidates().into_iter().take(limit) {
            let started = Instant::now();
            let reachable = match ep
                .rsplit_once(':')
                .and_then(|(ip, p)| Some((ip.parse::<IpAddr>().ok()?, p.parse::<u16>().ok()?)))
            {
                Some((ip, port)) => TcpStream::connect_timeout(
                    &(ip, port).into(),
                    Duration::from_millis(timeout_ms),
                )
                .is_ok(),
                None => false,
            };
            results.push(json!({
                "endpoint": ep,
                "reachable": reachable,
                "ms": started.elapsed().as_millis() as u64,
            }));
        }
        json!({
            "warp": warp::report(self.warp_bin.clone()),
            "candidates": results,
            "note": "TCP reachability only; it does not prove a WireGuard handshake succeeds.",
        })
    }

    /// Clears a failure notice and puts only failed subsystems back to `Off`, so the
    /// panel's "dismiss" button does not disturb a different subsystem that is still on.
    pub fn dismiss(&self) -> Value {
        let st = self.mutate_state(|s| {
            if s.warp_phase == Phase::Failed {
                s.warp_phase = Phase::Off;
            }
            if s.bypass_phase == Phase::Failed {
                s.bypass_phase = Phase::Off;
            }
            s.warp_error = None;
            s.bypass_error = None;
            s.sync_error();
            if s.phase == Phase::Off {
                s.started_at = None;
            }
            s.recompute_overall();
        });
        self.save_state();
        self.bus
            .publish("dismissed", "dismissed the last problem", st);
        self.status()
    }

    /// Restores every configurable setting to its default. Refuses while something is on,
    /// because changing listener ports or flags under a live tunnel is not reversible in place.
    pub fn reset_settings(&self) -> Result<Value> {
        if matches!(
            self.state().phase,
            Phase::On | Phase::Starting | Phase::Stopping
        ) {
            return Err(Error::new(
                codes::BUSY,
                "stop WARP and the bypass before resetting settings",
            ));
        }
        let defaults = Settings::default();
        self.save_settings(&defaults)?;
        *self.settings.lock().unwrap_or_else(|e| e.into_inner()) = defaults.clone();
        self.publish("settings", "restored default settings");
        Ok(json!({ "settings": defaults }))
    }

    /// Tail of the daemon and ciadpi logs plus the in-memory recent events, for the panel's
    /// log viewer and the diagnostic export.
    pub fn logs(&self, tail: usize) -> Value {
        let tail = tail.clamp(1, 2000);
        let entries = |name: &str, path: PathBuf| -> Value {
            let text = byedpi::tail_log(&path, tail);
            let exists = path.exists();
            let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            json!({
                "name": name,
                "path": path.display().to_string(),
                "exists": exists,
                "bytes": bytes,
                "text": text,
            })
        };
        json!({
            "tail": tail,
            "dir": self.paths.logs_dir().display().to_string(),
            "logs": [
                entries("daemon", self.paths.log_file()),
                entries("ciadpi", self.paths.ciadpi_log()),
            ],
            "events": self.events(),
        })
    }

    /// Human-readable diagnostic bundle; `export_diagnostics` also writes it to a file.
    pub fn diagnostics_text(&self) -> String {
        let status = self.status();
        let logs = self.logs(200);
        let snap = self.paths.proxy_snapshot();
        let snapshot_present = snap.exists();
        let mut out = String::new();
        out.push_str("Splitwire Linux diagnostic report\n");
        out.push_str("===================================\n");
        out.push_str(&format!("generated: {}\n", crate::now()));
        out.push_str(&format!("cli version: {}\n", env!("CARGO_PKG_VERSION")));
        out.push_str(&format!("kernel: {}\n", diagnostics::kernel()));
        out.push_str(&format!("arch: {}\n", diagnostics::arch()));
        out.push_str(&format!("desktop: {}\n", diagnostics::desktop()));
        out.push_str(&format!("distro: {}\n", warp::distro()));
        out.push_str(&format!("wsl: {}\n", diagnostics::is_wsl()));
        out.push_str(&format!("container: {}\n", diagnostics::is_container()));
        if let Some(w) = &self.warp_bin {
            out.push_str(&format!("warp-cli: {}\n", w.display()));
            if let Some(v) = diagnostics::tool_version(w, &["--version"]) {
                out.push_str(&format!("warp version: {v}\n"));
            }
        } else {
            out.push_str("warp-cli: not found\n");
        }
        if let Some(c) = self.paths.ciadpi() {
            out.push_str(&format!("ciadpi: {}\n", c.display()));
        } else {
            out.push_str("ciadpi: not found\n");
        }
        out.push_str(&format!("proxy snapshot present: {snapshot_present}\n"));
        out.push_str("\n--- status JSON ---\n");
        out.push_str(&serde_json::to_string_pretty(&status).unwrap_or_default());
        out.push_str("\n\n--- nftables hotspot table (hotspot-hub) ---\n");
        out.push_str(
            &serde_json::to_string_pretty(&diagnostics::nft_table("hotspot_splitwire"))
                .unwrap_or_default(),
        );
        out.push_str("\n\n--- in-memory events ---\n");
        if let Some(events) = logs.get("events").and_then(|v| v.as_array()) {
            for e in events {
                out.push_str(&format!(
                    "#{} {} [{}] {}\n",
                    e.get("seq").and_then(|v| v.as_u64()).unwrap_or(0),
                    e.get("at").and_then(|v| v.as_u64()).unwrap_or(0),
                    e.get("kind").and_then(|v| v.as_str()).unwrap_or(""),
                    e.get("message").and_then(|v| v.as_str()).unwrap_or("")
                ));
            }
        }
        out.push_str("\n--- daemon log (tail 200) ---\n");
        if let Some(arr) = logs.get("logs").and_then(|v| v.as_array()) {
            for l in arr {
                out.push_str(&format!(
                    "\n[{}] {}\n",
                    l.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                    l.get("text").and_then(|v| v.as_str()).unwrap_or("")
                ));
            }
        }
        out
    }

    /// Returns the diagnostic bundle and writes it under `~/.local/state/splitwire/` so a
    /// headless user or hotspot-hub support flow can attach it to a report.
    pub fn export_diagnostics(&self) -> Result<Value> {
        let text = self.diagnostics_text();
        let dir = self.paths.logs_dir();
        std::fs::create_dir_all(&dir).map_err(map_io)?;
        let path = dir.join(format!("diagnostics-{}.txt", crate::now()));
        std::fs::write(&path, &text).map_err(map_io)?;
        Ok(json!({ "path": path.display().to_string(), "text": text }))
    }

    /// Restores everything that can be left behind, regardless of how the engine thinks it
    /// stopped: proxy snapshot, orphaned ciadpi, WARP exclusions and a disconnected tunnel.
    /// Safe to call repeatedly and while off.
    pub fn cleanup(&self) -> Result<Value> {
        let _ = self.stop();
        if let Some(pac) = self.pac.lock().unwrap_or_else(|e| e.into_inner()).take() {
            pac.stop();
        }
        if let Err(e) = self.proxy.restore() {
            self.publish("proxy_restore_failed", e);
        }
        if let Some(bin) = self.paths.ciadpi() {
            byedpi::sweep_orphans(&bin);
            byedpi::stop_from_pidfile(&bin, &self.paths.ciadpi_pidfile());
        }
        if let Some(cli) = self.warp_cli() {
            let settings = self.settings();
            for range in &settings.exclude_ranges {
                let _ = warp::remove_exclusion(&cli, range);
            }
            let _ = warp::disconnect(&cli);
        }
        {
            let mut s = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            s.exclude_ranges.clear();
            let _ = self.save_settings(&s);
        }
        let st = self.mutate_state(|s| {
            s.warp_phase = Phase::Off;
            s.bypass_phase = Phase::Off;
            s.warp_error = None;
            s.bypass_error = None;
            s.warp_progress = None;
            s.sync_error();
            s.started_at = None;
            s.health = None;
            s.ciadpi_pid = None;
            s.bind = None;
            s.pac_url = None;
            s.socks_proxy = None;
            s.http_proxy = None;
            s.https_proxy = None;
            s.warp_full_tunnel = false;
            s.recompute_overall();
        });
        self.save_state();
        self.bus.publish(
            "cleanup",
            "restored routes, proxy settings and processes",
            st,
        );
        Ok(self.status())
    }

    pub fn events(&self) -> Vec<crate::state::Event> {
        self.bus.recent()
    }
}

/// Maps a failure code to the stable `problem.kind` the panel and hotspot-hub consume.
fn problem_kind(code: &str) -> &'static str {
    match code {
        codes::WARP_NOT_INSTALLED => "missing",
        codes::WARP_SERVICE_INACTIVE => "service_inactive",
        codes::NEEDS_REGISTRATION => "needs_registration",
        codes::MASQUE_FALLBACK => "masque_key",
        codes::NO_ENDPOINT => "no_endpoint",
        codes::WARP_NOT_FULL_TUNNEL => "not_full_tunnel",
        codes::WARP_REFUSED => "refused",
        codes::CIADPI_NOT_INSTALLED => "bypass_missing",
        codes::CIADPI_FAILED => "bypass_failed",
        codes::PORT_IN_USE => "port_in_use",
        codes::NO_TUNNEL => "no_tunnel",
        codes::INVALID_SETTING => "invalid_setting",
        _ => "error",
    }
}

fn problem_json(
    kind: &str,
    subsystem: &str,
    code: &str,
    message: impl Into<String>,
    hint: Option<String>,
) -> Value {
    json!({
        "kind": kind,
        "subsystem": subsystem,
        "code": code,
        "message": message.into(),
        "hint": hint,
    })
}

/// The WARP problem the panel should present, including setup guidance before the first
/// attempt (not installed / service down / no registration / MASQUE-only key).
pub fn warp_problem(st: &RuntimeState, w: &warp::WarpReport) -> Option<Value> {
    if let Some(e) = &st.warp_error {
        let kind = problem_kind(&e.code);
        let mut v = problem_json(kind, "warp", &e.code, e.message.clone(), e.hint.clone());
        if let Some(p) = &st.warp_progress {
            v["tried"] = json!(p.tried);
            v["total"] = json!(p.total);
        }
        return Some(v);
    }
    if !w.installed {
        return Some(problem_json(
            "missing",
            "warp",
            codes::WARP_NOT_INSTALLED,
            "Cloudflare WARP is not installed",
            Some(w.install_hint.clone()),
        ));
    }
    if !w.daemon_active {
        return Some(problem_json(
            "service_inactive",
            "warp",
            codes::WARP_SERVICE_INACTIVE,
            format!("warp-svc is {}", w.daemon_state),
            Some("sudo systemctl enable --now warp-svc".into()),
        ));
    }
    if !w.registration.registered {
        return Some(problem_json(
            "needs_registration",
            "warp",
            codes::NEEDS_REGISTRATION,
            "WARP has no registration yet",
            Some("Run `splitwire-cli register` (or `warp-cli --accept-tos registration new`) on an unfiltered network.".into()),
        ));
    }
    if w.registration.is_masque && st.warp_phase != Phase::On {
        return Some(problem_json(
            "masque_key",
            "warp",
            codes::MASQUE_FALLBACK,
            "WARP holds a MASQUE key; it will re-key to WireGuard when started if Cloudflare's API is reachable",
            Some("If the API is blocked here, run `splitwire-cli register` once on an unfiltered network.".into()),
        ));
    }
    None
}

/// The bypass problem, separately from WARP so both cards can explain their own state.
pub fn bypass_problem(st: &RuntimeState) -> Option<Value> {
    let e = st.bypass_error.as_ref()?;
    Some(problem_json(
        problem_kind(&e.code),
        "bypass",
        &e.code,
        e.message.clone(),
        e.hint.clone(),
    ))
}

fn as_str(v: &Value, key: &str) -> Result<String> {
    v.as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| Error::new(codes::INVALID_SETTING, format!("{key} must be a string")))
}
fn as_bool(v: &Value, key: &str) -> Result<bool> {
    v.as_bool()
        .ok_or_else(|| Error::new(codes::INVALID_SETTING, format!("{key} must be a boolean")))
}
fn as_u16(v: &Value, key: &str) -> Result<u16> {
    v.as_u64()
        .filter(|n| *n > 0 && *n <= u16::MAX as u64)
        .map(|n| n as u16)
        .ok_or_else(|| {
            Error::new(
                codes::INVALID_SETTING,
                format!("{key} must be a port (1-65535)"),
            )
        })
}
fn as_u64(v: &Value, key: &str) -> Result<u64> {
    v.as_u64()
        .ok_or_else(|| Error::new(codes::INVALID_SETTING, format!("{key} must be a number")))
}
fn as_strings(v: &Value, key: &str) -> Result<Vec<String>> {
    match v {
        Value::Array(a) => Ok(a
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.to_string()))
            .collect()),
        // CLI/shell friendly: one host per line or comma/space separated.
        Value::String(s) => Ok(s
            .split(['\n', ',', ' ', '\t'])
            .map(|x| x.trim())
            .filter(|x| !x.is_empty())
            .map(|x| x.to_string())
            .collect()),
        _ => Err(Error::new(
            codes::INVALID_SETTING,
            format!("{key} must be an array of strings or a newline-separated string"),
        )),
    }
}

fn wait_status(cli: &WarpCli, connected: bool, ticks: usize) -> bool {
    for _ in 0..ticks {
        let s = warp::status(cli);
        if splitwire_shared::warp_endpoints::is_connected(&s) == connected {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

/// `10.42.0.1` -> `10.42.0.0/24`. Only private/loopback addresses yield a range.
pub fn lan_range(bind: Option<&str>) -> Option<String> {
    let ip: Ipv4Addr = bind?.parse().ok()?;
    if ip.is_loopback() || !(ip.is_private() || ip.is_link_local()) {
        return None;
    }
    let o = ip.octets();
    Some(format!("{}.{}.{}.0/24", o[0], o[1], o[2]))
}

pub fn daemon_running(paths: &LinuxPaths) -> bool {
    use std::os::unix::net::UnixStream;
    UnixStream::connect(paths.socket()).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_ranges_are_conservative() {
        assert_eq!(
            lan_range(Some("10.42.0.1")).as_deref(),
            Some("10.42.0.0/24")
        );
        assert_eq!(
            lan_range(Some("192.168.1.5")).as_deref(),
            Some("192.168.1.0/24")
        );
        assert_eq!(lan_range(Some("8.8.8.8")), None);
        assert_eq!(lan_range(Some("127.0.0.1")), None);
        assert_eq!(lan_range(None), None);
    }

    #[test]
    fn setting_validators() {
        assert!(as_u16(&json!(1080), "port").is_ok());
        assert!(as_u16(&json!(0), "port").is_err());
        assert_eq!(as_strings(&json!(["a", "b"]), "x").unwrap(), vec!["a", "b"]);
    }
}

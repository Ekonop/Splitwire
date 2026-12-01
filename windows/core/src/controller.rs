//! The brain: port of `../../Sources/Controller.swift`.
//!
//! Threading: one worker thread owns the Engine, the PAC server's updates and every proxy
//! setting change. It receives `Job`s on a channel and *reconciles* to `settings.want_on`
//! (and the saved flags) rather than replaying clicks, so fast toggling settles on the last
//! request. Safety orderings stay inside single jobs: the snapshot (`settings::save_owned`) is
//! written before any proxy change; shutdown is PAC to DIRECT, then restore, then stop ciadpi.
//! Between jobs the worker polls `engine.take_unexpected_exit()` (recv_timeout ~500 ms) and
//! treats a death as a failure (shutdown + Phase::Failed).
//!
//! Health checks and WARP jobs run on their own threads (never on the worker), and report
//! back through the shared state. Checks go through the active path only: the bypass when it
//! is on, else directly while WARP is connected (so through WARP), else none. Never directly
//! on the open network: a plain probe of a blocked site makes the filter block that server
//! for a while. Checks carry a session number: a check that started before the path changed
//! (the bypass restarted or turned off/on, WARP connected or dropped) or the site list
//! changed is discarded.
//!
//! WARP is polled every 10 s in the background (every 2 s while the panel is open), so the
//! tray and the check path follow it when it is changed outside Splitwire too.
//!
//! The UI never blocks: `send` returns at once; every state change calls `on_change` with a
//! full `State` snapshot (from whichever thread changed it).

use serde::Serialize;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::engine::{self, Engine};
use crate::pac::{self, PacServer};
use crate::probe::{self, SiteResult};
use crate::proxy::{self, ConnSettings, PROXY_TYPE_AUTO_PROXY_URL, PROXY_TYPE_DIRECT};
use crate::settings::{self, Settings, DEFAULT_FLAGS, PAC_PORT, SOCKS_PORT};
use crate::{autostart, warp};

#[derive(Clone, Debug, Serialize, PartialEq)]
#[serde(tag = "kind", content = "message", rename_all = "lowercase")]
pub enum Phase { Off, Starting, Stopping, On, Failed(String) }

/// The WARP action running (alongside `WarpState::busy`).
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WarpJob { Connect, Find, Disconnect }

/// How the test sites are checked.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum CheckPath {
    /// Through ciadpi's SOCKS port (the bypass is on).
    Bypass,
    /// Directly, while WARP is connected: the traffic goes through WARP.
    Warp,
}

/// "Get Cloudflare WARP": where getting Cloudflare's installer is.
#[derive(Clone, Copy, Debug, Serialize, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum GetWarp {
    #[default]
    Idle,
    /// Downloading it (`WarpState::get_mb` so far) or checking it is Cloudflare's.
    Downloading,
    /// Cloudflare's installer is open; Splitwire waits for it to close.
    Installing,
}

#[derive(Clone, Debug, Serialize, Default, PartialEq)]
pub struct WarpState {
    pub installed: bool,
    /// "Connected", "Disconnected", "Connecting"...; None if not answering or not loaded yet.
    pub status: Option<String>,
    pub endpoint: Option<String>,
    /// WARP's mode ("Warp", "WarpWithDnsOverHttps", "DnsOverHttps", "WarpProxy on port …").
    pub mode: Option<String>,
    /// The mode sends all traffic through the tunnel (`warp::full_tunnel`). Only then do the
    /// test sites get checked through WARP.
    pub full_tunnel: bool,
    /// False until the first status read finished.
    pub loaded: bool,
    /// Progress text while a connect / endpoint search / disconnect runs.
    pub busy: Option<String>,
    /// Which action `busy` is for.
    pub job: Option<WarpJob>,
    /// The switch went off during a connect or search, which is stopping (WARP ends off).
    pub stopping: bool,
    /// Shown under the WARP card after a failed search (or a failed download of WARP).
    pub message: Option<String>,
    /// Getting WARP while it isn't installed.
    pub get: GetWarp,
    /// Megabytes of the installer downloaded so far.
    pub get_mb: u64,
}

/// Everything the panel and Settings window show. Serialised to the UI as JSON (snake_case).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct State {
    pub phase: Phase,
    /// What the user asked for.
    pub want_on: bool,
    /// An on/off/apply job is queued or running: the switch is disabled with a spinner.
    pub busy: bool,
    pub active_port: Option<u16>,
    /// Test site results, for `check_path`.
    pub results: Vec<SiteResult>,
    /// How the sites are checked now; None when neither the bypass nor WARP is on (no checks).
    pub check_path: Option<CheckPath>,
    /// Unix seconds of the last finished check.
    pub last_check: Option<u64>,
    pub checking: bool,
    /// e.g. "A VPN connection (Work VPN) is active, so the bypass may not apply."
    pub note: Option<String>,
    pub warp: WarpState,
    pub flags: String,
    pub default_flags: String,
    pub sites: Vec<String>,
    pub default_sites: Vec<String>,
    pub routed: Vec<String>,
    pub default_routed: Vec<String>,
    pub only_routed: bool,
    pub validating_flags: bool,
    pub flags_error: Option<String>,
    pub login_enabled: bool,
    pub login_message: Option<String>,
    pub log_path: String,
}

/// What the UI can ask for.
#[derive(Clone, Debug)]
pub enum Command {
    SetOn(bool),
    /// Toggle relative to the current phase (on/starting -> off, else on).
    Toggle,
    /// Through the active path (the bypass, else WARP); never directly on the open network.
    CheckNow,
    /// Validated with a throwaway ciadpi first; on error sets `flags_error`.
    SaveFlags(String),
    SaveSites(String),
    SaveRouted(String),
    SetOnlyRouted(bool),
    /// Connect with the saved endpoint override; if there is none or it doesn't connect,
    /// search for a working endpoint.
    WarpConnect,
    /// Disconnect; while a connect or search runs, stops it (and WARP ends disconnected).
    WarpDisconnect,
    WarpFind,
    /// "Get Cloudflare WARP": download Cloudflare's installer and run it (see `get_warp`).
    GetWarp,
    SetLogin(bool),
    /// The panel opened/closed: WARP status is polled every 2 s while it is open.
    PanelVisible(bool),
}

// ---------------------------------------------------------------------------------------------
// Internals

const CHECK_EVERY_TICKS: u64 = 180; // 90 s of 500 ms ticks
const WARP_POLL_TICKS: u64 = 4; // 2 s, while the panel is open
const WARP_IDLE_POLL_TICKS: u64 = 20; // 10 s otherwise, so the tray stays right
const TICK: Duration = Duration::from_millis(500);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(10);
const WARP_SEARCH_FAILED: &str =
    "No endpoint got through. The network seems to block WARP by address; the log lists the ones tried.";
const WARP_RECONNECT_FAILED: &str =
    "WARP didn't reconnect after Splitwire tried to get it a WireGuard key. Turn it on again; the log has the details.";
const WARP_DISCONNECT_FAILED: &str = "WARP did not confirm that it disconnected. Check the Cloudflare WARP app.";

/// What a set of check results is valid for. Any change means new results.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    /// Through ciadpi on `port`; `warp`: WARP carried ciadpi's traffic.
    Bypass { port: u16, warp: bool },
    Warp,
}

impl Route {
    fn path(self) -> CheckPath {
        match self {
            Route::Bypass { .. } => CheckPath::Bypass,
            Route::Warp => CheckPath::Warp,
        }
    }
}

/// Connected and not in the middle of one of our own actions (a search connects and
/// disconnects as it goes).
/// Only in a full-tunnel mode: in the DNS-only and proxy modes a direct check would go out on
/// the open network.
fn warp_connected(w: &WarpState) -> bool {
    w.busy.is_none() && w.status.as_deref() == Some("Connected") && w.full_tunnel
}

/// The bypass when it is on; else WARP when it is connected; else no checks.
fn route_of(s: &State) -> Option<Route> {
    match (&s.phase, s.active_port) {
        (Phase::On, Some(port)) => Some(Route::Bypass { port, warp: warp_connected(&s.warp) }),
        _ if warp_connected(&s.warp) => Some(Route::Warp),
        _ => None,
    }
}

/// Locks, recovering the data if another thread panicked while holding the lock.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

fn now_secs() -> Option<u64> {
    SystemTime::now().duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs())
}

fn conn_name(c: &Option<String>) -> String {
    c.clone().unwrap_or_else(|| "LAN".to_string())
}

/// The domains the PAC routes: the routed list in "only these sites" mode, else all (empty).
fn routing(s: &Settings) -> Vec<String> {
    if s.only_routed { s.routed.clone() } else { Vec::new() }
}

fn vpn_note() -> Option<String> {
    proxy::active_vpn().map(|name| format!("A VPN connection ({name}) is active, so the bypass may not apply."))
}

/// The public state plus what only the controller needs, under one lock.
struct Model {
    state: State,
    /// Bumped on every change of the check path and on a new site list; checks from an older
    /// session are dropped.
    session: u64,
    /// On/off/apply jobs queued or running (drives `state.busy`).
    pending: usize,
    warp_refreshing: bool,
    /// An endpoint read was asked for while a status-only read was running.
    warp_refresh_again: bool,
    /// The path the current results (and the session) are for.
    route: Option<Route>,
}

impl Model {
    /// Re-derives the check path from the state. On a change, results for the old path are
    /// dropped and a check in flight becomes stale. Returns true if the path changed.
    fn retarget(&mut self) -> bool {
        let now = route_of(&self.state);
        if now == self.route {
            return false;
        }
        self.route = now;
        self.session += 1;
        self.state.results.clear();
        self.state.last_check = None;
        self.state.check_path = now.map(Route::path);
        true
    }

    /// `retarget`, and whether a check should start now (the path changed to a usable one).
    fn retarget_kick(&mut self) -> bool {
        self.retarget() && self.route.is_some()
    }
}

enum Job {
    /// Kill orphan ciadpi, restore a snapshot left by a crash.
    Recover,
    /// Bring ciadpi and the proxy settings to `settings.want_on` (counted).
    Reconcile,
    /// Save the routing settings and apply them to the running bypass (counted).
    ApplyRouting,
    /// Validate normalised flags with a throwaway ciadpi, then save them.
    SaveFlags(String),
    PersistSettings,
    /// A check found the PAC not served for this SOCKS port; look again, fail if so.
    PacCheck(u16),
    Shutdown(Sender<()>),
}

impl Job {
    fn counted(&self) -> bool {
        matches!(self, Job::Reconcile | Job::ApplyRouting)
    }
    fn name(&self) -> &'static str {
        match self {
            Job::Recover => "recovery",
            Job::Reconcile => "turn on/off",
            Job::ApplyRouting => "routing update",
            Job::SaveFlags(_) => "flag validation",
            Job::PersistSettings => "saving settings",
            Job::PacCheck(_) => "PAC check",
            Job::Shutdown(_) => "shutdown",
        }
    }
}

struct Shared {
    model: Mutex<Model>,
    /// Never held together with `model`.
    settings: Mutex<Settings>,
    pac: PacServer,
    ciadpi: PathBuf,
    on_change: Box<dyn Fn(&State) + Send + Sync>,
    jobs: Sender<Job>,
    /// Held by whichever thread is delivering snapshots to `on_change`.
    notify_lock: Mutex<()>,
    dirty: AtomicBool,
    terminating: AtomicBool,
    panel_visible: AtomicBool,
    /// Asks a running WARP connect/search to stop.
    warp_stop: AtomicBool,
    /// Serialises Open at Login changes.
    login_lock: Mutex<()>,
}

impl Shared {
    fn terminating(&self) -> bool {
        self.terminating.load(Ordering::SeqCst)
    }

    /// Changes the model, then tells the UI (outside the lock).
    fn update<R>(&self, f: impl FnOnce(&mut Model) -> R) -> R {
        let r = {
            let mut m = lock(&self.model);
            f(&mut m)
        };
        self.notify();
        r
    }

    /// Delivers the latest state to `on_change`, in order, from at most one thread at a time.
    /// A change made while another thread is delivering (or from inside the callback) only
    /// marks the state dirty; the delivering thread sends it on before it lets go.
    fn notify(&self) {
        // Once shutting down, the UI may be blocked waiting on us; it gets nothing more.
        if self.terminating() {
            return;
        }
        self.dirty.store(true, Ordering::SeqCst);
        loop {
            let guard = match self.notify_lock.try_lock() {
                Ok(g) => g,
                Err(TryLockError::Poisoned(e)) => e.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            while self.dirty.swap(false, Ordering::SeqCst) {
                let snapshot = lock(&self.model).state.clone();
                let _ = catch_unwind(AssertUnwindSafe(|| (self.on_change)(&snapshot)));
            }
            drop(guard);
            // A change may have landed between the last swap and the unlock.
            if !self.dirty.load(Ordering::SeqCst) {
                return;
            }
        }
    }

    /// Queues a job for the worker; counted jobs show the busy spinner until they finish.
    fn enqueue(&self, job: Job) {
        let counted = job.counted();
        if counted {
            self.update(|m| {
                m.pending += 1;
                m.state.busy = true;
            });
        }
        if self.jobs.send(job).is_err() && counted {
            self.finish_counted();
        }
    }

    fn finish_counted(&self) {
        self.update(|m| {
            m.pending = m.pending.saturating_sub(1);
            m.state.busy = m.pending > 0;
        });
    }

    fn persist(&self) {
        let s = lock(&self.settings).clone();
        if let Err(e) = s.save() {
            crate::log!("error: could not save the settings: {e}");
        }
    }

    /// Records what the user wants and queues a job to make it so.
    fn set_wanted(self: &Arc<Self>, on: bool) {
        lock(&self.settings).want_on = on;
        let kick = self.update(|m| {
            m.state.want_on = on;
            if on {
                m.state.phase = Phase::Starting;
                m.state.note = None;
            } else {
                m.state.phase = Phase::Stopping;
            }
            m.retarget_kick()
        });
        self.enqueue(Job::Reconcile);
        if kick {
            self.check();
        }
    }

    // -- Health check --------------------------------------------------------------------

    /// Checks the test sites on the current path (none: nothing to do).
    fn check(self: &Arc<Self>) {
        if self.terminating() {
            return;
        }
        let start = {
            let mut m = lock(&self.model);
            match (m.route, m.state.checking) {
                (Some(route), false) => {
                    m.state.checking = true;
                    Some((m.session, route))
                }
                _ => None,
            }
        };
        let Some((session, route)) = start else { return };
        self.notify();
        let sites = lock(&self.settings).sites.clone();
        let pac_url = self.pac.url();
        let sh = self.clone();
        let spawned = std::thread::Builder::new().name("splitwire-check".into()).spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| match route {
                Route::Bypass { port, .. } => {
                    // Is Windows actually being told to use the proxy? (Fetch the PAC as it would.)
                    let pac_ok = pac::fetch_local(&pac_url).contains(&format!("127.0.0.1:{port}"));
                    Some((pac_ok, probe::probe_all(&sites, Some(port))))
                }
                // Direct, so only while WARP carries it: the cached status can be seconds old,
                // and a plain probe on the open network gets blocked servers blocked harder.
                // Read fresh before and after; a change in between voids the results.
                Route::Warp => {
                    if !warp::tunnelling() {
                        return None;
                    }
                    let via = probe::probe_all(&sites, None);
                    if !warp::tunnelling() {
                        return None;
                    }
                    Some((true, via))
                }
            }));
            let (pac_ok, via) = match outcome {
                Ok(Some(r)) => r,
                Ok(None) => {
                    sh.update(|m| m.state.checking = false);
                    crate::log!("check skipped: WARP is not connected in a full-tunnel mode");
                    sh.refresh_warp(true);
                    return;
                }
                Err(p) => {
                    sh.update(|m| m.state.checking = false);
                    crate::log!("error: the check failed: {}", panic_text(&*p));
                    return;
                }
            };
            enum Next { Nothing, Kick, RecheckPac(u16), Done(String) }
            let line = via.iter().map(|r| format!("{}={}", r.host, r.verdict.word())).collect::<Vec<_>>().join(" ");
            let next = sh.update(|m| {
                m.state.checking = false;
                // A check from an earlier path or session says nothing about this one.
                if m.route != Some(route) || m.session != session {
                    return if m.route.is_some() && m.state.results.is_empty() { Next::Kick } else { Next::Nothing };
                }
                if let (false, Route::Bypass { port, .. }) = (pac_ok, route) {
                    return Next::RecheckPac(port);
                }
                m.state.results = via;
                m.state.last_check = now_secs();
                Next::Done(line)
            });
            match next {
                Next::Nothing => {}
                Next::Kick => sh.check(),
                Next::RecheckPac(port) => sh.enqueue(Job::PacCheck(port)),
                Next::Done(line) => {
                    let via = match route {
                        Route::Bypass { .. } => "bypass",
                        Route::Warp => "WARP",
                    };
                    crate::log!("check via {via}: {line}")
                }
            }
        });
        if spawned.is_err() {
            self.update(|m| m.state.checking = false);
        }
    }

    // -- Open at Login -------------------------------------------------------------------

    fn refresh_login(self: &Arc<Self>) {
        let sh = self.clone();
        let _ = std::thread::Builder::new().name("splitwire-login".into()).spawn(move || {
            let _g = lock(&sh.login_lock);
            let enabled = catch_unwind(autostart::is_enabled).unwrap_or(false);
            sh.update(|m| m.state.login_enabled = enabled);
        });
    }

    fn set_login(self: &Arc<Self>, on: bool) {
        let sh = self.clone();
        let _ = std::thread::Builder::new().name("splitwire-login".into()).spawn(move || {
            let _g = lock(&sh.login_lock);
            sh.update(|m| m.state.login_message = None);
            let result = catch_unwind(|| autostart::set(on)).unwrap_or_else(|p| Err(panic_text(&*p)));
            let enabled = catch_unwind(autostart::is_enabled).unwrap_or(false);
            if let Err(e) = &result {
                crate::log!("could not change Open at Login: {e}");
            }
            sh.update(|m| {
                m.state.login_enabled = enabled;
                if let Err(e) = result {
                    m.state.login_message = Some(format!("Could not change it: {e}"));
                }
            });
        });
    }

    // -- WARP ----------------------------------------------------------------------------

    /// Reads WARP's state on its own thread. The endpoint override only changes when we
    /// change it (or the user does in a terminal), so it is read on open and after actions.
    fn refresh_warp(self: &Arc<Self>, endpoint: bool) {
        if self.terminating() {
            return;
        }
        let go = {
            let mut m = lock(&self.model);
            if !m.state.warp.installed {
                false
            } else if m.warp_refreshing {
                if endpoint {
                    m.warp_refresh_again = true;
                }
                false
            } else {
                m.warp_refreshing = true;
                true
            }
        };
        if !go {
            return;
        }
        let sh = self.clone();
        let spawned = std::thread::Builder::new().name("splitwire-warp-status".into()).spawn(move || {
            let read = catch_unwind(|| (warp::status(), if endpoint { Some(warp::settings()) } else { None }));
            // Only tell the UI when something changed: this runs every few seconds.
            let (changed, again, kick, newly_connected) = {
                let mut m = lock(&sh.model);
                let before = m.state.warp.clone();
                m.warp_refreshing = false;
                if let Ok((status, settings)) = read {
                    m.state.warp.status = status;
                    if let Some((ep, mode)) = settings {
                        m.state.warp.full_tunnel = warp::full_tunnel(mode.as_deref());
                        m.state.warp.endpoint = ep;
                        m.state.warp.mode = mode;
                    }
                }
                m.state.warp.loaded = true;
                let moved = m.retarget();
                let kick = moved && m.route.is_some();
                let connected = |s: &Option<String>| s.as_deref() == Some("Connected");
                let newly_connected = !connected(&before.status) && connected(&m.state.warp.status) && m.state.warp.busy.is_none();
                (moved || m.state.warp != before, std::mem::take(&mut m.warp_refresh_again), kick, newly_connected)
            };
            if changed {
                sh.notify();
            }
            if kick {
                sh.check();
            }
            if again {
                sh.refresh_warp(true);
            }
            // Connected, so Cloudflare is reachable: the time to get a fresh WARP a WireGuard key.
            if newly_connected && catch_unwind(warp::setup_rekey_needed).ok().flatten().is_some() {
                sh.run_warp(WarpJob::Connect, "Getting WARP a WireGuard key…", WARP_RECONNECT_FAILED, warp_setup_key_job);
            }
        });
        if spawned.is_err() {
            lock(&self.model).warp_refreshing = false;
        }
    }

    /// WARP may have been installed (or removed) since the last look.
    fn refresh_installed(self: &Arc<Self>) {
        let installed = catch_unwind(warp::installed).unwrap_or(false);
        if lock(&self.model).state.warp.installed == installed {
            return;
        }
        crate::log!("Cloudflare WARP {}", if installed { "found" } else { "is no longer installed" });
        let kick = self.update(|m| {
            m.state.warp.installed = installed;
            m.state.warp.loaded = !installed;
            m.state.warp.message = None;
            if !installed {
                m.state.warp.status = None;
                m.state.warp.endpoint = None;
                m.state.warp.mode = None;
                m.state.warp.full_tunnel = false;
            }
            m.retarget_kick()
        });
        if kick {
            self.check();
        }
        self.refresh_warp(true);
    }

    /// "Get Cloudflare WARP": downloads Cloudflare's installer to Downloads, checks it is
    /// Cloudflare's, runs it and waits for it to close, then looks for WARP again. If the
    /// download fails (Cloudflare's sites may be blocked here), opens WARP's page instead. The
    /// installer asks for admin permission and WARP asks the user to accept its terms in its
    /// own app: Splitwire does neither for them.
    fn get_warp(self: &Arc<Self>) {
        if self.terminating() {
            return;
        }
        let started = self.update(|m| {
            if m.state.warp.installed || m.state.warp.get != GetWarp::Idle {
                return false;
            }
            m.state.warp.get = GetWarp::Downloading;
            m.state.warp.get_mb = 0;
            m.state.warp.message = None;
            true
        });
        if !started {
            return;
        }
        let sh = self.clone();
        let spawned = std::thread::Builder::new().name("splitwire-get-warp".into()).spawn(move || {
            let outcome = catch_unwind(AssertUnwindSafe(|| sh.get_warp_job()))
                .unwrap_or_else(|p| Err(GetWarpError::Download(format!("unexpected error: {}", panic_text(&*p)))));
            if sh.terminating() {
                return;
            }
            let message = match outcome {
                Ok(true) => None,
                Ok(false) => {
                    crate::log!("WARP installer cancelled");
                    None
                }
                Err(GetWarpError::Download(why)) => {
                    crate::log!("WARP download failed: {why}");
                    crate::open_path(warp::PAGE_URL);
                    Some(format!("Couldn't download WARP ({why}). Its page is open in your browser instead. If that doesn't load either, this network blocks Cloudflare: download WARP once on your phone's hotspot."))
                }
                Err(GetWarpError::Install(why)) => {
                    crate::log!("WARP installer: {why}");
                    Some(format!("Cloudflare's installer didn't finish ({why}). Try again, or install WARP from one.one.one.one."))
                }
            };
            sh.update(|m| {
                m.state.warp.get = GetWarp::Idle;
                if !m.state.warp.installed {
                    m.state.warp.message = message;
                }
            });
            sh.refresh_installed();
        });
        if spawned.is_err() {
            self.update(|m| m.state.warp.get = GetWarp::Idle);
        }
    }

    /// Ok(true): the installer finished; Ok(false): the user cancelled it.
    fn get_warp_job(self: &Arc<Self>) -> Result<bool, GetWarpError> {
        let path = warp::installer_path();
        // An installer from an earlier try today (cancelled, say) is used again.
        let recent = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < Duration::from_secs(24 * 3600));
        if !(recent && warp::check_installer(&path).is_ok()) {
            crate::log!("downloading Cloudflare WARP to {}", path.display());
            let to = self.clone();
            let mut progress = move |mb: u64| {
                let changed = {
                    let mut m = lock(&to.model);
                    let changed = m.state.warp.get_mb != mb;
                    m.state.warp.get_mb = mb;
                    changed
                };
                if changed {
                    to.notify();
                }
            };
            let stop = || self.terminating();
            warp::download_installer(&path, &mut progress, &stop).map_err(GetWarpError::Download)?;
            if let Err(why) = warp::check_installer(&path) {
                let _ = std::fs::remove_file(&path);
                return Err(GetWarpError::Download(why));
            }
        }
        // Installed another way meanwhile: msiexec would only offer to repair or remove it.
        if warp::installed() {
            return Ok(true);
        }
        self.update(|m| m.state.warp.get = GetWarp::Installing);
        crate::log!("starting the WARP installer {}", path.display());
        warp::run_installer(&path).map_err(GetWarpError::Install)
    }

    /// Runs a WARP action on its own thread with progress in `warp.busy`; one at a time.
    /// `failed` is shown if it returns false (and wasn't stopped).
    fn run_warp(self: &Arc<Self>, kind: WarpJob, start: &str, failed: &'static str, job: WarpJobFn) {
        if self.terminating() {
            return;
        }
        let started = self.update(|m| {
            if !m.state.warp.installed || m.state.warp.busy.is_some() {
                return None;
            }
            self.warp_stop.store(false, Ordering::SeqCst);
            m.state.warp.busy = Some(start.to_string());
            m.state.warp.job = Some(kind);
            m.state.warp.stopping = false;
            m.state.warp.message = None;
            Some(m.retarget_kick())
        });
        let Some(kick) = started else { return };
        if kick {
            self.check();
        }
        let sh = self.clone();
        let spawned = std::thread::Builder::new().name("splitwire-warp".into()).spawn(move || {
            let progress_to = sh.clone();
            let mut progress = move |text: String| {
                progress_to.update(|m| {
                    if !m.state.warp.stopping {
                        m.state.warp.busy = Some(text);
                    }
                })
            };
            let stop_on = sh.clone();
            let stop = move || stop_on.warp_stop.load(Ordering::SeqCst) || stop_on.terminating();
            let ok = match catch_unwind(AssertUnwindSafe(|| job(&mut progress, &stop))) {
                Ok(ok) => ok,
                Err(p) => {
                    crate::log!("error: WARP action failed: {}", panic_text(&*p));
                    false
                }
            };
            let stopped = sh.warp_stop.swap(false, Ordering::SeqCst);
            if stopped {
                // Whatever it got to, WARP ends off, not trying an address that doesn't answer.
                let off = catch_unwind(|| warp::disconnect_and_wait(5)).unwrap_or(false);
                crate::log!("WARP {} stopped; {}", if kind == WarpJob::Find { "endpoint search" } else { "connect" },
                    if off { "disconnected" } else { "it did not confirm the disconnect" });
            }
            // A fresh read, so the check path isn't decided on a status from before the action.
            let status = catch_unwind(warp::status).ok().flatten();
            let (kick, late_stop) = sh.update(|m| {
                // The switch went off after the stop flag was read: disconnect next.
                let late_stop = !stopped && m.state.warp.stopping;
                m.state.warp.busy = None;
                m.state.warp.job = None;
                m.state.warp.stopping = false;
                m.state.warp.status = status;
                m.state.warp.loaded = true;
                let not_wireguard = warp::take_not_wireguard();
                let refusal = warp::take_refusal().or(not_wireguard);
                if !ok && !stopped && !late_stop {
                    m.state.warp.message = Some(refusal.unwrap_or_else(|| failed.to_string()));
                }
                (m.retarget_kick(), late_stop)
            });
            if kick {
                sh.check();
            }
            if late_stop {
                sh.run_warp(WarpJob::Disconnect, "Disconnecting…", WARP_DISCONNECT_FAILED, warp_disconnect_job);
            } else {
                sh.refresh_warp(true);
            }
        });
        if spawned.is_err() {
            let kick = self.update(|m| {
                m.state.warp.busy = None;
                m.state.warp.job = None;
                m.retarget_kick()
            });
            if kick {
                self.check();
            }
        }
    }

    /// The switch went off: stops a connect/search in progress, else disconnects.
    fn warp_off(self: &Arc<Self>) {
        let stopping = self.update(|m| match m.state.warp.job {
            Some(WarpJob::Connect | WarpJob::Find) => {
                self.warp_stop.store(true, Ordering::SeqCst);
                m.state.warp.busy = Some("Stopping…".to_string());
                m.state.warp.stopping = true;
                true
            }
            _ => false,
        });
        if !stopping {
            self.run_warp(WarpJob::Disconnect, "Disconnecting…", WARP_DISCONNECT_FAILED, warp_disconnect_job);
        }
    }

    // -- Timers --------------------------------------------------------------------------

    /// Every 90 s a check (when the bypass or WARP is on); a WARP status read every 10 s, or
    /// every 2 s while the panel is open. After the PC wakes from sleep (the wall clock
    /// jumped), a check 8 s later, as on macOS.
    fn ticker(self: Arc<Self>) {
        let mut ticks: u64 = 0;
        let mut last = std::time::SystemTime::now();
        let mut wake_check_at: Option<u64> = None;
        while !self.terminating() {
            std::thread::sleep(TICK);
            ticks += 1;
            if self.terminating() {
                break;
            }
            let now = std::time::SystemTime::now();
            if now.duration_since(last).map(|d| d > Duration::from_secs(30)).unwrap_or(false) {
                crate::log!("woke from sleep; checking in 8 s");
                wake_check_at = Some(ticks + 16);
            }
            last = now;
            if ticks.is_multiple_of(CHECK_EVERY_TICKS) || wake_check_at == Some(ticks) {
                if wake_check_at == Some(ticks) {
                    wake_check_at = None;
                }
                self.check();
            }
            let idle_poll = ticks.is_multiple_of(WARP_IDLE_POLL_TICKS);
            if idle_poll {
                self.refresh_installed();
            }
            if idle_poll || (ticks.is_multiple_of(WARP_POLL_TICKS) && self.panel_visible.load(Ordering::SeqCst)) {
                self.refresh_warp(false);
            }
        }
    }
}

enum GetWarpError {
    /// Downloading (or checking) the installer failed.
    Download(String),
    /// The installer ran but didn't finish.
    Install(String),
}

/// A WARP action: (progress text, stop asked) -> success.
type WarpJobFn = fn(&mut dyn FnMut(String), &dyn Fn() -> bool) -> bool;

/// WARP: connect as it is set up (with the saved endpoint override if there is one, else on
/// WARP's own addresses); if that doesn't connect within 14 s, search for a working endpoint.
/// Trying WARP's own addresses first means an open network never gets the override.
fn warp_connect_job(progress: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> bool {
    // Set to WireGuard (by an earlier search) with a MASQUE key, WARP dials MASQUE and can't get
    // through where the search found WireGuard was needed. Re-key now: on a network that reaches
    // Cloudflare (a hotspot) this succeeds, even though there the plain connect below would work
    // over MASQUE and no search would run. A WARP still on MASQUE is left as it is.
    let mut no_key = false;
    if warp::protocol_is_wireguard() {
        no_key = warp::ensure_wireguard_key(progress).is_err();
        if stop() {
            return false;
        }
        progress("Connecting…".to_string());
    }
    let saved = warp::endpoint_override();
    if !warp::connect() {
        return false; // WARP refused; run_warp shows its words
    }
    let started = std::time::Instant::now();
    if warp::wait_connected(14, stop) {
        crate::log!("WARP connected {} after {:.1} s",
            if saved.is_some() { "with the saved endpoint" } else { "on its own addresses" }, started.elapsed().as_secs_f32());
        return rekey_if_fresh(progress, stop);
    }
    if stop() {
        return false;
    }
    if no_key {
        // Without a WireGuard key every endpoint fails the same way; run_warp shows why.
        crate::log!("WARP did not connect and has no WireGuard key; not searching");
        warp::disconnect_and_wait(5); // not left dialing MASQUE at addresses that don't answer
        return false;
    }
    crate::log!("WARP did not connect {}; searching (last status: {})",
        if saved.is_some() { "with the saved endpoint" } else { "on its own addresses" }, warp::status_detail());
    warp_search(progress, stop)
}

/// WARP connected (seen by the status poll, for example right after WARP's own setup).
fn warp_setup_key_job(progress: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> bool {
    rekey_if_fresh(progress, stop)
}

/// WARP has just connected, so Cloudflare is reachable: if it's a free WARP on Cloudflare's
/// default protocol with a MASQUE key, get it a WireGuard key now (`warp::setup_rekey`) and
/// connect again. Saves a second trip to a hotspot later on a network that only lets WireGuard
/// through. If WireGuard then doesn't connect here, puts MASQUE back. True if WARP ends connected.
fn rekey_if_fresh(progress: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> bool {
    if stop() {
        return false;
    }
    let Some(id) = warp::setup_rekey_needed() else { return true };
    let rekeyed_from = warp::setup_rekey(&id, progress);
    if stop() {
        return false;
    }
    if warp::status().as_deref() == Some("Connected") {
        return true; // nothing was done after all
    }
    warp::set_job_message(WARP_RECONNECT_FAILED);
    progress("Reconnecting…".to_string());
    if !warp::connect() {
        return false;
    }
    if warp::wait_connected(30, stop) {
        crate::log!("WARP connected again {}", if rekeyed_from.is_some() { "over WireGuard" } else { "as before" });
        return true;
    }
    let Some(before) = rekeyed_from else { return false };
    if stop() {
        return false;
    }
    // No endpoint search here: Splitwire started this, not the user, and on this network MASQUE
    // works, so put that back rather than spend minutes.
    progress("Going back to MASQUE…".to_string());
    warp::undo_setup_rekey(&before);
    warp::set_job_message(WARP_RECONNECT_FAILED);
    if !warp::connect() {
        return false;
    }
    warp::wait_connected(30, stop)
}

fn warp_find_job(progress: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> bool {
    warp_search(progress, stop)
}

/// Disconnects and waits until WARP says so (asks twice).
fn warp_disconnect_job(_progress: &mut dyn FnMut(String), _stop: &dyn Fn() -> bool) -> bool {
    warp::disconnect_and_wait(5)
}

fn warp_search(progress: &mut dyn FnMut(String), stop: &dyn Fn() -> bool) -> bool {
    // The search uses WireGuard: without a WireGuard key no endpoint can work.
    if warp::ensure_wireguard_key(progress).is_err() || stop() {
        return false;
    }
    let n = warp::candidates().len().min(16);
    warp::find_endpoint(n, &mut |i, ep| progress(format!("Trying {ep} ({i} of {n})…")), stop).is_some()
}

// ---------------------------------------------------------------------------------------------
// The worker: owns ciadpi and every proxy setting change.

struct Worker {
    sh: Arc<Shared>,
    engine: Engine,
    /// Connections whose proxy settings we changed, with what they were before. Mirrors
    /// owned.json, which is always written before a connection is changed.
    owned: Vec<ConnSettings>,
}

impl Worker {
    fn run(mut self, rx: Receiver<Job>) {
        match catch_unwind(settings::load_owned) {
            Ok(owned) => self.owned = owned,
            Err(p) => crate::log!("error: could not read the saved proxy settings: {}", panic_text(&*p)),
        }
        loop {
            match rx.recv_timeout(TICK) {
                Ok(Job::Shutdown(reply)) => {
                    self.final_shutdown();
                    // Before any UI update: the caller is blocked in shutdown().
                    let _ = reply.send(());
                    self.mark_off();
                    return;
                }
                Ok(job) => {
                    let counted = job.counted();
                    if !self.sh.terminating() {
                        self.handle(job);
                    }
                    if counted {
                        self.sh.finish_counted();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    self.final_shutdown();
                    self.mark_off();
                    return;
                }
            }
            if !self.sh.terminating() {
                if let Err(p) = catch_unwind(AssertUnwindSafe(|| self.watch())) {
                    crate::log!("error: internal error while watching ciadpi: {}", panic_text(&*p));
                }
            }
        }
    }

    /// Runs one job; a panic is logged and, for on/off work, treated as a failure.
    fn handle(&mut self, job: Job) {
        let name = job.name();
        let on_off = matches!(job, Job::Reconcile | Job::ApplyRouting | Job::SaveFlags(_));
        let validating = matches!(job, Job::SaveFlags(_));
        let result = catch_unwind(AssertUnwindSafe(|| self.run_job(job)));
        let Err(p) = result else { return };
        let msg = format!("internal error during {name}: {}", panic_text(&*p));
        if validating {
            self.sh.update(|m| {
                m.state.validating_flags = false;
                m.state.flags_error = Some(msg.clone());
            });
        }
        if on_off {
            if catch_unwind(AssertUnwindSafe(|| self.fail(&msg))).is_err() {
                self.sh.update(|m| {
                    m.state.phase = Phase::Failed(msg.clone());
                    m.state.active_port = None;
                    m.retarget();
                });
            }
        } else {
            crate::log!("error: {msg}");
        }
    }

    fn run_job(&mut self, job: Job) {
        match job {
            Job::Recover => self.recover(),
            Job::Reconcile => self.reconcile(),
            Job::ApplyRouting => {
                self.sh.persist();
                if self.engine.is_running() {
                    let s = lock(&self.sh.settings).clone();
                    self.apply_pac(Some(self.engine.port()), &s);
                }
            }
            Job::SaveFlags(flags) => self.save_flags(flags),
            Job::PersistSettings => self.sh.persist(),
            Job::PacCheck(port) => {
                if !self.engine.is_running() || self.engine.port() != port {
                    return;
                }
                // Look again here: an off/on since the check makes the first look stale.
                if pac::fetch_local(&self.sh.pac.url()).contains(&format!("127.0.0.1:{port}")) {
                    return;
                }
                self.fail("the proxy auto-config file is not being served");
            }
            Job::Shutdown(_) => {} // handled in run()
        }
    }

    /// Between jobs: ciadpi death, or the PAC server dying while the bypass is on.
    fn watch(&mut self) {
        if let Some(msg) = self.engine.take_unexpected_exit() {
            self.fail(&msg);
            return;
        }
        if let Some(f) = self.sh.pac.failure() {
            if self.engine.is_running() {
                self.fail(&f);
            }
        }
    }

    /// Undo whatever an earlier run left behind if it was killed or crashed.
    fn recover(&mut self) {
        Engine::kill_orphans(&self.sh.ciadpi);
        if self.owned.is_empty() {
            return;
        }
        crate::log!("restoring proxy settings left by an earlier run");
        self.restore_owned();
    }

    /// Brings ciadpi and the proxy settings to `settings.want_on`.
    fn reconcile(&mut self) {
        if self.sh.terminating() {
            return;
        }
        self.sh.persist();
        let s = lock(&self.sh.settings).clone();
        if s.want_on {
            if !self.engine.is_running() {
                self.start_bypass(&s);
            } else if self.engine.flags() != s.flags {
                self.restart_in_place(&s);
            } else {
                self.publish(Phase::On, vpn_note(), false);
            }
        } else {
            self.shutdown_bypass();
            self.publish(Phase::Off, None, false);
        }
    }

    fn start_bypass(&mut self, s: &Settings) {
        let port = engine::free_port(SOCKS_PORT, &[self.sh.pac.port()]);
        let _ = self.engine.take_unexpected_exit(); // an earlier child's death isn't this one's
        if let Err(e) = self.engine.start(&s.flags, port) {
            self.fail(&e);
            return;
        }
        crate::log!("ciadpi started on 127.0.0.1:{port} with: {}", s.flags);
        if let Some(f) = self.sh.pac.failure() {
            self.fail(&f);
            return;
        }
        self.sh.pac.update(Some(port), &routing(s));

        // Remember what every connection had (never our own URL: "restore" would re-enable
        // us), and get it on disk before any of them changes.
        let connections = proxy::connections();
        let before = self.owned.len();
        let mut lan_error: Option<String> = None;
        for c in &connections {
            if self.owned.iter().any(|o| o.connection == *c) {
                continue; // already snapshotted (a restore that failed): keep the original
            }
            match proxy::get(c.as_deref()) {
                Ok(mut prev) => {
                    prev.connection = c.clone(); // the key for "already owned" and restore
                    if proxy::is_ours(prev.autoconfig_url.as_deref()) {
                        prev.autoconfig_url = None;
                        prev.flags &= !PROXY_TYPE_AUTO_PROXY_URL;
                        if prev.flags == 0 {
                            prev.flags = PROXY_TYPE_DIRECT;
                        }
                    }
                    self.owned.push(prev);
                }
                Err(e) => {
                    crate::log!("could not read the proxy settings of {}: {e}", conn_name(c));
                    if c.is_none() {
                        lan_error = Some(format!("could not read the proxy settings: {e}"));
                    }
                }
            }
        }
        if let Some(e) = lan_error {
            self.owned.truncate(before);
            self.fail(&e);
            return;
        }
        if let Err(e) = settings::save_owned(&self.owned) {
            self.owned.truncate(before);
            self.fail(&format!("could not save the current proxy settings, so nothing was changed: {e}"));
            return;
        }

        let url = self.sh.pac.url();
        let mut set_on: Vec<String> = Vec::new();
        let mut failed: Vec<String> = Vec::new();
        let mut lan_error: Option<String> = None;
        for o in self.owned.clone() {
            if self.sh.terminating() {
                break;
            }
            let name = conn_name(&o.connection);
            match proxy::set_pac(o.connection.as_deref(), &url) {
                Ok(()) => set_on.push(name),
                Err(e) => {
                    if o.connection.is_none() {
                        lan_error = Some(e.clone());
                    }
                    failed.push(format!("{name} ({e})"));
                }
            }
        }
        if !failed.is_empty() {
            crate::log!("could not set proxy on: {}", failed.join(", "));
        }
        if !set_on.is_empty() {
            crate::log!("proxy auto-config set on: {}", set_on.join(", "));
        }
        if self.sh.terminating() {
            return; // the shutdown job right behind puts everything back
        }
        if let Some(e) = lan_error {
            self.fail(&format!("could not set the system proxy: {e}"));
            return;
        }
        // ciadpi may have died while the settings were being changed.
        if let Some(msg) = self.engine.take_unexpected_exit() {
            self.fail(&msg);
            return;
        }
        if !self.engine.is_running() {
            self.fail("ciadpi stopped while starting");
            return;
        }
        self.publish(Phase::On, vpn_note(), false);
    }

    /// New flags on the running bypass: restart ciadpi on the same port, keeping the proxy
    /// settings. Earlier check results describe the old flags, so they are dropped.
    fn restart_in_place(&mut self, s: &Settings) {
        let port = self.engine.port();
        let _ = self.engine.take_unexpected_exit();
        match self.engine.start(&s.flags, port) {
            Ok(()) => {
                crate::log!("ciadpi restarted with: {}", s.flags);
                self.apply_pac(Some(port), s);
                self.publish(Phase::On, vpn_note(), true);
            }
            Err(e) => self.fail(&e),
        }
    }

    /// Updates the PAC script; when it changed and the bypass is on, points the owned
    /// connections at the new versioned URL so nothing keeps using a cached copy.
    fn apply_pac(&mut self, socks: Option<u16>, s: &Settings) {
        if !self.sh.pac.update(socks, &routing(s)) || socks.is_none() {
            return;
        }
        let url = self.sh.pac.url();
        for o in &self.owned {
            if let Err(e) = proxy::set_pac(o.connection.as_deref(), &url) {
                crate::log!("could not update proxy auto-config on {}: {e}", conn_name(&o.connection));
            }
        }
    }

    /// PAC to DIRECT first, then settings back, then the engine: never a moment where
    /// Windows is pointed at a dead proxy.
    fn shutdown_bypass(&mut self) {
        self.sh.pac.update(None, &[]);
        self.restore_owned();
        let was_running = self.engine.is_running();
        self.engine.stop(); // also when ciadpi already died, so its exit isn't reported as a failure
        let _ = self.engine.take_unexpected_exit();
        if was_running {
            crate::log!("ciadpi stopped");
        }
    }

    /// Puts every connection we changed back; keeps the ones that failed for next time.
    /// Never consults `terminating`: this is what quitting relies on.
    fn restore_owned(&mut self) {
        if self.owned.is_empty() {
            return;
        }
        let mut keep: Vec<ConnSettings> = Vec::new();
        for prev in self.owned.clone() {
            let name = conn_name(&prev.connection);
            // Only undo our own change. If something else (the user, IT policy, a VPN client)
            // has set the proxy since, putting the old snapshot back would clobber it.
            if let Ok(now) = proxy::get(prev.connection.as_deref()) {
                if !proxy::is_ours(now.autoconfig_url.as_deref()) {
                    crate::log!("proxy settings on {name} were changed by something else since Splitwire set them; leaving them as they are");
                    continue;
                }
            }
            match proxy::restore(&prev) {
                Ok(()) => crate::log!("proxy settings restored on {name}"),
                Err(e) => {
                    crate::log!("could not restore proxy settings on {name}: {e}; will retry");
                    keep.push(prev);
                }
            }
        }
        self.owned = keep;
        if let Err(e) = settings::save_owned(&self.owned) {
            crate::log!("error: could not save the proxy snapshot: {e}");
        }
    }

    fn fail(&mut self, msg: &str) {
        crate::log!("error: {msg}");
        self.shutdown_bypass();
        self.publish(Phase::Failed(msg.to_string()), None, false);
    }

    /// Sends the new phase to the UI, and moves the checks to the path that is now active
    /// (the bypass when on; WARP if it is connected and the bypass went off or failed).
    /// `fresh` means ciadpi was restarted, so earlier results (and any check in flight) no
    /// longer apply.
    fn publish(&mut self, phase: Phase, note: Option<String>, fresh: bool) {
        let on = phase == Phase::On;
        let port = if on { Some(self.engine.port()) } else { None };
        let kick = self.sh.update(|m| {
            let off = phase == Phase::Off;
            m.state.phase = phase;
            m.state.active_port = port;
            if on {
                m.state.note = note;
            } else if off {
                m.state.note = None;
            }
            if fresh {
                m.route = None; // forces new results below
            }
            m.retarget();
            m.route.is_some() && m.state.results.is_empty()
        });
        if kick {
            self.sh.check();
        }
    }

    /// Validates with a throwaway ciadpi, never the running one; on the worker, so picking
    /// its port can't race a turn-on. Saved here, so a turn-on queued behind uses them.
    fn save_flags(&mut self, flags: String) {
        let mut busy = vec![self.sh.pac.port()];
        if self.engine.is_running() {
            busy.push(self.engine.port());
        }
        let mut test = Engine::new(self.sh.ciadpi.clone());
        let result = test.start(&flags, engine::free_port(19600, &busy));
        test.stop();
        let _ = test.take_unexpected_exit();
        if let Err(e) = result {
            self.sh.update(|m| {
                m.state.validating_flags = false;
                m.state.flags_error = Some(e);
            });
            return;
        }
        let want_on = {
            let mut s = lock(&self.sh.settings);
            s.flags = flags.clone();
            s.want_on
        };
        self.sh.persist();
        crate::log!("flags saved: {flags}");
        self.sh.update(|m| {
            m.state.validating_flags = false;
            m.state.flags = flags;
        });
        // Reconcile restarts ciadpi in place when it runs with other flags (or turns on
        // after a failure).
        if want_on {
            let restart = lock(&self.sh.model).state.phase == Phase::On;
            if restart {
                self.sh.enqueue(Job::Reconcile);
            } else {
                self.sh.set_wanted(true);
            }
        }
    }

    /// The last thing the worker does: put everything back, and save the settings (a
    /// skipped job may not have). Panics are contained so the caller waiting on `shutdown()`
    /// always gets its answer.
    fn final_shutdown(&mut self) {
        if let Err(p) = catch_unwind(AssertUnwindSafe(|| self.shutdown_bypass())) {
            crate::log!("error: internal error during shutdown: {}", panic_text(&*p));
        }
        if let Err(p) = catch_unwind(AssertUnwindSafe(|| self.sh.persist())) {
            crate::log!("error: could not save the settings: {}", panic_text(&*p));
        }
    }

    /// The state after shutdown (not sent to `on_change`: the app is going away).
    fn mark_off(&mut self) {
        self.sh.update(|m| {
            m.state.phase = Phase::Off;
            m.state.active_port = None;
            m.state.checking = false;
        });
    }
}

// ---------------------------------------------------------------------------------------------

pub struct Controller {
    sh: Arc<Shared>,
    worker: Mutex<Option<JoinHandle<()>>>,
    /// Held for the whole of `shutdown`; true once it finished.
    shutdown_done: Mutex<bool>,
}

// Tauri keeps the controller in managed state, shared between threads.
const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Controller>();
};

impl Controller {
    /// Starts the PAC server and the worker, recovers from an earlier crash (kills orphan
    /// ciadpi, restores a leftover snapshot), turns on if `want_on`, starts the 90 s check timer.
    /// `ciadpi` is the path of ciadpi.exe (next to the app exe).
    pub fn start(ciadpi: PathBuf, on_change: Box<dyn Fn(&State) + Send + Sync>) -> Controller {
        crate::log::init();
        let settings = Settings::load();
        let pac = match PacServer::start(PAC_PORT) {
            Ok(p) => p,
            Err(e) => {
                crate::log!("PAC server failed: {e}");
                PacServer::failed(format!("the proxy auto-config server could not start: {e}"))
            }
        };
        pac.update(None, &[]);

        let installed = warp::installed();
        let state = State {
            phase: Phase::Off,
            want_on: settings.want_on,
            busy: false,
            active_port: None,
            results: Vec::new(),
            check_path: None,
            last_check: None,
            checking: false,
            note: None,
            warp: WarpState { installed, loaded: !installed, ..WarpState::default() },
            flags: settings.flags.clone(),
            default_flags: DEFAULT_FLAGS.to_string(),
            sites: settings.sites.clone(),
            default_sites: settings::default_sites(),
            routed: settings.routed.clone(),
            default_routed: settings::default_routed(),
            only_routed: settings.only_routed,
            validating_flags: false,
            flags_error: None,
            login_enabled: false,
            login_message: None,
            log_path: crate::log::path().display().to_string(),
        };
        let want_on = settings.want_on;
        let (tx, rx) = mpsc::channel();
        let sh = Arc::new(Shared {
            model: Mutex::new(Model {
                state,
                session: 0,
                pending: 0,
                warp_refreshing: false,
                warp_refresh_again: false,
                route: None,
            }),
            settings: Mutex::new(settings),
            pac,
            ciadpi: ciadpi.clone(),
            on_change,
            jobs: tx,
            notify_lock: Mutex::new(()),
            dirty: AtomicBool::new(false),
            terminating: AtomicBool::new(false),
            panel_visible: AtomicBool::new(false),
            warp_stop: AtomicBool::new(false),
            login_lock: Mutex::new(()),
        });

        let worker = Worker { sh: sh.clone(), engine: Engine::new(ciadpi), owned: Vec::new() };
        let handle = match std::thread::Builder::new().name("splitwire-worker".into()).spawn(move || worker.run(rx)) {
            Ok(h) => Some(h),
            Err(e) => {
                let msg = format!("could not start the worker thread: {e}");
                crate::log!("error: {msg}");
                sh.update(|m| m.state.phase = Phase::Failed(msg));
                None
            }
        };

        sh.enqueue(Job::Recover);
        if want_on {
            sh.set_wanted(true);
        }
        let ticker = sh.clone();
        let _ = std::thread::Builder::new().name("splitwire-timer".into()).spawn(move || ticker.ticker());
        sh.refresh_login();
        sh.refresh_warp(true);
        sh.notify();

        Controller { sh, worker: Mutex::new(handle), shutdown_done: Mutex::new(false) }
    }

    /// Returns at once.
    pub fn send(&self, command: Command) {
        let sh = &self.sh;
        if sh.terminating() {
            return;
        }
        match command {
            Command::SetOn(on) => sh.set_wanted(on),
            Command::Toggle => {
                let phase = lock(&sh.model).state.phase.clone();
                sh.set_wanted(!matches!(phase, Phase::On | Phase::Starting));
            }
            Command::CheckNow => sh.check(),
            Command::SaveFlags(text) => {
                let flags = engine::normalize_flags(&text);
                sh.update(|m| {
                    m.state.flags_error = None;
                    m.state.validating_flags = true;
                });
                sh.enqueue(Job::SaveFlags(flags));
            }
            Command::SaveSites(text) => {
                let list = probe::parse_hosts(&text);
                let list = if list.is_empty() { settings::default_sites() } else { list };
                lock(&sh.settings).sites = list.clone();
                sh.update(|m| {
                    m.state.sites = list;
                    m.session += 1; // a check in flight was for the old list
                    m.state.results.clear();
                    m.state.last_check = None;
                });
                sh.enqueue(Job::PersistSettings);
                sh.check();
            }
            Command::SaveRouted(text) => {
                let list = probe::parse_hosts(&text);
                let list = if list.is_empty() { settings::default_routed() } else { list };
                lock(&sh.settings).routed = list.clone();
                sh.update(|m| m.state.routed = list);
                sh.enqueue(Job::ApplyRouting);
            }
            Command::SetOnlyRouted(on) => {
                lock(&sh.settings).only_routed = on;
                sh.update(|m| m.state.only_routed = on);
                sh.enqueue(Job::ApplyRouting);
            }
            Command::WarpConnect => sh.run_warp(WarpJob::Connect, "Connecting…", WARP_SEARCH_FAILED, warp_connect_job),
            Command::WarpDisconnect => sh.warp_off(),
            Command::WarpFind => sh.run_warp(WarpJob::Find, "Finding an endpoint…", WARP_SEARCH_FAILED, warp_find_job),
            Command::GetWarp => sh.get_warp(),
            Command::SetLogin(on) => sh.set_login(on),
            Command::PanelVisible(visible) => {
                sh.panel_visible.store(visible, Ordering::SeqCst);
                sh.refresh_login();
                if visible {
                    sh.refresh_installed();
                    sh.refresh_warp(true);
                }
            }
        }
    }

    pub fn state(&self) -> State {
        lock(&self.sh.model).state.clone()
    }

    /// Blocks until everything is put back (PAC to DIRECT, restore, stop ciadpi). For quit
    /// and WM_ENDSESSION. Queued jobs are skipped. Idempotent.
    pub fn shutdown(&self) {
        let mut done = lock(&self.shutdown_done);
        if *done {
            return;
        }
        // Before `terminating`, which makes a running WARP job give up and clear its `job`.
        let warp_job = lock(&self.sh.model).state.warp.job;
        self.sh.terminating.store(true, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel();
        let finished = self.sh.jobs.send(Job::Shutdown(tx)).is_ok() && rx.recv_timeout(SHUTDOWN_TIMEOUT).is_ok();
        if finished {
            if let Some(h) = lock(&self.worker).take() {
                let _ = h.join();
            }
        } else {
            crate::log!("error: shutdown did not finish within {} s", SHUTDOWN_TIMEOUT.as_secs());
        }
        // A WARP connect or search of ours dies with the process, possibly with WARP set to
        // an endpoint that doesn't answer and stuck at "Connecting": leave it disconnected
        // unless it got through. A connection that is up stays up (WARP is its own app, with
        // its own tray icon).
        if matches!(warp_job, Some(WarpJob::Connect | WarpJob::Find))
            && catch_unwind(warp::status).ok().flatten().as_deref() != Some("Connected")
        {
            crate::log!("quitting during a WARP connect: disconnecting WARP");
            let _ = catch_unwind(warp::disconnect);
        }
        *done = true;
    }
}

impl Drop for Controller {
    /// Dropping the controller without `shutdown()` still puts the system back.
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::time::Instant;

    #[cfg(unix)]
    fn wait_for(c: &Controller, what: impl Fn(&State) -> bool, secs: u64) -> State {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let s = c.state();
            if what(&s) || Instant::now() > deadline {
                return s;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    #[test]
    fn routing_only_when_asked() {
        let mut s = Settings { flags: String::new(), sites: vec![], routed: vec!["a.com".into()], only_routed: false, want_on: false };
        assert!(routing(&s).is_empty());
        s.only_routed = true;
        assert_eq!(routing(&s), vec!["a.com".to_string()]);
        assert_eq!(conn_name(&None), "LAN");
        assert_eq!(conn_name(&Some("Work VPN".into())), "Work VPN");
    }

    fn test_state() -> State {
        State {
            phase: Phase::Off,
            want_on: false,
            busy: false,
            active_port: None,
            results: Vec::new(),
            check_path: None,
            last_check: None,
            checking: false,
            note: None,
            warp: WarpState {
                installed: true,
                loaded: true,
                status: Some("Disconnected".into()),
                full_tunnel: true,
                ..WarpState::default()
            },
            flags: String::new(),
            default_flags: String::new(),
            sites: Vec::new(),
            default_sites: Vec::new(),
            routed: Vec::new(),
            default_routed: Vec::new(),
            only_routed: false,
            validating_flags: false,
            flags_error: None,
            login_enabled: false,
            login_message: None,
            log_path: String::new(),
        }
    }

    /// Bypass first, then WARP (only while connected and not mid-action), else no checks.
    #[test]
    fn check_path_follows_bypass_then_warp() {
        let mut s = test_state();
        assert_eq!(route_of(&s), None);
        s.warp.status = Some("Connecting".into());
        assert_eq!(route_of(&s), None);
        s.warp.status = Some("Connected".into());
        assert_eq!(route_of(&s), Some(Route::Warp));
        s.warp.busy = Some("Trying 188.114.97.1:854 (1 of 16)…".into());
        assert_eq!(route_of(&s), None, "a search connects and disconnects as it goes");
        s.warp.busy = None;
        s.warp.full_tunnel = false;
        assert_eq!(route_of(&s), None, "DNS-only or proxy mode: a direct check would go out unprotected");
        s.warp.full_tunnel = true;
        s.phase = Phase::Starting;
        assert_eq!(route_of(&s), Some(Route::Warp));
        s.phase = Phase::On;
        s.active_port = Some(1080);
        assert_eq!(route_of(&s), Some(Route::Bypass { port: 1080, warp: true }));
        s.warp.status = Some("Disconnected".into());
        assert_eq!(route_of(&s), Some(Route::Bypass { port: 1080, warp: false }));
        s.phase = Phase::Failed("x".into());
        s.active_port = None;
        assert_eq!(route_of(&s), None);
        s.warp.installed = false;
        s.warp.status = None;
        assert_eq!(route_of(&s), None);
    }

    /// A path change drops the old results and bumps the session; no change keeps them.
    #[test]
    fn retarget_drops_results_on_a_new_path() {
        let mut m = Model { state: test_state(), session: 0, pending: 0, warp_refreshing: false, warp_refresh_again: false, route: None };
        assert!(!m.retarget());
        m.state.warp.status = Some("Connected".into());
        assert!(m.retarget_kick());
        assert_eq!((m.session, m.state.check_path), (1, Some(CheckPath::Warp)));
        m.state.results = vec![SiteResult { host: "a.com".into(), verdict: probe::Verdict::Pass, detail: "HTTP 200".into() }];
        m.state.last_check = Some(1);
        assert!(!m.retarget());
        assert_eq!(m.state.results.len(), 1);
        m.state.phase = Phase::On;
        m.state.active_port = Some(1080);
        assert!(m.retarget_kick());
        assert_eq!((m.session, m.state.check_path, m.state.results.len(), m.state.last_check), (2, Some(CheckPath::Bypass), 0, None));
        m.state.phase = Phase::Off;
        m.state.active_port = None;
        m.state.warp.status = Some("Disconnected".into());
        assert!(m.retarget());
        assert!(!m.retarget_kick());
        assert_eq!(m.state.check_path, None);
        assert_eq!(serde_json::to_string(&CheckPath::Warp).unwrap(), r#""warp""#);
        assert_eq!(serde_json::to_string(&WarpJob::Find).unwrap(), r#""find""#);
    }

    #[test]
    fn phase_json() {
        assert_eq!(serde_json::to_string(&Phase::On).unwrap(), r#"{"kind":"on"}"#);
        assert_eq!(serde_json::to_string(&Phase::Failed("x".into())).unwrap(), r#"{"kind":"failed","message":"x"}"#);
    }

    /// End to end, in two parts. 1: a ciadpi path that doesn't exist: turning on fails
    /// cleanly and keeps want_on. 2: a shell script standing in for ciadpi: on, restart in
    /// place on new flags, forbidden flags refused, ciadpi death -> Failed, off. On macOS the
    /// proxy layer is a stub, so no system setting is touched; never a real ciadpi path,
    /// since kill_orphans would kill a running Splitwire's.
    #[test]
    #[ignore = "writes the shared demo settings file (temp dir/Splitwire) and takes ~15 s; run with --ignored"]
    #[cfg(unix)]
    fn end_to_end_with_fake_ciadpi() {
        use std::os::unix::fs::PermissionsExt;

        // Part 1.
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let c = Controller::start(
            PathBuf::from("/nonexistent/splitwire-test/ciadpi"),
            Box::new(move |_s: &State| {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let s = wait_for(&c, |s| !s.busy, 10);
        let (orig_on, orig_flags) = (s.want_on, s.flags.clone());
        c.send(Command::SetOn(true));
        let s = wait_for(&c, |s| matches!(s.phase, Phase::Failed(_)) && !s.busy, 10);
        assert!(matches!(s.phase, Phase::Failed(_)), "{:?}", s.phase);
        assert!(s.want_on);
        assert_eq!(s.active_port, None);
        assert!(calls.load(Ordering::SeqCst) > 0);
        let t = Instant::now();
        c.shutdown();
        c.shutdown();
        assert!(t.elapsed() < Duration::from_secs(5));
        c.send(Command::SetOn(false)); // ignored after shutdown
        assert!(!c.state().busy);
        drop(c);

        // Part 2.
        let dir = std::env::temp_dir().join(format!("splitwire-ctl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("ciadpi");
        std::fs::write(&bin, "#!/bin/sh\ncase \"$*\" in *--die*) sleep 2; exit 3;; esac\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let c = Controller::start(bin, Box::new(|_s: &State| {}));
        c.send(Command::SetOn(true));
        let s = wait_for(&c, |s| s.phase == Phase::On && !s.busy, 10);
        assert_eq!(s.phase, Phase::On);
        let port = s.active_port.expect("port");

        c.send(Command::SaveFlags("  --split   2 ".into()));
        let s = wait_for(&c, |s| !s.validating_flags && !s.busy && s.flags == "--split 2" && s.phase == Phase::On, 10);
        assert_eq!(s.flags, "--split 2");
        assert_eq!((s.phase.clone(), s.active_port), (Phase::On, Some(port)), "restarted in place");

        c.send(Command::SaveFlags("--split 3 -p 99".into()));
        let s = wait_for(&c, |s| !s.validating_flags, 10);
        assert!(s.flags_error.as_deref().unwrap_or("").contains("-p"), "{:?}", s.flags_error);
        assert_eq!(s.flags, "--split 2");

        c.send(Command::SaveFlags("--die".into()));
        let s = wait_for(&c, |s| matches!(s.phase, Phase::Failed(_)), 15);
        assert!(matches!(&s.phase, Phase::Failed(m) if m.contains("exited")), "{:?}", s.phase);
        assert!(s.want_on, "a failure keeps want_on");

        c.send(Command::SaveFlags(orig_flags.clone()));
        wait_for(&c, |s| !s.validating_flags && !s.busy && s.flags == orig_flags, 10);
        c.send(Command::SetOn(false));
        let s = wait_for(&c, |s| s.phase == Phase::Off && !s.busy, 10);
        assert_eq!(s.phase, Phase::Off);
        assert_eq!(s.active_port, None);
        c.send(Command::SetOn(orig_on));
        wait_for(&c, |s| !s.busy, 10);
        c.shutdown();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

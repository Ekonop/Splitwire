//! `--demo <state>`: a fake backend for working on the UI (and the only mode on macOS).
//!
//! Same sample states as the macOS `--snapshot` (`../../Sources/Snapshot.swift`). Commands
//! are simulated with short delays so the switch, checks, WARP and Settings can be tried.
//! Never calls into the controller, proxy, engine, log or settings code of splitwire-core
//! (most of it is unimplemented on macOS); only constants and plain types are used.

use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use splitwire_core::controller::{Command, Phase, State, WarpState};
use splitwire_core::probe::{SiteResult, Verdict};
use splitwire_core::settings::DEFAULT_FLAGS;

pub const STATES: &[&str] = &["off", "starting", "on-mixed", "on-warp", "failed", "vpn-warpfail", "many-sites", "flags-error"];

/// `settings::default_routed()`'s list (the 45 macOS domains), copied: that function is
/// implemented in parallel and must not be called from the demo.
const ROUTED: &[&str] = &[
    "steampowered.com", "steamcommunity.com", "steamstatic.com", "steamserver.net",
    "steamcontent.com", "steamusercontent.com", "valvesoftware.com", "steam-chat.com",
    "epicgames.com", "epicgames.dev", "epicgamescdn.com", "unrealengine.com", "fortnite.com",
    "gog.com", "gogalaxy.com", "gog-statics.com",
    "ea.com", "origin.com", "ubisoft.com", "ubi.com", "battle.net", "blizzard.com",
    "riotgames.com", "leagueoflegends.com", "rockstargames.com", "itch.io", "itch.zone",
    "humblebundle.com", "xbox.com", "playstation.com",
    "nexusmods.com", "moddb.com",
    "discord.com", "discord.gg", "discordapp.com", "discordapp.net", "discord.media",
    "reddit.com", "redd.it", "redditmedia.com", "redditstatic.com",
    "telegram.org", "t.me", "twitch.tv", "ttvnw.net",
];

const SITES: &[&str] = &["store.steampowered.com", "steamcommunity.com", "epicgames.com", "gog.com", "discord.com", "www.reddit.com"];

type Notify = Box<dyn Fn(&State) + Send + Sync>;

pub struct Demo {
    state: Arc<Mutex<State>>,
    notify: Arc<Notify>,
}

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

fn r(host: &str, verdict: Verdict, detail: &str) -> SiteResult {
    SiteResult { host: host.into(), verdict, detail: detail.into() }
}

fn mixed() -> Vec<SiteResult> {
    vec![
        r("store.steampowered.com", Verdict::Pass, "HTTP 200"),
        r("steamcommunity.com", Verdict::Blocked, "connection reset after the TLS hello"),
        r("epicgames.com", Verdict::Pass, "HTTP 403"),
        r("gog.com", Verdict::Pass, "HTTP 200"),
        r("discord.com", Verdict::Blocked, "no answer (timed out)"),
        r("www.reddit.com", Verdict::Unreachable, "proxy could not connect (IP block or no network)"),
    ]
}

fn base() -> State {
    let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    State {
        phase: Phase::Off,
        want_on: false,
        busy: false,
        active_port: None,
        results: vec![],
        direct_results: vec![],
        last_check: None,
        checking: false,
        note: None,
        warp: WarpState { installed: true, loaded: true, status: Some("Disconnected".into()), ..Default::default() },
        flags: DEFAULT_FLAGS.into(),
        default_flags: DEFAULT_FLAGS.into(),
        sites: list(SITES),
        default_sites: list(SITES),
        routed: list(ROUTED),
        default_routed: list(ROUTED),
        only_routed: false,
        validating_flags: false,
        flags_error: None,
        login_enabled: true,
        login_message: None,
        log_path: std::env::temp_dir().join("Splitwire-demo.log").display().to_string(),
    }
}

fn sample(name: &str) -> State {
    let mut s = base();
    let on = |s: &mut State| { s.phase = Phase::On; s.want_on = true; s.active_port = Some(1080); };
    match name {
        "starting" => { s.phase = Phase::Starting; s.want_on = true; s.busy = true; }
        "on-mixed" => {
            on(&mut s);
            s.results = mixed();
            s.last_check = Some(now() - 40);
            s.direct_results = vec![r("gog.com", Verdict::Pass, "HTTP 200")];
            s.checking = true;
            s.warp.endpoint = Some("188.114.97.1:854".into());
        }
        "on-warp" => {
            on(&mut s);
            s.results = mixed().into_iter().map(|x| r(&x.host, Verdict::Pass, "HTTP 200")).collect();
            s.last_check = Some(now());
            s.warp.status = Some("Connected".into());
            s.warp.endpoint = Some("188.114.97.1:854".into());
        }
        "failed" => {
            s.phase = Phase::Failed("ciadpi exited (status 9): listen: Address already in use".into());
            s.warp.status = None;
            s.warp.busy = Some("Trying 188.114.98.1:500 (2 of 16)…".into());
        }
        "many-sites" => {
            on(&mut s);
            s.last_check = Some(now());
            let m = mixed();
            let mut all = m.clone();
            all.extend(m.iter().map(|x| r(&format!("x.{}", x.host), Verdict::Pass, "HTTP 200")));
            all.extend(m.iter().take(3).map(|x| r(&format!("y.{}", x.host), Verdict::Pass, "HTTP 200")));
            s.sites = all.iter().map(|x| x.host.clone()).collect();
            s.results = all;
            s.warp.installed = false;
        }
        "vpn-warpfail" => {
            on(&mut s);
            s.note = Some("A VPN connection (Work VPN) is active, so the bypass may not apply.".into());
            s.warp.message = Some("No endpoint got through. The network seems to block WARP by address; Show Log lists the ones tried.".into());
        }
        "flags-error" => {
            s.flags_error = Some("ciadpi refused to start: invalid value: --tlsrec 1+x".into());
        }
        _ => {
            // "off", and anything unknown.
            s.warp.endpoint = Some("188.114.97.1:854".into());
        }
    }
    s
}

impl Demo {
    pub fn start(name: &str, _settings: bool, notify: Notify) -> Demo {
        if !STATES.contains(&name) {
            eprintln!("unknown demo state {name:?}; known: {}", STATES.join(", "));
        }
        Demo { state: Arc::new(Mutex::new(sample(name))), notify: Arc::new(notify) }
    }

    pub fn state(&self) -> State { self.state.lock().unwrap().clone() }

    pub fn send(&self, command: Command) {
        match command {
            Command::Toggle => {
                let on = matches!(self.state().phase, Phase::On | Phase::Starting);
                self.set_on(!on);
            }
            Command::SetOn(on) => self.set_on(on),
            Command::CheckNow => {
                if self.state().phase != Phase::On { return; }
                self.update(|s| s.checking = true);
                self.later(1500, |s| {
                    s.checking = false;
                    s.results = mixed();
                    s.direct_results = vec![r("gog.com", Verdict::Pass, "HTTP 200")];
                    s.last_check = Some(now());
                });
            }
            Command::SaveFlags(text) => {
                let flags = text.split_whitespace().collect::<Vec<_>>().join(" ");
                let flags = if flags.is_empty() { DEFAULT_FLAGS.to_string() } else { flags };
                self.update(|s| { s.validating_flags = true; s.flags_error = None; });
                self.later(1200, move |s| {
                    s.validating_flags = false;
                    if flags.contains("1+x") {
                        s.flags_error = Some("ciadpi refused to start: invalid value: --tlsrec 1+x".into());
                    } else {
                        s.flags = flags;
                    }
                });
            }
            Command::SaveSites(text) => {
                let hosts = parse_hosts(&text);
                self.update(|s| {
                    s.sites = if hosts.is_empty() { s.default_sites.clone() } else { hosts };
                    s.results.clear();
                    s.direct_results.clear();
                });
            }
            Command::SaveRouted(text) => {
                let hosts = parse_hosts(&text);
                self.update(|s| s.routed = if hosts.is_empty() { s.default_routed.clone() } else { hosts });
            }
            Command::SetOnlyRouted(b) => self.update(|s| s.only_routed = b),
            Command::SetLogin(b) => self.update(|s| s.login_enabled = b),
            Command::WarpConnect => {
                self.update(|s| { s.warp.status = Some("Connecting".into()); s.warp.message = None; });
                self.later(1500, |s| s.warp.status = Some("Connected".into()));
            }
            Command::WarpDisconnect => self.update(|s| s.warp.status = Some("Disconnected".into())),
            Command::WarpFind => {
                self.update(|s| { s.warp.busy = Some("Trying 162.159.192.1:2408 (1 of 16)…".into()); s.warp.message = None; });
                self.later(1500, |s| s.warp.busy = Some("Trying 188.114.98.1:500 (2 of 16)…".into()));
                self.later(3000, |s| {
                    s.warp.busy = None;
                    s.warp.message = Some("No endpoint got through. The network seems to block WARP by address; Show Log lists the ones tried.".into());
                });
            }
            Command::PanelVisible(_) => {}
        }
    }

    fn set_on(&self, on: bool) {
        if on {
            self.update(|s| { s.want_on = true; s.busy = true; s.phase = Phase::Starting; s.results.clear(); s.direct_results.clear(); });
            self.later(1000, |s| { s.busy = false; s.phase = Phase::On; s.active_port = Some(1080); s.checking = true; });
            self.later(2500, |s| {
                if s.phase == Phase::On { s.checking = false; s.results = mixed(); s.last_check = Some(now()); }
            });
        } else {
            self.update(|s| { s.want_on = false; s.busy = true; s.phase = Phase::Stopping; });
            self.later(700, |s| {
                s.busy = false; s.phase = Phase::Off; s.active_port = None; s.checking = false;
                s.results.clear(); s.direct_results.clear(); s.note = None;
            });
        }
    }

    fn update(&self, f: impl FnOnce(&mut State)) {
        let snapshot = { let mut s = self.state.lock().unwrap(); f(&mut s); s.clone() };
        (self.notify)(&snapshot);
    }

    fn later(&self, ms: u64, f: impl FnOnce(&mut State) + Send + 'static) {
        let state = self.state.clone();
        let notify = self.notify.clone();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(ms));
            let snapshot = { let mut s = state.lock().unwrap(); f(&mut s); s.clone() };
            notify(&snapshot);
        });
    }
}

/// Port of macOS `normalizeHost`: "https://Store.SteamPowered.com/app/1" -> "store.steampowered.com".
fn normalize_host(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(i) = s.find("://") { s = &s[i + 3..]; }
    let s = s.split(|c| "/?#".contains(c)).next().unwrap_or("");
    let s = s.rsplit('@').next().unwrap_or("");
    let s = s.split(':').next().unwrap_or("");
    let s = s.to_lowercase();
    let s = s.trim_matches('.');
    let ok = s.contains('.') && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-');
    ok.then(|| s.to_string())
}

fn parse_hosts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in text.split(|c: char| c == '\n' || c == ',' || c.is_whitespace()).filter_map(normalize_host) {
        if !out.contains(&h) { out.push(h); }
    }
    out
}

#[cfg(test)]
pub fn sample_for_test(name: &str) -> State { sample(name) }

//! OS seams. Everything above this module talks to these traits, never to `gsettings` or
//! `kwriteconfig` directly, which is what keeps the core testable and the desktop backends
//! replaceable.
//!
//! The snapshot/restore contract is deliberately paranoid:
//!
//!   1. read and persist every key we are about to touch, with `applied=false`
//!   2. flip `applied=true` and fsync
//!   3. mutate
//!
//! Restoring a stale snapshot on the next launch therefore always knows whether a mutation
//! may have happened. Restore is idempotent.

use crate::paths::LinuxPaths;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

pub trait AppPaths {
    fn paths(&self) -> &LinuxPaths;
}

/// The slice of WARP the engine needs. Keeping it a trait lets the whole start/stop lifecycle
/// be exercised against a fake client.
pub trait WarpService: Send + Sync {
    fn registered(&self) -> bool;
    fn full_tunnel(&self) -> bool;
    fn status(&self) -> String;
    fn interface(&self) -> String;
}

pub trait PlatformProxy {
    /// "gnome", "kde" or "none".
    fn backend(&self) -> &'static str;
    /// Persist the old values, then apply the splitwire proxy.
    fn snapshot_and_apply(&self, apply: &ProxyApply) -> Result<(), String>;
    /// Restore whatever the snapshot says, even if it came from a crashed earlier run.
    fn restore(&self) -> Result<bool, String>;
    /// True if an un-restored snapshot is on disk.
    fn stale(&self) -> bool;
    /// Called at startup before anything else.
    fn recover(&self) -> Result<bool, String> {
        if self.stale() {
            self.restore()
        } else {
            Ok(false)
        }
    }
}

pub trait Autostart {
    fn install(&self) -> Result<PathBuf, String>;
    fn remove(&self) -> Result<bool, String>;
    fn installed(&self) -> bool;
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProxyMode {
    Pac { url: String },
    Socks { host: String, port: u16 },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxyApply {
    pub mode: ProxyMode,
    /// Hosts/prefixes that must stay direct (the LAN, localhost).
    pub ignore: Vec<String>,
}

impl ProxyApply {
    pub fn pac(url: impl Into<String>, ignore: Vec<String>) -> ProxyApply {
        ProxyApply {
            mode: ProxyMode::Pac { url: url.into() },
            ignore,
        }
    }
    pub fn socks(host: impl Into<String>, port: u16, ignore: Vec<String>) -> ProxyApply {
        ProxyApply {
            mode: ProxyMode::Socks {
                host: host.into(),
                port,
            },
            ignore,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Entry {
    /// Backend-specific address: "schema key" for gsettings, "group/key" for KDE.
    key: String,
    /// Raw value exactly as the backend returned it; None means "was not set".
    value: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
struct Snapshot {
    backend: String,
    applied: bool,
    entries: Vec<Entry>,
}

/// Chooses a backend from the session, never from guesswork.
pub fn detect_backend() -> &'static str {
    if let Ok(v) = std::env::var("SPLITWIRE_DESKTOP") {
        return match v.to_ascii_lowercase().as_str() {
            "gnome" => "gnome",
            "kde" | "plasma" => "kde",
            _ => "none",
        };
    }
    let desktop = format!(
        "{} {}",
        std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default(),
        std::env::var("DESKTOP_SESSION").unwrap_or_default()
    )
    .to_ascii_lowercase();
    if (desktop.contains("kde") || desktop.contains("plasma"))
        && (which("kwriteconfig6").is_some() || which("kwriteconfig5").is_some())
    {
        return "kde";
    }
    if ["gnome", "unity", "cinnamon", "mate", "budgie", "pop"]
        .iter()
        .any(|d| desktop.contains(d))
        && which("gsettings").is_some()
    {
        return "gnome";
    }
    "none"
}

pub fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|paths| {
        std::env::split_paths(&paths)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    })
}

fn program(env: &str, default: &str) -> String {
    std::env::var(env)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn run(prog: &str, args: &[&str]) -> (bool, String) {
    match Command::new(prog).args(args).output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if !err.is_empty() {
                    text = format!("{text} {err}").trim().to_string();
                }
            }
            (out.status.success(), text)
        }
        Err(e) => (false, e.to_string()),
    }
}

/// kreadconfig/kwriteconfig 6 live on Plasma 6, 5 on Plasma 5. Prefer the matching pair so a
/// snapshot written on one desktop can be read back on the other.
fn kde_tool(env: &str, six: &str, five: &str) -> String {
    let overridden = std::env::var(env).ok().filter(|v| !v.is_empty());
    pick_kde_tool(
        overridden,
        which(six).is_some(),
        which(five).is_some(),
        six,
        five,
    )
}

fn pick_kde_tool(
    overridden: Option<String>,
    has_six: bool,
    has_five: bool,
    six: &str,
    five: &str,
) -> String {
    if let Some(v) = overridden {
        return v;
    }
    if has_six {
        six.to_string()
    } else if has_five {
        // Plasma 5 has no kreadconfig6; reading with it fails and restore() would delete the
        // user's keys instead of putting them back.
        five.to_string()
    } else {
        six.to_string()
    }
}

pub struct DesktopProxy {
    pub paths: LinuxPaths,
    pub backend: &'static str,
}

impl DesktopProxy {
    pub fn new(paths: LinuxPaths) -> DesktopProxy {
        let backend = detect_backend();
        DesktopProxy { paths, backend }
    }

    pub fn with_backend(paths: LinuxPaths, backend: &'static str) -> DesktopProxy {
        DesktopProxy { paths, backend }
    }

    fn snapshot_path(&self) -> PathBuf {
        self.paths.proxy_snapshot()
    }

    fn load(&self) -> Option<Snapshot> {
        std::fs::read_to_string(self.snapshot_path())
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
    }

    fn save(&self, snap: &Snapshot) -> Result<(), String> {
        crate::config::save_to(&self.snapshot_path(), snap)
            .map_err(|e| format!("could not write proxy snapshot: {e}"))
    }

    fn read_keys(&self, keys: &[&str]) -> Result<Vec<Entry>, String> {
        let mut out = Vec::new();
        for key in keys {
            out.push(Entry {
                key: (*key).to_string(),
                value: self.read_key(key)?,
            });
        }
        Ok(out)
    }

    fn read_key(&self, key: &str) -> Result<Option<String>, String> {
        match self.backend {
            "gnome" => {
                let (schema, k) = key.split_once(' ').ok_or("bad gnome key")?;
                let gsettings = program("SPLITWIRE_GSETTINGS", "gsettings");
                let (ok, out) = run(&gsettings, &["get", schema, k]);
                if ok && !out.is_empty() {
                    Ok(Some(out))
                } else {
                    Ok(None)
                }
            }
            "kde" => {
                let (group, k) = key.split_once('/').ok_or("bad kde key")?;
                let reader = kde_tool("SPLITWIRE_KREADCONFIG", "kreadconfig6", "kreadconfig5");
                let (ok, out) = run(
                    &reader,
                    &["--file", "kioslaverc", "--group", group, "--key", k],
                );
                if ok && !out.is_empty() {
                    Ok(Some(out))
                } else {
                    Ok(None)
                }
            }
            _ => Ok(None),
        }
    }

    fn write_key(&self, key: &str, value: Option<&str>) -> Result<(), String> {
        match self.backend {
            "gnome" => {
                let (schema, k) = key.split_once(' ').ok_or("bad gnome key")?;
                let gsettings = program("SPLITWIRE_GSETTINGS", "gsettings");
                match value {
                    Some(v) => {
                        let (ok, err) = run(&gsettings, &["set", schema, k, v]);
                        if ok {
                            Ok(())
                        } else {
                            Err(format!("gsettings set {schema} {k}: {err}"))
                        }
                    }
                    None => {
                        let (ok, err) = run(&gsettings, &["reset", schema, k]);
                        if ok {
                            Ok(())
                        } else {
                            Err(format!("gsettings reset {schema} {k}: {err}"))
                        }
                    }
                }
            }
            "kde" => {
                let (group, k) = key.split_once('/').ok_or("bad kde key")?;
                let writer = if which("kwriteconfig6").is_some() {
                    program("SPLITWIRE_KWRITECONFIG", "kwriteconfig6")
                } else {
                    program("SPLITWIRE_KWRITECONFIG", "kwriteconfig5")
                };
                let mut args = vec!["--file", "kioslaverc", "--group", group, "--key", k];
                match value {
                    Some(v) => args.push(v),
                    None => args.push("--delete"),
                }
                let (ok, err) = run(&writer, &args);
                if ok {
                    Ok(())
                } else {
                    Err(format!("kwriteconfig {group} {k}: {err}"))
                }
            }
            _ => Ok(()),
        }
    }

    fn reload(&self) {
        if self.backend == "kde" {
            let _ = Command::new("dbus-send")
                .args([
                    "--session",
                    "--type=signal",
                    "/KIO/Scheduler",
                    "org.kde.KIO.Scheduler.reparseSlaveConfiguration",
                    "string:",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

const GNOME_KEYS: &[&str] = &[
    "org.gnome.system.proxy mode",
    "org.gnome.system.proxy autoconfig-url",
    "org.gnome.system.proxy ignore-hosts",
    "org.gnome.system.proxy use-same-proxy",
    "org.gnome.system.proxy.http host",
    "org.gnome.system.proxy.http port",
    "org.gnome.system.proxy.https host",
    "org.gnome.system.proxy.https port",
    "org.gnome.system.proxy.socks host",
    "org.gnome.system.proxy.socks port",
];

const KDE_KEYS: &[&str] = &[
    "Proxy Settings/ProxyType",
    "Proxy Settings/httpProxy",
    "Proxy Settings/httpsProxy",
    "Proxy Settings/socksProxy",
    "Proxy Settings/NoProxyFor",
    "Proxy Settings/Proxy Config Script",
];

impl PlatformProxy for DesktopProxy {
    fn backend(&self) -> &'static str {
        self.backend
    }

    fn stale(&self) -> bool {
        self.load().map(|s| s.applied).unwrap_or(false)
    }

    fn snapshot_and_apply(&self, apply: &ProxyApply) -> Result<(), String> {
        if self.backend == "none" {
            return Ok(());
        }
        // A stale snapshot from a crash must be restored before taking a new one, otherwise
        // the old originals would be overwritten by our own values.
        if self.stale() {
            self.restore()?;
        }
        let keys: &[&str] = if self.backend == "gnome" {
            GNOME_KEYS
        } else {
            KDE_KEYS
        };
        let entries = self.read_keys(keys)?;
        let mut snap = Snapshot {
            backend: self.backend.to_string(),
            applied: false,
            entries,
        };
        // Phase 1: durable snapshot of the originals. If this fails, mutate nothing.
        self.save(&snap)?;
        // Phase 2: mark that a mutation may follow.
        snap.applied = true;
        self.save(&snap)?;

        let mut result = Ok(());
        if self.backend == "gnome" {
            let set = |k: &str, v: &str| {
                let (ok, err) = run(
                    &program("SPLITWIRE_GSETTINGS", "gsettings"),
                    &["set", "org.gnome.system.proxy", k, v],
                );
                if ok {
                    Ok(())
                } else {
                    Err(format!("gsettings set {k}: {err}"))
                }
            };
            let ignore = format!(
                "[{}]",
                apply
                    .ignore
                    .iter()
                    .map(|h| format!("'{h}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            result = (|| {
                set("ignore-hosts", &ignore)?;
                match &apply.mode {
                    ProxyMode::Pac { url } => {
                        set("autoconfig-url", &format!("'{url}'"))?;
                        set("mode", "'auto'")?;
                    }
                    ProxyMode::Socks { host, port } => {
                        let p = port.to_string();
                        // ciadpi speaks SOCKS5 only; pointing the HTTP(S) proxy keys at it makes
                        // HTTP clients speak the wrong protocol.
                        let (ok, err) = run(
                            &program("SPLITWIRE_GSETTINGS", "gsettings"),
                            &[
                                "set",
                                "org.gnome.system.proxy.socks",
                                "host",
                                &format!("'{host}'"),
                            ],
                        );
                        if !ok {
                            return Err(format!("gsettings set socks host: {err}"));
                        }
                        let (ok, err) = run(
                            &program("SPLITWIRE_GSETTINGS", "gsettings"),
                            &["set", "org.gnome.system.proxy.socks", "port", &p],
                        );
                        if !ok {
                            return Err(format!("gsettings set socks port: {err}"));
                        }
                        set("use-same-proxy", "false")?;
                        set("mode", "'manual'")?;
                    }
                }
                Ok(())
            })();
        } else if self.backend == "kde" {
            let ignore = apply.ignore.join(",");
            result = (|| {
                self.write_key("Proxy Settings/NoProxyFor", Some(&ignore))?;
                match &apply.mode {
                    ProxyMode::Pac { url } => {
                        self.write_key("Proxy Settings/ProxyType", Some("2"))?;
                        self.write_key("Proxy Settings/Proxy Config Script", Some(url))?;
                    }
                    ProxyMode::Socks { host, port } => {
                        let proxy = format!("socks://{host} {port}");
                        self.write_key("Proxy Settings/socksProxy", Some(&proxy))?;
                        self.write_key("Proxy Settings/ProxyType", Some("1"))?;
                    }
                }
                Ok(())
            })();
            self.reload();
        }
        // If a mutation failed, put everything back now rather than leaving a half-applied
        // desktop pointed at nothing.
        if result.is_err() {
            let _ = self.restore();
        }
        result
    }

    fn restore(&self) -> Result<bool, String> {
        let Some(snap) = self.load() else {
            return Ok(false);
        };
        let mut errors = Vec::new();
        for entry in &snap.entries {
            if let Err(e) = self.write_key(&entry.key, entry.value.as_deref()) {
                errors.push(e);
            }
        }
        if self.backend == "kde" {
            self.reload();
        }
        // Only drop the snapshot if every key went back; otherwise keep it so the next launch
        // can retry instead of losing the originals forever.
        if errors.is_empty() {
            let _ = std::fs::remove_file(self.snapshot_path());
            Ok(true)
        } else {
            Err(errors.join("; "))
        }
    }
}

/// `~/.config/autostart/splitwire.desktop`; the tray app tolerates being started twice.
pub struct XdgAutostart {
    pub paths: LinuxPaths,
}

impl XdgAutostart {
    pub fn new(paths: LinuxPaths) -> XdgAutostart {
        XdgAutostart { paths }
    }

    pub fn desktop_file(&self) -> PathBuf {
        let config = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| self.paths.home.join(".config"));
        config.join("autostart/splitwire.desktop")
    }
}

impl Autostart for XdgAutostart {
    fn install(&self) -> Result<PathBuf, String> {
        let path = self.desktop_file();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let exec = std::env::var("SPLITWIRE_TRAY").unwrap_or_else(|_| "splitwire-tray".to_string());
        let body = format!(
            "[Desktop Entry]\nType=Application\nName=Splitwire\nComment=DPI bypass and WARP unblocker\nExec={exec} --hidden\nIcon=io.splitwire.linux\nStartupWMClass=io.splitwire.linux\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        );
        std::fs::write(&path, body).map_err(|e| e.to_string())?;
        Ok(path)
    }

    fn remove(&self) -> Result<bool, String> {
        let path = self.desktop_file();
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.to_string()),
        }
    }

    fn installed(&self) -> bool {
        self.desktop_file().is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    fn script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        let mut f = std::fs::File::create(&p).unwrap();
        f.write_all(body.as_bytes()).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    #[test]
    fn gnome_snapshot_restores_every_key() {
        let dir = std::env::temp_dir().join(format!("splitwire-gnome-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("calls.log");
        // Fake gsettings: `get` returns a stable fake value, `set`/`reset` log the call.
        let g = script(
            &dir,
            "gsettings",
            &format!(
                "#!/bin/sh\ncase \"$1\" in get) case \"$3\" in mode) echo \"'none'\" ;; ignore-hosts) echo \"['localhost']\" ;; port) echo \"0\" ;; use-same-proxy) echo \"false\" ;; *) echo \"''\" ;; esac ;; *) echo \"$@\" >> '{}' ;; esac\n",
                log.display()
            ),
        );
        std::env::set_var("SPLITWIRE_GSETTINGS", &g);
        let paths = LinuxPaths {
            home: dir.clone(),
            config: dir.clone(),
            data: dir.clone(),
            state: dir.clone(),
            runtime: dir.clone(),
        };
        let proxy = DesktopProxy::with_backend(paths, "gnome");
        proxy
            .snapshot_and_apply(&ProxyApply::socks(
                "127.0.0.1",
                1080,
                vec!["10.42.0.0/24".into()],
            ))
            .unwrap();
        assert!(proxy.stale());
        assert!(proxy.restore().unwrap());
        assert!(!proxy.stale());
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            calls.contains("set org.gnome.system.proxy mode 'manual'"),
            "{calls}"
        );
        // Restore writes the snapshot back verbatim.
        assert!(
            calls.contains("set org.gnome.system.proxy mode 'none'"),
            "{calls}"
        );
        assert!(
            calls.contains("set org.gnome.system.proxy ignore-hosts ['localhost']"),
            "{calls}"
        );
        std::env::remove_var("SPLITWIRE_GSETTINGS");
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn headless_is_a_noop() {
        let dir = std::env::temp_dir().join(format!("splitwire-headless-{}", std::process::id()));
        let paths = LinuxPaths {
            home: dir.clone(),
            config: dir.clone(),
            data: dir.clone(),
            state: dir.clone(),
            runtime: dir.clone(),
        };
        let proxy = DesktopProxy::with_backend(paths, "none");
        proxy
            .snapshot_and_apply(&ProxyApply::socks("127.0.0.1", 1080, vec![]))
            .unwrap();
        assert_eq!(proxy.backend(), "none");
        assert!(!proxy.stale());
    }

    #[test]
    fn kde_tool_falls_back_to_plasma5_reader() {
        assert_eq!(
            pick_kde_tool(None, false, true, "kreadconfig6", "kreadconfig5"),
            "kreadconfig5"
        );
        assert_eq!(
            pick_kde_tool(None, true, true, "kreadconfig6", "kreadconfig5"),
            "kreadconfig6"
        );
        assert_eq!(
            pick_kde_tool(
                Some("fake".into()),
                true,
                true,
                "kreadconfig6",
                "kreadconfig5"
            ),
            "fake"
        );
    }
}

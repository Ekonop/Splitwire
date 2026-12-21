//! Settings, persisted as JSON under `$XDG_CONFIG_HOME/splitwire/settings.json`.
//!
//! Writes are atomic (temp file, fsync, rename). That matters for the proxy snapshot next to
//! it: the snapshot must be durable *before* any desktop proxy key is mutated, otherwise a
//! crash could leave the desktop pointed at a port nobody is listening on.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::Path;

pub const SOCKS_PORT: u16 = 1080;
pub const PAC_PORT: u16 = 19590;
/// 90 s at the upstream 500 ms tick.
pub const HEALTH_SECONDS: u64 = 90;

/// Linux default. The first two groups match macOS/Windows. The third adds split+disorder,
/// which tames the DPI boxes that let a bare `--tlsrec` through but reset fragmented hellos.
pub const DEFAULT_FLAGS: &str = "--tlsrec 1+s -A torst,ssl_err --tlsrec 1:30:1+s -A torst,ssl_err --tlsrec 1+s --split 1+s --disorder 3+s -A torst,ssl_err --disorder 1 --fake -1";

/// Arguments always passed before the user's flags. `-U`: no UDP, so no firewall prompt and
/// no stray QUIC traffic that would bypass the TCP desync.
pub const FIXED_ARGS: &[&str] = &["-i", "127.0.0.1", "-U"];

pub fn default_sites() -> Vec<String> {
    [
        "store.steampowered.com",
        "steamcommunity.com",
        "epicgames.com",
        "gog.com",
        "discord.com",
        "www.reddit.com",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

/// Same 45 domains as macOS and Windows.
pub fn default_routed() -> Vec<String> {
    [
        "steampowered.com",
        "steamcommunity.com",
        "steamstatic.com",
        "steamserver.net",
        "steamcontent.com",
        "steamusercontent.com",
        "valvesoftware.com",
        "steam-chat.com",
        "epicgames.com",
        "epicgames.dev",
        "epicgamescdn.com",
        "unrealengine.com",
        "fortnite.com",
        "gog.com",
        "gogalaxy.com",
        "gog-statics.com",
        "ea.com",
        "origin.com",
        "ubisoft.com",
        "ubi.com",
        "battle.net",
        "blizzard.com",
        "riotgames.com",
        "leagueoflegends.com",
        "rockstargames.com",
        "itch.io",
        "itch.zone",
        "humblebundle.com",
        "xbox.com",
        "playstation.com",
        "nexusmods.com",
        "moddb.com",
        "discord.com",
        "discord.gg",
        "discordapp.com",
        "discordapp.net",
        "discord.media",
        "reddit.com",
        "redd.it",
        "redditmedia.com",
        "redditstatic.com",
        "telegram.org",
        "t.me",
        "twitch.tv",
        "ttvnw.net",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub flags: String,
    pub sites: Vec<String>,
    pub routed: Vec<String>,
    pub only_routed: bool,
    pub socks_port: u16,
    pub pac_port: u16,
    /// Bind ciadpi and the PAC to this address instead of loopback. Set by a LAN
    /// integrator to the AP gateway (e.g. 10.42.0.1); never 0.0.0.0.
    pub lan_bind: Option<String>,
    /// Apply GNOME/KDE proxy settings. Headless installs leave this false.
    pub desktop_proxy: bool,
    /// "pac" (default) or "socks".
    pub proxy_mode: String,
    /// Add the LAN range to WARP's split-tunnel exclusions so clients can still reach
    /// the host and the management UI while WARP carries their internet traffic.
    pub exclude_lan: bool,
    /// Ranges this tool added to WARP's split tunnel; removed on stop so we never accumulate
    /// exclusions across runs.
    pub exclude_ranges: Vec<String>,
    /// Ask WARP to hunt for a reachable endpoint before connecting.
    pub find_endpoint: bool,
    /// WireGuard is the only protocol that yields a full tunnel on Linux; recorded so the UI
    /// can explain when the installed client fell back to MASQUE.
    pub prefer_wireguard: bool,
    pub health_seconds: u64,
    /// Ask GitHub once a day whether a newer Splitwire exists.
    pub update_checks: bool,
    /// Last time GitHub answered (Unix seconds; 0 = never).
    pub update_checked_at: u64,
    /// Last time a check was tried, whether or not it reached GitHub.
    pub update_tried_at: u64,
    pub latest_version: Option<String>,
    pub dismissed_version: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            flags: DEFAULT_FLAGS.into(),
            sites: default_sites(),
            routed: default_routed(),
            only_routed: false,
            socks_port: SOCKS_PORT,
            pac_port: PAC_PORT,
            lan_bind: None,
            desktop_proxy: true,
            proxy_mode: "pac".into(),
            exclude_lan: true,
            exclude_ranges: Vec::new(),
            find_endpoint: true,
            prefer_wireguard: true,
            health_seconds: HEALTH_SECONDS,
            update_checks: true,
            update_checked_at: 0,
            update_tried_at: 0,
            latest_version: None,
            dismissed_version: None,
        }
    }
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        load_from(path)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        save_to(path, self)
    }

    /// Rejects values that would expose the bypass on a public interface or break the
    /// proxy contract. Called before every start.
    pub fn validate(&self) -> Result<(), String> {
        if self.socks_port == 0 || self.pac_port == 0 {
            return Err("ports must be non-zero".into());
        }
        if let Some(bind) = &self.lan_bind {
            let addr: std::net::Ipv4Addr = bind
                .parse()
                .map_err(|_| format!("lan_bind is not an IPv4 address: {bind}"))?;
            if addr.is_unspecified() {
                return Err(
                    "lan_bind must not be 0.0.0.0 / ::; bind the LAN gateway or loopback".into(),
                );
            }
            if !addr.is_loopback() && !is_private(addr.into()) {
                return Err(format!(
                    "refusing to bind the bypass on a public address: {addr}"
                ));
            }
        }
        if self.proxy_mode != "pac" && self.proxy_mode != "socks" {
            return Err("proxy_mode must be \"pac\" or \"socks\"".into());
        }
        Ok(())
    }
}

fn is_private(addr: std::net::IpAddr) -> bool {
    match addr {
        std::net::IpAddr::V4(v4) => v4.is_private() || v4.is_link_local(),
        std::net::IpAddr::V6(v6) => v6.is_unique_local() || v6.is_loopback(),
    }
}

pub fn load_from<T: DeserializeOwned + Default>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_to<T: Serialize>(path: &Path, value: &T) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let data = serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?;
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&data)?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_validation() {
        let s = Settings::default();
        assert_eq!(s.routed.len(), 45);
        assert!(s.validate().is_ok());
        assert_eq!(s.flags, DEFAULT_FLAGS);
    }

    #[test]
    fn refuses_public_bind() {
        let mut s = Settings {
            lan_bind: Some("0.0.0.0".into()),
            ..Default::default()
        };
        assert!(s.validate().is_err());
        s.lan_bind = Some("8.8.8.8".into());
        assert!(s.validate().is_err());
        s.lan_bind = Some("10.42.0.1".into());
        assert!(s.validate().is_ok());
    }

    #[test]
    fn round_trips_atomically() {
        let dir = std::env::temp_dir().join(format!("splitwire-cfg-{}", std::process::id()));
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.sites.push("example.com".into());
        s.save(&path).unwrap();
        let loaded = Settings::load(&path);
        assert_eq!(loaded.sites, s.sites);
        std::fs::remove_dir_all(dir).ok();
    }
}

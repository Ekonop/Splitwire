//! WARP endpoint hunting data and `warp-cli` output parsing, shared by the desktop ports.
//!
//! The candidate list is deliberately literal. Cloudflare's 188.114.96.0/22 is the closest
//! block to the consumer WARP edge, and DPI middleboxes tend to allow one of these
//! IP:port pairs while resetting the rest; the order below is "known good first, then scan".

use serde::{Deserialize, Serialize};

pub const TRY_SECONDS: u64 = 18;
pub const MAX_TRIES: usize = 16;
pub const WARP_CIDR: &str = "188.114.96.0/22";
/// Endpoint used when an explicit override is not wanted.
pub const DEFAULT_ENDPOINT: &str = "engage.cloudflareclient.com:2408";

const KNOWN: [&str; 2] = ["188.114.97.1:854", "188.114.98.1:500"];
const IPS: [&str; 4] = [
    "188.114.97.1",
    "188.114.98.1",
    "188.114.99.1",
    "188.114.96.1",
];
const PORTS: [u16; 18] = [
    854, 500, 2408, 1701, 4500, 880, 894, 908, 939, 987, 1018, 1074, 2371, 3138, 4177, 5279, 7103,
    8742,
];

/// The exact probing order: the two known-good pairs first, then every IP × port pair.
pub fn candidates() -> Vec<String> {
    let mut out: Vec<String> = KNOWN.iter().map(|s| s.to_string()).collect();
    for ip in IPS {
        for port in PORTS {
            let ep = format!("{ip}:{port}");
            if !out.contains(&ep) {
                out.push(ep);
            }
        }
    }
    out
}

/// Why the endpoint search ended.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SearchEnd {
    /// A candidate connected; `SearchOutcome::endpoint` carries it.
    Connected,
    /// stop() was called.
    Stopped,
    /// The API refused this client (TOS, registration, permission).
    Refused(String),
    /// WireGuard is unusable here and WARP fell back to MASQUE.
    DialsMasque(Option<String>),
    /// Every candidate was tried; carries how many.
    NoneWorked(usize),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Registration {
    pub registered: bool,
    /// WireGuard public key (64 hex) or MASQUE P-256 point (DER SubjectPublicKeyInfo).
    pub public_key: Option<String>,
    pub is_masque: bool,
    pub account_type: Option<String>,
    pub device_id: Option<String>,
}

/// Parses `warp-cli registration show`. Cloudflare prints `Missing registration` (or a
/// `registration new` hint) when there is nothing to show.
pub fn parse_registration(text: &str) -> Registration {
    let lower = text.to_lowercase();
    if lower.contains("missing registration") || lower.contains("not registered") {
        return Registration {
            registered: false,
            public_key: None,
            is_masque: false,
            account_type: None,
            device_id: None,
        };
    }
    let field = |name: &str| -> Option<String> {
        text.lines().find_map(|line| {
            let (k, v) = line.split_once(':')?;
            if k.trim().eq_ignore_ascii_case(name) {
                Some(v.trim().to_string())
            } else {
                None
            }
        })
    };
    let public_key = field("Public key").or_else(|| field("Public Key"));
    let is_masque = public_key.as_deref().map(is_masque_key).unwrap_or(false);
    Registration {
        registered: public_key.is_some() || lower.contains("account type"),
        public_key,
        is_masque,
        account_type: field("Account type"),
        device_id: field("Device ID"),
    }
}

/// WireGuard keys are 32 raw bytes as 64 hex characters. MASQUE keys are a DER
/// SubjectPublicKeyInfo that ends in the uncompressed P-256 point `04 || X || Y`
/// (the `03420004` prefix the macOS/Windows clients look for).
pub fn is_masque_key(key: &str) -> bool {
    let k = key.trim();
    if k.len() == 64 && k.chars().all(|c| c.is_ascii_hexdigit()) {
        return false;
    }
    k.to_lowercase().contains("03420004") || (k.starts_with("3059") && k.len() > 120)
}

/// Normalises `warp-cli status` output. Accepts both `status -j` JSON and the text form.
pub fn parse_status(text: &str) -> String {
    let t = text.trim();
    if t.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(t) {
            if let Some(s) = v.get("status").and_then(|s| s.as_str()) {
                return s.to_string();
            }
        }
    }
    for line in t.lines() {
        if let Some(rest) = line.trim().strip_prefix("Status update:") {
            return rest.trim().to_string();
        }
    }
    t.lines().next().unwrap_or("").trim().to_string()
}

pub fn is_connected(status: &str) -> bool {
    status.eq_ignore_ascii_case("connected")
}

/// `warp-cli settings` prints `Override WARP endpoint: 1.2.3.4:854` (absent when unset).
pub fn parse_endpoint(settings: &str) -> Option<String> {
    for line in settings.lines() {
        if let Some(v) = value_after_label(line, "Override WARP endpoint") {
            if !v.is_empty() && v != "None" {
                return Some(v.to_string());
            }
        }
    }
    // Some builds print the endpoint without the label.
    settings
        .lines()
        .filter_map(|l| l.trim().strip_prefix("Endpoint:"))
        .map(|v| v.trim().to_string())
        .find(|v| v.contains(':') && !v.is_empty())
}

/// `Mode: Warp` / `Mode: WarpProxy` / `Mode: TunnelOnly` / `Mode: DoH`.
pub fn parse_mode(settings: &str) -> Option<String> {
    settings
        .lines()
        .find_map(|line| value_after_label(line, "Mode").map(|v| v.to_string()))
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

/// `warp-cli settings` prefixes rows with provenance and a tab, for example
/// `(consumer overrides)\tWARP tunnel protocol: WireGuard`, and endpoint values contain
/// their own colons (`188.114.97.1:854`). Match the label, then take everything after the
/// first colon that follows it.
fn value_after_label<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    // Rows look like `(consumer overrides)\tWARP tunnel protocol: WireGuard`. Only accept the
    // label at the start of the final tab-separated field so substrings such as
    // "Split Tunnel mode" can never be mistaken for "Mode".
    let field = line.rsplit('\t').next().unwrap_or(line).trim_start();
    let rest = strip_prefix_ignore_case(field, label)?;
    rest.trim_start().strip_prefix(':').map(|v| v.trim())
}

/// A full tunnel is what routes other hosts' traffic (LAN clients) through WARP. Proxy mode
/// only offers a local listener and would silently leave those clients unprotected.
pub fn full_tunnel(mode: &str) -> bool {
    let m = mode.trim();
    m.starts_with("Warp") && !m.starts_with("WarpProxy") && m != "TunnelOnly"
}

pub fn parse_protocol(settings: &str) -> Option<String> {
    settings
        .lines()
        .find_map(|line| value_after_label(line, "WARP tunnel protocol").map(|v| v.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_label_is_not_a_substring_match() {
        let s = "(default)\tSplit Tunnel mode: Exclude\n(user set)\tMode: Warp\n";
        assert_eq!(parse_mode(s).as_deref(), Some("Warp"));
        assert!(full_tunnel(&parse_mode(s).unwrap()));
    }

    #[test]
    fn parses_real_v2_settings_rows() {
        let s = "Merged configuration:\n\
                 (user set)\tMode: Warp\n\
                 (consumer overrides)\tWARP tunnel protocol: WireGuard\n\
                 (user set)\tOverride WARP endpoint: 188.114.97.1:854\n";
        assert_eq!(parse_mode(s).as_deref(), Some("Warp"));
        assert_eq!(parse_protocol(s).as_deref(), Some("WireGuard"));
        assert_eq!(parse_endpoint(s).as_deref(), Some("188.114.97.1:854"));
    }

    #[test]
    fn candidate_order_and_size() {
        let c = candidates();
        assert_eq!(c[0], "188.114.97.1:854");
        assert_eq!(c[1], "188.114.98.1:500");
        assert_eq!(c.len(), 72);
        assert_eq!(c.iter().filter(|e| **e == "188.114.96.1:8742").count(), 1);
    }

    #[test]
    fn parses_json_and_text_status() {
        assert_eq!(
            parse_status(r#"{"status":"Connected","reason":null}"#),
            "Connected"
        );
        assert_eq!(parse_status("Status update: Connecting\n"), "Connecting");
    }

    #[test]
    fn parses_settings() {
        let s = "Mode: Warp\nWARP tunnel protocol: WireGuard\nOverride WARP endpoint: 188.114.97.1:854\n";
        assert_eq!(parse_endpoint(s).as_deref(), Some("188.114.97.1:854"));
        assert_eq!(parse_mode(s).as_deref(), Some("Warp"));
        assert!(full_tunnel("Warp"));
        assert!(!full_tunnel("WarpProxy"));
        assert!(!full_tunnel("TunnelOnly"));
        assert_eq!(parse_protocol(s).as_deref(), Some("WireGuard"));
        assert_eq!(parse_endpoint("Mode: Warp\n"), None);
    }

    #[test]
    fn registration_keys() {
        let wg = "Account type: Free\nPublic key: 0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\n";
        let r = parse_registration(wg);
        assert!(r.registered && !r.is_masque);
        let masque = "Account type: Free\nPublic key: 3059301306072a8648ce3d020106082a8648ce3d030107034200044761e2ff\n";
        assert!(parse_registration(masque).is_masque);
        assert!(!parse_registration("Missing registration").registered);
    }
}

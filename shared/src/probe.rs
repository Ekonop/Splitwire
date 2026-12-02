//! Health checks via curl, with the same exit-code mapping as the macOS client.
//!
//! A check must never accidentally bypass the tunnel it is testing, so the route is explicit:
//! `Direct` only makes sense while a full-tunnel WARP session is up, `Socks` goes through
//! ciadpi, and `Interface` binds curl to a named interface (used by the hotspot integrator).

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Pass,
    Blocked,
    Unreachable,
}

impl Verdict {
    /// "pass", "blocked", "unreachable" (as in the log).
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Blocked => "blocked",
            Verdict::Unreachable => "unreachable",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SiteResult {
    pub host: String,
    pub verdict: Verdict,
    pub detail: String,
}

/// How a probe reaches the network.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Route {
    /// No proxy: rely on the OS routing table (WARP full tunnel).
    Direct,
    /// ciadpi's SOCKS5 listener on loopback.
    Socks(u16),
    /// ciadpi's SOCKS5 listener on an explicit address (hotspot gateway bind).
    SocksAt(String, u16),
    /// Bind curl to this interface, e.g. the hotspot AP.
    Interface(String),
}

impl Route {
    pub fn from_socks(port: Option<u16>) -> Route {
        match port {
            Some(p) => Route::Socks(p),
            None => Route::Direct,
        }
    }
}

/// "https://store.steampowered.com/app/1" -> "store.steampowered.com"; None if not a host name.
pub fn normalize_host(raw: &str) -> Option<String> {
    let mut s = raw.trim();
    if let Some(i) = s.find("://") {
        s = &s[i + 3..];
    }
    // Like Swift's split: empty pieces are skipped.
    s = s
        .split(['/', '?', '#'])
        .find(|p| !p.is_empty())
        .unwrap_or("");
    s = s.split('@').rfind(|p| !p.is_empty()).unwrap_or("");
    s = s.split(':').find(|p| !p.is_empty()).unwrap_or("");
    let lower = s.to_lowercase();
    let host = lower.trim_matches('.');
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-';
    if host.contains('.') && host.chars().all(allowed) {
        Some(host.to_string())
    } else {
        None
    }
}

/// Parses a list typed by the user (newlines, commas, spaces), normalised, de-duplicated, in order.
pub fn parse_hosts(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for piece in text.split(|c: char| c == ',' || c.is_whitespace()) {
        if let Some(h) = normalize_host(piece) {
            if !out.contains(&h) {
                out.push(h);
            }
        }
    }
    out
}

/// Maps curl's exit code (and its `%{http_code}` output) to a verdict: any HTTP answer =
/// pass; reset/timeout after the TLS hello = blocked; DNS or TCP failure = unreachable (an
/// IP block or no network, which splitting can't fix).
pub fn classify(host: &str, code: i32, out: &str) -> SiteResult {
    let (verdict, detail) = match code {
        0 => (Verdict::Pass, format!("HTTP {}", out.trim())),
        35 | 56 => (
            Verdict::Blocked,
            "connection reset after the TLS hello".to_string(),
        ),
        28 => (Verdict::Blocked, "no answer (timed out)".to_string()),
        52 => (Verdict::Blocked, "empty reply".to_string()),
        6 => (Verdict::Unreachable, "DNS lookup failed".to_string()),
        7 => (Verdict::Unreachable, "could not connect".to_string()),
        97 => (
            Verdict::Unreachable,
            "proxy could not connect (IP block or no network)".to_string(),
        ),
        60 => (
            Verdict::Pass,
            "server reached (certificate problem)".to_string(),
        ),
        n => (Verdict::Blocked, format!("curl error {n}")),
    };
    SiteResult {
        host: host.to_string(),
        verdict,
        detail,
    }
}

pub fn curl() -> &'static str {
    if cfg!(windows) {
        "curl.exe"
    } else {
        "/usr/bin/curl"
    }
}

/// Opens https://host/ over `route`. `--socks5-hostname` keeps DNS inside the proxy, so the
/// resolver never sees (and never leaks) the blocked domain.
pub fn probe_via(host: &str, route: &Route) -> SiteResult {
    let null = if cfg!(windows) { "NUL" } else { "/dev/null" };
    let mut args: Vec<String> = [
        "-s",
        "-o",
        null,
        "-w",
        "%{http_code}",
        "--connect-timeout",
        "5",
        "--max-time",
        "10",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if cfg!(windows) {
        // Schannel's revocation check fails behind DPI filters (and with no network to the
        // CRL servers), which would read as a block.
        args.push("--ssl-no-revoke".into());
    }
    match route {
        Route::Direct => {}
        Route::Socks(p) => {
            args.push("--socks5-hostname".into());
            args.push(format!("127.0.0.1:{p}"));
        }
        Route::SocksAt(host, p) => {
            args.push("--socks5-hostname".into());
            args.push(format!("{host}:{p}"));
        }
        Route::Interface(iface) => {
            args.push("--interface".into());
            args.push(iface.clone());
        }
    }
    args.push(format!("https://{host}/"));
    let refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let (code, out) = crate::run(curl(), &refs);
    classify(host, code, &out)
}

/// Backwards-compatible helper: `Some(port)` is a SOCKS5 proxy, `None` is direct.
pub fn probe(host: &str, socks: Option<u16>) -> SiteResult {
    probe_via(host, &Route::from_socks(socks))
}

/// All hosts in parallel (threads), input order kept.
pub fn probe_all_via(hosts: &[String], route: &Route) -> Vec<SiteResult> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = hosts
            .iter()
            .map(|h| (h, scope.spawn(move || probe_via(h, route))))
            .collect();
        handles
            .into_iter()
            .map(|(h, t)| {
                t.join().unwrap_or_else(|_| SiteResult {
                    host: h.clone(),
                    verdict: Verdict::Blocked,
                    detail: "the check failed".to_string(),
                })
            })
            .collect()
    })
}

pub fn probe_all(hosts: &[String], socks: Option<u16>) -> Vec<SiteResult> {
    probe_all_via(hosts, &Route::from_socks(socks))
}

/// GET a URL (3 s timeout) and return the body, "" on failure. Used to check the PAC is served.
pub fn fetch(url: &str) -> String {
    // --noproxy: an http_proxy environment variable must not intercept a 127.0.0.1 fetch.
    let (code, out) = crate::run(curl(), &["-s", "--max-time", "3", "--noproxy", "*", url]);
    if code == 0 {
        out
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_hosts() {
        let n = |s: &str| normalize_host(s);
        assert_eq!(
            n("https://store.steampowered.com/app/1").as_deref(),
            Some("store.steampowered.com")
        );
        assert_eq!(n("  Discord.COM  ").as_deref(), Some("discord.com"));
        assert_eq!(
            n("http://user:pw@example.com:8080/x?y#z").as_deref(),
            Some("example.com")
        );
        assert_eq!(n("example.com.").as_deref(), Some("example.com"));
        assert_eq!(n(".example.com").as_deref(), Some("example.com"));
        assert_eq!(n("/www.reddit.com/r").as_deref(), Some("www.reddit.com"));
        assert_eq!(n("example.com?q=1").as_deref(), Some("example.com"));
        assert_eq!(n("1.2.3.4").as_deref(), Some("1.2.3.4"));
        assert_eq!(n("localhost"), None);
        assert_eq!(n(""), None);
        assert_eq!(n("bad\"host.com"), None);
        assert_eq!(n("ex ample.com"), None);
        assert_eq!(n("пример.рф"), None);
        assert_eq!(n("under_score.com"), None);
    }

    #[test]
    fn parses_lists() {
        let text = "discord.com, https://www.reddit.com/r/x\r\nDISCORD.com\tgog.com\n\n  ,bogus, epicgames.com ";
        assert_eq!(
            parse_hosts(text),
            vec!["discord.com", "www.reddit.com", "gog.com", "epicgames.com"]
        );
        assert!(parse_hosts("").is_empty());
        assert!(parse_hosts(" , \r\n").is_empty());
    }

    #[test]
    fn exit_codes() {
        let v = |c: i32| classify("h.com", c, "200").verdict;
        assert_eq!(classify("h.com", 0, "301\n").detail, "HTTP 301");
        assert_eq!(v(0), Verdict::Pass);
        assert_eq!(v(60), Verdict::Pass);
        for c in [35, 56, 28, 52, 23, -1] {
            assert_eq!(v(c), Verdict::Blocked, "{c}");
        }
        for c in [6, 7, 97] {
            assert_eq!(v(c), Verdict::Unreachable, "{c}");
        }
        assert_eq!(classify("h.com", 23, "").detail, "curl error 23");
    }

    #[test]
    fn socks_route_is_explicit() {
        assert_eq!(Route::from_socks(Some(1080)), Route::Socks(1080));
        assert_eq!(Route::from_socks(None), Route::Direct);
    }
}

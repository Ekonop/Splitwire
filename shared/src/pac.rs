//! Serves a PAC script over plain HTTP from a std TcpListener thread.
//!
//! Fails open by construction: while ciadpi is down the script is `DIRECT`; if this process
//! dies the URL stops answering and the client falls back to direct.
//!
//! `start(preferred)` binds 127.0.0.1 (desktop). `start_on(addr, preferred)` exists for the
//! hotspot case, which must bind the LAN gateway only — never 0.0.0.0 — and needs the PAC to
//! advertise that gateway instead of loopback.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

pub const DIRECT_SCRIPT: &str = "function FindProxyForURL(url, host) { return \"DIRECT\"; }\n";

struct Inner {
    addr: IpAddr,
    port: u16,
    /// Bumped whenever the script changes, so the URL changes too and nothing keeps a stale copy.
    version: u64,
    body: String,
    failure: Option<String>,
    stop: bool,
}

pub struct PacServer {
    inner: Arc<Mutex<Inner>>,
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PacServer {
    /// Binds 127.0.0.1 on the first free port from `preferred` and serves "DIRECT" until updated.
    pub fn start(preferred: u16) -> Result<PacServer, String> {
        PacServer::start_on(
            SocketAddr::from((Ipv4Addr::LOCALHOST, preferred)),
            preferred,
        )
    }

    /// Binds `addr` (port 0 means "any free port") and serves "DIRECT" until updated.
    pub fn start_on(addr: SocketAddr, preferred: u16) -> Result<PacServer, String> {
        let mut last_err = String::new();
        let first = if addr.port() == 0 {
            preferred
        } else {
            addr.port()
        };
        let tries = std::iter::once(first)
            .chain((preferred..preferred.saturating_add(200)).filter(move |p| *p != first))
            .take(201);
        for port in tries {
            let candidate = SocketAddr::new(addr.ip(), port);
            match TcpListener::bind(candidate) {
                Ok(listener) => return Ok(PacServer::serve(listener, addr.ip())),
                Err(e) => last_err = e.to_string(),
            }
        }
        Err(format!(
            "could not listen on {addr} near port {preferred}: {last_err}"
        ))
    }

    /// A server that never started (so the controller can carry on and report the error).
    pub fn failed(msg: String) -> PacServer {
        PacServer {
            inner: Arc::new(Mutex::new(Inner {
                addr: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 0,
                version: 0,
                body: DIRECT_SCRIPT.to_string(),
                failure: Some(msg),
                stop: true,
            })),
        }
    }

    /// Serves on an already bound listener (accept loop on its own thread).
    fn serve(listener: TcpListener, addr: IpAddr) -> PacServer {
        let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
        let inner = Arc::new(Mutex::new(Inner {
            addr,
            port,
            version: 0,
            body: DIRECT_SCRIPT.to_string(),
            failure: None,
            stop: false,
        }));
        let shared = inner.clone();
        let spawned = std::thread::Builder::new()
            .name("splitwire-pac".into())
            .spawn(move || {
                let mut consecutive_errors = 0u32;
                for conn in listener.incoming() {
                    match conn {
                        Ok(stream) => {
                            consecutive_errors = 0;
                            if lock(&shared).stop {
                                break;
                            }
                            let s = shared.clone();
                            // One short-lived thread per request, so a client that never sends its
                            // request can't hold up the others.
                            let _ = std::thread::Builder::new()
                                .name("splitwire-pac-conn".into())
                                .spawn(move || answer(stream, &s));
                        }
                        Err(_) => {
                            consecutive_errors += 1;
                            if consecutive_errors > 200 {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        }
                    }
                }
                lock(&shared).failure =
                    Some("PAC server stopped: the listener kept failing".to_string());
            });
        if let Err(e) = spawned {
            lock(&inner).failure = Some(format!(
                "PAC server failed: could not start its thread: {e}"
            ));
        }
        PacServer { inner }
    }

    pub fn port(&self) -> u16 {
        lock(&self.inner).port
    }

    pub fn addr(&self) -> IpAddr {
        lock(&self.inner).addr
    }

    /// Versioned URL; the version bumps whenever the script changes.
    pub fn url(&self) -> String {
        let i = lock(&self.inner);
        let host = i.addr.to_string();
        format!("http://{host}:{}/splitwire.pac?v={}", i.port, i.version)
    }

    /// Versioned URL for a specific host (when the socket is bound to a wildcard address).
    pub fn url_with(&self, host: &str) -> String {
        let i = lock(&self.inner);
        format!("http://{host}:{}/splitwire.pac?v={}", i.port, i.version)
    }

    /// socks None => everything DIRECT. domains empty => proxy every non-local host.
    /// Returns true if the script changed (and so did `url`).
    pub fn update(&self, socks: Option<u16>, domains: &[String]) -> bool {
        self.update_for(socks, domains, Ipv4Addr::LOCALHOST)
    }

    /// Same as `update`, but the PAC advertises `proxy_host` (the hotspot gateway) rather than
    /// 127.0.0.1 — a phone cannot reach the host's loopback.
    pub fn update_for(&self, socks: Option<u16>, domains: &[String], proxy_host: Ipv4Addr) -> bool {
        let text = script_for(socks, domains, proxy_host);
        let mut i = lock(&self.inner);
        if text == i.body {
            return false;
        }
        i.body = text;
        i.version += 1;
        true
    }

    /// Set if the listener thread died.
    pub fn failure(&self) -> Option<String> {
        lock(&self.inner).failure.clone()
    }

    /// Stops the accept loop. Wakes the blocking `accept()` with one loopback connection.
    pub fn stop(&self) {
        let addr = {
            let mut i = lock(&self.inner);
            i.stop = true;
            SocketAddr::new(i.addr, i.port)
        };
        if addr.port() != 0 {
            let _ = TcpStream::connect_timeout(&addr, Duration::from_millis(300));
        }
    }
}

/// Reads the request (content ignored) and sends the current script.
fn answer(mut stream: TcpStream, inner: &Mutex<Inner>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut req = Vec::with_capacity(512);
    let mut buf = [0u8; 2048];
    while req.len() < 16 * 1024 {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                req.extend_from_slice(&buf[..n]);
                if req.windows(4).any(|w| w == b"\r\n\r\n") || req.windows(2).any(|w| w == b"\n\n")
                {
                    break;
                }
            }
        }
    }
    let body = lock(inner).body.clone();
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/x-ns-proxy-autoconfig\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let mut out = head.into_bytes();
    out.extend_from_slice(body.as_bytes());
    let _ = stream.write_all(&out);
    let _ = stream.flush();
    let _ = stream.shutdown(Shutdown::Write);
}

const TEMPLATE: &str = r#"var PROXY = "SOCKS5 @HOST@:@PORT@; SOCKS @HOST@:@PORT@; DIRECT";
var ONLY = [@LIST@];
function FindProxyForURL(url, host) {
  host = host.toLowerCase();
  if (isPlainHostName(host) || host == "localhost" || shExpMatch(host, "*.local")) return "DIRECT";
  if (/^[0-9.]+$/.test(host)) {
    if (isInNet(host, "127.0.0.0", "255.0.0.0") || isInNet(host, "10.0.0.0", "255.0.0.0") ||
        isInNet(host, "172.16.0.0", "255.240.0.0") || isInNet(host, "192.168.0.0", "255.255.0.0") ||
        isInNet(host, "169.254.0.0", "255.255.0.0") || isInNet(host, "100.64.0.0", "255.192.0.0")) return "DIRECT";
  }
  if (host.indexOf(":") >= 0) return "DIRECT";
  if (ONLY.length == 0) return PROXY;
  for (var i = 0; i < ONLY.length; i++) {
    var d = ONLY[i];
    if (host == d || dnsDomainIs(host, "." + d)) return PROXY;
  }
  return "DIRECT";
}
"#;

/// The script. Local/private/plain hosts and IPv6 are DIRECT; anything else goes through
/// ciadpi's SOCKS5 endpoint and falls back to SOCKS (WinINet) then DIRECT.
pub fn script(socks: Option<u16>, domains: &[String]) -> String {
    script_for(socks, domains, Ipv4Addr::LOCALHOST)
}

pub fn script_for(socks: Option<u16>, domains: &[String], proxy_host: Ipv4Addr) -> String {
    let Some(p) = socks else {
        return DIRECT_SCRIPT.to_string();
    };
    // Only plain host names get here (normalize_host), but never let a quote break the script.
    let list = domains
        .iter()
        .filter_map(|d| crate::probe::normalize_host(d))
        .map(|d| format!("\"{d}\""))
        .collect::<Vec<_>>()
        .join(", ");
    TEMPLATE
        .replace("@HOST@", &proxy_host.to_string())
        .replace("@PORT@", &p.to_string())
        .replace("@LIST@", &list)
}

/// GET a URL on this machine over a plain TcpStream, 3 s timeouts, returning the body
/// ("" on any failure). Avoids spawning curl just to check that the PAC is being served.
pub fn fetch_local(url: &str) -> String {
    let Some(rest) = url.strip_prefix("http://") else {
        return String::new();
    };
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let (host, port) = match hostport.rsplit_once(':') {
        Some((h, p)) => (h, p),
        None => (hostport, "80"),
    };
    let Ok(port) = port.parse::<u16>() else {
        return String::new();
    };
    let Ok(ip) = host.parse::<Ipv4Addr>() else {
        return String::new();
    };
    let t = Duration::from_secs(3);
    let addr = SocketAddr::from((ip, port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, t) else {
        return String::new();
    };
    let _ = s.set_read_timeout(Some(t));
    let _ = s.set_write_timeout(Some(t));
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n");
    if s.write_all(req.as_bytes()).is_err() {
        return String::new();
    }
    let mut buf = Vec::new();
    let _ = s.take(1 << 20).read_to_end(&mut buf);
    let text = String::from_utf8_lossy(&buf);
    match text.split_once("\r\n\r\n") {
        Some((head, body))
            if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") =>
        {
            body.to_string()
        }
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_when_off() {
        assert_eq!(script(None, &["example.com".into()]), DIRECT_SCRIPT);
    }

    #[test]
    fn proxy_string_and_list() {
        let s = script(
            Some(1081),
            &[
                "Discord.com".into(),
                "https://www.reddit.com/r/x".into(),
                "bad\"host".into(),
                "nodot".into(),
            ],
        );
        assert!(s.contains(r#"var PROXY = "SOCKS5 127.0.0.1:1081; SOCKS 127.0.0.1:1081; DIRECT";"#));
        assert!(s.contains(r#"var ONLY = ["discord.com", "www.reddit.com"];"#));
        assert!(s.contains(r#"dnsDomainIs(host, "." + d)"#));
        assert!(s.contains(r#"isInNet(host, "100.64.0.0", "255.192.0.0")"#));
        assert!(s.contains(r#"shExpMatch(host, "*.local")"#));
        assert!(s.contains(r#"host.indexOf(":") >= 0"#));
        assert!(!s.contains('@'));
        assert!(s.ends_with("}\n"));
        assert_eq!(s.matches('{').count(), s.matches('}').count());
    }

    #[test]
    fn lan_gateway_is_advertised() {
        let s = script_for(
            Some(1080),
            &["store.steampowered.com".into()],
            Ipv4Addr::new(10, 42, 0, 1),
        );
        assert!(s.contains("SOCKS5 10.42.0.1:1080"));
        assert!(!s.contains("127.0.0.1:1080"));
    }

    #[test]
    fn empty_list_proxies_everything() {
        let s = script(Some(1080), &[]);
        assert!(s.contains("var ONLY = [];"));
        assert!(s.contains("if (ONLY.length == 0) return PROXY;"));
    }

    fn get(port: u16, path: &str) -> String {
        let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").expect("write");
        let mut out = String::new();
        s.read_to_string(&mut out).expect("read");
        out
    }

    #[test]
    fn serves_and_versions() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let pac = PacServer::serve(listener, IpAddr::V4(Ipv4Addr::LOCALHOST));
        let port = pac.port();
        assert_ne!(port, 0);
        assert_eq!(
            pac.url(),
            format!("http://127.0.0.1:{port}/splitwire.pac?v=0")
        );
        assert!(!pac.update(None, &[]), "already DIRECT");

        let r = get(port, "/splitwire.pac?v=0");
        assert!(r.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(r.contains("Content-Type: application/x-ns-proxy-autoconfig\r\n"));
        assert!(r.contains("Cache-Control: no-store\r\n"));
        assert!(r.contains("Connection: close\r\n"));
        assert!(r.ends_with(DIRECT_SCRIPT));

        assert!(pac.update(Some(1090), &["example.com".into()]));
        assert!(!pac.update(Some(1090), &["example.com".into()]));
        assert_eq!(
            pac.url(),
            format!("http://127.0.0.1:{port}/splitwire.pac?v=1")
        );
        let r = get(port, "/anything");
        let (head, body) = r.split_once("\r\n\r\n").expect("headers");
        assert!(head.contains(&format!("Content-Length: {}", body.len())));
        assert_eq!(body, script(Some(1090), &["example.com".into()]));
        assert!(body.contains("127.0.0.1:1090"));
        assert!(pac.failure().is_none());
        assert_eq!(
            fetch_local(&pac.url()),
            script(Some(1090), &["example.com".into()])
        );
        assert_eq!(fetch_local("http://127.0.0.1:1/x"), "");
        assert_eq!(fetch_local("https://example.com/"), "");
    }

    #[test]
    fn failed_server() {
        let pac = PacServer::failed("boom".into());
        assert_eq!(pac.failure().as_deref(), Some("boom"));
        assert_eq!(pac.port(), 0);
    }
}

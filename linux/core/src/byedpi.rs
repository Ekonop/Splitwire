//! Supervises the bundled `ciadpi` (ByeDPI) process.
//!
//! ciadpi is a plain child process, but it is the one piece that must never survive a crash:
//! a stale listener would keep the desktop proxy pointing at a port whose owner nobody can
//! identify. Therefore:
//!   * it is started in its own process group (`setpgid`) and tagged with
//!     `SPLITWIRE_OWNED=1` in its environment;
//!   * its pid/pgid is persisted before we report success;
//!   * stop sends SIGTERM to the group, waits, then SIGKILL;
//!   * every launch sweeps `/proc` for tagged orphans from a previous crash.

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const OWNED_ENV: &str = "SPLITWIRE_OWNED";
const FORBIDDEN: &[&str] = &[
    "-i",
    "--ip",
    "-p",
    "--port",
    "-D",
    "--daemon",
    "-w",
    "--pidfile",
];

pub fn addr_of(host: &str, port: u16) -> SocketAddr {
    let ip: IpAddr = host.parse().unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    SocketAddr::new(ip, port)
}

pub fn port_listening_on(host: &str, port: u16) -> bool {
    TcpStream::connect_timeout(&addr_of(host, port), Duration::from_millis(300)).is_ok()
}

pub fn port_listening(port: u16) -> bool {
    port_listening_on("127.0.0.1", port)
}

pub fn port_free_on(host: &str, port: u16) -> bool {
    TcpListener::bind(addr_of(host, port)).is_ok()
}

pub fn port_free(port: u16) -> bool {
    port_free_on("127.0.0.1", port)
}

/// First port at or after `preferred` that is free, skipping `taken`.
pub fn free_port(preferred: u16, taken: &[u16]) -> u16 {
    for p in preferred..preferred.saturating_add(200) {
        if !taken.contains(&p) && port_free(p) {
            return p;
        }
    }
    preferred
}

/// Splits a flags string the way a shell would for simple quoting, so a copied macOS/Windows
/// flag line works unchanged. No expansion, no escapes beyond `\ ` and quotes.
pub fn tokenize(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut had = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {
                cur.push(c);
                had = true;
            }
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    had = true;
                }
                '\\' => {
                    if let Some(n) = chars.next() {
                        cur.push(n);
                        had = true;
                    }
                }
                c if c.is_whitespace() => {
                    if had || !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                        had = false;
                    }
                }
                c => {
                    cur.push(c);
                    had = true;
                }
            },
        }
    }
    if had || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Rejects flags that would override our listener or detach ciadpi from supervision.
pub fn validate_flags(text: &str) -> Result<Vec<String>, String> {
    let tokens = tokenize(text);
    for t in &tokens {
        let bare = t.split('=').next().unwrap_or(t);
        if FORBIDDEN.contains(&bare) {
            return Err(format!(
                "flag {t} is managed by Splitwire and cannot be set here"
            ));
        }
    }
    Ok(tokens)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PidFile {
    pub pid: u32,
    pub pgid: i32,
}

pub struct Byedpi {
    pub pid: u32,
    pub pgid: i32,
    pub port: u16,
    pub bind: String,
}

fn read_pidfile(path: &Path) -> Option<PidFile> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut it = text.split_whitespace();
    Some(PidFile {
        pid: it.next()?.parse().ok()?,
        pgid: it.next()?.parse().ok()?,
    })
}

fn write_pidfile(path: &Path, pf: PidFile) -> std::io::Result<()> {
    let body = format!("{} {}\n", pf.pid, pf.pgid);
    let tmp = path.with_extension("tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(body.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(tmp, path)
}

#[cfg(unix)]
fn cmdline(pid: u32) -> String {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|b| {
            b.split(|c| *c == 0)
                .map(|s| String::from_utf8_lossy(s).into_owned())
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

#[cfg(unix)]
fn owned(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/environ"))
        .map(|b| {
            b.split(|c| *c == 0)
                .any(|e| e == format!("{OWNED_ENV}=1").as_bytes())
        })
        .unwrap_or(false)
}

#[cfg(unix)]
fn kill_group(pgid: i32, sig: i32) -> bool {
    unsafe { libc::kill(-pgid, sig) == 0 }
}

#[cfg(unix)]
fn alive(pid: u32) -> bool {
    // A zombie still answers kill(pid, 0); check /proc state so stop does not wait 3 s for it.
    if let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        if let Some(rest) = stat.rsplit(')').next() {
            if rest.trim_start().starts_with('Z') {
                return false;
            }
        }
    }
    unsafe { libc::kill(pid as i32, 0) == 0 }
}

/// Kills tagged ciadpi processes left over from a crash. Only processes whose cmdline names
/// `bin` and whose environment carries our marker are touched.
pub fn sweep_orphans(bin: &Path) -> usize {
    let mut killed = 0;
    #[cfg(unix)]
    {
        let needle = bin.display().to_string();
        let Ok(entries) = std::fs::read_dir("/proc") else {
            return 0;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(pid) = name.to_str().and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            if pid == std::process::id() {
                continue;
            }
            if owned(pid) && cmdline(pid).contains(&needle) {
                // Kill the pid, not its process group: an orphan adopted by another group
                // (or a manually launched ciadpi) must never take unrelated processes down.
                if unsafe { libc::kill(pid as i32, libc::SIGTERM) == 0 } {
                    killed += 1;
                }
            }
        }
        if killed > 0 {
            std::thread::sleep(Duration::from_millis(300));
            for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
                let Some(pid) = entry
                    .file_name()
                    .to_str()
                    .and_then(|s| s.parse::<u32>().ok())
                else {
                    continue;
                };
                if owned(pid) && cmdline(pid).contains(&needle) {
                    let _ = unsafe { libc::kill(pid as i32, libc::SIGKILL) };
                }
            }
        }
    }
    #[cfg(not(unix))]
    let _ = bin;
    killed
}

impl Byedpi {
    /// Starts ciadpi and waits until its local SOCKS port accepts connections.
    pub fn start(
        bin: &Path,
        bind: &str,
        port: u16,
        flags: &str,
        log_path: &Path,
        pidfile: &Path,
    ) -> Result<Byedpi, String> {
        if !bin.is_file() {
            return Err(format!("ciadpi not found at {}", bin.display()));
        }
        let extra = validate_flags(flags)?;
        if port_listening_on(bind, port) {
            return Err(format!(
                "{bind}:{port} is already in use; refusing to attach to an unknown listener"
            ));
        }
        if let Some(dir) = log_path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log_path)
            .map_err(|e| format!("could not open {}: {e}", log_path.display()))?;
        let log_err = log.try_clone().map_err(|e| e.to_string())?;

        let mut args: Vec<String> = vec![
            "-i".into(),
            bind.to_string(),
            "-p".into(),
            port.to_string(),
            "-U".into(),
        ];
        args.extend(extra);

        let mut cmd = Command::new(bin);
        cmd.args(&args)
            .env(OWNED_ENV, "1")
            .stdin(Stdio::null())
            .stdout(Stdio::from(log))
            .stderr(Stdio::from(log_err));
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // New process group: a terminal Ctrl-C goes to Splitwire, which then stops ciadpi
            // in a controlled order instead of killing it mid-handshake.
            unsafe {
                cmd.pre_exec(|| {
                    if libc::setpgid(0, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start ciadpi: {e}"))?;
        let pid = child.id();
        let pf = PidFile {
            pid,
            pgid: pid as i32,
        };
        write_pidfile(pidfile, pf).map_err(|e| format!("could not write ciadpi pidfile: {e}"))?;

        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait().ok().flatten() {
                let tail = tail_log(log_path, 6);
                let _ = std::fs::remove_file(pidfile);
                return Err(format!("ciadpi exited immediately ({status}). {tail}"));
            }
            if port_listening_on(bind, port) {
                // Reap the child when it exits; otherwise a stopped ciadpi stays a zombie and
                // `kill(pid, 0)` would keep reporting it alive for the whole stop timeout.
                let _ = std::thread::Builder::new()
                    .name("splitwire-ciadpi-reap".into())
                    .spawn(move || {
                        let mut status = 0;
                        unsafe { libc::waitpid(pid as i32, &mut status, 0) };
                    });
                return Ok(Byedpi {
                    pid,
                    pgid: pid as i32,
                    port,
                    bind: bind.to_string(),
                });
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        // Timed out: do not leave a half-started process behind.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
        let tail = tail_log(log_path, 6);
        let _ = std::fs::remove_file(pidfile);
        Err(format!(
            "ciadpi did not listen on {bind}:{port} within 4 s. {tail}"
        ))
    }

    /// SIGTERM the group, wait up to 3 s, then SIGKILL. Removes the pidfile last.
    pub fn stop(&self, pidfile: &Path) -> Result<(), String> {
        #[cfg(unix)]
        {
            let _ = kill_group(self.pgid, libc::SIGTERM);
            let deadline = Instant::now() + Duration::from_secs(3);
            while Instant::now() < deadline {
                if !alive(self.pid) {
                    let _ = std::fs::remove_file(pidfile);
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = kill_group(self.pgid, libc::SIGKILL);
            let _ = unsafe { libc::kill(self.pid as i32, libc::SIGKILL) };
            std::thread::sleep(Duration::from_millis(150));
            let _ = std::fs::remove_file(pidfile);
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let _ = pidfile;
            Err("process groups are not supported on this platform".into())
        }
    }
}

/// Stops a previous instance recorded in the pidfile, verifying it is ours first.
pub fn stop_from_pidfile(bin: &Path, pidfile: &Path) -> bool {
    let Some(pf) = read_pidfile(pidfile) else {
        let _ = std::fs::remove_file(pidfile);
        return false;
    };
    #[cfg(unix)]
    {
        let needle = bin.display().to_string();
        let ours = owned(pf.pid) && cmdline(pf.pid).contains(&needle);
        if ours {
            let _ = kill_group(pf.pgid, libc::SIGTERM);
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline && alive(pf.pid) {
                std::thread::sleep(Duration::from_millis(100));
            }
            if alive(pf.pid) {
                let _ = kill_group(pf.pgid, libc::SIGKILL);
            }
        }
    }
    let _ = std::fs::remove_file(pidfile);
    true
}

pub fn tail_log(path: &Path, lines: usize) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let all: Vec<&str> = text.lines().collect();
    let start = all.len().saturating_sub(lines);
    let tail = all[start..].join("\n");
    if tail.is_empty() {
        String::new()
    } else {
        format!("last output:\n{tail}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn tokenizes_quotes() {
        assert_eq!(
            tokenize("--tlsrec 1+s  --fake 'a b' \"c d\""),
            vec!["--tlsrec", "1+s", "--fake", "a b", "c d"]
        );
    }

    #[test]
    fn rejects_managed_flags() {
        assert!(validate_flags("--tlsrec 1+s").is_ok());
        for bad in [
            "-i 0.0.0.0",
            "--port 9999",
            "-D",
            "--daemon",
            "-w /tmp/x.pid",
        ] {
            assert!(validate_flags(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn free_port_skips_taken() {
        let p = free_port(45000, &[45000, 45001]);
        assert!(p >= 45002);
    }

    #[test]
    fn sweeps_tagged_orphans() {
        let dir = std::env::temp_dir().join(format!("splitwire-sweep-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A binary whose argv[0] names the fake "ciadpi" is enough for the matcher.
        let fake = dir.join("ciadpi");
        std::fs::copy("/bin/sleep", &fake).unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut child = Command::new(&fake)
            .arg("60")
            .env(OWNED_ENV, "1")
            .spawn()
            .unwrap();
        let pid = child.id();
        std::thread::sleep(Duration::from_millis(200));
        let killed = sweep_orphans(&fake);
        assert!(killed >= 1);
        std::thread::sleep(Duration::from_millis(500));
        let gone = child.try_wait().unwrap().is_some();
        if !gone {
            let _ = child.kill();
        }
        assert!(gone, "orphan {pid} survived the sweep");
        std::fs::remove_dir_all(dir).ok();
    }
}

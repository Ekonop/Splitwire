//! Cloudflare WARP through warp-cli.exe (C:\Program Files\Cloudflare\Cloudflare WARP\).
//! Port of `../../Sources/Warp.swift`, including the WireGuard endpoint search.
//!
//! On the network this was built on, WARP's default endpoints are blocked by IP, so WARP sits
//! at "Connecting" forever; some addresses in 188.114.96.0/22 are not, and WARP connects over
//! WireGuard when forced to one of them with `warp-cli tunnel endpoint set`.

use std::path::{Path, PathBuf};
use std::time::Duration;

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

pub fn cli() -> Option<std::path::PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        if let Some(pf) = std::env::var_os("ProgramFiles") {
            paths.push(PathBuf::from(pf).join("Cloudflare").join("Cloudflare WARP").join("warp-cli.exe"));
        }
        paths.push(PathBuf::from(r"C:\Program Files\Cloudflare\Cloudflare WARP\warp-cli.exe"));
    } else {
        paths.push(PathBuf::from("/usr/local/bin/warp-cli"));
        paths.push(PathBuf::from("/opt/homebrew/bin/warp-cli"));
    }
    paths.into_iter().find(|p| is_executable(p))
}

pub fn installed() -> bool { cli().is_some() }

/// Runs warp-cli with `args`: (exit code, output); (-1, ..) if it is not installed.
fn cmd(args: &[&str]) -> (i32, String) {
    match cli() {
        Some(path) => crate::run_hidden(&path.to_string_lossy(), args),
        None => (-1, "warp-cli not found".to_string()),
    }
}

/// The "status" field of `warp-cli -j status`. Tolerates text around the JSON object
/// (stderr is mixed into the output).
fn parse_status(out: &str) -> Option<String> {
    let value: serde_json::Value = match serde_json::from_str(out.trim()) {
        Ok(v) => v,
        Err(_) => {
            let start = out.find('{')?;
            let end = out.rfind('}')?;
            if end < start {
                return None;
            }
            serde_json::from_str(&out[start..=end]).ok()?
        }
    };
    value.get("status")?.as_str().map(|s| s.to_string())
}

/// "Connected", "Disconnected", "Connecting"... (None if missing or not answering).
pub fn status() -> Option<String> {
    let (code, out) = cmd(&["-j", "status"]);
    if code != 0 {
        return None;
    }
    parse_status(&out)
}

fn parse_endpoint(out: &str) -> Option<String> {
    const KEY: &str = "Override WARP endpoint:";
    let line = out.lines().find(|l| l.contains(KEY))?;
    let value = line.rsplit(KEY).next()?.trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

pub fn endpoint_override() -> Option<String> {
    parse_endpoint(&cmd(&["settings"]).1)
}

/// The "Mode:" of `warp-cli settings`: "Warp", "WarpWithDnsOverHttps", "DnsOverHttps",
/// "WarpProxy on port 40000", "TunnelOnly"...
fn parse_mode(out: &str) -> Option<String> {
    let line = out.lines().find(|l| l.contains("Mode:") && !l.contains("mode:"))?;
    let value = line.split("Mode:").nth(1)?.trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

/// The "WARP tunnel protocol:" of `warp-cli settings`: "WireGuard", "MASQUE".
fn parse_protocol(out: &str) -> Option<String> {
    const KEY: &str = "WARP tunnel protocol:";
    let line = out.lines().find(|l| l.contains(KEY))?;
    let value = line.split(KEY).nth(1)?.trim();
    if value.is_empty() { None } else { Some(value.to_string()) }
}

/// Endpoint override and mode, from one `warp-cli settings`.
pub fn settings() -> (Option<String>, Option<String>) {
    let out = cmd(&["settings"]).1;
    (parse_endpoint(&out), parse_mode(&out))
}

/// True for the modes that carry all of this PC's traffic through the tunnel. Not the
/// DNS-only modes (DnsOverHttps, DnsOverTls) or local proxy mode (WarpProxy), where an app
/// that ignores the proxy (curl) still goes out on the open network. Unknown: false.
pub fn full_tunnel(mode: Option<&str>) -> bool {
    match mode {
        Some(m) => (m.starts_with("Warp") && !m.starts_with("WarpProxy")) || m.starts_with("TunnelOnly"),
        None => false,
    }
}

/// Fresh: connected and in a full-tunnel mode, so a direct request goes through WARP.
pub fn tunnelling() -> bool {
    status().as_deref() == Some("Connected") && full_tunnel(settings().1.as_deref())
}

/// What warp-cli said when it last refused to connect (for example: WARP isn't set up yet).
/// Taken by the controller to show instead of its generic message.
static REFUSAL: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Asks WARP to connect. False if warp-cli refused; `take_refusal` then has its words.
pub fn connect() -> bool {
    let (code, out) = cmd(&["connect"]);
    if code == 0 {
        return true;
    }
    let mut why = out.trim().to_string();
    if why.is_empty() {
        why = "warp-cli connect failed".into();
    }
    if !why.ends_with('.') {
        why.push('.');
    }
    crate::log!("warp-cli connect failed: {why}");
    *REFUSAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
    false
}

/// The user-facing message for the last refusal, if any (and clears it).
pub fn take_refusal() -> Option<String> {
    REFUSAL.lock().unwrap_or_else(|e| e.into_inner()).take().map(|why| {
        format!("WARP said: {why} If you haven't yet, open the Cloudflare WARP app once and accept its terms. If its setup can't reach Cloudflare on this network, do that once on your phone's hotspot.")
    })
}
pub fn disconnect() { cmd(&["disconnect"]); }

/// Waits up to `seconds` for "Connected"; gives up early (false) once `stop()` is true.
pub fn wait_connected(seconds: u32, stop: &dyn Fn() -> bool) -> bool {
    for _ in 0..seconds.saturating_mul(2) {
        if stop() {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
        if status().as_deref() == Some("Connected") {
            return true;
        }
    }
    false
}

/// Disconnects and waits up to `seconds` for WARP to say so; asks once more if it doesn't.
/// True once it reads "Disconnected" (or WARP isn't answering at all).
pub fn disconnect_and_wait(seconds: u32) -> bool {
    for attempt in 0..2 {
        disconnect();
        for _ in 0..seconds.saturating_mul(2) {
            match status().as_deref() {
                Some("Disconnected") | None => return true,
                _ => std::thread::sleep(Duration::from_millis(500)),
            }
        }
        if attempt == 0 {
            crate::log!("WARP still not disconnected after {seconds} s; asking again");
        }
    }
    false
}

// -- WARP ignoring the WireGuard setting -------------------------------------------------------
//
// Some WARP versions (2025.9.558 on Windows, seen 2026-12-01) accept `tunnel protocol set
// WireGuard` and show it in `warp-cli settings`, yet still dial MASQUE (QUIC). The endpoints we
// try only answer WireGuard, so every one times out and the search runs for minutes for
// nothing. WARP's own service log says which protocol it really dialed.

/// WARP's service log (readable without admin rights on macOS; on Windows, if it isn't, the
/// check below just doesn't happen).
fn service_log() -> PathBuf {
    if cfg!(windows) {
        let base = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        base.join("Cloudflare").join("cfwarp_service_log.txt")
    } else {
        PathBuf::from("/Library/Application Support/Cloudflare/cfwarp_service_log.txt")
    }
}

/// Where WARP's service log ends now: what it writes after this is about our own tries.
/// None if it can't be read (then nothing is concluded from it).
fn service_log_mark() -> Option<u64> {
    match std::fs::metadata(service_log()) {
        Ok(m) => Some(m.len()),
        Err(e) => {
            crate::log!("WARP service log {} can't be read ({e}); not checking which protocol WARP dials", service_log().display());
            None
        }
    }
}

/// Which tunnel protocols WARP dialed in these service log lines: (MASQUE, WireGuard).
/// Every attempt logs one of these spans: `happy_eyeballs_with_retry{protocol="masque" …}` and
/// `connect_with_fallback{primary="masque" …}` (2025.9 on Windows), `happy_eyeballs_with_retry`,
/// `connect_single_protocol` and `tunnel_loop{protocol="wireguard"}` (2026.9 on macOS).
fn dialed_protocols(log: &str) -> (bool, bool) {
    const SPANS: [&str; 4] = [
        "happy_eyeballs_with_retry{protocol=\"",
        "connect_single_protocol{protocol=\"",
        "tunnel_loop{protocol=\"",
        "connect_with_fallback{primary=\"",
    ];
    let (mut masque, mut wireguard) = (false, false);
    for span in SPANS {
        for (at, _) in log.match_indices(span) {
            let rest = &log[at + span.len()..];
            let value = rest.split('"').next().unwrap_or("");
            masque |= value.eq_ignore_ascii_case("masque");
            wireguard |= value.eq_ignore_ascii_case("wireguard");
        }
    }
    (masque, wireguard)
}

/// True if, since `mark`, WARP's service log shows it dialing MASQUE and never WireGuard (we had
/// asked for WireGuard). False when the log can't be read or says nothing either way.
fn dialed_only_masque_since(mark: u64) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    const MAX: u64 = 2 << 20; // one try's lines, seconds old: 2 MB is plenty
    let mut file = match std::fs::File::open(service_log()) {
        Ok(f) => f,
        Err(e) => {
            crate::log!("WARP service log {} can't be opened ({e})", service_log().display());
            return false;
        }
    };
    let len = file.metadata().map(|m| m.len()).unwrap_or(0);
    // A shorter file was rotated since the mark: read what there is.
    let start = if mark <= len { mark.max(len.saturating_sub(MAX)) } else { len.saturating_sub(MAX) };
    let mut bytes = Vec::new();
    if file.seek(SeekFrom::Start(start)).is_err() || file.take(MAX).read_to_end(&mut bytes).is_err() {
        return false;
    }
    dialed_protocols(&String::from_utf8_lossy(&bytes)) == (true, false)
}

/// "2025.9.558.0" from `warp-cli --version`.
fn version() -> Option<String> {
    let (code, out) = cmd(&["--version"]);
    if code != 0 {
        return None;
    }
    out.split_whitespace().find(|w| w.chars().next().is_some_and(|c| c.is_ascii_digit())).map(str::to_string)
}

/// Set when the search stopped because WARP dialed MASQUE although set to WireGuard; taken by
/// the controller to show instead of its generic message.
static NOT_WIREGUARD: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn not_wireguard_message(version: Option<&str>) -> String {
    let which = version.map(|v| format!(" ({v})")).unwrap_or_default();
    format!("Cloudflare WARP{which} is set to WireGuard but keeps trying MASQUE, which doesn't get through here. Updating WARP usually fixes this: get the current version from one.one.one.one (on your phone's hotspot if Cloudflare's sites don't load here), install it over this one, then try again.")
}

/// The message for a search that stopped because WARP dialed MASQUE (and clears it).
pub fn take_not_wireguard() -> Option<String> {
    NOT_WIREGUARD.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Logs a warp-cli command that failed, with what it said (it is otherwise ignored).
fn log_failure(what: &str, (code, out): (i32, String)) {
    if code != 0 {
        crate::log!("warp-cli {what} failed (exit {code}): {}", one_line(&out));
    }
}

/// Raw `warp-cli -j status` on one line, for the log: it carries the reason WARP gives
/// while it sits at Connecting, which `status()` drops.
pub fn status_detail() -> String {
    let (code, out) = cmd(&["-j", "status"]);
    format!("{} (exit {code})", one_line(&out))
}

fn one_line(s: &str) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    joined.chars().take(400).collect()
}

/// Known-good first, then other IP:port pairs Cloudflare serves WireGuard on.
pub fn candidates() -> Vec<String> {
    let mut list: Vec<String> = vec!["188.114.97.1:854".into(), "188.114.98.1:500".into()];
    let ips = ["188.114.97.1", "188.114.98.1", "188.114.99.1", "188.114.96.1"];
    let ports = [854, 500, 2408, 1701, 4500, 880, 894, 908, 939, 987, 1018, 1074, 2371, 3138, 4177, 5279, 7103, 8742];
    for port in ports {
        for ip in ips {
            let ep = format!("{ip}:{port}");
            if !list.contains(&ep) {
                list.push(ep);
            }
        }
    }
    list
}

/// Tries candidates over WireGuard until one connects; leaves WARP connected on it. If none
/// does (or `stop()` turns true), removes the override and disconnects, so WARP is never left
/// trying an address that doesn't answer. `progress(i, endpoint)` before each try.
/// The tunnel protocol stays WireGuard (the endpoints tried are WireGuard ones).
pub fn find_endpoint(max_tries: usize, progress: &mut dyn FnMut(usize, &str), stop: &dyn Fn() -> bool) -> Option<String> {
    let set = cmd(&["tunnel", "protocol", "set", "WireGuard"]);
    let set_ok = set.0 == 0;
    log_failure("tunnel protocol set WireGuard", set);
    // Only once WARP says it is on WireGuard is a MASQUE attempt WARP's fault (on a managed
    // profile, say, the set can be refused and MASQUE is then expected).
    let protocol = parse_protocol(&cmd(&["settings"]).1);
    let on_wireguard = set_ok && protocol.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("WireGuard"));
    if !on_wireguard {
        crate::log!("WARP tunnel protocol reads {protocol:?} after setting WireGuard");
    }
    *NOT_WIREGUARD.lock().unwrap_or_else(|e| e.into_inner()) = None;
    // Tries in a row where WARP dialed only MASQUE: two settle it (the second one's lines all
    // come after the WireGuard set, so none can be left over from before).
    let mut masque_tries = 0;
    for (i, ep) in candidates().iter().take(max_tries).enumerate() {
        if stop() {
            crate::log!("WARP endpoint search stopped");
            break;
        }
        progress(i + 1, ep);
        // Confirmed off, so what WARP logs after `mark` is this try's alone.
        let off = disconnect_and_wait(5) && status().is_some();
        log_failure(&format!("tunnel endpoint set {ep}"), cmd(&["tunnel", "endpoint", "set", ep]));
        // If the override didn't land, every try below runs on WARP's own (blocked) addresses.
        let (now, mode) = settings();
        if now.as_deref() != Some(ep.as_str()) {
            crate::log!("WARP endpoint override reads {now:?} after setting {ep} (mode {mode:?})");
        }
        let mark = if on_wireguard && off { service_log_mark() } else { None };
        if !connect() {
            // WARP itself refused (not set up, or another problem): no endpoint will help.
            break;
        }
        if wait_connected(14, stop) {
            crate::log!("WARP connected via {ep}");
            return Some(ep.clone());
        }
        if stop() {
            continue; // reported at the top of the loop
        }
        crate::log!("WARP endpoint {ep} did not connect; last status: {}", status_detail());
        if mark.is_some_and(dialed_only_masque_since) {
            masque_tries += 1;
            crate::log!("WARP dialed MASQUE on {ep} although set to WireGuard");
        } else {
            masque_tries = 0;
        }
        if masque_tries == 2 {
            // Every other endpoint would fail the same way: stop and say what to do.
            let v = version();
            crate::log!("WARP {} keeps dialing MASQUE; stopping the search", v.as_deref().unwrap_or("(version unknown)"));
            *NOT_WIREGUARD.lock().unwrap_or_else(|e| e.into_inner()) = Some(not_wireguard_message(v.as_deref()));
            break;
        }
    }
    cmd(&["disconnect"]);
    cmd(&["tunnel", "endpoint", "reset"]);
    None
}

// -- Getting WARP ------------------------------------------------------------------------------

/// Cloudflare's direct link to the current WARP release for Windows (an .msi).
pub const DOWNLOAD_URL: &str = "https://downloads.cloudflareclient.com/v1/download/windows/ga";
/// WARP's page, opened when the download fails.
pub const PAGE_URL: &str = "https://one.one.one.one/";
const NOT_CLOUDFLARE: &str = "what came back isn't Cloudflare's installer; the network may have replaced it";

fn system32(name: &str) -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join("System32").join(name)
}

/// Where the installer is saved: the user's Downloads folder, else the temp folder.
pub fn installer_path() -> PathBuf {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let dir = home.map(|h| PathBuf::from(h).join("Downloads")).filter(|d| d.is_dir()).unwrap_or_else(std::env::temp_dir);
    dir.join("Cloudflare_WARP.msi")
}

/// curl's error line without the "curl: (28) " in front.
fn curl_error(stderr: &str) -> Option<String> {
    let line = stderr.lines().map(str::trim).rfind(|l| !l.is_empty())?;
    let line = line.strip_prefix("curl: ").unwrap_or(line);
    let line = match line.strip_prefix('(').and_then(|r| r.split_once(") ")) {
        Some((code, rest)) if code.chars().all(|c| c.is_ascii_digit()) => rest,
        _ => line,
    };
    Some(line.trim_end_matches('.').to_string())
}

/// Downloads Cloudflare's installer to `dest` with curl.exe (part of Windows since 10 1803),
/// calling `progress` with the megabytes so far about twice a second. Gives up on a stall
/// (under 1 KB/s for a minute) or when `stop` says so. Err: why, for the user.
pub fn download_installer(dest: &Path, progress: &mut dyn FnMut(u64), stop: &dyn Fn() -> bool) -> Result<(), String> {
    // Schannel's certificate revocation check fails when the revocation servers are blocked,
    // as they may be on the networks this is for: best effort. Curl before 7.70 (Windows 10
    // 1803's) doesn't know the option and exits 2: then once more without it.
    match curl_download(dest, true, progress, stop) {
        Err((2, _)) if cfg!(windows) => curl_download(dest, false, progress, stop).map_err(|(_, why)| why),
        other => other.map_err(|(_, why)| why),
    }
}

/// One curl run: Err((curl's exit code, why)).
fn curl_download(dest: &Path, revoke_best_effort: bool, progress: &mut dyn FnMut(u64), stop: &dyn Fn() -> bool) -> Result<(), (i32, String)> {
    use std::io::Read;
    use std::process::Stdio;
    let curl = if cfg!(windows) { system32("curl.exe") } else { PathBuf::from("/usr/bin/curl") };
    let _ = std::fs::remove_file(dest);
    let mut cmd = std::process::Command::new(&curl);
    cmd.args(["-fsSL", "--connect-timeout", "20", "--speed-limit", "1024", "--speed-time", "60"]);
    if revoke_best_effort && cfg!(windows) {
        cmd.arg("--ssl-revoke-best-effort");
    }
    cmd.arg("-o")
        .arg(dest)
        .arg(DOWNLOAD_URL)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().map_err(|e| (-1, format!("could not start curl: {e}")))?;
    loop {
        if stop() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(dest);
            return Err((-1, "stopped".into()));
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                // -s -S: stderr only ever has the one error line, so it can't fill the pipe first.
                let mut err = String::new();
                if let Some(mut e) = child.stderr.take() {
                    let _ = e.read_to_string(&mut err);
                }
                if status.success() {
                    return Ok(());
                }
                let _ = std::fs::remove_file(dest);
                let code = status.code().unwrap_or(-1);
                return Err((code, curl_error(&err).unwrap_or_else(|| format!("curl exit code {code}"))));
            }
            Ok(None) => {}
            Err(e) => return Err((-1, e.to_string())),
        }
        progress(std::fs::metadata(dest).map(|m| m.len() / 1_000_000).unwrap_or(0));
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// The file is Cloudflare's installer: an MSI by its first bytes and, on Windows, with a valid
/// Authenticode signature whose signer is "Cloudflare, Inc." (the name on the real MSI). (A network's block page or captive portal also
/// downloads fine.)
pub fn check_installer(path: &Path) -> Result<(), String> {
    use std::io::Read;
    const MSI: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]; // OLE compound file
    let mut head = [0u8; 8];
    let is_msi = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == MSI;
    if !is_msi {
        crate::log!("WARP installer: not an MSI ({:02x?})", head);
        return Err(NOT_CLOUDFLARE.into());
    }
    if cfg!(windows) {
        let ps = system32(r"WindowsPowerShell\v1.0\powershell.exe");
        // No double quotes in the script: they would need escaping on the command line.
        let quoted = path.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$ProgressPreference = 'SilentlyContinue'; $s = Get-AuthenticodeSignature -LiteralPath '{quoted}'; [string]$s.Status + '|' + $s.SignerCertificate.GetNameInfo('SimpleName', $false)"
        );
        let (code, out) = crate::run_hidden(&ps.to_string_lossy(), &["-NoProfile", "-NonInteractive", "-Command", &script]);
        // Stderr is mixed in (PowerShell can print progress records there): look for the line.
        let signed = out.lines().any(|l| l.trim() == "Valid|Cloudflare, Inc.");
        let out = out.trim();
        if code != 0 || !signed {
            crate::log!("WARP installer: signature check said {out:?} (exit {code})");
            return Err(NOT_CLOUDFLARE.into());
        }
    }
    Ok(())
}

/// Runs the installer (msiexec shows Cloudflare's setup, which asks for admin permission) and
/// waits for it to close. Ok(true): installed; Ok(false): cancelled.
pub fn run_installer(path: &Path) -> Result<bool, String> {
    let status = std::process::Command::new(system32("msiexec.exe"))
        .arg("/i")
        .arg(path)
        .status()
        .map_err(|e| format!("could not start it: {e}"))?;
    match status.code() {
        Some(0) | Some(1641) | Some(3010) => Ok(true), // 1641 and 3010: done, restart needed
        Some(1602) => Ok(false),                         // the user cancelled
        Some(1603) | Some(1625) => Err("it didn't finish, or Windows didn't allow it".into()),
        Some(1618) => Err("another installation is running; try again when it has finished".into()),
        Some(code) => Err(format!("it stopped with code {code}")),
        None => Err("it stopped".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_list() {
        let c = candidates();
        assert_eq!(c[0], "188.114.97.1:854");
        assert_eq!(c[1], "188.114.98.1:500");
        assert_eq!(c[2], "188.114.98.1:854");
        assert_eq!(c.len(), 4 * 18);
        let mut d = c.clone();
        d.sort();
        d.dedup();
        assert_eq!(d.len(), c.len());
    }

    #[test]
    fn parses_status() {
        assert_eq!(parse_status(r#"{"status":"Connected"}"#).as_deref(), Some("Connected"));
        assert_eq!(parse_status("note: x\n{\"status\": \"Disconnected\", \"reason\": \"Manual\"}\n").as_deref(), Some("Disconnected"));
        assert_eq!(parse_status("Error: daemon not running"), None);
        assert_eq!(parse_status(r#"{"other":1}"#), None);
    }

    #[test]
    fn parses_endpoint() {
        let out = "Merged settings:\n(user set)\tOverride WARP endpoint: 188.114.97.1:854\nMode: WarpWithDnsOverHttps\n";
        assert_eq!(parse_endpoint(out).as_deref(), Some("188.114.97.1:854"));
        assert_eq!(parse_endpoint("Mode: Warp\n"), None);
        assert_eq!(parse_endpoint("Override WARP endpoint:   \n"), None);
    }

    #[test]
    fn parses_mode() {
        let out = "Merged settings:\n(user set)\tOverride WARP endpoint: 188.114.97.1:854\n(default)\tMode: WarpWithDnsOverHttps\n";
        assert_eq!(parse_mode(out).as_deref(), Some("WarpWithDnsOverHttps"));
        assert_eq!(parse_mode("Mode: Warp\n").as_deref(), Some("Warp"));
        assert_eq!(parse_mode("Nothing here\n"), None);
        for m in ["Warp", "WarpWithDnsOverHttps", "WarpWithDnsOverTls", "TunnelOnly"] {
            assert!(full_tunnel(Some(m)), "{m}");
        }
        for m in ["DnsOverHttps", "DnsOverTls", "WarpProxy on port 40000"] {
            assert!(!full_tunnel(Some(m)), "{m}");
        }
        assert!(!full_tunnel(None));
    }

    #[test]
    fn reads_the_protocols_warp_dialed() {
        // WARP 2025.9.558 on Windows, set to WireGuard, still dialing MASQUE.
        let old = "2026-12-01T10:39:20.938Z DEBUG firewall::change: Firewall allow tunnel UDP ipv4=[188.114.97.1] ipv6=[]\n\
            2026-12-01T10:39:20.966Z DEBUG main_loop:connect_with_fallback{primary=\"masque\" fallback=\"H2\"}:happy_eyeballs_with_retry{protocol=\"masque\" pq=true}: warp_edge::happy_eyeballs: Attempting Happy Eyeballs to 188.114.97.1:854 / [::]:0\n\
            2026-12-01T10:39:21.972Z DEBUG slog: connection timedout\n";
        assert_eq!(dialed_protocols(old), (true, false));
        // WARP 2026.9 on macOS, over WireGuard.
        let new = "2026-12-01T10:21:12.700Z DEBUG main_loop:connect_single_protocol{protocol=\"wireguard\"}:happy_eyeballs_with_retry{protocol=\"wireguard\" pq=true}: warp_edge::happy_eyeballs: Attempting\n\
            2026-12-01T10:21:27.087Z DEBUG tunnel_loop{protocol=\"wireguard\"}: warp_edge::connection_provider: Aborted connection driver task\n";
        assert_eq!(dialed_protocols(new), (false, true));
        // Any WireGuard attempt at all means WARP honours the setting: not flagged.
        assert_eq!(dialed_protocols(&format!("{old}{new}")), (true, true));
        assert_eq!(dialed_protocols("DEBUG captive_portal: Running captive portal detections\n"), (false, false));
        assert_eq!(dialed_protocols("tunnel_loop{protocol=\"wiregu"), (false, false));
    }

    #[test]
    fn not_wireguard_message_names_the_version() {
        assert!(not_wireguard_message(Some("2025.9.558.0")).starts_with("Cloudflare WARP (2025.9.558.0) is set to WireGuard"));
        assert!(not_wireguard_message(None).starts_with("Cloudflare WARP is set to WireGuard"));
    }

    #[test]
    fn parses_protocol() {
        // From WARP 2025.9.558 on Windows.
        let out = "(default)       Mode: Warp\r\n(consumer overrides)    WARP tunnel protocol: WireGuard\r\n(not set)       MASQUE Protocol Settings:\r\n";
        assert_eq!(parse_protocol(out).as_deref(), Some("WireGuard"));
        assert_eq!(parse_protocol("(default)\tWARP tunnel protocol: MASQUE\n").as_deref(), Some("MASQUE"));
        assert_eq!(parse_protocol("Mode: Warp\n"), None);
    }

    #[test]
    fn curl_errors_read_well() {
        assert_eq!(curl_error("curl: (28) Connection timed out after 20001 milliseconds\n").as_deref(),
            Some("Connection timed out after 20001 milliseconds"));
        assert_eq!(curl_error("curl: (22) The requested URL returned error: 403").as_deref(),
            Some("The requested URL returned error: 403"));
        assert_eq!(curl_error("\n").as_deref(), None);
    }

    #[test]
    fn a_block_page_is_not_the_installer() {
        let dir = std::env::temp_dir().join(format!("splitwire-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let page = dir.join("Cloudflare_WARP.msi");
        std::fs::write(&page, "<html>This site is blocked</html>").unwrap();
        assert!(check_installer(&page).is_err());
        assert!(check_installer(&dir.join("missing.msi")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

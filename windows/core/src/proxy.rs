//! Per-user WinINet proxy settings, through InternetQueryOptionW / InternetSetOptionW with
//! INTERNET_OPTION_PER_CONNECTION_OPTION (never raw registry writes, which leave the
//! DefaultConnectionSettings blob out of sync). Then INTERNET_OPTION_SETTINGS_CHANGED and
//! INTERNET_OPTION_REFRESH so running apps pick it up.
//!
//! Connections: `None` is the LAN (default) connection; `Some(name)` is a RAS/VPN/dial-up
//! phonebook entry (WinINet uses that entry's settings while it is connected).
//! On non-Windows everything is a stub: `connections()` is empty, set/restore return Err.

use serde::{Deserialize, Serialize};

/// One connection's full proxy state: all four per-connection options.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ConnSettings {
    /// None = LAN.
    pub connection: Option<String>,
    /// PROXY_TYPE_* bit flags (DIRECT=1, PROXY=2, AUTO_PROXY_URL=4, AUTO_DETECT=8).
    pub flags: u32,
    pub proxy_server: Option<String>,
    pub proxy_bypass: Option<String>,
    pub autoconfig_url: Option<String>,
}

/// The LAN connection plus every RAS phonebook entry.
pub fn connections() -> Vec<Option<String>> {
    #[cfg(windows)]
    {
        let mut out = vec![None];
        for name in win::ras_entries() {
            if !out.iter().any(|c| c.as_deref() == Some(name.as_str())) {
                out.push(Some(name));
            }
        }
        out
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

pub fn get(connection: Option<&str>) -> Result<ConnSettings, String> {
    #[cfg(windows)]
    {
        win::get(connection)
    }
    #[cfg(not(windows))]
    {
        let _ = connection;
        Err(UNSUPPORTED.into())
    }
}

/// Points `connection` at the PAC `url`: flags = DIRECT | AUTO_PROXY_URL (auto-detect off, so
/// WPAD can't win), keeps proxy_server/bypass as they were. Reads back and returns Err if it
/// did not stick (policy-forced or machine-wide proxy settings).
pub fn set_pac(connection: Option<&str>, url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set_pac(connection, url)
    }
    #[cfg(not(windows))]
    {
        let _ = (connection, url);
        Err(UNSUPPORTED.into())
    }
}

/// Puts a connection back exactly as `prev` (a snapshot from `get`). A previous autoconfig
/// URL that is our own (left by a crash) counts as none, and AUTO_PROXY_URL is dropped with it.
pub fn restore(prev: &ConnSettings) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::restore(prev)
    }
    #[cfg(not(windows))]
    {
        let _ = prev;
        Err(UNSUPPORTED.into())
    }
}

#[cfg(not(windows))]
const UNSUPPORTED: &str = "proxy settings can only be changed on Windows";

pub const PROXY_TYPE_DIRECT: u32 = 1;
pub const PROXY_TYPE_PROXY: u32 = 2;
pub const PROXY_TYPE_AUTO_PROXY_URL: u32 = 4;
pub const PROXY_TYPE_AUTO_DETECT: u32 = 8;

/// The flags and autoconfig URL `restore` writes for `prev`: our own PAC URL counts as none,
/// AUTO_PROXY_URL goes with it, and DIRECT is always set.
#[cfg_attr(not(windows), allow(dead_code))]
fn restored_flags_and_url(prev: &ConnSettings) -> (u32, Option<String>) {
    let url = if is_ours(prev.autoconfig_url.as_deref()) { None } else { prev.autoconfig_url.clone() };
    let url = url.filter(|u| !u.is_empty());
    let mut flags = prev.flags | PROXY_TYPE_DIRECT;
    if url.is_none() {
        flags &= !PROXY_TYPE_AUTO_PROXY_URL;
    }
    (flags, url)
}

/// The flags `set_pac` writes: auto-detect and the manual proxy off, PAC on.
#[cfg_attr(not(windows), allow(dead_code))]
fn pac_flags() -> u32 {
    PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL
}

/// True if `now` (read back) shows the PAC `url` in effect.
#[cfg_attr(not(windows), allow(dead_code))]
fn pac_applied(now: &ConnSettings, url: &str) -> bool {
    now.autoconfig_url.as_deref() == Some(url)
        && now.flags & PROXY_TYPE_AUTO_PROXY_URL != 0
        && now.flags & (PROXY_TYPE_AUTO_DETECT | PROXY_TYPE_PROXY) == 0
}

/// True for any URL this app ever set: http://127.0.0.1:<any port>/splitwire.pac...
pub fn is_ours(url: Option<&str>) -> bool {
    matches!(url, Some(u) if u.starts_with("http://127.0.0.1:") && u.contains("/splitwire.pac"))
}

/// Name of an active RAS/VPN connection, if any (for the "a VPN carries traffic" note).
pub fn active_vpn() -> Option<String> {
    #[cfg(windows)]
    {
        win::active_vpn()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
mod win {
    use super::{pac_applied, pac_flags, restored_flags_and_url, ConnSettings};
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{GlobalFree, HGLOBAL};
    use windows::Win32::NetworkManagement::Rras::{
        RasEnumConnectionsW, RasEnumEntriesW, RasGetConnectStatusW, ERROR_BUFFER_TOO_SMALL, RASCONNSTATUSW, RASCONNW,
        RASCS_Connected, RASENTRYNAMEW,
    };
    use windows::Win32::Networking::WinInet::{
        InternetQueryOptionW, InternetSetOptionW, INTERNET_OPTION_PER_CONNECTION_OPTION, INTERNET_OPTION_REFRESH,
        INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_PER_CONN, INTERNET_PER_CONN_AUTOCONFIG_URL, INTERNET_PER_CONN_FLAGS,
        INTERNET_PER_CONN_FLAGS_UI, INTERNET_PER_CONN_OPTIONW, INTERNET_PER_CONN_OPTIONW_0,
        INTERNET_PER_CONN_OPTION_LISTW, INTERNET_PER_CONN_PROXY_BYPASS, INTERNET_PER_CONN_PROXY_SERVER,
    };

    /// NUL-terminated UTF-16.
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Text of a NUL-terminated (or full) fixed-size UTF-16 buffer.
    pub(super) fn from_wide_buf(buf: &[u16]) -> String {
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..n])
    }

    fn query(connection: Option<&str>, flags_option: u32) -> Result<ConnSettings, String> {
        let mut conn_name = connection.map(wide);
        let mut options = [
            INTERNET_PER_CONN_OPTIONW { dwOption: INTERNET_PER_CONN(flags_option), ..Default::default() },
            INTERNET_PER_CONN_OPTIONW { dwOption: INTERNET_PER_CONN_PROXY_SERVER, ..Default::default() },
            INTERNET_PER_CONN_OPTIONW { dwOption: INTERNET_PER_CONN_PROXY_BYPASS, ..Default::default() },
            INTERNET_PER_CONN_OPTIONW { dwOption: INTERNET_PER_CONN_AUTOCONFIG_URL, ..Default::default() },
        ];
        let mut list = INTERNET_PER_CONN_OPTION_LISTW {
            dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
            pszConnection: conn_name.as_mut().map_or(PWSTR::null(), |v| PWSTR(v.as_mut_ptr())),
            dwOptionCount: options.len() as u32,
            dwOptionError: 0,
            pOptions: options.as_mut_ptr(),
        };
        let mut size = std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32;
        // SAFETY: `list` points at `options` and `conn_name`, which outlive the call; `size`
        // is the size of `list`.
        let r = unsafe {
            InternetQueryOptionW(
                None,
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                Some(&mut list as *mut _ as *mut core::ffi::c_void),
                &mut size,
            )
        };
        // Take ownership of every returned string first, so they are freed even on error.
        // SAFETY: on success WinINet filled pszValue for the string options (or left them NULL).
        let strings: Vec<Option<String>> = if r.is_ok() {
            options[1..].iter().map(|o| unsafe { take_string(o.Value.pszValue) }).collect()
        } else {
            Vec::new()
        };
        r.map_err(|e| format!("could not read the proxy settings of {}: {}", label(connection), e))?;
        // SAFETY: the first option is a DWORD option.
        let flags = unsafe { options[0].Value.dwValue };
        let mut it = strings.into_iter();
        Ok(ConnSettings {
            connection: connection.map(str::to_string),
            flags,
            proxy_server: it.next().flatten(),
            proxy_bypass: it.next().flatten(),
            autoconfig_url: it.next().flatten(),
        })
    }

    /// Copies and frees a string WinINet allocated with GlobalAlloc. Empty counts as none.
    unsafe fn take_string(p: PWSTR) -> Option<String> {
        if p.is_null() {
            return None;
        }
        // SAFETY: WinINet returns a NUL-terminated string.
        let s = String::from_utf16_lossy(unsafe { p.as_wide() });
        // The 0.61 wrapper reports GlobalFree's success value (NULL) as an Err, so the result
        // is deliberately ignored; there is nothing to do if freeing failed anyway.
        // SAFETY: the pointer came from WinINet's GlobalAlloc and is freed exactly once.
        let _ = unsafe { GlobalFree(Some(HGLOBAL(p.0 as *mut core::ffi::c_void))) };
        if s.is_empty() { None } else { Some(s) }
    }

    pub(super) fn get(connection: Option<&str>) -> Result<ConnSettings, String> {
        // FLAGS_UI (Windows 7+) is what the user configured; plain FLAGS can lack AUTO_DETECT
        // after WinINet's own detection gave up, and restoring that would turn it off.
        // Flags 0 would mean FLAGS_UI isn't really supported (DIRECT is always set).
        match query(connection, INTERNET_PER_CONN_FLAGS_UI) {
            Ok(s) if s.flags != 0 => Ok(s),
            _ => query(connection, INTERNET_PER_CONN_FLAGS.0),
        }
    }

    /// Value of one option to set: a DWORD or a string (None = NULL).
    enum Val {
        Dword(u32),
        Str(Option<Vec<u16>>),
    }

    fn set(connection: Option<&str>, values: &mut [(INTERNET_PER_CONN, Val)]) -> Result<(), String> {
        let mut conn_name = connection.map(wide);
        let mut options: Vec<INTERNET_PER_CONN_OPTIONW> = values
            .iter_mut()
            .map(|(opt, v)| INTERNET_PER_CONN_OPTIONW {
                dwOption: *opt,
                Value: match v {
                    Val::Dword(d) => INTERNET_PER_CONN_OPTIONW_0 { dwValue: *d },
                    Val::Str(s) => INTERNET_PER_CONN_OPTIONW_0 {
                        pszValue: s.as_mut().map_or(PWSTR::null(), |w| PWSTR(w.as_mut_ptr())),
                    },
                },
            })
            .collect();
        let mut list = INTERNET_PER_CONN_OPTION_LISTW {
            dwSize: std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
            pszConnection: conn_name.as_mut().map_or(PWSTR::null(), |v| PWSTR(v.as_mut_ptr())),
            dwOptionCount: options.len() as u32,
            dwOptionError: 0,
            pOptions: options.as_mut_ptr(),
        };
        // SAFETY: `list` points at `options`, whose strings live in `values`, and at
        // `conn_name`; all outlive the call.
        unsafe {
            InternetSetOptionW(
                None,
                INTERNET_OPTION_PER_CONNECTION_OPTION,
                Some(&mut list as *mut _ as *const core::ffi::c_void),
                std::mem::size_of::<INTERNET_PER_CONN_OPTION_LISTW>() as u32,
            )
        }
        .map_err(|e| format!("could not change the proxy settings of {}: {}", label(connection), e))?;
        notify();
        Ok(())
    }

    /// Tells running apps (and WinINet itself) that the settings changed.
    fn notify() {
        // SAFETY: both options take no buffer.
        unsafe {
            if let Err(e) = InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0) {
                crate::log!("INTERNET_OPTION_SETTINGS_CHANGED failed: {}", e);
            }
            if let Err(e) = InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0) {
                crate::log!("INTERNET_OPTION_REFRESH failed: {}", e);
            }
        }
    }

    pub(super) fn set_pac(connection: Option<&str>, url: &str) -> Result<(), String> {
        set(
            connection,
            &mut [
                (INTERNET_PER_CONN_FLAGS, Val::Dword(pac_flags())),
                (INTERNET_PER_CONN_AUTOCONFIG_URL, Val::Str(Some(wide(url)))),
            ],
        )?;
        let now = query(connection, INTERNET_PER_CONN_FLAGS.0)?;
        if pac_applied(&now, url) {
            Ok(())
        } else {
            Err(format!(
                "Windows did not apply the proxy setting for {} (flags {}, URL {}); it may be set by policy",
                label(connection),
                now.flags,
                now.autoconfig_url.as_deref().unwrap_or("none")
            ))
        }
    }

    pub(super) fn restore(prev: &ConnSettings) -> Result<(), String> {
        let (flags, url) = restored_flags_and_url(prev);
        let conn = prev.connection.as_deref();
        let attempt = |empty_for_none: bool| {
            let s = |v: Option<&str>| match v {
                Some(t) => Val::Str(Some(wide(t))),
                None if empty_for_none => Val::Str(Some(wide(""))),
                None => Val::Str(None),
            };
            set(
                conn,
                &mut [
                    (INTERNET_PER_CONN_FLAGS, Val::Dword(flags)),
                    (INTERNET_PER_CONN_PROXY_SERVER, s(prev.proxy_server.as_deref())),
                    (INTERNET_PER_CONN_PROXY_BYPASS, s(prev.proxy_bypass.as_deref())),
                    (INTERNET_PER_CONN_AUTOCONFIG_URL, s(url.as_deref())),
                ],
            )
        };
        // The strings must read back as written (flags are not compared: a FLAGS read-back
        // can differ from a FLAGS_UI snapshot).
        let strings_match = || -> Result<(), String> {
            let now = query(conn, INTERNET_PER_CONN_FLAGS.0)?;
            if now.proxy_server == prev.proxy_server && now.proxy_bypass == prev.proxy_bypass && now.autoconfig_url == url {
                Ok(())
            } else {
                Err(format!("the proxy settings of {} did not go back as they were", label(conn)))
            }
        };
        // NULL clears a string option; should WinINet reject or ignore that, an empty string
        // does the same (get() reads it back as None).
        attempt(false).and_then(|_| strings_match()).or_else(|e| {
            crate::log!("{}; retrying with empty strings", e);
            attempt(true).and_then(|_| strings_match())
        })
    }

    fn label(connection: Option<&str>) -> String {
        match connection {
            None => "the LAN connection".into(),
            Some(n) => format!("\"{}\"", n),
        }
    }

    /// Names of the RAS phonebook entries (VPN, dial-up). Empty if RAS fails.
    pub(super) fn ras_entries() -> Vec<String> {
        let entry_size = std::mem::size_of::<RASENTRYNAMEW>();
        let mut buf: Vec<RASENTRYNAMEW> = vec![RASENTRYNAMEW::default()];
        for _ in 0..4 {
            buf[0].dwSize = entry_size as u32;
            let mut cb = (buf.len() * entry_size) as u32;
            let mut count = 0u32;
            // SAFETY: `buf` holds `cb` bytes of RASENTRYNAMEW with dwSize set on the first.
            let r = unsafe { RasEnumEntriesW(PCWSTR::null(), PCWSTR::null(), Some(buf.as_mut_ptr()), &mut cb, &mut count) };
            if r == ERROR_BUFFER_TOO_SMALL {
                let n = (cb as usize).div_ceil(entry_size).max(buf.len() + 1);
                buf = vec![RASENTRYNAMEW::default(); n];
                continue;
            }
            if r != 0 {
                crate::log!("RasEnumEntriesW failed ({})", r);
                return Vec::new();
            }
            let count = (count as usize).min(buf.len());
            return buf[..count].iter().map(|e| from_wide_buf(&e.szEntryName)).filter(|n| !n.is_empty()).collect();
        }
        Vec::new()
    }

    pub(super) fn active_vpn() -> Option<String> {
        let entry_size = std::mem::size_of::<RASCONNW>();
        let mut buf: Vec<RASCONNW> = vec![RASCONNW::default()];
        for _ in 0..4 {
            buf[0].dwSize = entry_size as u32;
            let mut cb = (buf.len() * entry_size) as u32;
            let mut count = 0u32;
            // SAFETY: `buf` holds `cb` bytes of RASCONNW with dwSize set on the first.
            let r = unsafe { RasEnumConnectionsW(Some(buf.as_mut_ptr()), &mut cb, &mut count) };
            if r == ERROR_BUFFER_TOO_SMALL {
                let n = (cb as usize).div_ceil(entry_size).max(buf.len() + 1);
                buf = vec![RASCONNW::default(); n];
                continue;
            }
            if r != 0 {
                crate::log!("RasEnumConnectionsW failed ({})", r);
                return None;
            }
            let count = (count as usize).min(buf.len());
            for c in &buf[..count] {
                let mut status = RASCONNSTATUSW {
                    dwSize: std::mem::size_of::<RASCONNSTATUSW>() as u32,
                    ..Default::default()
                };
                // SAFETY: `status` is a RASCONNSTATUSW with dwSize set; the handle came from RAS.
                let r = unsafe { RasGetConnectStatusW(c.hrasconn, &mut status) };
                // Only VPN entries: a PPPoE or dial-up link is how this machine reaches the
                // internet, not a tunnel that would carry traffic past the bypass.
                let is_vpn = from_wide_buf(&c.szDeviceType).eq_ignore_ascii_case("vpn");
                if r == 0 && status.rasconnstate == RASCS_Connected && is_vpn {
                    let name = from_wide_buf(&c.szEntryName);
                    if !name.is_empty() {
                        return Some(name);
                    }
                }
            }
            return None;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(flags: u32, url: Option<&str>) -> ConnSettings {
        ConnSettings { connection: None, flags, proxy_server: None, proxy_bypass: None, autoconfig_url: url.map(str::to_string) }
    }

    #[test]
    fn ours() {
        assert!(is_ours(Some("http://127.0.0.1:19590/splitwire.pac?v=3")));
        assert!(is_ours(Some("http://127.0.0.1:1/splitwire.pac")));
        assert!(!is_ours(Some("http://127.0.0.1:8080/proxy.pac")));
        assert!(!is_ours(Some("http://corp/splitwire.pac")));
        assert!(!is_ours(None));
    }

    #[test]
    fn restore_drops_our_url() {
        let (f, u) = restored_flags_and_url(&snap(PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL, Some("http://127.0.0.1:19590/splitwire.pac?v=1")));
        assert_eq!((f, u), (PROXY_TYPE_DIRECT, None));
        let (f, u) = restored_flags_and_url(&snap(PROXY_TYPE_AUTO_PROXY_URL | PROXY_TYPE_AUTO_DETECT, Some("http://corp/wpad.dat")));
        assert_eq!(f, PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_PROXY_URL | PROXY_TYPE_AUTO_DETECT);
        assert_eq!(u.as_deref(), Some("http://corp/wpad.dat"));
        let (f, u) = restored_flags_and_url(&snap(PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT, None));
        assert_eq!((f, u), (PROXY_TYPE_DIRECT | PROXY_TYPE_AUTO_DETECT, None));
    }

    #[test]
    fn pac_check() {
        let url = "http://127.0.0.1:19590/splitwire.pac?v=1";
        assert!(pac_applied(&snap(pac_flags(), Some(url)), url));
        assert!(!pac_applied(&snap(pac_flags() | PROXY_TYPE_AUTO_DETECT, Some(url)), url));
        assert!(!pac_applied(&snap(pac_flags() | PROXY_TYPE_PROXY, Some(url)), url));
        assert!(!pac_applied(&snap(PROXY_TYPE_DIRECT, Some(url)), url));
        assert!(!pac_applied(&snap(pac_flags(), Some("http://127.0.0.1:19590/splitwire.pac?v=0")), url));
    }

    #[cfg(not(windows))]
    #[test]
    fn stubs() {
        assert!(connections().is_empty());
        assert!(get(None).is_err());
        assert!(set_pac(None, "http://127.0.0.1:1/splitwire.pac").is_err());
        assert!(restore(&snap(1, None)).is_err());
        assert_eq!(active_vpn(), None);
    }
}

//! Open at Login: HKCU\Software\Microsoft\Windows\CurrentVersion\Run, value "Splitwire" =
//! "\"<exe>\" --autostart". Stubs on non-Windows (disabled, set returns Err).
//!
//! Task Manager's Startup tab can disable a Run entry without removing it (a value under
//! ...\Explorer\StartupApproved\Run). Such an entry counts as off, and turning the option on
//! removes that mark so the entry runs again.

/// True if the Run value exists and points at the current exe (and Task Manager hasn't
/// disabled it).
pub fn is_enabled() -> bool {
    #[cfg(windows)]
    {
        win::is_enabled()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn set(enabled: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::set(enabled)
    }
    #[cfg(not(windows))]
    {
        let _ = enabled;
        Err("Open at Login is only available on Windows".into())
    }
}

/// The exe path from a Run command line: the quoted part, or everything before " --".
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn exe_of_command(cmd: &str) -> &str {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"') {
        rest.split('"').next().unwrap_or("")
    } else {
        cmd.split(" --").next().unwrap_or("").trim()
    }
}

/// Windows paths compare case-insensitively, either slash.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn same_path(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.trim().replace('/', "\\").to_lowercase();
    norm(a) == norm(b)
}

#[cfg(windows)]
mod win {
    use super::{exe_of_command, same_path};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, WIN32_ERROR};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY, REG_EXPAND_SZ, REG_OPTION_NON_VOLATILE,
        REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE,
    };

    const RUN: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const APPROVED: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
    const NAME: PCWSTR = w!("Splitwire");

    /// An open HKCU subkey, closed on drop.
    struct Key(HKEY);
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: the key was opened by RegOpenKeyExW/RegCreateKeyExW and is closed once.
            let _ = unsafe { RegCloseKey(self.0) };
        }
    }

    fn open(path: PCWSTR, access: REG_SAM_FLAGS) -> Result<Key, WIN32_ERROR> {
        let mut h = HKEY::default();
        // SAFETY: `path` is a static NUL-terminated string; `h` receives the key.
        let r = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path, Some(0), access, &mut h) };
        if r == ERROR_SUCCESS { Ok(Key(h)) } else { Err(r) }
    }

    /// Raw value data and type, None if the value (or key) doesn't exist.
    fn query(key: &Key) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
        let mut len = 0u32;
        let mut ty = REG_VALUE_TYPE::default();
        // SAFETY: size query: no data buffer, `len` receives the size.
        let r = unsafe { RegQueryValueExW(key.0, NAME, None, Some(&mut ty), None, Some(&mut len)) };
        if r != ERROR_SUCCESS {
            return None;
        }
        for _ in 0..3 {
            let mut data = vec![0u8; len as usize + 2];
            let mut got = data.len() as u32;
            // SAFETY: `data` holds `got` bytes.
            let r = unsafe { RegQueryValueExW(key.0, NAME, None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut got)) };
            if r == ERROR_MORE_DATA {
                len = got;
                continue;
            }
            if r != ERROR_SUCCESS {
                return None;
            }
            data.truncate(got as usize);
            return Some((ty, data));
        }
        None
    }

    fn utf16_bytes_to_string(data: &[u8]) -> String {
        let units: Vec<u16> = data.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let n = units.iter().position(|&c| c == 0).unwrap_or(units.len());
        String::from_utf16_lossy(&units[..n])
    }

    fn current_exe() -> Result<String, String> {
        std::env::current_exe()
            .map(|p| p.to_string_lossy().into_owned())
            .map_err(|e| format!("could not find the app's own path: {}", e))
    }

    fn disabled_in_task_manager() -> bool {
        let Ok(key) = open(APPROVED, KEY_QUERY_VALUE) else { return false };
        match query(&key) {
            // First byte 2 (or 6) = enabled, 3 (or 7) = disabled by the user.
            Some((ty, data)) if ty == REG_BINARY => data.first().is_some_and(|b| b & 1 == 1),
            _ => false,
        }
    }

    pub(super) fn is_enabled() -> bool {
        let Ok(exe) = current_exe() else { return false };
        let Ok(key) = open(RUN, KEY_QUERY_VALUE) else { return false };
        let Some((ty, data)) = query(&key) else { return false };
        if ty != REG_SZ && ty != REG_EXPAND_SZ {
            return false;
        }
        let cmd = utf16_bytes_to_string(&data);
        same_path(exe_of_command(&cmd), &exe) && !disabled_in_task_manager()
    }

    pub(super) fn set(enabled: bool) -> Result<(), String> {
        if enabled {
            let exe = current_exe()?;
            let cmd = format!("\"{}\" --autostart", exe);
            let bytes: Vec<u8> = cmd.encode_utf16().chain(std::iter::once(0)).flat_map(|u| u.to_le_bytes()).collect();
            let mut h = HKEY::default();
            // SAFETY: static NUL-terminated path; `h` receives the key (the Run key normally
            // exists; created if not).
            let r = unsafe {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    RUN,
                    Some(0),
                    PCWSTR::null(),
                    REG_OPTION_NON_VOLATILE,
                    KEY_SET_VALUE,
                    None,
                    &mut h,
                    None,
                )
            };
            if r != ERROR_SUCCESS {
                return Err(format!("could not open the Run key: {}", r.to_hresult().message()));
            }
            let key = Key(h);
            // SAFETY: `bytes` is REG_SZ data (UTF-16LE with its NUL).
            let r = unsafe { RegSetValueExW(key.0, NAME, Some(0), REG_SZ, Some(&bytes)) };
            if r != ERROR_SUCCESS {
                return Err(format!("could not add the startup entry: {}", r.to_hresult().message()));
            }
            // Clear a "disabled in Task Manager" mark so the entry runs again.
            if let Ok(k) = open(APPROVED, KEY_SET_VALUE) {
                // SAFETY: open key, static value name.
                let r = unsafe { RegDeleteValueW(k.0, NAME) };
                if r != ERROR_SUCCESS && r != ERROR_FILE_NOT_FOUND {
                    crate::log!("could not clear the Task Manager startup mark: {}", r.to_hresult().message());
                }
            }
            Ok(())
        } else {
            let key = match open(RUN, KEY_SET_VALUE) {
                Ok(k) => k,
                Err(e) if e == ERROR_FILE_NOT_FOUND => return Ok(()),
                Err(e) => return Err(format!("could not open the Run key: {}", e.to_hresult().message())),
            };
            // SAFETY: open key, static value name.
            let r = unsafe { RegDeleteValueW(key.0, NAME) };
            if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("could not remove the startup entry: {}", r.to_hresult().message()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_run_command() {
        assert_eq!(exe_of_command("\"C:\\Program Files\\Splitwire\\Splitwire.exe\" --autostart"), "C:\\Program Files\\Splitwire\\Splitwire.exe");
        assert_eq!(exe_of_command("C:\\Apps\\Splitwire.exe --autostart"), "C:\\Apps\\Splitwire.exe");
        assert_eq!(exe_of_command("C:\\Apps\\Splitwire.exe"), "C:\\Apps\\Splitwire.exe");
        assert!(same_path("c:/apps/SPLITWIRE.exe", "C:\\Apps\\Splitwire.exe"));
        assert!(!same_path("C:\\Other\\Splitwire.exe", "C:\\Apps\\Splitwire.exe"));
    }

    #[cfg(not(windows))]
    #[test]
    fn stubs() {
        assert!(!is_enabled());
        assert!(set(true).is_err());
    }
}

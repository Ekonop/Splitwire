//! Logic shared by every Splitwire desktop port.
//!
//! This crate deliberately has no UI, no OS-specific proxy code and no knowledge of a
//! particular desktop environment. The Windows and Linux clients both use it, so the
//! endpoint list, the curl verdict mapping and the PAC script can never drift apart.

pub mod pac;
pub mod probe;
pub mod warp_endpoints;

use std::process::Command;

/// Runs a program, returning (exit code, combined stdout+stderr).
///
/// On Windows this suppresses the console window; `std::process::Command` otherwise pops one
/// up for every health check, which is unacceptable at a 90 s cadence.
pub fn run(program: &str, args: &[&str]) -> (i32, String) {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.output() {
        Ok(out) => {
            let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&out.stderr));
            (out.status.code().unwrap_or(-1), text)
        }
        Err(e) => (-1, e.to_string()),
    }
}

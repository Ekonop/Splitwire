//! XDG paths and binary discovery. No hard-coded home directory, no root requirement.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct LinuxPaths {
    pub home: PathBuf,
    pub config: PathBuf,
    pub data: PathBuf,
    pub state: PathBuf,
    pub runtime: PathBuf,
}

impl LinuxPaths {
    pub fn discover() -> LinuxPaths {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        let xdg = |var: &str, fallback: &str| -> PathBuf {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(fallback))
        };
        let config = xdg("XDG_CONFIG_HOME", ".config").join("splitwire");
        let data = xdg("XDG_DATA_HOME", ".local/share").join("splitwire");
        let state = xdg("XDG_STATE_HOME", ".local/state").join("splitwire");
        let runtime = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(p) if Path::new(&p).is_absolute() => PathBuf::from(p).join("splitwire"),
            _ => PathBuf::from(format!("/tmp/splitwire-{}", unsafe { libc::getuid() })),
        };
        LinuxPaths {
            home,
            config,
            data,
            state,
            runtime,
        }
    }

    /// Creates the directories this instance owns, with user-only permissions.
    pub fn ensure(&self) -> std::io::Result<()> {
        for dir in [&self.config, &self.data, &self.state, &self.runtime] {
            std::fs::create_dir_all(dir)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
            }
        }
        Ok(())
    }

    pub fn socket(&self) -> PathBuf {
        self.runtime.join("daemon.sock")
    }
    pub fn pidfile(&self) -> PathBuf {
        self.runtime.join("daemon.pid")
    }
    pub fn ciadpi_pidfile(&self) -> PathBuf {
        self.runtime.join("ciadpi.pid")
    }
    pub fn proxy_snapshot(&self) -> PathBuf {
        self.state.join("proxy-snapshot.json")
    }
    pub fn state_file(&self) -> PathBuf {
        self.state.join("state.json")
    }
    pub fn log_file(&self) -> PathBuf {
        self.state.join("splitwire.log")
    }
    pub fn ciadpi_log(&self) -> PathBuf {
        self.state.join("ciadpi.log")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.state.clone()
    }
    pub fn settings_file(&self) -> PathBuf {
        self.config.join("settings.json")
    }

    /// `$SPLITWIRE_CIADPI`, then a binary shipped next to the executable, then common install
    /// prefixes, then PATH. A distro package puts it in /usr/lib/splitwire/.
    pub fn ciadpi(&self) -> Option<PathBuf> {
        let mut extra = vec![
            PathBuf::from("/usr/lib/splitwire/ciadpi"),
            PathBuf::from("/usr/local/lib/splitwire/ciadpi"),
            self.home.join(".local/lib/splitwire/ciadpi"),
        ];
        // install.sh --prefix <dir> puts the CLI in <dir>/bin and ciadpi in
        // <dir>/lib/splitwire, so resolve it relative to our own executable too.
        if let Ok(exe) = std::env::current_exe() {
            if let Some(prefix) = exe.parent().and_then(|p| p.parent()) {
                extra.push(prefix.join("lib/splitwire/ciadpi"));
            }
        }
        self.find_binary("ciadpi", &extra)
    }

    pub fn warp_cli(&self) -> Option<PathBuf> {
        self.find_binary(
            "warp-cli",
            &[
                PathBuf::from("/usr/bin/warp-cli"),
                PathBuf::from("/usr/local/bin/warp-cli"),
            ],
        )
    }

    fn find_binary(&self, env: &str, extra: &[PathBuf]) -> Option<PathBuf> {
        let var = format!("SPLITWIRE_{}", env.replace('-', "_").to_uppercase());
        if let Some(p) = std::env::var_os(&var).map(PathBuf::from) {
            if is_executable(&p) {
                return Some(p);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                let p = dir.join(env);
                if is_executable(&p) {
                    return Some(p);
                }
            }
        }
        for p in extra {
            if is_executable(p) {
                return Some(p.clone());
            }
        }
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|d| d.join(env))
                .find(|p| is_executable(p))
        })
    }
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_absolute_and_scoped() {
        let p = LinuxPaths::discover();
        assert!(p.config.is_absolute());
        assert!(p.config.ends_with("splitwire"));
        assert!(p.socket().is_absolute());
    }
}

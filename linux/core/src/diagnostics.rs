//! Read-only system probes for `splitwire-cli diagnostics` and the Settings/Help surfaces.
//!
//! Everything here is local (files under `/proc`, `/sys`, `/etc/os-release`, and quick
//! `ip`/`systemctl` calls). It never contacts the network and never contains proxy keys.

use crate::warp::WarpReport;
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;

fn read_trim(path: &str) -> String {
    std::fs::read_to_string(path)
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

pub fn kernel() -> String {
    read_trim("/proc/sys/kernel/osrelease")
}

pub fn arch() -> String {
    std::env::consts::ARCH.to_string()
}

pub fn desktop() -> String {
    std::env::var("XDG_CURRENT_DESKTOP")
        .or_else(|_| std::env::var("DESKTOP_SESSION"))
        .unwrap_or_default()
}

pub fn is_wsl() -> bool {
    read_trim("/proc/version")
        .to_lowercase()
        .contains("microsoft")
}

pub fn is_container() -> bool {
    Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists()
}

/// Default-route interface from `/proc/net/route` (destination 00000000, lowest metric).
pub fn default_route_interface() -> Option<String> {
    let text = std::fs::read_to_string("/proc/net/route").ok()?;
    let mut best: Option<(u32, String)> = None;
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 8 || f[1] != "00000000" {
            continue;
        }
        let metric: u32 = f[6].parse().unwrap_or(u32::MAX);
        if best.as_ref().map(|(m, _)| metric < *m).unwrap_or(true) {
            best = Some((metric, f[0].to_string()));
        }
    }
    best.map(|(_, name)| name)
}

/// `ip -4 -o addr show scope global`: one `{interface, address}` per assigned IPv4 address.
pub fn ipv4_addresses() -> Vec<Value> {
    let out = match Command::new("ip")
        .args(["-4", "-o", "addr", "show", "scope", "global"])
        .output()
    {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => return Vec::new(),
    };
    let mut list = Vec::new();
    for line in out.lines() {
        // "2: wlan0    inet 10.42.0.1/24 brd 10.42.0.255 scope global wlan0"
        let mut it = line.split_whitespace();
        let _idx = it.next();
        let iface = it.next().unwrap_or("").trim_end_matches(':').to_string();
        let mut addr = String::new();
        while let Some(tok) = it.next() {
            if tok == "inet" {
                addr = it.next().unwrap_or("").to_string();
                break;
            }
        }
        if !iface.is_empty() && !addr.is_empty() {
            list.push(json!({ "interface": iface, "address": addr }));
        }
    }
    list
}

pub fn interfaces() -> Vec<Value> {
    let mut names: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir("/sys/class/net") {
        for e in rd.flatten() {
            names.push(e.file_name().to_string_lossy().to_string());
        }
    }
    names.sort();
    names
        .into_iter()
        .map(|name| {
            let oper = read_trim(&format!("/sys/class/net/{name}/operstate"));
            let kind = if Path::new(&format!("/sys/class/net/{name}/wireless")).exists() {
                "wireless"
            } else if name == "lo" {
                "loopback"
            } else {
                "other"
            };
            json!({ "name": name, "state": oper, "kind": kind })
        })
        .collect()
}

/// Does an interface with this name exist? (WARP names its tun device differently across
/// client versions, so `warp::INTERFACE` is a hint, not a guarantee.)
pub fn interface_exists(name: &str) -> bool {
    Path::new(&format!("/sys/class/net/{name}")).exists()
}

/// Network context for the panel and diagnostics. WARP's actual interface wins when present.
pub fn network(warp: &WarpReport, lan_range: Option<String>, lan_bind: Option<String>) -> Value {
    let default_iface = default_route_interface();
    let warp_ifaces: Vec<&str> = ["CloudflareWARP", "wgcf", "wg0", "tun0", "utun"]
        .into_iter()
        .filter(|n| interface_exists(n))
        .collect();
    let active_warp_if = if interface_exists(&warp.interface) {
        Some(warp.interface.clone())
    } else {
        warp_ifaces.first().map(|s| s.to_string())
    };
    json!({
        "default_interface": default_iface,
        "warp_interface": active_warp_if,
        "warp_interface_hint": warp.interface,
        "tunnel_interfaces": warp_ifaces,
        "interfaces": interfaces(),
        "addresses": ipv4_addresses(),
        "lan_range": lan_range,
        "lan_bind": lan_bind,
    })
}

/// Best-effort probe of firewall state; never errors, missing tools yield `available:false`.
pub fn nft_table(table: &str) -> Value {
    let out = Command::new("nft")
        .args(["list", "table", "inet", table])
        .output();
    match out {
        Ok(o) if o.status.success() => json!({
            "available": true,
            "table": table,
            "present": true,
            "rules": String::from_utf8_lossy(&o.stdout).to_string(),
        }),
        Ok(o) => json!({
            "available": o.status.code() != Some(127),
            "table": table,
            "present": false,
            "stderr": String::from_utf8_lossy(&o.stderr).trim().to_string(),
        }),
        Err(e) => json!({ "available": false, "table": table, "error": e.to_string() }),
    }
}

pub fn tool_version(bin: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new(bin).args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    Some(s.lines().next().unwrap_or("").to_string())
}

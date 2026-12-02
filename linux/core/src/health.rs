//! The 90 s health loop, with the same classification as macOS/Windows.
//!
//! The route is never implicit. Off/WARP-without-full-tunnel refuses to run a check rather
//! than issuing a direct request that would leak the probe over the filtered interface.

use serde::{Deserialize, Serialize};
use splitwire_shared::probe::{self, Route, SiteResult, Verdict};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HealthReport {
    pub at: u64,
    pub route: String,
    pub open: usize,
    pub blocked: usize,
    pub unreachable: usize,
    pub sites: Vec<SiteResult>,
}

impl HealthReport {
    pub fn summary(&self) -> String {
        format!(
            "{}/{} open, {} SNI-blocked, {} unreachable",
            self.open,
            self.sites.len(),
            self.blocked,
            self.unreachable
        )
    }
}

pub fn check(sites: &[String], route: &Route) -> HealthReport {
    let sites = probe::probe_all_via(sites, route);
    let count = |v: Verdict| sites.iter().filter(|s| s.verdict == v).count();
    HealthReport {
        at: crate::now(),
        route: match route {
            Route::Direct => "direct".into(),
            Route::Socks(p) => format!("socks5h://127.0.0.1:{p}"),
            Route::SocksAt(host, p) => format!("socks5h://{host}:{p}"),
            Route::Interface(i) => format!("interface:{i}"),
        },
        open: count(Verdict::Pass),
        blocked: count(Verdict::Blocked),
        unreachable: count(Verdict::Unreachable),
        sites,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_counts() {
        let r = HealthReport {
            at: 0,
            route: "socks5h://127.0.0.1:1080".into(),
            open: 1,
            blocked: 2,
            unreachable: 0,
            sites: vec![],
        };
        assert_eq!(r.summary(), "1/0 open, 2 SNI-blocked, 0 unreachable");
    }
}

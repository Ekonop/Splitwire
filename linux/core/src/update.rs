//! "Check for updates": asks GitHub which Splitwire release is the newest. One HEAD request
//! to github.com with no account and nothing about the machine in it. Splitwire never
//! downloads or runs anything: the panel says a new version is out and how to install it.

use serde::Serialize;

/// This build's version ("0.3.0").
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Once a day; after a try that didn't reach GitHub, not again for an hour.
pub const EVERY_S: u64 = 24 * 60 * 60;
pub const RETRY_S: u64 = 60 * 60;

/// How to install this Linux fork's build. Override at build time for a different fork.
pub const INSTALL_COMMAND: &str =
    "curl -fsSL https://raw.githubusercontent.com/vansh-git-hub/Splitwire/feat/linux-support/linux/install.sh | bash";

const LATEST_PAGE: &str = "https://github.com/arpanz/Splitwire/releases/latest";

/// A newer Splitwire on GitHub, for the panel.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct AppUpdate {
    /// "0.5.0"
    pub version: String,
    /// The release's page on GitHub.
    pub url: String,
    /// What to run to update (`INSTALL_COMMAND`).
    pub command: String,
}

impl AppUpdate {
    pub fn new(version: &str) -> AppUpdate {
        AppUpdate {
            version: version.to_string(),
            url: release_page(version),
            command: INSTALL_COMMAND.to_string(),
        }
    }
}

/// "v0.2.0", "0.2", "0.2.0-beta" to [0, 2, 0] etc. (suffix ignored); None if it isn't a version.
pub fn parse(version: &str) -> Option<Vec<u32>> {
    let t = version.trim();
    let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
    let core = t.split(['-', '+']).next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    if !(1..=4).contains(&parts.len()) {
        return None;
    }
    parts
        .iter()
        .map(|p| {
            if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) {
                p.parse().ok()
            } else {
                None
            }
        })
        .collect()
}

/// Whether `latest` is a higher version than `installed`; false if either isn't a version.
pub fn is_newer(latest: &str, installed: &str) -> bool {
    let (Some(a), Some(b)) = (parse(latest), parse(installed)) else {
        return false;
    };
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if x != y {
            return x > y;
        }
    }
    false
}

/// "https://github.com/arpanz/Splitwire/releases/tag/v0.2.0" to "v0.2.0"; None if it isn't a
/// version tag.
pub fn tag_from_location(location: &str) -> Option<String> {
    let (_, rest) = location.split_once("/releases/tag/")?;
    let tag = rest
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    (!tag.is_empty() && !tag.contains('/') && parse(tag).is_some()).then(|| tag.to_string())
}

/// Whether something done at `at` (Unix seconds) is less than `within` seconds ago. A time
/// in the future (the clock was wrong then) doesn't count, so a check isn't put off for it.
pub fn recent(now: u64, at: u64, within: u64) -> bool {
    at <= now && now - at < within
}

/// "0.4.0" to its release page (tags are "v0.4.0").
pub fn release_page(version: &str) -> String {
    format!("https://github.com/arpanz/Splitwire/releases/tag/v{version}")
}

/// curl's `-w "%{http_code} %{redirect_url}"` output to the version it points at ("0.4.0").
fn parse_answer(out: &str) -> Option<String> {
    let (code, location) = out.trim().split_once(' ')?;
    if !code.starts_with('3') {
        return None;
    }
    let tag = tag_from_location(location.trim())?;
    Some(tag.trim_start_matches(['v', 'V']).to_string())
}

/// The newest release's version, or None if GitHub couldn't be reached or answered oddly.
/// Blocks (up to about 15 s).
///
/// Reads where /releases/latest redirects (…/releases/tag/v0.4.0) rather than calling GitHub's
/// API: the API allows 60 requests an hour per address without an account, and a campus or
/// office network shares one address among everyone. Like the API, /releases/latest skips
/// drafts and pre-releases. Not through the bypass: github.com isn't blocked by name.
pub fn fetch_latest() -> Option<String> {
    let agent = format!("Splitwire/{VERSION}");
    let (code, out) = splitwire_shared::run(
        splitwire_shared::probe::curl(),
        &[
            "-s",
            "-I",
            "-o",
            "/dev/null",
            "-w",
            "%{http_code} %{redirect_url}",
            "--max-time",
            "15",
            "-A",
            &agent,
            LATEST_PAGE,
        ],
    );
    let latest = if code == 0 { parse_answer(&out) } else { None };
    if latest.is_none() {
        eprintln!(
            "update check: no answer (curl {code}: {})",
            out.trim().chars().take(200).collect::<String>()
        );
    }
    latest
}

/// The update the panel should show, if any. A version the user dismissed stays hidden until
/// a newer one appears or update checks are turned back on.
pub fn update_to_show(settings: &crate::config::Settings) -> Option<AppUpdate> {
    let v = settings.latest_version.as_deref()?;
    let show = settings.update_checks
        && settings.dismissed_version.as_deref() != Some(v)
        && is_newer(v, VERSION);
    show.then(|| AppUpdate::new(v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_versions() {
        assert_eq!(parse("v0.2.0"), Some(vec![0, 2, 0]));
        assert_eq!(parse("0.2"), Some(vec![0, 2]));
        assert_eq!(parse("V1.2.3-beta"), Some(vec![1, 2, 3]));
        assert_eq!(parse("1.2.3+build"), Some(vec![1, 2, 3]));
        assert_eq!(parse(""), None);
        assert_eq!(parse("v"), None);
        assert_eq!(parse("1..2"), None);
        assert_eq!(parse("1.2.3.4.5"), None);
        assert_eq!(parse("1.-2"), None);
        assert_eq!(parse("latest"), None);
    }

    #[test]
    fn compares_versions() {
        assert!(is_newer("0.4.0", "0.3.0"));
        assert!(is_newer("v0.3.1", "0.3"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(is_newer("0.10.0", "0.9.0"));
        assert!(!is_newer("0.3.0", "0.3.0"));
        assert!(!is_newer("0.3", "0.3.0"));
        assert!(!is_newer("0.2.9", "0.3.0"));
        assert!(!is_newer("junk", "0.3.0"));
        assert!(!is_newer("0.4.0", "junk"));
    }

    #[test]
    fn reads_the_redirect() {
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases/tag/v0.2.0"),
            Some("v0.2.0".into())
        );
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases/tag/v0.2.0/"),
            Some("v0.2.0".into())
        );
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases/tag/v0.2.0?x=1#y"),
            Some("v0.2.0".into())
        );
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases"),
            None
        );
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases/tag/"),
            None
        );
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases/tag/nightly"),
            None
        );
        assert_eq!(
            tag_from_location("https://github.com/arpanz/Splitwire/releases/tag/v1/x"),
            None
        );

        assert_eq!(
            parse_answer("302 https://github.com/arpanz/Splitwire/releases/tag/v0.4.0"),
            Some("0.4.0".into())
        );
        assert_eq!(parse_answer("302 https://github.com/login"), None);
        assert_eq!(parse_answer("200 "), None);
        assert_eq!(
            parse_answer("200 https://github.com/arpanz/Splitwire/releases/tag/v0.4.0"),
            None
        );
        assert_eq!(parse_answer(""), None);
    }

    /// Asks the real GitHub: `cargo test -p splitwire-linux-core live_latest -- --ignored`.
    #[test]
    #[ignore]
    fn live_latest() {
        let v = fetch_latest().expect("GitHub answered");
        assert!(parse(&v).is_some(), "{v}");
    }

    #[test]
    fn recent_ignores_future_times() {
        assert!(recent(1000, 990, 60));
        assert!(!recent(1000, 900, 60));
        assert!(!recent(1000, 0, 60));
        assert!(!recent(1000, 5000, 60), "a time ahead of the clock");
    }

    #[test]
    fn update_says_how() {
        let u = AppUpdate::new("0.4.0");
        assert_eq!(
            u.url,
            "https://github.com/arpanz/Splitwire/releases/tag/v0.4.0"
        );
        assert_eq!(u.command, INSTALL_COMMAND);
    }

    #[test]
    fn dismissed_version_stays_hidden() {
        let mut s = crate::config::Settings {
            latest_version: Some("9.0.0".into()),
            ..Default::default()
        };
        assert!(update_to_show(&s).is_some());
        s.dismissed_version = Some("9.0.0".into());
        assert!(update_to_show(&s).is_none());
        s.dismissed_version = None;
        s.update_checks = false;
        assert!(update_to_show(&s).is_none());
    }
}

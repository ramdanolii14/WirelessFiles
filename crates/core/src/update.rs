//! Update check against the official GitHub releases page.
//!
//! The app asks GitHub for the newest published release and compares its tag
//! with the running version. The check runs on its own thread from the UI, so
//! a slow or blocked network never stalls the interface.

use std::cmp::Ordering;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

/// Official release page shown when a newer version exists.
pub const RELEASES_URL: &str =
    "https://github.com/ramdanolii14/WirelessFiles/releases/latest";

const LATEST_API_URL: &str =
    "https://api.github.com/repos/ramdanolii14/WirelessFiles/releases/latest";

/// Newest release reported by GitHub.
#[derive(Debug, Clone)]
pub struct LatestRelease {
    /// Version tag as shown on GitHub, such as `v0.1.3`.
    pub tag: String,
    /// Numeric version without a leading `v`, used for comparison.
    pub version: String,
    /// Release page to open or copy.
    pub url: String,
}

#[derive(Debug, Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    html_url: String,
}

/// Fetch the newest published release from GitHub.
pub fn fetch_latest() -> Result<LatestRelease> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(8))
        .timeout(Duration::from_secs(12))
        .user_agent(concat!("WirelessFiles/", env!("CARGO_PKG_VERSION")))
        .build();
    let response = agent
        .get(LATEST_API_URL)
        .set("Accept", "application/vnd.github+json")
        .call()
        .context("could not reach GitHub")?;
    let status = response.status();
    if !(200..300).contains(&status) {
        bail!("GitHub returned HTTP {status}");
    }
    let body = response
        .into_string()
        .context("could not read the GitHub response")?;
    parse_release(&body)
}

fn parse_release(body: &str) -> Result<LatestRelease> {
    let release: ApiRelease =
        serde_json::from_str(body).context("GitHub returned an unexpected release payload")?;
    let tag = release.tag_name.trim().to_string();
    if tag.is_empty() {
        bail!("the latest GitHub release has no version tag");
    }
    let version = normalize_version(&tag);
    if parse_version(&version).is_none() {
        bail!("unrecognized version tag {tag} on GitHub");
    }
    let url = if release.html_url.trim().is_empty() {
        RELEASES_URL.to_string()
    } else {
        release.html_url.trim().to_string()
    };
    Ok(LatestRelease { tag, version, url })
}

fn normalize_version(tag: &str) -> String {
    let tag = tag.trim();
    tag.strip_prefix('v')
        .or_else(|| tag.strip_prefix('V'))
        .unwrap_or(tag)
        .to_string()
}

fn parse_version(input: &str) -> Option<Vec<u64>> {
    let normalized = normalize_version(input);
    let core = normalized.split('-').next().unwrap_or(&normalized);
    if core.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for part in core.split('.') {
        let digits: String = part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.is_empty() {
            return None;
        }
        parts.push(digits.parse().ok()?);
    }
    Some(parts)
}

fn compare_parts(left: &[u64], right: &[u64]) -> Ordering {
    let len = left.len().max(right.len());
    for index in 0..len {
        let a = left.get(index).copied().unwrap_or(0);
        let b = right.get(index).copied().unwrap_or(0);
        match a.cmp(&b) {
            Ordering::Equal => {}
            other => return other,
        }
    }
    Ordering::Equal
}

/// True when `latest` is a newer release than `current`.
///
/// Tags may include a leading `v`. Missing trailing numeric parts count as
/// zero, so `0.1` and `0.1.0` are the same version. Pre-release suffixes are
/// ignored for ordering because the GitHub latest endpoint returns stable
/// releases.
pub fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(latest), Some(current)) => compare_parts(&latest, &current) == Ordering::Greater,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_release_versions() {
        assert!(is_newer("v0.1.3", "0.1.2"));
        assert!(is_newer("0.2.0", "v0.1.9"));
        assert!(is_newer("v0.1.10", "0.1.2"));
        assert!(!is_newer("v0.1.2", "0.1.2"));
        assert!(!is_newer("0.1.2", "0.1.12"));
        assert!(!is_newer("v0.1.0", "0.1"));
        assert!(!is_newer("not-a-version", "0.1.2"));
    }

    #[test]
    fn parses_github_release_payload() {
        let body = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/ramdanolii14/WirelessFiles/releases/tag/v0.2.0"}"#;
        let release = parse_release(body).unwrap();
        assert_eq!(release.tag, "v0.2.0");
        assert_eq!(release.version, "0.2.0");
        assert!(release.url.ends_with("/v0.2.0"));
        assert!(is_newer(&release.version, "0.1.2"));
    }

    #[test]
    fn rejects_malformed_release_payload() {
        assert!(parse_release("not json").is_err());
        assert!(parse_release(r#"{"tag_name":"nightly"}"#).is_err());
    }
}

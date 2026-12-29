//! A quiet check for a newer release: one small request to GitHub's
//! "latest release" API, 15 s after startup and then once a day. Uses the
//! `curl.exe` that ships with Windows, so there is no HTTP library to carry.
//! Any failure (offline, rate-limited, no curl) just means "no news".
//! **No UI code here.**

use std::process::Command;

pub const REPO: &str = "oodles44/dropflash";

pub fn repo_url() -> String {
    format!("https://github.com/{REPO}")
}

pub fn release_url(tag: &str) -> String {
    format!("https://github.com/{REPO}/releases/tag/v{}", tag.trim_start_matches('v'))
}

pub fn releases_url() -> String {
    format!("https://github.com/{REPO}/releases")
}

/// The newest release's version ("0.2.0"), or `None` on any failure. Blocks
/// for up to 15 s: call it off the UI thread.
pub fn latest() -> Option<String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases/latest");
    let mut cmd = Command::new(curl_path());
    cmd.args(["-sfL", "-m", "15", "-A", "dropflash-update-check", "-H", "Accept: application/vnd.github+json"])
        .arg(url);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    parse_tag(&String::from_utf8_lossy(&out.stdout))
}

/// Windows' own curl, by full path so a stray `curl.exe` elsewhere on PATH
/// (or in the current folder) is never the one run.
fn curl_path() -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        std::path::PathBuf::from(root).join("System32").join("curl.exe")
    }
    #[cfg(not(windows))]
    {
        "curl".into()
    }
}

/// `"tag_name": "v1.2.3"` from the API's JSON, as "1.2.3".
pub fn parse_tag(json: &str) -> Option<String> {
    let at = json.find("\"tag_name\"")?;
    let rest = json[at + "\"tag_name\"".len()..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let tag = &rest[..rest.find('"')?];
    let tag = tag.trim_start_matches('v');
    version(tag).map(|_| tag.to_string())
}

/// "1.2.3" or "1.2.3-dev" as numbers plus "has a pre-release suffix".
fn version(v: &str) -> Option<([u32; 3], bool)> {
    let v = v.trim().trim_start_matches('v');
    let (core, pre) = match v.split_once(['-', '+']) {
        Some((c, _)) => (c, true),
        None => (v, false),
    };
    let mut n = [0u32; 3];
    let mut parts = core.split('.');
    for slot in &mut n {
        *slot = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some((n, pre))
}

/// Is release `tag` newer than the running `current` version? A release is
/// newer than its own pre-release ("0.2.0" beats "0.2.0-dev").
pub fn is_newer(tag: &str, current: &str) -> bool {
    match (version(tag), version(current)) {
        (Some((t, _)), Some((c, c_pre))) => t > c || (t == c && c_pre),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_from_api_json() {
        let json = r#"{"url":"x","tag_name": "v0.2.0","name":"dropflash 0.2.0","draft":false}"#;
        assert_eq!(parse_tag(json).as_deref(), Some("0.2.0"));
        assert_eq!(parse_tag(r#"{"tag_name":"0.10.3"}"#).as_deref(), Some("0.10.3"));
        assert_eq!(parse_tag(r#"{"message":"Not Found"}"#), None);
        assert_eq!(parse_tag(r#"{"tag_name":"nightly"}"#), None);
    }

    #[test]
    fn newer_versions() {
        assert!(is_newer("0.2.0", "0.1.1"));
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("0.2.0", "0.2.0-dev"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.1.0", "0.2.0-dev"));
        assert!(!is_newer("garbage", "0.1.0"));
    }
}

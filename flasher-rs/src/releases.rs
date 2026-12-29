//! Firmware published as GitHub releases of the LensFace repository: any release tagged
//! `v<version>` with the whole-flash image `lensface-full.bin` attached.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::PathBuf;
use std::time::Duration;

pub const REPOSITORY: &str = "syousif94/LensFace";
const FILE: &str = "lensface-full.bin";
const AGENT: &str = concat!("lensflash/", env!("CARGO_PKG_VERSION"));
const MAX_IMAGE: u64 = 16 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
    pub size: usize,
    /// The day it was published, as GitHub writes it (2026-12-28).
    pub published: Option<String>,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    size: usize,
}

/// `[0, 2, 0]` from "v0.2.0"; `None` for any other tag, such as the Mac flasher's releases.
fn version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.strip_prefix('v')?.split('.').map(|p| p.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

/// The firmware releases in GitHub's release list, newest version first. Drafts, pre-releases and
/// files from anywhere but the repository's own releases are left out.
pub fn parse(json: &[u8]) -> Vec<Release> {
    let prefix = format!("https://github.com/{REPOSITORY}/releases/download/");
    let list: Vec<RawRelease> = serde_json::from_slice(json).unwrap_or_default();
    let mut found: Vec<([u32; 3], Release)> = Vec::new();
    for entry in list.into_iter().filter(|e| !e.draft && !e.prerelease) {
        let Some(v) = version(&entry.tag_name) else { continue };
        if found.iter().any(|(seen, _)| *seen == v) {
            continue;
        }
        let asset = entry.assets.into_iter().find(|a| a.name == FILE && a.size > 0 && a.browser_download_url.starts_with(&prefix));
        if let Some(asset) = asset {
            let published = entry.published_at.and_then(|d| d.get(..10).map(str::to_string));
            found.push((v, Release { version: entry.tag_name[1..].to_string(), url: asset.browser_download_url, size: asset.size, published }));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, r)| r).collect()
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).user_agent(AGENT).build().into()
}

/// Ask GitHub for the firmware releases. Blocks.
pub fn fetch() -> Result<Vec<Release>> {
    let url = format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=30");
    let mut response = match agent().get(&url).header("Accept", "application/vnd.github+json").call() {
        Ok(r) => r,
        Err(ureq::Error::StatusCode(code)) => bail!("GitHub answered with error {code}. Try again later, or choose a file."),
        Err(e) => bail!("Could not reach GitHub: {e}"),
    };
    let body = response.body_mut().read_to_vec().context("Could not read GitHub's answer")?;
    Ok(parse(&body))
}

/// Where a downloaded release is kept, so it is fetched once.
fn cached(release: &Release) -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("lensflash").join(format!("lensface-full-{}.bin", release.version)))
}

pub fn is_downloaded(release: &Release) -> bool {
    cached(release).and_then(|p| std::fs::metadata(p).ok()).is_some_and(|m| m.len() == release.size as u64)
}

/// The release's image, downloaded once and kept. Blocks.
pub fn image(release: &Release) -> Result<Vec<u8>> {
    let file = cached(release);
    if is_downloaded(release) {
        if let Some(bytes) = file.as_ref().and_then(|f| std::fs::read(f).ok()) {
            return Ok(bytes);
        }
    }
    let mut response = agent().get(&release.url).call().map_err(|e| anyhow::anyhow!("Could not download {}: {e}", release.version))?;
    let bytes = response.body_mut().with_config().limit(MAX_IMAGE).read_to_vec().context("The download was cut off")?;
    if bytes.len() != release.size {
        bail!("The download is {} bytes, but the release says {}.", bytes.len(), release.size);
    }
    // keeping a copy is a convenience; flashing goes on without it
    if let Some(file) = file {
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(file, &bytes);
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_firmware_releases_newest_first() {
        let base = "https://github.com/syousif94/LensFace/releases/download";
        let listing = format!(
            r#"[{{"tag_name":"v0.2.0","draft":false,"prerelease":false,"published_at":"2026-12-28T22:00:00Z","assets":[
                {{"name":"lensface-fw.bin","size":2188896,"browser_download_url":"{base}/v0.2.0/lensface-fw.bin"}},
                {{"name":"lensface-full.bin","size":2319968,"browser_download_url":"{base}/v0.2.0/lensface-full.bin"}}]}},
             {{"tag_name":"v0.10.0","draft":false,"prerelease":false,"assets":[
                {{"name":"lensface-full.bin","size":5,"browser_download_url":"{base}/v0.10.0/lensface-full.bin"}}]}},
             {{"tag_name":"v0.9.0","draft":true,"prerelease":false,"assets":[
                {{"name":"lensface-full.bin","size":5,"browser_download_url":"{base}/v0.9.0/lensface-full.bin"}}]}},
             {{"tag_name":"v0.8.0","draft":false,"prerelease":false,"assets":[
                {{"name":"lensface-full.bin","size":5,"browser_download_url":"https://example.com/lensface-full.bin"}}]}},
             {{"tag_name":"v0.1.0","draft":false,"prerelease":false,"assets":[
                {{"name":"lensface-fw.bin","size":5,"browser_download_url":"{base}/v0.1.0/lensface-fw.bin"}}]}},
             {{"tag_name":"flasher-v1.0-202612290000","draft":false,"prerelease":false,"assets":[
                {{"name":"lensface-full.bin","size":5,"browser_download_url":"{base}/flasher-v1.0-202612290000/lensface-full.bin"}}]}}]"#
        );
        let releases = parse(listing.as_bytes());
        assert_eq!(releases.iter().map(|r| r.version.as_str()).collect::<Vec<_>>(), ["0.10.0", "0.2.0"]);
        assert_eq!(releases[1].size, 2_319_968);
        assert_eq!(releases[1].published.as_deref(), Some("2026-12-28"));
        assert!(parse(br#"{"message":"rate limited"}"#).is_empty());
    }
}

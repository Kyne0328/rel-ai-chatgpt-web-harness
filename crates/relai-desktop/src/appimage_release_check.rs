//! Read only official GitHub release metadata from the mounted native app.
//! A listing does not verify its native role or grant download/install rights.
use semver::Version;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{io::Read, sync::Mutex, time::Duration};
use ureq::http::header::CONTENT_TYPE;

const API: &str = "https://api.github.com/repos/Kyne0328/rel-ai-chatgpt-web-harness/releases";
const WEB: &str = "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases";
const LATEST: &str =
    "https://api.github.com/repos/Kyne0328/rel-ai-chatgpt-web-harness/releases/latest";
const MAX_METADATA: u64 = 512 * 1024;
const MAX_ARCHIVE: u64 = 1024 * 1024 * 1024;
const MAX_ROLE_RECEIPT: u64 = 16 * 1024;
const ROLE_LABEL: &str = "Rel.AI native Linux x64 AppImage release input";
static CHECKING: Mutex<()> = Mutex::new(());

#[derive(Deserialize)]
struct Release {
    id: u64,
    url: String,
    html_url: String,
    assets_url: String,
    draft: bool,
    prerelease: bool,
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    id: u64,
    url: String,
    name: String,
    browser_download_url: String,
    size: u64,
    digest: Option<String>,
    state: String,
    label: Option<String>,
}

fn stable(tag: &str) -> Option<Version> {
    let version = Version::parse(tag).ok()?;
    (version.pre.is_empty()
        && version.build.is_empty()
        && [version.major, version.minor, version.patch]
            .into_iter()
            .all(|part| part <= 9_007_199_254_740_991))
    .then_some(version)
}

fn asset_listed(asset: &Asset, tag: &str, max: u64) -> bool {
    asset.id > 0
        && asset.url == format!("{API}/assets/{}", asset.id)
        && asset.browser_download_url == format!("{WEB}/download/{tag}/{}", asset.name)
        && asset.state == "uploaded"
        && (1..=max).contains(&asset.size)
        && asset
            .digest
            .as_deref()
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .is_some_and(|hash| {
                hash.len() == 64
                    && hash
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            })
}

fn result(bytes: &[u8], installed: &str) -> Option<Value> {
    let release: Release = serde_json::from_slice(bytes).ok()?;
    let tag = release.tag_name.as_str();
    let latest = stable(tag.strip_prefix('v').unwrap_or(tag))?;
    let current = stable(installed)?;
    if release.id == 0
        || release.draft
        || release.prerelease
        || release.url != format!("{API}/{}", release.id)
        || release.assets_url != format!("{API}/{}/assets", release.id)
        || release.html_url != format!("{WEB}/tag/{tag}")
        || release.assets.len() > 100
    {
        return None;
    }
    let archive_name = format!("Rel.AI-MCP-{latest}-linux-x64.AppImage");
    // This is the role companion name reserved for the official release
    // producer, not the separate unsigned rust-port candidate filename.
    let role_name = format!("{archive_name}.native-release-input.json");
    let pick = |name: &str| {
        let mut matches = release.assets.iter().filter(|asset| asset.name == name);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    };
    let listed = pick(&archive_name)
        .zip(pick(&role_name))
        .is_some_and(|(archive, role)| {
            archive.id != role.id
                && role.label.as_deref() == Some(ROLE_LABEL)
                && asset_listed(archive, tag, MAX_ARCHIVE)
                && asset_listed(role, tag, MAX_ROLE_RECEIPT)
        });
    Some(if !listed {
        json!({"state":"channelUnavailable"})
    } else if latest <= current {
        // Do not claim that siblings/receipts have been fetched or verified.
        json!({"state":"noNewerListing"})
    } else {
        json!({"state":"listedUnverified","version":latest.to_string()})
    })
}

fn request_metadata() -> Option<Vec<u8>> {
    // One public request, no profile credentials or proxy from the process,
    // no redirects and no release asset links followed.
    let client: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(10)))
        .max_response_header_size(32 * 1024)
        .user_agent("Rel.AI-MCP-Updater")
        .build()
        .into();
    let response = client
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .header("Cache-Control", "no-cache")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
        .ok()?;
    let mut types = response.headers().get_all(CONTENT_TYPE).iter();
    let content_type = types.next()?.to_str().ok()?;
    if response.status().as_u16() != 200
        || types.next().is_some()
        || content_type.split(';').next()? != "application/json"
    {
        return None;
    }
    let mut buffer = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_METADATA + 1)
        .read_to_end(&mut buffer)
        .ok()?;
    ((buffer.len() as u64) <= MAX_METADATA).then_some(buffer)
}

pub(super) fn check() -> Value {
    let Ok(_slot) = CHECKING.try_lock() else {
        return json!({"state":"unavailable"});
    };
    request_metadata()
        .and_then(|bytes| result(&bytes, env!("CARGO_PKG_VERSION")))
        .unwrap_or_else(|| json!({"state":"unavailable"}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Value {
        let tag = "v1.4.0";
        let archive = "Rel.AI-MCP-1.4.0-linux-x64.AppImage";
        let role = format!("{archive}.native-release-input.json");
        let asset = |id: u64, name: &str, label: Option<&str>| {
            json!({"id":id,"url":format!("{API}/assets/{id}"),"name":name,"label":label,
                "browser_download_url":format!("{WEB}/download/{tag}/{name}"),
                "size":3210,"digest":format!("sha256:{}", "a".repeat(64)),"state":"uploaded"})
        };
        json!({"id":40,"url":format!("{API}/40"),"html_url":format!("{WEB}/tag/{tag}"),
            "assets_url":format!("{API}/40/assets"),"draft":false,"prerelease":false,
            "tag_name":tag,"assets":[asset(31,archive,None),asset(32,&role,Some(ROLE_LABEL))]})
    }

    fn check_fixture(doc: &Value, installed: &str) -> Option<Value> {
        result(&serde_json::to_vec(doc).unwrap(), installed)
    }

    #[test]
    fn a_listing_is_not_a_verified_update() {
        let mut doc = fixture();
        assert_eq!(
            check_fixture(&doc, "1.3.0").unwrap(),
            json!({"state":"listedUnverified","version":"1.4.0"})
        );
        assert_eq!(
            check_fixture(&doc, "1.4.0").unwrap(),
            json!({"state":"noNewerListing"})
        );
        assert_eq!(
            check_fixture(&doc, "1.4.1").unwrap(),
            json!({"state":"noNewerListing"})
        );
        // Same-version and newer stock AppImages have the canonical basename
        // but cannot select a native check result with no release-role listing.
        doc["assets"].as_array_mut().unwrap().pop();
        for version in ["1.3.0", "1.4.0"] {
            assert_eq!(
                check_fixture(&doc, version).unwrap(),
                json!({"state":"channelUnavailable"})
            );
        }
    }

    #[test]
    fn rejects_wrong_release_role_or_descriptor() {
        for (key, value) in [
            ("draft", json!(true)),
            ("prerelease", json!(true)),
            ("tag_name", json!("v01.4.0")),
            ("tag_name", json!("v1.4.0-beta.1")),
            ("html_url", json!("https://example.invalid/release")),
            (
                "assets_url",
                json!("https://api.github.com/repos/Another/Repo/releases/40/assets"),
            ),
        ] {
            let mut doc = fixture();
            doc[key] = value;
            assert!(check_fixture(&doc, "1.3.0").is_none());
        }
        for (key, value) in [
            (
                "name",
                json!("native-appimage-release-input.candidate.json"),
            ),
            ("label", json!("unsigned candidate")),
            ("size", json!(MAX_ROLE_RECEIPT + 1)),
            ("state", json!("open")),
            ("digest", json!(null)),
            ("digest", json!(format!("sha256:{}", "G".repeat(64)))),
            (
                "browser_download_url",
                json!("https://example.invalid/receipt"),
            ),
            (
                "browser_download_url",
                json!(
                    "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/1.3.0/Rel.AI-MCP-1.4.0-linux-x64.AppImage.native-release-input.json"
                ),
            ),
            (
                "url",
                json!("https://api.github.com/repos/Other/Repo/releases/assets/32"),
            ),
        ] {
            let mut doc = fixture();
            doc["assets"][1][key] = value;
            assert_eq!(
                check_fixture(&doc, "1.3.0").unwrap(),
                json!({"state":"channelUnavailable"})
            );
        }
        let mut ambiguous = fixture();
        let repeated = ambiguous["assets"][1].clone();
        ambiguous["assets"].as_array_mut().unwrap().push(repeated);
        assert_eq!(
            check_fixture(&ambiguous, "1.3.0").unwrap(),
            json!({"state":"channelUnavailable"})
        );
        assert!(check_fixture(&fixture(), "development").is_none());
    }
}

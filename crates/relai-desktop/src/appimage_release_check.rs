//! Read only official GitHub release metadata from the eligible native app.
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
#[cfg(any(target_os = "linux", test))]
const ROLE_LABEL: &str = "Rel.AI native Linux x64 AppImage release input";
#[cfg(any(windows, test))]
const NSIS_LABEL: &str = "relai-windows-native-nsis-v1";

#[derive(Clone, Copy)]
pub(super) enum Role {
    #[cfg(any(target_os = "linux", test))]
    AppImage,
    #[cfg(any(windows, test))]
    WindowsNsis,
}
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

// Only fixed categories may leave this module. Neither the HTTP library's
// error text nor any part of a release response belongs in diagnostics.
type Lookup<T> = Result<T, &'static str>;

fn result(bytes: &[u8], installed: &str, role: Role) -> Lookup<Value> {
    let release: Release = serde_json::from_slice(bytes).map_err(|_| "metadata-json")?;
    let tag = release.tag_name.as_str();
    let latest = stable(tag.strip_prefix('v').unwrap_or(tag)).ok_or("metadata-contract")?;
    let current = stable(installed).ok_or("metadata-contract")?;
    if release.id == 0
        || release.draft
        || release.prerelease
        || release.url != format!("{API}/{}", release.id)
        || release.assets_url != format!("{API}/{}/assets", release.id)
        || release.html_url != format!("{WEB}/tag/{tag}")
        || release.assets.len() > 100
    {
        return Err("metadata-contract");
    }
    let pick = |name: &str| {
        let mut matches = release.assets.iter().filter(|asset| asset.name == name);
        let first = matches.next()?;
        matches.next().is_none().then_some(first)
    };
    let listed = match role {
        #[cfg(any(target_os = "linux", test))]
        Role::AppImage => {
            let archive = format!("Rel.AI-MCP-{latest}-linux-x64.AppImage");
            let receipt = format!("{archive}.native-release-input.json");
            pick(&archive)
                .zip(pick(&receipt))
                .is_some_and(|(archive, receipt)| {
                    archive.id != receipt.id
                        && receipt.label.as_deref() == Some(ROLE_LABEL)
                        && asset_listed(archive, tag, MAX_ARCHIVE)
                        && asset_listed(receipt, tag, MAX_ROLE_RECEIPT)
                })
        }
        #[cfg(any(windows, test))]
        Role::WindowsNsis => {
            let installer = format!("Rel.AI-MCP-Setup-{latest}.exe");
            let sidecar = format!("{installer}.blockmap");
            pick(&installer)
                .zip(pick("latest.yml"))
                .zip(pick(&sidecar))
                .is_some_and(|((installer, feed), map)| {
                    installer.id != feed.id
                        && installer.id != map.id
                        && feed.id != map.id
                        && installer.label.as_deref() == Some(NSIS_LABEL)
                        && asset_listed(installer, tag, MAX_ARCHIVE)
                        && asset_listed(feed, tag, MAX_ROLE_RECEIPT)
                        && asset_listed(map, tag, 4 * 1024 * 1024)
                })
        }
    };
    Ok(if !listed {
        json!({"state":"channelUnavailable"})
    } else if latest <= current {
        // Do not claim that siblings/receipts have been fetched or verified.
        json!({"state":"noNewerListing"})
    } else {
        json!({"state":"listedUnverified","version":latest.to_string()})
    })
}

fn request_failure(error: ureq::Error) -> &'static str {
    match error {
        ureq::Error::StatusCode(403) => "http-403",
        ureq::Error::StatusCode(429) => "http-429",
        ureq::Error::StatusCode(400..=499) => "http-4xx",
        ureq::Error::StatusCode(500..=599) => "http-5xx",
        ureq::Error::Timeout(_) => "timeout",
        ureq::Error::HostNotFound => "dns",
        ureq::Error::Io(error) => match error.kind() {
            std::io::ErrorKind::TimedOut => "timeout",
            std::io::ErrorKind::InvalidData => "transport-data",
            _ => "transport-io",
        },
        ureq::Error::Tls(_) | ureq::Error::Rustls(_) => "tls",
        _ => "transport",
    }
}

fn request_metadata() -> Lookup<Vec<u8>> {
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
        .map_err(request_failure)?;
    read_metadata(response)
}

fn read_metadata(response: ureq::http::Response<ureq::Body>) -> Lookup<Vec<u8>> {
    if response.status().as_u16() != 200 {
        return Err("http-status");
    }
    let mut types = response.headers().get_all(CONTENT_TYPE).iter();
    let content_type = types.next().and_then(|header| header.to_str().ok());
    if types.next().is_some()
        || content_type.and_then(|value| value.split(';').next()) != Some("application/json")
    {
        return Err("content-type");
    }
    let mut buffer = Vec::new();
    response
        .into_body()
        .into_reader()
        .take(MAX_METADATA + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| "body-read")?;
    ((buffer.len() as u64) <= MAX_METADATA)
        .then_some(buffer)
        .ok_or("body-limit")
}

fn lookup(role: Role) -> Lookup<Value> {
    let _slot = CHECKING.try_lock().map_err(|_| "busy")?;
    result(&request_metadata()?, env!("CARGO_PKG_VERSION"), role)
}

pub(super) fn check(role: Role) -> Value {
    let outcome = lookup(role);
    #[cfg(target_os = "linux")]
    if matches!(role, Role::AppImage) {
        use std::io::Write;
        // A checked listing is not proof of renderer delivery or update authority.
        let code = outcome.as_ref().err().copied().unwrap_or("checked");
        let _ = writeln!(std::io::stderr().lock(), "RELAI_APPIMAGE_LISTING={code}");
    }
    outcome.unwrap_or_else(|_| json!({"state":"unavailable"}))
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
        result(&serde_json::to_vec(doc).unwrap(), installed, Role::AppImage).ok()
    }

    #[test]
    fn lookup_categories_are_fixed_and_fail_closed() {
        use ureq::{Body, Error, http::Response};
        for (error, code) in [
            (Error::StatusCode(403), "http-403"),
            (Error::StatusCode(429), "http-429"),
            (Error::StatusCode(404), "http-4xx"),
            (Error::StatusCode(503), "http-5xx"),
            (Error::Timeout(ureq::Timeout::Global), "timeout"),
            (Error::HostNotFound, "dns"),
            (Error::Tls("private detail"), "tls"),
            (
                Error::Io(std::io::Error::other("private detail")),
                "transport-io",
            ),
            (Error::BadUri("private detail".into()), "transport"),
        ] {
            assert_eq!(request_failure(error), code);
        }
        let read = |status: u16, ty: &str, bytes: Vec<u8>| {
            read_metadata(
                Response::builder()
                    .status(status)
                    .header(CONTENT_TYPE, ty)
                    .body(Body::builder().data(bytes))
                    .unwrap(),
            )
        };
        let ty = "application/json; charset=utf-8";
        assert_eq!(read(302, ty, vec![]), Err("http-status"));
        assert_eq!(read(200, "text/html", vec![]), Err("content-type"));
        assert_eq!(
            read(200, ty, vec![0; MAX_METADATA as usize + 1]),
            Err("body-limit")
        );
        assert_eq!(
            read(200, ty, vec![0; MAX_METADATA as usize]).unwrap().len() as u64,
            MAX_METADATA
        );
        assert_eq!(
            result(b"private detail", "1.3.0", Role::AppImage),
            Err("metadata-json")
        );
        let mut doc = fixture();
        doc["draft"] = json!(true);
        assert_eq!(
            result(&serde_json::to_vec(&doc).unwrap(), "1.3.0", Role::AppImage),
            Err("metadata-contract")
        );
        let _slot = CHECKING.lock().unwrap();
        assert_eq!(check(Role::AppImage), json!({"state":"unavailable"}));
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
    fn nsis_requires_an_explicit_native_label_and_distinct_canonical_feed_assets() {
        let mut doc = fixture();
        let tag = doc["tag_name"].as_str().unwrap().to_owned();
        let asset = |id: u64, name: &str, label: Option<&str>| {
            json!({"id":id,"url":format!("{API}/assets/{id}"),"name":name,"label":label,
                "browser_download_url":format!("{WEB}/download/{tag}/{name}"),
                "size":3210,"digest":format!("sha256:{}", "a".repeat(64)),"state":"uploaded"})
        };
        let installer = "Rel.AI-MCP-Setup-1.4.0.exe";
        doc["assets"] = json!([
            asset(51, installer, Some(NSIS_LABEL)),
            asset(52, "latest.yml", None),
            asset(53, &format!("{installer}.blockmap"), None),
            asset(54, "Rel.AI-MCP-Portable-1.4.0.exe", None)
        ]);
        let check = |doc: &Value, current| {
            result(
                &serde_json::to_vec(doc).unwrap(),
                current,
                Role::WindowsNsis,
            )
            .ok()
        };
        assert_eq!(
            check(&doc, "1.3.0"),
            Some(json!({"state":"listedUnverified","version":"1.4.0"}))
        );
        assert_eq!(
            check(&doc, "1.4.0"),
            Some(json!({"state":"noNewerListing"}))
        );
        for value in [json!(null), json!(""), json!("Rel.AI installer")] {
            let mut changed = doc.clone();
            changed["assets"][0]["label"] = value;
            assert_eq!(
                check(&changed, "1.3.0"),
                Some(json!({"state":"channelUnavailable"}))
            );
        }
        for (idx, key, value) in [
            (0, "name", json!("Rel.AI-MCP-Portable-1.4.0.exe")),
            (0, "digest", json!(null)),
            (1, "size", json!(MAX_ROLE_RECEIPT + 1)),
            (2, "url", json!(format!("{API}/assets/52"))),
            (
                2,
                "browser_download_url",
                json!("https://example.invalid/latest.yml"),
            ),
        ] {
            let mut changed = doc.clone();
            changed["assets"][idx][key] = value;
            assert_eq!(
                check(&changed, "1.3.0"),
                Some(json!({"state":"channelUnavailable"}))
            );
        }
        let mut duplicate = doc.clone();
        duplicate["assets"]
            .as_array_mut()
            .unwrap()
            .push(doc["assets"][0].clone());
        assert_eq!(
            check(&duplicate, "1.3.0"),
            Some(json!({"state":"channelUnavailable"}))
        );
        // A fully matching role under a nonstable release never becomes an offer.
        doc["prerelease"] = json!(true);
        assert!(check(&doc, "1.3.0").is_none());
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

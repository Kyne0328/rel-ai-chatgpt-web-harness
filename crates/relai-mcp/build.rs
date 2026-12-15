//! Bind the public server identity to the repository release at build time.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use std::{env, fs, io::Read, path::PathBuf};

const MANIFEST: &str = "../../release-manifest.json";
const MANIFEST_LIMIT: u64 = 64 * 1024;
const MAX_RELEASE_NUMBER: u64 = 9_007_199_254_740_991;

#[derive(Deserialize)]
struct ReleaseManifest {
    #[serde(rename = "applicationVersion")]
    application_version: String,
}

fn identifiers(value: &str, allow_numeric_zeroes: bool) -> bool {
    value.split('.').all(|part| {
        !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && (allow_numeric_zeroes
                || part.len() == 1
                || !part.starts_with('0')
                || !part.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn canonical_version(version: &str) -> bool {
    if version.is_empty() || version.len() > 256 {
        return false;
    }
    let (core_and_pre, build) = version
        .split_once('+')
        .map_or((version, None), |(core, build)| (core, Some(build)));
    let (core, pre) = core_and_pre
        .split_once('-')
        .map_or((core_and_pre, None), |(core, pre)| (core, Some(pre)));
    let mut parts = core.split('.');
    for _ in 0..3 {
        let Some(part) = parts.next() else {
            return false;
        };
        if part.is_empty()
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
            || !matches!(part.parse::<u64>(), Ok(number) if number <= MAX_RELEASE_NUMBER)
        {
            return false;
        }
    }
    parts.next().is_none()
        && pre.is_none_or(|value| identifiers(value, false))
        && build.is_none_or(|value| identifiers(value, true))
}

fn main() {
    println!("cargo:rerun-if-changed={MANIFEST}");
    let root = env::var_os("CARGO_MANIFEST_DIR").expect("Cargo crate location is required");
    let manifest = PathBuf::from(root).join(MANIFEST);
    let info = fs::symlink_metadata(&manifest).expect("missing canonical release-manifest.json");
    assert!(
        info.is_file() && info.len() > 0 && info.len() <= MANIFEST_LIMIT,
        "canonical release-manifest.json must be a small regular, non-symlink file"
    );
    let mut bytes = Vec::new();
    fs::File::open(&manifest)
        .expect("could not open canonical release-manifest.json")
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)
        .expect("could not read canonical release-manifest.json");
    assert_eq!(
        bytes.len() as u64,
        info.len(),
        "canonical release-manifest.json changed during capture"
    );
    let release: ReleaseManifest =
        serde_json::from_slice(&bytes).expect("invalid canonical release-manifest.json");
    assert!(
        canonical_version(&release.application_version),
        "canonical release-manifest.json has an invalid applicationVersion"
    );
    println!(
        "cargo:rustc-env=RELAI_MANIFEST_APPLICATION_VERSION={}",
        release.application_version
    );
    // Bind the Windows lifecycle check to this same validated capture.
    // Standard base64 keeps the exact bytes on one Cargo directive line.
    println!(
        "cargo:rustc-env=RELAI_MANIFEST_BYTES_BASE64={}",
        STANDARD.encode(&bytes)
    );
}

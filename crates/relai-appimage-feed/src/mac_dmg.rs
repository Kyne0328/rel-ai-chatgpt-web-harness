//! Sealed native macOS DMG CycloneDX inventory and publication checks.
//! The platform driver alone mounts, decodes Info.plist, and invokes the
//! system seal / Mach-O tools. Never inventory source trees or npm guesses.
mod service;
mod stage;

use super::{Result, identity, open_input};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs,
    io::{self, Read, Write},
    os::unix::fs::PermissionsExt,
    path::{Component, Path},
};

const DESKTOP: &str = "Contents/MacOS/relai-desktop";
const MCP: &str = "Contents/Helpers/relai-mcp";
const PLIST: &str = "Contents/Info.plist";
const ICON: &str = "Contents/Resources/RelAI.icns";
const SIGNATURE: &str = "Contents/_CodeSignature/CodeResources";
const SERVICE: &str = "Contents/Resources/relai-service/";
const RECEIPT: &str = "Contents/Resources/relai-service/relai-service-runtime.json";
const REQUIRED: &[&str] = &[
    DESKTOP,
    MCP,
    PLIST,
    ICON,
    "Contents/Resources/LICENSE",
    "Contents/Resources/NOTICE",
    "Contents/Resources/THIRD_PARTY_NOTICES.md",
    RECEIPT,
];
const MAX_RECEIPT: u64 = 32 * 1024 * 1024;

// Playwright Core 1.64.1 reads this bundled dock PNG for Browser.setDockTile.
// Pin this one data file, not a directory or extension; it must still match
// the service receipt and is included in the ordinary file inventory.
const PLAYWRIGHT_ICON: &str = concat!(
    "Contents/Resources/relai-service/node_modules/playwright-core/",
    "lib/server/chromium/appIcon.png"
);
const ICON_BYTES: u64 = 16_565;
const ICON_SHA256: &str = "6ba994f05c5cf18e22d9b6bef9898fbdec6ad4d4d77f5187d0609cb42d72d01e";

fn check_runtime_path(name: &str) -> Result<()> {
    // Keep the old casefold behavior for the three forbidden strings.
    let folded = name.to_lowercase().replace('ſ', "s");
    if name != PLAYWRIGHT_ICON
        && ["electron", "chromium", "app.asar"]
            .iter()
            .any(|s| folded.contains(*s))
    {
        return Err("Electron/Chromium path in native DMG.".into());
    }
    Ok(())
}

struct Measured {
    digest: String,
    size: u64,
    executable: bool,
}

// Read the descriptor, then recheck both its identity and the name by which
// the sealed bundle / downloaded release supplied it.
fn measure(path: &Path, mut capture: Option<&mut Vec<u8>>) -> Result<Measured> {
    let mut file = open_input(path)?;
    let before = identity(&file)?;
    let meta = file.metadata()?;
    if !meta.is_file() || (capture.is_some() && meta.len() > MAX_RECEIPT) {
        return Err("Expected a regular file or bounded native receipt.".into());
    }
    let mut hash = Sha256::new();
    let mut size = 0;
    let mut buf = [0; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > meta.len() {
            return Err("File grew while measuring native inventory.".into());
        }
        hash.update(&buf[..n]);
        if let Some(bytes) = capture.as_mut() {
            bytes.extend_from_slice(&buf[..n]);
        }
    }
    if size != meta.len() || before != identity(&file)? || before != identity(&open_input(path)?)? {
        return Err("Native inventory input changed during measurement.".into());
    }
    Ok(Measured {
        digest: format!("{:x}", hash.finalize()),
        size,
        executable: meta.permissions().mode() & 0o111 != 0,
    })
}

fn safe_service_path(value: &Value) -> Result<String> {
    let raw = value.as_str().ok_or("Missing service entry path.")?;
    let path = Path::new(raw);
    if raw.contains(['\\', '\0'])
        || path
            .components()
            .any(|part| !matches!(part, Component::Normal(_) | Component::CurDir))
    {
        return Err("Unsafe service entry path.".into());
    }
    let parts: Vec<_> = path
        .components()
        .filter_map(|c| match c {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect();
    if parts.is_empty() {
        return Err("Empty service entry path.".into());
    }
    Ok(format!("{SERVICE}{}", parts.join("/")))
}

fn inventory(app: &Path) -> Result<(BTreeMap<String, Measured>, Value)> {
    if app.file_name().and_then(|n| n.to_str()) != Some("Rel.AI MCP.app")
        || !app.symlink_metadata()?.is_dir()
    {
        return Err("Expected mounted ordinary native app.".into());
    }
    let mut files = BTreeMap::new();
    let mut directories = vec![app.to_path_buf()];
    let mut receipt = Vec::new();
    while let Some(dir) = directories.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                directories.push(path);
                continue;
            }
            if !kind.is_file() {
                return Err("Symlink or special file in sealed app.".into());
            }
            let relative = path
                .strip_prefix(app)?
                .to_str()
                .ok_or("Invalid shipped path.")?;
            check_runtime_path(relative)?;
            let record = measure(&path, (relative == RECEIPT).then_some(&mut receipt))?;
            if relative == PLAYWRIGHT_ICON
                && (record.executable || record.size != ICON_BYTES || record.digest != ICON_SHA256)
            {
                return Err("Invalid Playwright Chromium dock icon.".into());
            }
            if files.insert(relative.to_owned(), record).is_some() {
                return Err("Repeated native inventory path.".into());
            }
        }
    }
    if REQUIRED.iter().any(|name| !files.contains_key(*name))
        || !files[DESKTOP].executable
        || !files[MCP].executable
    {
        return Err("Missing native file or executable.".into());
    }
    let mut magic = [0; 4];
    open_input(&app.join(ICON))?.read_exact(&mut magic)?;
    if &magic != b"icns" {
        return Err("Invalid native DMG icon.".into());
    }
    Ok((files, serde_json::from_slice(&receipt)?))
}

fn valid_digest(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn hash_record(digest: &str) -> Value {
    json!({"alg": "SHA-256", "content": digest})
}

fn prop(name: &str, value: impl ToString) -> Value {
    json!({"name":format!("rel.ai.{name}"), "value":value.to_string()})
}

fn components(app: &Path, arch: &str, plist_sha: &str) -> Result<Vec<Value>> {
    let (files, receipt) = inventory(app)?;
    if files[PLIST].digest != plist_sha {
        return Err("App identity changed after inspection.".into());
    }
    let node = &receipt["node"];
    if receipt["schemaVersion"] != 1
        || receipt["platform"] != "darwin"
        || receipt["arch"] != arch
        || receipt["electronImports"] != json!([])
        || !node["version"].is_string()
        || !valid_digest(&node["archiveSha256"])
    {
        return Err("Invalid macOS service identity or Electron imports.".into());
    }
    let records = receipt["files"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or("Missing service file inventory.")?;
    let mut owned = BTreeSet::new();
    for record in records {
        let name = safe_service_path(&record["path"])?;
        let measured = files
            .get(&name)
            .ok_or("Missing receipt-owned service file.")?;
        if name == RECEIPT
            || !owned.insert(name)
            || record["bytes"] != measured.size
            || record["sha256"] != measured.digest
            || record["executable"] != measured.executable
        {
            return Err("Receipt-owned service file changed or repeated.".into());
        }
    }
    if !owned.contains(&safe_service_path(&node["path"])?)
        || !owned.contains(&safe_service_path(&receipt["serviceEntry"])?)
    {
        return Err("Service executable or entry is absent from the inventory.".into());
    }
    let mut result = Vec::with_capacity(files.len());
    for (name, measured) in files {
        if !REQUIRED.contains(&name.as_str()) && name != SIGNATURE && !owned.contains(&name) {
            return Err("Sealed native DMG contains an unrecorded file.".into());
        }
        let mut properties = vec![prop("shippedPath", &name), prop("bytes", measured.size)];
        if let Some(relative) = name.strip_prefix(SERVICE) {
            if let Some(package) = receipt["nativeDependencies"]
                .as_array()
                .and_then(|items| items.iter().rev().find(|d| d["path"] == relative))
                .and_then(|d| d["package"].as_str())
                .filter(|s| !s.is_empty())
            {
                properties.push(prop("package", package));
            }
        }
        if name != SIGNATURE {
            properties.push(prop("executable", measured.executable));
        }
        result.push(
            json!({"bom-ref":format!("rel.ai:file:macos:{name}"),"type":"file",
            "name":name,"hashes":[hash_record(&measured.digest)],"properties":properties}),
        );
    }
    result.extend(software_components(&result, arch, Some((app, &receipt)))?);
    Ok(result)
}

// Index only actual node_modules installation boundaries. A package's
// lib/package.json or export-map directory is not another installed package.
// Each nested install gets its own manifest and lock key, even when two
// versions (or two copies of one version) are present.
fn package_roots<'a>(path: &'a str, roots: &mut BTreeSet<&'a str>) -> Result<()> {
    let mut tail = path;
    while let Some(module) = tail.strip_prefix("node_modules/") {
        let (_, rest) = module.split_once('/').ok_or("Invalid npm package path.")?;
        tail = if module.starts_with('@') {
            rest.split_once('/')
                .ok_or("Invalid scoped npm package path.")?
                .1
        } else {
            rest
        };
        roots.insert(&path[..path.len() - tail.len() - 1]);
    }
    Ok(())
}

// The release job and the later Linux publication job both have the locked
// checkout. Neither its dev dependencies nor unshipped optional packages are
// evidence. Discover packages from *measured file rows*, require an identical
// shipped lock, and verify each manifest in the sealed mount at production.
// At publication rebuild these identities from those rows and that same lock.
fn software_components(
    files: &[Value],
    arch: &str,
    mounted: Option<(&Path, &Value)>,
) -> Result<Vec<Value>> {
    let mut shipped = BTreeMap::new();
    let mut roots = BTreeSet::new();
    for file in files {
        if let Some(path) = file["name"]
            .as_str()
            .and_then(|name| name.strip_prefix(SERVICE))
        {
            if path.split('/').any(|s| matches!(s, "" | "." | "..")) || path.contains(['\\', '\0'])
            {
                return Err("Invalid measured service path.".into());
            }
            package_roots(path, &mut roots)?;
            shipped.insert(
                path,
                file["hashes"][0]["content"]
                    .as_str()
                    .ok_or("Missing file digest.")?,
            );
        }
    }
    let (lock, lock_sha) = service::read_json(Path::new("package-lock.json"))?;
    if lock["lockfileVersion"] != 3 || shipped.get("package-lock.json") != Some(&lock_sha.as_str())
    {
        return Err("Sealed npm lock does not match the release checkout.".into());
    }
    let (runtime, _) = service::read_json(Path::new("vendor/node-runtime/manifest.json"))?;
    let version = runtime["nodeVersion"]
        .as_str()
        .ok_or("Missing Node version.")?;
    let target = &runtime["targets"][format!("darwin/{arch}")];
    let executable = "node-runtime/node";
    let binary = shipped
        .get(executable)
        .ok_or("Missing bundled Node executable.")?;
    if !valid_digest(&target["archiveSha256"])
        || !shipped.contains_key("node-runtime/LICENSE")
        || !shipped.contains_key("bin/rel-ai-mcp-http.js")
        || !roots.contains("node_modules/node-pty")
        || !roots.contains("node_modules/7zip-bin")
    {
        return Err("Missing native Mac service components.".into());
    }
    if let Some((_, receipt)) = mounted {
        let node = &receipt["node"];
        if receipt["packageIdentity"] != "com.relai.mcp"
            || receipt["serviceEntry"] != "bin/rel-ai-mcp-http.js"
            || receipt["dependencyLock"]["path"] != "package-lock.json"
            || receipt["dependencyLock"]["sha256"] != lock_sha
            || node["path"] != executable
            || node["license"] != "node-runtime/LICENSE"
            || node["version"] != version
            || node["archive"] != target["archive"]
            || node["archiveSha256"] != target["archiveSha256"]
        {
            return Err("Mac runtime or dependency lock does not match its receipt.".into());
        }
    }
    let purl = format!("pkg:generic/nodejs@{version}?arch={arch}&os=darwin");
    let mut rows = vec![json!({
        "type":"application", "name":"Node.js", "version":version, "purl":purl, "bom-ref":purl,
        "hashes":[hash_record(binary)],
        "properties":[prop("shippedPath",format!("{SERVICE}{executable}")),
            prop("nodeArchiveSha256",target["archiveSha256"].as_str().unwrap())]
    })];
    for root in roots {
        let manifest = format!("{root}/package.json");
        let digest = shipped
            .get(manifest.as_str())
            .ok_or("Missing shipped npm manifest.")?;
        let name = root.rsplit_once("node_modules/").unwrap().1;
        let locked = &lock["packages"][root];
        let version = locked["version"]
            .as_str()
            .filter(|s| semver::Version::parse(s).is_ok())
            .ok_or("Installed npm package is not in the release lock.")?;
        if locked.get("name").is_some_and(|v| v != name) || locked["link"] == true {
            return Err("Invalid locked npm identity.".into());
        }
        if let Some((app, _)) = mounted {
            let (package, sha) = service::read_json(&app.join(SERVICE).join(&manifest))?;
            if sha != *digest || package["name"] != name || package["version"] != version {
                return Err(
                    "Shipped npm identity does not match its measured manifest and lock.".into(),
                );
            }
        }
        // The manifest digest identifies that file only, not the tarball.
        let purl = format!(
            "pkg:npm/{}@{}",
            name.replace('@', "%40"),
            version.replace('+', "%2B")
        );
        rows.push(json!({
            "type":"library", "name":name, "version":version, "purl":purl,
            "bom-ref":format!("rel.ai:npm:macos:{root}"),
            "properties":[prop("shippedPath",format!("{SERVICE}{manifest}")),
                prop("npmManifestSha256",digest), prop("npmLockSha256",&lock_sha)]
        }));
    }
    Ok(rows)
}

struct Subject<'a> {
    version: &'a str,
    arch: &'a str,
    name: String,
    dmg: Measured,
}

impl Subject<'_> {
    fn document(&self, components: Vec<Value>) -> Value {
        let Self {
            version,
            arch,
            name,
            dmg,
        } = self;
        let purl = format!("pkg:generic/rel.ai-mcp@{version}?arch={arch}&os=macos");
        let mut serial = format!(
            "{:x}",
            Sha256::digest(format!("{purl}{}", dmg.digest).as_bytes())
        );
        serial.replace_range(12..13, "4");
        serial.replace_range(16..17, "8");
        let uuid = format!(
            "urn:uuid:{}-{}-{}-{}-{}",
            &serial[..8],
            &serial[8..12],
            &serial[12..16],
            &serial[16..20],
            &serial[20..32]
        );
        let refs: Vec<_> = components.iter().map(|c| &c["bom-ref"]).collect();
        json!({
            "$schema":"http://cyclonedx.org/schema/bom-1.6.schema.json",
            "bomFormat":"CycloneDX","specVersion":"1.6","serialNumber":uuid,"version":1,
            "metadata":{"component":{
                "type":"application","bom-ref":purl,
                "name":format!("Rel.AI MCP macOS DMG ({arch})"),"version":version,"purl":purl,
                "hashes":[hash_record(&dmg.digest)],
                "properties":[prop("platform","darwin"),prop("arch",arch),
                    prop("inventoryComplete","false"),prop("signing","adhoc"),
                    prop("inventoryScope","Exact sealed app files, bundled Node runtime and installed service npm manifests matched to the shipped release lock."),
                    prop("file",name),prop("dmgSha256",&dmg.digest),prop("dmgBytes",dmg.size)]
            },"properties":[prop("inventoryComplete","false"),
                prop("inventoryScope","Sealed app files, Node.js and receipt-owned npm installations."),
                prop("omissionReason","Renderer bundles, linked Cargo dependencies and system frameworks have no independently verified component graph in this inventory."),
                prop("archive",name),prop("dmgSha256",&dmg.digest),prop("dmgBytes",dmg.size)]},
            "components":components,"dependencies":[{"ref":purl,"dependsOn":refs}],
            "compositions":[{"aggregate":"incomplete","assemblies":[purl]}]
        })
    }

    fn verify(&self, output: &Path) -> Result<String> {
        let expected = format!(
            "Rel.AI-MCP-{}-mac-{}.sbom.cdx.json",
            self.version, self.arch
        );
        if output.file_name().and_then(|p| p.to_str()) != Some(expected.as_str()) {
            return Err("Unexpected native Mac publication filename.".into());
        }
        let mut bytes = Vec::new();
        let measured = measure(output, Some(&mut bytes))?;
        let doc: Value = serde_json::from_slice(&bytes)?;
        let components = doc["components"]
            .as_array()
            .filter(|rows| !rows.is_empty())
            .ok_or("Missing native inventory.")?;
        let mut names = BTreeSet::new();
        let file_count = components
            .iter()
            .take_while(|c| c["type"] == "file")
            .count();
        let (files, software) = components.split_at(file_count);
        for file in files {
            let name = file["name"].as_str().ok_or("Invalid component path.")?;
            check_runtime_path(name)?;
            if name == PLAYWRIGHT_ICON
                && (file["hashes"] != json!([hash_record(ICON_SHA256)])
                    || file["properties"]
                        != json!([
                            prop("shippedPath", name),
                            prop("bytes", ICON_BYTES),
                            prop("executable", false)
                        ]))
            {
                return Err("Invalid Playwright Chromium dock icon evidence.".into());
            }
            if !names.insert(name)
                || file["type"] != "file"
                || file["bom-ref"] != format!("rel.ai:file:macos:{name}")
                || file["hashes"].as_array().map(Vec::len) != Some(1)
                || file["hashes"][0]["alg"] != "SHA-256"
                || !valid_digest(&file["hashes"][0]["content"])
            {
                return Err("Missing, duplicate, or invalid file evidence.".into());
            }
        }
        if REQUIRED.iter().any(|name| !names.contains(*name))
            || software_components(files, self.arch, None)? != software
            || self.document(components.clone()) != doc
        {
            return Err(
                "Native Mac SBOM is not bound to this exact archive and architecture.".into(),
            );
        }
        Ok(measured.digest)
    }
}

pub(super) fn run(args: &[OsString]) -> Result<()> {
    if let [mode, rest @ ..] = args {
        if mode == "--mac-dmg-stage" {
            return stage::run(rest);
        }
        if mode == "--mac-service-stage" {
            return service::run(rest);
        }
    }
    let [mode, archive, version, arch, rest @ ..] = args else {
        return Err("Invalid native DMG arguments.".into());
    };
    let version = version.to_str().ok_or("Invalid macOS version.")?;
    let arch = arch.to_str().ok_or("Invalid macOS architecture.")?;
    let mut parts = version.split('.');
    if !matches!(arch, "x64" | "arm64")
        || !(0..3).all(|_| {
            parts
                .next()
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        })
        || parts.next().is_some()
    {
        return Err("Invalid macOS release version or architecture.".into());
    }
    let name = format!("Rel.AI-MCP-{version}-mac-{arch}.dmg");
    let path = Path::new(archive);
    if path.file_name().and_then(|p| p.to_str()) != Some(name.as_str()) {
        return Err("Unexpected native macOS DMG name.".into());
    }
    let subject = Subject {
        version,
        arch,
        name,
        dmg: measure(path, None)?,
    };
    if subject.dmg.size == 0 {
        return Err("Empty native macOS DMG.".into());
    }
    match rest {
        [app, pre_mount, plist] if mode == "--mac-dmg-sbom" => {
            if pre_mount.to_str() != Some(subject.dmg.digest.as_str()) {
                return Err("DMG changed while mounting.".into());
            }
            let rows = components(
                Path::new(app),
                arch,
                plist.to_str().ok_or("Invalid Info.plist digest.")?,
            )?;
            let mut body = subject.document(rows);
            body.sort_all_objects();
            let mut out = io::stdout().lock();
            serde_json::to_writer_pretty(&mut out, &body)?;
            out.write_all(b"\n")?;
        }
        [receipt] if mode == "--verify-mac-dmg-sbom" => {
            let digest = subject.verify(Path::new(receipt))?;
            println!(
                "RELAI_MACOS_NATIVE_SBOM_VERIFIED file={} sha256={} arch={arch} inventoryComplete=false sbomSha256={digest}",
                subject.name, subject.dmg.digest
            );
        }
        _ => return Err("Invalid native macOS inventory mode or inputs.".into()),
    }
    Ok(())
}

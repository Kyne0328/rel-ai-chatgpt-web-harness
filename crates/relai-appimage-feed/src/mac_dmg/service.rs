//! Publish the Darwin service receipt and the native node-pty and 7za inputs.
//! The shared JS transport has staged and scanned the dependency graph, but
//! must not supply any prebuild or an existing receipt. No launch or download.
use super::{MAX_RECEIPT, Result, identity, measure, open_input, stage::child};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions, Permissions},
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

const PTY: &str = "node_modules/node-pty";
const ZIP: &str = "node_modules/7zip-bin";
const RECEIPT: &str = "relai-service-runtime.json";

pub(super) fn read_json(path: &Path) -> Result<(Value, String)> {
    let mut data = Vec::new();
    let record = measure(path, Some(&mut data))?;
    Ok((serde_json::from_slice(&data)?, record.digest))
}

fn open_dir(path: &Path) -> Result<File> {
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)?;
    let meta = dir.metadata()?;
    let at_name = path.symlink_metadata()?;
    if path.canonicalize()? != path || (meta.dev(), meta.ino()) != (at_name.dev(), at_name.ino()) {
        return Err("Expected an unredirected Mac service directory.".into());
    }
    Ok(dir)
}

fn publish(directory: &File, root: &Path, name: &str, bytes: &[u8], mode: u32) -> Result<String> {
    let mut output = child(directory, name, false)?;
    output.write_all(bytes)?;
    output.set_permissions(Permissions::from_mode(mode))?;
    output.sync_all()?;
    let path = root.join(name);
    let digest = format!("{:x}", Sha256::digest(bytes));
    if identity(&output)? != identity(&open_input(&path)?)?
        || output.metadata()?.nlink() != 1
        || output.metadata()?.mode() & 0o7777 != mode
        || measure(&path, None)?.digest != digest
    {
        return Err("Mac service output changed during publication.".into());
    }
    Ok(digest)
}

fn names(directory: &Path) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(directory)? {
        let name = entry?
            .file_name()
            .into_string()
            .map_err(|_| "Invalid service file name.")?;
        if name.contains('\\') {
            return Err("Invalid Mac service path.".into());
        }
        out.push(name);
    }
    // Match readdir().sort() in the existing cross-platform receipt: depth
    // first, sorted independently in each directory by UTF-16 code units.
    out.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    Ok(out)
}

fn inventory(root: &Path, dir: &Path, files: &mut Vec<Value>) -> Result<()> {
    for name in names(dir)? {
        let path = dir.join(name);
        let kind = path.symlink_metadata()?.file_type();
        if kind.is_dir() {
            inventory(root, &path, files)?;
        } else if kind.is_file() && path != root.join(RECEIPT) {
            let record = measure(&path, None)?;
            files.push(json!({"path":path.strip_prefix(root)?, "bytes":record.size,
                "sha256":record.digest, "executable":record.executable}));
        } else {
            return Err("Unexpected receipt, link or special file in Mac service.".into());
        }
    }
    Ok(())
}

fn prebuild(path: &Path, expected: &Value, cpu: u32, kind: u32) -> Result<(Vec<u8>, u32)> {
    let held = open_input(path)?;
    let before = identity(&held)?;
    let meta = held.metadata()?;
    let mut data = Vec::new();
    let measured = measure(path, Some(&mut data))?;
    if identity(&held)? != before
        || identity(&open_input(path)?)? != before
        || meta.mode() & 0o7000 != 0
        || expected.as_str() != Some(measured.digest.as_str())
        || data.len() < 32
        || data[..4] != 0xfeed_facf_u32.to_le_bytes()
        || data[4..8] != cpu.to_le_bytes()
        || data[12..16] != kind.to_le_bytes()
    {
        return Err("Invalid locked Mac service prebuild.".into());
    }
    Ok((data, meta.mode() & 0o777))
}

pub(super) fn run(args: &[OsString]) -> Result<()> {
    let [service, arch] = args else {
        return Err("Expected the Mac service root and target architecture.".into());
    };
    let root = Path::new(service);
    let arch = arch.to_str().ok_or("Invalid Mac service architecture.")?;
    let cpu = match arch {
        "arm64" => 0x0100_000c,
        "x64" => 0x0100_0007,
        _ => return Err("Invalid Mac service architecture.".into()),
    };
    let directory = open_dir(root)?;
    let meta = directory.metadata()?;
    // SAFETY: geteuid has no arguments or preconditions.
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("Expected an owner-private Mac staging root.".into());
    }
    let repo = env::current_dir()?;
    let (manifest, manifest_sha) =
        read_json(&repo.join("vendor/node-runtime/service-resources.json"))?;
    let (runtime, _) = read_json(&repo.join("vendor/node-runtime/manifest.json"))?;
    let target = &runtime["targets"][format!("darwin/{arch}")];
    let (lock, lock_sha) = read_json(&repo.join("package-lock.json"))?;
    let (package, package_sha) = read_json(&repo.join(PTY).join("package.json"))?;
    let (zip_package, zip_package_sha) = read_json(&repo.join(ZIP).join("package.json"))?;
    if manifest["schemaVersion"] != 1
        || manifest["packageIdentity"] != "com.relai.mcp"
        || manifest["serviceEntry"] != "bin/rel-ai-mcp-http.js"
        || manifest["dependencyLock"] != "package-lock.json"
        || manifest["nodeExecutable"] != "node-runtime/node"
        || manifest["nodeLicense"] != "node-runtime/LICENSE"
        || runtime["schemaVersion"] != 1
        || !runtime["nodeVersion"].is_string()
        || !target["archive"].is_string()
        || !target["archiveSha256"].is_string()
        || zip_package["name"] != "7zip-bin"
        || !zip_package["version"].is_string()
        || zip_package["version"] != lock["packages"][ZIP]["version"]
        || !lock["packages"][ZIP]["integrity"]
            .as_str()
            .is_some_and(|s| s.starts_with("sha512-"))
        || package["name"] != "node-pty"
        || !package["version"].is_string()
        || package["version"] != lock["packages"][PTY]["version"]
        || !lock["packages"][PTY]["integrity"]
            .as_str()
            .is_some_and(|s| s.starts_with("sha512-"))
    {
        return Err("Mac service manifest or locked dependency mismatch.".into());
    }
    let selected = format!("darwin-{arch}");
    let source = repo.join(PTY).join("prebuilds").join(&selected);
    let source_dir = open_dir(&source)?;
    if names(&source)? != ["pty.node", "spawn-helper"] {
        return Err("Unexpected native files in Mac PTY package.".into());
    }
    // MH_BUNDLE is loaded by Node, while the helper is MH_EXECUTE. Only the
    // new copy of the latter needs chmod after npm ci --ignore-scripts.
    let (addon, mode) = prebuild(&source.join("pty.node"), &target["nodePtySha256"], cpu, 8)?;
    let (helper, _) = prebuild(
        &source.join("spawn-helper"),
        &target["spawnHelperSha256"],
        cpu,
        2,
    )?;
    if identity(&source_dir)? != identity(&open_dir(&source)?)? {
        return Err("Mac service PTY input changed.".into());
    }
    // npm ships 7za as 0644. The extension installer can't chmod an
    // immutable DMG; publish only the exact target as executable before seal.
    let zip = format!("{ZIP}/mac/{arch}");
    let zip_source = repo.join(&zip);
    let zip_dir = open_dir(&zip_source)?;
    let (binary, _) = prebuild(&zip_source.join("7za"), &target["sevenZipSha256"], cpu, 2)?;
    if identity(&zip_dir)? != identity(&open_dir(&zip_source)?)? {
        return Err("Mac service 7za input changed.".into());
    }
    let zip_parent = open_dir(&root.join(ZIP))?;
    let mac = child(&zip_parent, "mac", true)?;
    let destination = child(&mac, arch, true)?;
    let zip_sha = publish(&destination, &root.join(&zip), "7za", &binary, 0o755)?;
    // Preserve the traversal permissions of the other staged npm assets.
    for dir in [&mac, &destination] {
        dir.set_permissions(Permissions::from_mode(
            zip_parent.metadata()?.mode() & 0o755,
        ))?;
    }
    let package_root = root.join(PTY);
    let parent = open_dir(&package_root)?;
    let prebuilds = child(&parent, "prebuilds", true)?;
    let output = child(&prebuilds, &selected, true)?;
    let dest = package_root.join("prebuilds").join(&selected);
    let module_sha = publish(&output, &dest, "pty.node", &addon, mode)?;
    let helper_sha = publish(&output, &dest, "spawn-helper", &helper, 0o755)?;

    let mut files = Vec::new();
    inventory(root, root, &mut files)?;
    let file = |name: &str| {
        files
            .iter()
            .find(|entry| entry["path"] == name)
            .ok_or("Missing required Mac service file.")
    };
    let module = format!("{PTY}/prebuilds/{selected}/pty.node");
    let helper = format!("{PTY}/prebuilds/{selected}/spawn-helper");
    let module_record = file(&module)?;
    let zip_record = file(&format!("{zip}/7za"))?;
    if file("package-lock.json")?["sha256"] != lock_sha
        || file("node_modules/7zip-bin/package.json")?["sha256"] != zip_package_sha
        || zip_record["sha256"] != zip_sha
        || zip_record["executable"] != true
        || file("node_modules/node-pty/package.json")?["sha256"] != package_sha
        || file("node-runtime/node")?["executable"] != true
        || module_record["sha256"] != module_sha
        || file(&helper)?["sha256"] != helper_sha
        || file(&helper)?["executable"] != true
        || identity(&directory)? != identity(&open_dir(root)?)?
    {
        return Err("Stale Mac service or PTY input.".into());
    }
    file("node-runtime/LICENSE")?;
    file("bin/rel-ai-mcp-http.js")?;
    let receipt = json!({
        "schemaVersion":1, "packageIdentity":manifest["packageIdentity"], "platform":"darwin", "arch":arch,
        "node":{"path":manifest["nodeExecutable"], "license":manifest["nodeLicense"],
            "version":runtime["nodeVersion"], "archive":target["archive"], "archiveSha256":target["archiveSha256"]},
        "serviceEntry":manifest["serviceEntry"],
        "dependencyLock":{"path":manifest["dependencyLock"], "sha256":lock_sha},
        "sourceManifestSha256":manifest_sha, "electronImports":[],
        "nativeDependencies":[{"package":"node-pty","path":module,"bytes":module_record["bytes"],"sha256":module_sha}],
        "files":files
    });
    let mut bytes = serde_json::to_vec_pretty(&receipt)?;
    bytes.push(b'\n');
    if bytes.len() as u64 > MAX_RECEIPT {
        return Err("Mac service receipt too large.".into());
    }
    let digest = publish(&directory, root, RECEIPT, &bytes, 0o600)?;
    println!(
        "RELAI_MACOS_NATIVE_SERVICE_STAGED=rust arch={arch} receipt={digest} module={module_sha} helper={helper_sha} sevenZip={zip_sha}"
    );
    Ok(())
}

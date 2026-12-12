//! Component identities come from the checked-in manifests, never from a
//! preformatted list of native SBOM rows. Keep their declared order.
use super::{Graph, Result, field};
use serde_json::{Value, json};

fn digest<'a>(parent: &'a Value, name: &str) -> Result<&'a str> {
    parent[name]
        .as_str()
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .ok_or_else(|| format!("Native SBOM requires a valid {name}.").into())
}

// Preserve the previous encodeURIComponent spelling in package identifiers.
fn encoded(value: &str) -> String {
    const HEX: &[u8] = b"0123456789ABCDEF";
    let mut output = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            output.push(char::from(b));
        } else {
            output.push('%');
            output.push(char::from(HEX[(b >> 4) as usize]));
            output.push(char::from(HEX[(b & 15) as usize]));
        }
    }
    output
}

fn normalize(arch: &str) -> String {
    match arch.trim().to_lowercase().as_str() {
        "amd64" | "" => "x64".to_owned(),
        "aarch64" => "arm64".to_owned(),
        other => other.to_owned(),
    }
}

fn variants(
    manifest: &Value,
    mut visit: impl FnMut(&str, Option<&str>, &Value) -> Result<()>,
) -> Result<()> {
    let platforms = manifest["platforms"]
        .as_object()
        .filter(|map| !map.is_empty())
        .ok_or("Native SBOM requires platform artifacts.")?;
    for (platform, spec) in platforms {
        if spec["architectures"].is_null() {
            visit(platform, None, spec)?;
        } else {
            let architectures = spec["architectures"]
                .as_object()
                .filter(|map| !map.is_empty())
                .ok_or("Native SBOM requires architecture artifacts.")?;
            for (arch, artifact) in architectures {
                visit(platform, Some(arch), artifact)?;
            }
        }
    }
    Ok(())
}

fn tunnel(graph: &mut Graph, manifest: &Value) -> Result<()> {
    let version = field(manifest, "version")?;
    let base = field(manifest, "baseUrl")?;
    let license = field(manifest, "license")?;
    let source = field(manifest, "source")?;
    variants(manifest, |platform, declared, artifact| {
        // Tunnel's nested architecture keys are already public qualifiers.
        let arch = declared
            .map(str::to_owned)
            .unwrap_or_else(|| normalize(artifact["architecture"].as_str().unwrap_or("x64")));
        let archive = field(artifact, "archive")?;
        let id = format!(
            "pkg:generic/openai-tunnel-client@{version}?arch={}&os={}",
            encoded(&arch),
            encoded(platform)
        );
        graph.append(&json!({
            "type": "application", "bom-ref": id, "name": "OpenAI tunnel-client",
            "version": version, "supplier": {"name": "OpenAI"},
            "licenses": [{"license": {"id": license}}],
            "hashes": [{"alg": "SHA-256", "content": digest(artifact, "sha256")?}],
            "externalReferences": [
                {"type": "distribution", "url": format!("{base}/{archive}")},
                {"type": "vcs", "url": source}
            ],
            "properties": [
                {"name": "rel.ai.platform", "value": platform},
                {"name": "rel.ai.arch", "value": arch},
                {"name": "rel.ai.file", "value": field(artifact, "file")?}
            ]
        }))
    })
}

fn zoekt(graph: &mut Graph, manifest: &Value) -> Result<()> {
    let upstream = &manifest["upstream"];
    let commit = field(upstream, "commit")?;
    let license = field(upstream, "license")?;
    let repository = field(upstream, "repository")?;
    let patches = field(upstream, "patchSet")?;
    variants(manifest, |platform, declared, spec| {
        let arch = normalize(
            declared
                .filter(|key| !key.is_empty())
                .or_else(|| spec["architecture"].as_str())
                .unwrap_or("x64"),
        );
        for role in ["search", "index"] {
            let artifact = &spec[role];
            if artifact.is_null() {
                continue;
            }
            let id = format!(
                "pkg:generic/sourcegraph-zoekt@{commit}?arch={}&os={}&role={role}",
                encoded(&arch),
                encoded(platform)
            );
            graph.append(&json!({
                "type": "application", "bom-ref": id, "name": format!("Zoekt {role}"),
                "version": commit, "licenses": [{"license": {"id": license}}],
                "hashes": [{"alg": "SHA-256", "content": digest(artifact, "sha256")?}],
                "externalReferences": [{"type": "vcs", "url": repository}],
                "properties": [
                    {"name": "rel.ai.platform", "value": platform},
                    {"name": "rel.ai.arch", "value": arch},
                    {"name": "rel.ai.file", "value": field(artifact, "file")?},
                    {"name": "rel.ai.patchSet", "value": patches}
                ]
            }))?;
        }
        Ok(())
    })
}

fn process_job(graph: &mut Graph, manifest: &Value) -> Result<()> {
    let companion = &manifest["provenance"]["companion"];
    if manifest["runtime"] != "nativeaot-win-x64" || companion["runtimeIdentifier"] != "win-x64" {
        return Err(
            "Windows process-job SBOM requires nativeaot-win-x64 companion provenance.".into(),
        );
    }
    let sha = digest(manifest, "binarySha256")?;
    for key in ["runtime", "sdk"] {
        if companion[key].as_str().is_none_or(|s| s.trim().is_empty()) {
            return Err(
                format!("Windows process-job SBOM requires companion {key} provenance.").into(),
            );
        }
    }
    let helper = format!("rel.ai:windows-process-job-host:sha256:{sha}");
    let runtime = format!(
        "pkg:generic/dotnet-nativeaot@{}?arch=x64&os=windows",
        encoded(field(companion, "runtime")?)
    );
    graph.append(&json!({
        "type": "application", "bom-ref": helper, "name": "Rel.AI Windows process-job host",
        "hashes": [{"alg": "SHA-256", "content": sha}],
        "properties": [
            {"name": "rel.ai.platform", "value": "win32"},
            {"name": "rel.ai.arch", "value": "x64"},
            {"name": "rel.ai.file", "value": "src/windows-process-job-host.exe"},
            {"name": "rel.ai.manifest", "value": "src/windows-process-job-host.manifest.json"},
            {"name": "rel.ai.runtime", "value": manifest["runtime"]},
            {"name": "rel.ai.buildSdk", "value": companion["sdk"]},
            {"name": "rel.ai.nativeSourceSha256", "value": digest(manifest, "nativeSourceSha256")?},
            {"name": "rel.ai.hostSourceSha256", "value": digest(manifest, "hostSourceSha256")?},
            {"name": "rel.ai.projectSourceSha256", "value": digest(manifest, "projectSourceSha256")?}
        ]
    }))?;
    // Only the helper owns the executable digest. Its runtime is a library
    // attached to that helper, not a second root-level executable.
    graph.append(&json!({
        "type": "library", "bom-ref": runtime, "purl": runtime,
        "name": ".NET NativeAOT runtime", "version": companion["runtime"],
        "licenses": [{"license": {"id": "MIT"}}],
        "externalReferences": [{"type": "vcs", "url": "https://github.com/dotnet/runtime"}],
        "properties": [
            {"name": "rel.ai.runtimeIdentifier", "value": companion["runtimeIdentifier"]},
            {"name": "rel.ai.bundledIn", "value": helper},
            {"name": "rel.ai.licenseFile", "value": "src/windows-process-job-licenses/LICENSE.TXT"},
            {"name": "rel.ai.noticesFile", "value": "src/windows-process-job-licenses/THIRD-PARTY-NOTICES.TXT"}
        ]
    }))
}

pub(super) fn append(graph: &mut Graph, native: &Value) -> Result<()> {
    if !native.is_object() {
        return Err("Native SBOM requires raw manifests.".into());
    }
    tunnel(graph, &native["tunnel"])?;
    zoekt(graph, &native["zoekt"])?;
    process_job(graph, &native["windows"])
}

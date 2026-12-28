"""CycloneDX inventory for the exact native DEB, not the Electron release graph."""

import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
from urllib.parse import quote

CRATE_ROOT = Path(__file__).resolve().parents[1] / "crates"
LINUX_TARGET = "x86_64-unknown-linux-gnu"
WASM_TARGET = "wasm32-unknown-unknown"
SERVICE = "usr/libexec/rel-ai-mcp-launcher/resources"
RUST_ARTIFACTS = {
    "usr/bin/relai-mcp-config": ("relai-config-doctor", LINUX_TARGET, ()),
    "usr/bin/rel-ai-mcp": ("relai-desktop", LINUX_TARGET, ("--no-default-features", "--features", "custom-protocol")),
    "usr/libexec/rel-ai-mcp-launcher/relai-mcp": ("relai-mcp", LINUX_TARGET, ()),
    f"{SERVICE}/bin/relai-native/linux-x64/relai-git-system-probe": ("relai-git-system-probe", LINUX_TARGET, ()),
    f"{SERVICE}/bin/relai-native/desktop-backend/relai-mcp": (
        "relai-mcp", LINUX_TARGET,
        ("--features", "desktop-project-folder,desktop-window-session,desktop-project-status"),
    ),
    **{f"{SERVICE}/bin/relai-native/{directory}/project.wasm": (crate, WASM_TARGET, ())
       for directory, crate in (
        ("snapshot", "relai-snapshot"),
        ("process-list", "relai-process-records-wasm"),
        ("git-status", "relai-git-status-receipt"),
        ("tunnel-recovery", "relai-tunnel-recovery"),
        ("work-history", "relai-work-history-wasm"),
        ("git-review", "relai-review-presentation-wasm"),
        ("diagnostics", "relai-diagnostics-presentation-wasm"),
        ("public-tool-catalog", "relai-public-tool-catalog"),
        ("dashboard-tool-catalog", "relai-public-tool-catalog"),
        ("exact-replace", "relai-exact-replace-wasm"),
    )},
}
NPM_MANIFEST = re.compile(r"(?:node_modules/(?:@[^/]+/)?[^/]+/)+package\.json\Z")


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha256(path):
    with path.open("rb") as body:
        return hashlib.file_digest(body, "sha256").hexdigest()


def read_json(path):
    return json.loads(path.read_text(encoding="utf-8"))


def prop(name, value):
    return {"name": f"rel.ai.{name}", "value": value}


def hash_record(digest):
    return {"alg": "SHA-256", "content": digest}


def file_component(extracted, path):
    file = extracted / path
    require(file.is_file() and not file.is_symlink(), f"Missing shipped component: {path}")
    return {"bom-ref": f"rel.ai:file:{path}", "type": "file", "name": path, "hashes": [hash_record(sha256(file))]}


def npm_items(resource, paths):
    lock = read_json(resource / "package-lock.json")["packages"]
    for path in sorted(paths):
        if not NPM_MANIFEST.fullmatch(path):
            continue
        package = read_json(resource / path)
        name, version = package.get("name"), package.get("version")
        locked = lock.get(path.removesuffix("/package.json"), {})
        require(isinstance(name, str) and name and isinstance(version, str) and version == locked.get("version"),
                f"Extracted npm package does not match its shipped lock: {path}")
        require(name != "electron" and not name.startswith("@electron/"), f"Electron package survived: {name}")
        yield {
            "bom-ref": f"rel.ai:npm:{path}",
            "type": "library", "name": name, "version": version,
            "purl": f"pkg:npm/{quote(name, safe='/')}${quote(version, safe='')}",
            "properties": [
                prop("archivePath", f"{SERVICE}/{path}"),
                prop("npmManifestSha256", sha256(resource / path)),
            ],
        }


def cargo_runtime_graph(crate, target, flags):
    # The packaging job resolves the same locked normal-dependency graph used
    # for the artifact's build. Do not inventory every Cargo.lock entry as a
    # linked component: exclude dev/build edges, host-only macros and other OSes.
    manifest = CRATE_ROOT / crate / "Cargo.toml"
    result = subprocess.run(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", target,
         "--manifest-path", manifest, *flags], check=True, capture_output=True, text=True, timeout=180
    )
    metadata = json.loads(result.stdout)
    packages = {entry["id"]: entry for entry in metadata["packages"]}
    resolve = metadata["resolve"]
    require(resolve["root"] in packages and packages[resolve["root"]]["name"] == crate,
            f"Cargo metadata does not identify the expected crate: {crate}")
    nodes = {entry["id"]: entry for entry in resolve["nodes"]}
    queue = [resolve["root"]]
    seen = set()
    while queue:
        key = queue.pop()
        if key in seen:
            continue
        seen.add(key)
        package = packages[key]
        if not any("proc-macro" in entry["kind"] for entry in package["targets"]):
            yield package["name"], package["version"]
            queue.extend(dep["pkg"] for dep in nodes[key]["deps"] if any(
                kind["kind"] is None for kind in dep["dep_kinds"]
            ))


def native_deb_sbom(deb, extracted, version, depends):
    subject = f"pkg:deb/ubuntu/rel-ai-mcp-launcher${version}?arch=amd64"
    resource = extracted / SERVICE
    receipt_path = resource / "relai-service-runtime.json"
    receipt = read_json(receipt_path)
    require((receipt["platform"], receipt["arch"], receipt["electronImports"]) == ("linux", "x64", []),
            "The extracted runtime receipt is not a native Linux x64 receipt")
    paths = {record["path"] for record in receipt["files"]}
    require(len(paths) == len(receipt["files"]) and
            "bin/rel-ai-mcp-http.js" in paths and receipt["node"]["path"] == "node-runtime/node",
            "The extracted service runtime is incomplete")
    # The ordinary --release package removed the Node Read selection bridge
    # and its projection. Never silently omit an unexpected reintroduced copy.
    retired = "bin/relai-native/read-selection"
    require(not os.path.lexists(resource / retired)
            and not any(path == retired or path.startswith(retired + "/") for path in paths),
            "The release must not contain the retired Read selection projection")
    # Ranking now ships in relai-mcp via its normal Cargo dependency graph.
    ranking = "bin/relai-native/search-ranking"
    require(not os.path.lexists(resource / ranking)
            and not any(path == ranking or path.startswith(ranking + "/") for path in paths),
            "The release must not contain the retired text Search ranking projection")
    for old in ("bin/relai-native/review-replay", "src/bridge/reviewReplayChecksum.js"):
        require(not os.path.lexists(resource / old)
                and not any(path == old or path.startswith(old + "/") for path in paths),
                "The release must not contain a retired Replay verifier")
    legacy_git_version = "src/core/desktopGitVersionProbe.js"
    require(legacy_git_version not in paths and not os.path.lexists(resource / legacy_git_version),
            "The release must not contain the retired Electron Git version bridge")
    git_version_files = ("src/core/diagnosticsGitVersionOwner.js", "src/core/systemGitVersionProbe.js",
                         "bin/relai-native/linux-x64/git-system-probe.json")
    for path in git_version_files:
        file = resource / path
        require(path in paths and file.is_file() and file.resolve(strict=True) == file
                and [row for row in receipt["files"] if row["path"] == path] == [
                    {"path": path, "bytes": file.stat().st_size, "sha256": sha256(file), "executable": False}],
                f"The fixed Git version component is not archive-bound: {path}")
    npm = list(npm_items(resource, paths))
    require(any(component["name"] == "node-pty" for component in npm),
            "The installed npm inventory is missing the native PTY owner")
    components = {item["bom-ref"]: item for item in npm}
    top = set(components)
    deps = {}

    for path, (crate, target, flags) in RUST_ARTIFACTS.items():
        item = file_component(extracted, path)
        name = item["bom-ref"]
        item["properties"] = [
            prop("cargoManifest", f"crates/{crate}/Cargo.toml"),
            prop("cargoTarget", target),
            prop("cargoLockSha256", sha256(CRATE_ROOT / crate / "Cargo.lock")),
            prop("cargoBuildFlags", " ".join(flags)),
        ]
        components[name] = item
        top.add(name)
        graph = list(cargo_runtime_graph(crate, target, flags))
        if path == "usr/libexec/rel-ai-mcp-launcher/relai-mcp":
            require(any(title == "relai-search-ranking-wasm" for title, _ in graph),
                    "The canonical text Search ranking dependency must be inventoried")
        for title, release in graph:
            ref = f"pkg:cargo/{quote(title, safe='')}${quote(release, safe='')}"
            components.setdefault(ref, {"bom-ref": ref, "type": "library", "name": title, "version": release, "purl": ref})
            deps.setdefault(name, set()).add(ref)

    node = file_component(extracted, f"{SERVICE}/node-runtime/node")
    node_version = receipt["node"]["version"]
    node.update(type="application", name="Node.js", version=node_version, purl=f"pkg:generic/nodejs${node_version}")
    components[node["bom-ref"]] = node
    top.add(node["bom-ref"])

    for path in ("bin/rel-ai-mcp-http.js", "relai-service-runtime.json", *git_version_files,
                 *sorted(path for path in paths if path.startswith("vendor/tree-sitter/") and path.endswith(".wasm")),
                 *sorted(dep["path"] for dep in receipt["nativeDependencies"])):
        item = file_component(extracted, f"{SERVICE}/{path}")
        components[item["bom-ref"]] = item
        top.add(item["bom-ref"])

    # These components come from the shipped renderer inventory. Confirm all
    # bundle digests before including its component identities.
    public = resource / "public"
    renderer = read_json(public / "dashboard-bundle-dependencies.json")
    require(renderer.get("schemaVersion") == 1 and renderer["outputs"] and renderer["components"],
            "The shipped renderer inventory is missing")
    for path, digest in renderer["outputs"].items():
        file = (public / path).resolve()
        require(file.is_relative_to(public) and file.is_file() and sha256(file) == digest,
                f"The shipped renderer manifest does not match {path}")
    for item in renderer["components"]:
        ref = item["bom-ref"]
        require(ref.startswith("pkg:npm/"), "Unexpected renderer component identity")
        components[ref] = item
        top.add(ref)
    deps[subject] = top
    return {
        "$schema": "http://cyclonedx.org/schema/bom-1.6.schema.json",
        "bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
        "metadata": {
            "component": {"type": "application", "bom-ref": subject, "name": "rel-ai-mcp-launcher",
                          "version": version, "purl": subject, "hashes": [hash_record(sha256(deb))]},
            "properties": [
                prop("archive", deb.name),
                prop("runtimeTarget", "Ubuntu 24.04 x64"),
                prop("externalDebianRuntimeDependencies", depends),
                prop("inventoryScope", "Exact DEB component inventory with shipped npm and renderer manifests and target-selected normal Cargo dependency graphs. Not an exhaustive symbol-level inventory of linked third-party binaries."),
            ],
        },
        "components": [components[key] for key in sorted(components)],
        "dependencies": [{"ref": key, "dependsOn": sorted(deps[key])} for key in sorted(deps)],
        "compositions": [{"aggregate": "incomplete", "assemblies": [subject]}],
    }

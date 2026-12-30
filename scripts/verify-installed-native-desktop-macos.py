"""Build or verify the hosted macOS native desktop candidate or release input."""
import argparse
from contextlib import ExitStack, contextmanager
import ctypes
from http.client import HTTPConnection, HTTPException
import hashlib
import json
import errno
import os
from pathlib import Path
import platform
import re
import plistlib
import runpy
import secrets
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import time

REPO = Path(__file__).resolve().parents[1]
PACKAGING = REPO / "crates/relai-desktop/packaging/macos"
APP_BINARY = Path("Contents/MacOS/relai-desktop")
MCP_BINARY = Path("Contents/Helpers/relai-mcp")
ICON = Path("Contents/Resources/RelAI.icns")
LEGAL = ("LICENSE", "NOTICE", "THIRD_PARTY_NOTICES.md")
SERVICE_ROOT = Path("Contents/Resources/relai-service")
SERVICE_RECEIPT = SERVICE_ROOT / "relai-service-runtime.json"
SERVICE_PORT = 3333
HTTP_CLI = "bin/rel-ai-mcp-http.js"
NODE_LOCAL_SETUP_OWNERS = ("src/localSetup.js", "src/localSetupOwner.js", "src/mcp/installedPlainLocalSetup.js")
NODE_LOCAL_SETUP_CLAIM = "src/localSetupClaim.js"
NODE_CONNECTOR_PUBLISH = {"src/httpServer.ts": 3, "src/connectionProfile.js": 2}
QUEUE_OWNER = "src/workspaceQueueState.js"
QUEUE_WASM = "bin/relai-native/workspace-queue/project.wasm"
MUTATION_HEALTH_OWNER = "src/mutationHealthOwner.js"
MUTATION_HEALTH_WASM = "bin/relai-native/diagnostics/project.wasm"
MAX_MUTATION_HEALTH_WASM = 256 * 1024
MUTATION_HEALTH_HOST = ("src/bridge/diagnosticProjection.js", "src/mutationProcessOwnership.js",
                        "src/productUx.js", "src/core/diagnostics.ts")
LOCAL_BEARER_OWNER = "src/http/configuredLocalBearerOwner.js"
LOCAL_BEARER_WASM = "bin/relai-native/local-mcp-bearer/project.wasm"
DASHBOARD_CATALOG_OWNER = "src/tools/surface.js"
DASHBOARD_CATALOG_WASM = "bin/relai-native/dashboard-tool-catalog/project.wasm"
PUBLIC_CATALOG_OWNER = "src/tools/publicToolCatalog.js"
PUBLIC_CATALOG_RETIRED = "src/tools/publicSchema.js"
PUBLIC_CATALOG_WASM = "bin/relai-native/public-tool-catalog/project.wasm"
MAX_PUBLIC_CATALOG_JSON = 64 * 1024
MAX_PUBLIC_CATALOG_WASM = 128 * 1024
DEVELOPER_GIT = Path("/Library/Developer/CommandLineTools/usr/bin/git")
GIT_CHECKED = b"[relai-desktop] system Git check completed"
DESKTOP_GIT_BRIDGE = "src/core/desktopGitVersionProbe.js"
DESKTOP_PROJECT_BRIDGE = "src/http/desktop-project-rust-bridge.js"
ELECTRON_IPC_CONTRACT = "src/contracts/desktop.ts"
ELECTRON_DESKTOP_OPERATIONS = "src/core/desktop-operations.ts"
MAC_WINDOWS_COMPUTER_HELPERS = (
    "src/computer/windows-app-capture.ps1",
    "src/computer/windows-app-targets.ps1",
    "src/computer/windows-graphics-capture.ps1",
    "src/computer/windows-uia-helper.ps1",
)
CORE_BARREL = "src/core/index.ts"
CORE_PACKAGE = "src/core/package.json"
DESKTOP_DISPATCH = "src/desktopManager.ts"
# Same no-bridge dispatcher as the native Debian release. Verify independently
# of the staged inventory so a re-inventoried Electron owner cannot pass.
NATIVE_DISPATCH_SHA256 = "815509988f9bae4ba51b563bdb8c6e187fea420f8c791ddebff80bcb0acd1c53"
PROJECT_FOLDER_ACCEPTED = b"[relai-desktop] configured project folder accepted"
SERVICE_STAGER = REPO / "scripts/stage-node-service-resources.mjs"
SERVICE_VERIFIER = REPO / "scripts/verify-node-service-resources.mjs"
NODE_ARCHES = {"arm64": "arm64", "x86_64": "x64"}
EXPECTED_FILES = {APP_BINARY, MCP_BINARY, ICON, Path("Contents/Info.plist")} | {
    Path("Contents/Resources") / item for item in LEGAL
}
DMG = "RelAI-Native-macOS-Candidate.dmg"
STOCK_VERSION = "1.2.0"
STOCK_RELEASE = "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/1.2.0"
STOCK_DMG_SHA = {
    "arm64": "d0d5e3e420a5da4ce324c470527404ce20a4bd2635629bd72796c6ec88b1bf5f",
    "x64": "97c027c80e91b500e0214e00f1f2fc59955aed4c290a22633012c09e5ec0d5c2",
}
# The ordinary release keeps the audited 1.2.0 predecessor proof. The
# rust-port candidate additionally replays the exact public 1.3.0 archive as
# the private same-identity predecessor; it is never launched or installed.
PUBLIC_MAC_VERSION = "1.3.0"
PUBLIC_MAC_RELEASE = "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/releases/download/1.3.0"
PUBLIC_MAC_METADATA_SHA = "e3db4a8fdebd0920d4b67d6a9416666646918a6064b7beb5ca6b4e09346b7ed3"
PUBLIC_MAC_DMG_SHA = {
    "arm64": "aea96202d3b074b1a4b027d862d66de2f6354edc3b11cdca359c4e830329aa59",
    "x64": "2416f144d7d2e2bfc0d0362e38f8d5682855206a1143d6d41fbf5938dfd5e58f",
}
PUBLIC_MAC_DMG_SIZE = {
    "arm64": 209209499,
    "x64": 218709819,
}
PUBLIC_MAC_DMG_SHA512 = {
    "arm64": "td69EUs/RCKXLAoek+NQ3RPrCD17clcACrfnQq80bsCvWq51zENHI1aWaq6DeQBcvnFRpT0d5oW6y+RKgD2gdg==",
    "x64": "+3ew6LCXXrquh/5upfVI1yI8+G3kqZJW4M+FVPnnn7GyRyCbcBmbpB6jahxTI4qac0Ng2f2FgIDFCzA+9vqQBg==",
}
AX_ALLOWED_DIAGNOSTICS = (
    "Hosted osascript process lacks existing Accessibility permission; not requesting it.",
    "Could not request normal close on the installed app’s native Close button.",
    "Could not press Start local service in the installed app.",
    "Could not press Stop local service in the installed app.",
    "Could not open Troubleshooting in the installed app.",
    "Could not repeat the installed Git check.",
    "Installed WKWebView did not expose the expected Git check or control.",
    "Could not open the configured project folder from the installed app.",
    "Installed WKWebView did not expose the expected project folder control and file access.",
    "Installed WKWebView did not expose the expected pristine local-service control or status.",
    "Installed WKWebView did not expose the expected visible Projects and health labels.",
    "Installed WKWebView did not expose the expected queue aliases, project count and health.",
)


def run(*argv, capture=True, **options):
    return subprocess.run(argv, check=True, text=True, capture_output=capture, **options)


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def native_node_arch():
    require(platform.machine() in NODE_ARCHES,
            "Native macOS service staging requires an arm64 or x86_64 runner.")
    return NODE_ARCHES[platform.machine()]


def build_node():
    # The workflow Node is a build-time tool only.  Installed launches below
    # always use the receipt-owned runtime under Contents/Resources.
    node = shutil.which("node")
    require(node is not None, "The hosted macOS runner has no Node executable for resource staging.")
    return Path(node)


def verify_service(service_root, *, arch=None):
    target_arch = arch or native_node_arch()
    run(build_node(), SERVICE_VERIFIER, "--root", service_root,
        "--platform", "darwin", "--arch", target_arch, capture=False)


def service_binding(service_root, arch):
    """Bind the service receipt, PTY pair and archive tool to pinned npm inputs."""
    pty = Path(f"node_modules/node-pty/prebuilds/darwin-{arch}")
    seven = Path(f"node_modules/7zip-bin/mac/{arch}")
    manifest = json.loads((REPO / "vendor/node-runtime/manifest.json").read_bytes())
    pins = manifest["targets"][f"darwin/{arch}"]
    for base in (REPO, service_root):
        for folder in (base / pty, base / seven):
            require(all(d.is_dir() and not d.is_symlink() for d in (folder, folder.parent, folder.parent.parent)),
                    "A native Mac service package is missing or redirected.")
    evidence = []
    for relative, name, field in ((pty, "pty.node", "nodePtySha256"), (pty, "spawn-helper", "spawnHelperSha256"),
                                  (seven, "7za", "sevenZipSha256")):
        source, staged = REPO / relative / name, service_root / relative / name
        require(source.is_file() and not source.is_symlink() and
                staged.is_file() and not staged.is_symlink() and not source.samefile(staged)
                and sha(source) == sha(staged) == pins[field],
                "Installed service bytes differ from the pinned Darwin input.")
        mode = stat.S_IMODE(source.stat().st_mode) if name == "pty.node" else 0o755
        require(stat.S_IMODE(staged.stat().st_mode) == mode, "The installed Mac service file mode changed.")
        evidence.append(pins[field])
    receipt = service_root / "relai-service-runtime.json"
    require(receipt.is_file() and not receipt.is_symlink(), "Missing native Mac service receipt.")
    return (f"arch={arch} receipt={sha(receipt)} module={evidence[0]} helper={evidence[1]} "
            f"sevenZip={evidence[2]}")


def verify_mounted_archive_tool(work, service_root, arch):
    """Use the shipping extension extractor on the read-only image, not the npm checkout."""
    helper = service_root / f"node_modules/7zip-bin/mac/{arch}/7za"
    require(os.geteuid() != 0 and os.access(helper, os.X_OK) and not os.access(helper, os.W_OK),
            "The Mac archive tool must be executable without write access or elevated privileges.")
    probe = r"""
import {extractToolBundleZip, prepareBundledSevenZipExecutable} from './src/extensions/toolBundle.js';
if (prepareBundledSevenZipExecutable() !== process.argv[1]) process.exit(1);
await extractToolBundleZip(process.argv[2], process.argv[3]);
"""
    with tempfile.TemporaryDirectory(dir=work, prefix="archive-") as name:
        folder = Path(name)
        sentinel = folder / "sample.txt"
        sentinel.write_bytes(b"Rel.AI native archive test")
        archive, output = folder / "sample.7z", folder / "expanded"
        env = {"PATH": "/usr/bin:/bin", "HOME": name, "TMPDIR": name}
        run(helper, "a", "-t7z", archive, sentinel.name, cwd=folder, env=env, timeout=15)
        run(service_root / "node-runtime/node", "--input-type=module", "-e", probe,
            helper.resolve(strict=True), archive, output, cwd=service_root, env=env, timeout=20)
        extracted = output / sentinel.name
        require(list(output.iterdir()) == [extracted] and not extracted.is_symlink()
                and extracted.read_bytes() == sentinel.read_bytes(),
                "The installed Mac extension extractor did not return the expected file.")
    print(f"RELAI_MACOS_MOUNTED_7ZA=arch={arch} read-only non-root bundled-node extracted", flush=True)


def stage_service(app):
    service_root = app / SERVICE_ROOT
    require(not service_root.exists(), "The service resource root already exists before staging.")
    arch = native_node_arch()
    env = os.environ.copy()
    # Only the ordinary same-ID bundle may select the Rust scheduler. Do not
    # let an inherited release variable change the unselected candidate.
    if plistlib.loads((app / "Contents/Info.plist").read_bytes())["CFBundleIdentifier"] != "com.relai.mcp":
        env.pop("RELAI_BUILD_MACOS_RELEASE_INPUT", None)
    else:
        require(env.get("RELAI_BUILD_MACOS_RELEASE_INPUT") == "1", "Missing macOS release-input role.")
    result = run(build_node(), SERVICE_STAGER, "--destination", service_root,
                 "--platform", "darwin", "--arch", arch, env=env)
    binding = service_binding(service_root, arch)
    marker = f"RELAI_MACOS_NATIVE_SERVICE_STAGED=rust {binding}"
    require(result.stdout == marker + "\n", "The native Mac service staging receipt did not match.")
    verify_service(service_root)
    print(marker, flush=True)
    return binding


def measure_service_file(service_root, receipt, relative, limit):
    """Match an ordinary resource to its sole Rust inventory row."""
    require(isinstance(receipt.get("files"), list), "No Mac service file inventory.")
    path = service_root / relative
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and path.resolve(strict=True) == path and 0 < info.st_size <= limit,
            "Unexpected macOS service file identity.")
    data = path.read_bytes()
    digest = hashlib.sha256(data).hexdigest()
    rows = [row for row in receipt["files"] if isinstance(row, dict) and row.get("path") == relative]
    require(len(data) == info.st_size and rows == [
        {"path": relative, "sha256": digest, "bytes": len(data), "executable": False}],
        "The macOS service bytes do not match their sole receipt entry.")
    return data


def verify_runtime_build_identity(service_root, receipt, *, release_input):
    identity = "src/runtimeBuildIdentity.js"
    legacy = "src/buildProvenance.js"
    data = measure_service_file(service_root, receipt, identity, 32 * 1024)
    if not release_input:
        require(data == (REPO / identity).read_bytes()
                and measure_service_file(service_root, receipt, legacy, 32 * 1024) == (REPO / legacy).read_bytes(),
                "The unselected Mac candidate changed its runtime build identity.")
        return
    require(hashlib.sha256(data).hexdigest() == "282c42548cab42e536762f2e467f2a71a3758c4eace4ea2a1541893450fb5b33",
            "The signed Mac service changed its unavailable build identity.")
    for relative in (legacy, "build-provenance.json"):
        require(not os.path.lexists(service_root / relative)
                and all(row.get("path") != relative for row in receipt["files"] if isinstance(row, dict)),
                "The signed Mac service contains a legacy build reader or provenance receipt.")


def verify_workspace_queue(service_root, receipt, *, release_input):
    """Recheck the one registration in the Rust inventory, including mounted and installed copies."""
    def measured(relative, limit):
        return measure_service_file(service_root, receipt, relative, limit)

    module = measured(QUEUE_OWNER, 16 * 1024)
    asset = service_root / QUEUE_WASM
    if not release_input:
        require(module == (REPO / QUEUE_OWNER).read_bytes() and not os.path.lexists(asset.parent),
                "Candidate workspace admission must remain unselected.")
        return None
    wasm = measured(QUEUE_WASM, 64 * 1024)
    digest = hashlib.sha256(wasm).hexdigest()
    declaration = (b"import { createWorkspaceQueueState as native } from './nativeWorkspaceQueueState.js';\n"
                   b"export function createWorkspaceQueueState() { return native('" + digest.encode() + b"'); }\n")
    require(wasm.startswith(b"\0asm\1\0\0\0") and len(wasm) > 8 and module == declaration
            and list(asset.parent.iterdir()) == [asset],
            "The Mac release must contain only the digest-bound Rust workspace queue.")
    for relative in ("src/workspaceOperationQueue.js", "src/nativeWorkspaceQueueState.js",
                     "src/bridge/packagedProjection.js"):
        require(measured(relative, 128 * 1024) == (REPO / relative).read_bytes(),
                "The Mac release altered the workspace queue transport or loader.")
    return digest


def mutation_health_declaration(digest):
    return (b"// Selected native macOS: the legacy mutation health classifier is absent.\n"
            b"import { projectIndependentMutationHealth as independent, projectServiceMutationHealth as service }"
            b" from './bridge/diagnosticProjection.js';\n\n"
            b"const DIAGNOSTICS_SHA256 = '" + digest.encode("ascii") + b"';\n\n"
            b"export const projectIndependentMutationHealth = facts => independent(facts, DIAGNOSTICS_SHA256);\n"
            b"export const projectServiceMutationHealth = facts => service(facts, DIAGNOSTICS_SHA256);\n")


def verify_local_setup_owner(service_root, receipt, *, release_input):
    entry = measure_service_file(service_root, receipt, HTTP_CLI, 32 * 1024)
    stock = (REPO / HTTP_CLI).read_bytes()
    require(measure_service_file(service_root, receipt, NODE_LOCAL_SETUP_CLAIM, 16 * 1024)
            == (REPO / NODE_LOCAL_SETUP_CLAIM).read_bytes(),
            "The Mac bundle changed the shared state database claim import.")
    if not release_input:
        require(entry == stock and all(measure_service_file(service_root, receipt, relative, 64 * 1024)
                                       == (REPO / relative).read_bytes() for relative in NODE_LOCAL_SETUP_OWNERS),
                "The candidate changed the standalone local setup CLI or initializer modules.")
        return

    selected, count = re.subn(
        rb"(?ms)^ *// relai-package: legacy-local-setup begin\n.*?^ *// relai-package: legacy-local-setup end\n",
        b"", stock)
    require(count == 3 and entry == selected
            and not any(value in entry for value in (
                b"legacy-local-setup", b"initializeLocal", b"initializePlainLocalHttpSetup",
                b"--initialize-local", b"--fresh-work-writer", b"localSetup.js", b"localSetupOwner.js",
                b"installedPlainLocalSetup.js"))
            and not any(os.path.lexists(service_root / relative) for relative in NODE_LOCAL_SETUP_OWNERS)
            and all(row.get("path") not in NODE_LOCAL_SETUP_OWNERS for row in receipt["files"] if isinstance(row, dict)),
            "The Mac release must omit the Node local setup modules and only their private CLI route.")


def verify_connector_publish_owner(service_root, receipt, *, release_input):
    electron_http_entry = (
        b"function startHttpServer(options: HttpServerOptions = {}): RelaiHttpServer {\n"
        b"  return createHttpServer(options,false);\n"
        b"}\n\n"
    )
    electron_http_export = b"export { resolveHttpRequestTimeoutMs, startHttpServer, startStandaloneHttpServer };\n"
    for relative, expected in NODE_CONNECTOR_PUBLISH.items():
        entry = measure_service_file(service_root, receipt, relative, 64 * 1024)
        stock = (REPO / relative).read_bytes()
        if not release_input:
            require(entry == stock, "The candidate changed its standalone connector publisher.")
            continue
        selected, count = re.subn(
            rb"(?ms)^ *// relai-package: legacy-connection-publish begin\n"
            rb".*?^ *// relai-package: legacy-connection-publish end\n", b"", stock)
        if relative == "src/httpServer.ts":
            require(selected.count(electron_http_entry) == 1 and selected.count(electron_http_export) == 1,
                    "Expected the stock Electron HTTP listener and export before release selection.")
            selected = selected.replace(electron_http_entry, b"", 1).replace(
                electron_http_export, b"export { resolveHttpRequestTimeoutMs, startStandaloneHttpServer };\n", 1)
            require(not re.search(rb"\bstartHttpServer\b", selected),
                    "The native Mac release retained the Electron HTTP listener.")
        require(count == expected and entry == selected
                and not any(value in entry for value in (b"legacy-connection-publish",
                                                         b"writeConnectionProfile", b"writeLaunchEnv",
                                                         b"clearConnectionState", b"const writeProfile")),
                "The Mac release must omit only the Node connector writers and Electron-only HTTP entry.")


def verify_dashboard_bootstrap_owner(service_root, receipt, *, release_input):
    # The ordinary native Dashboard is embedded. Preserve the selected
    # standalone browser's exact token/cookie owner; do not require it to be Rust.
    expected_release_sha = {
        "src/http/auth.ts": "e956793f5276fbb9a8deb9b4be79dded27785ce8b3b9d1b9607468c574ce3db3",
        "src/http/dashboardSessions.ts": "39442893cd3dcaec4e7d3bcdceeb7b68888acf9b222766912b0aacc135a8f5d3",
    }
    for relative, digest in expected_release_sha.items():
        data = measure_service_file(service_root, receipt, relative, 4096)
        if release_input:
            require(hashlib.sha256(data).hexdigest() == digest,
                    "The native Mac release retained Electron bootstrap or changed browser dashboard admission.")
        else:
            require(data == (REPO / relative).read_bytes(),
                    "The unselected Mac candidate changed its stock dashboard bootstrap and browser owner.")


def verify_mutation_health(service_root, receipt, *, release_input):
    owner = measure_service_file(service_root, receipt, MUTATION_HEALTH_OWNER, 16 * 1024)
    stock = (REPO / MUTATION_HEALTH_OWNER).read_bytes()
    if not release_input:
        require(owner == stock, "Candidate mutation health classifier must remain unselected.")
        return None

    asset = service_root / MUTATION_HEALTH_WASM
    wasm = measure_service_file(service_root, receipt, MUTATION_HEALTH_WASM, MAX_MUTATION_HEALTH_WASM)
    digest = hashlib.sha256(wasm).hexdigest()
    declaration = mutation_health_declaration(digest)
    require(wasm.startswith(b"\0asm\1\0\0\0") and len(wasm) > 8 and owner == declaration
            and list(asset.parent.iterdir()) == [asset],
            "The Mac release must contain only the digest-bound Rust mutation health classifier.")
    for relative in MUTATION_HEALTH_HOST:
        require(measure_service_file(service_root, receipt, relative, 64 * 1024) == (REPO / relative).read_bytes(),
                "The Mac release changed the mutation health observation or its caller.")
    return digest


def verify_local_bearer(service_root, receipt, *, release_input):
    owner = measure_service_file(service_root, receipt, LOCAL_BEARER_OWNER, 16 * 1024)
    source = (REPO / LOCAL_BEARER_OWNER).read_bytes()
    unsealed = b"const LOCAL_MCP_BEARER_SHA256 = null;"
    asset = service_root / LOCAL_BEARER_WASM
    require(source.count(unsealed) == 1, "The configured local MCP bearer declaration changed.")
    if not release_input:
        require(owner == source and not os.path.lexists(asset.parent),
                "Candidate local MCP bearer verification must remain unselected.")
        return
    wasm = measure_service_file(service_root, receipt, LOCAL_BEARER_WASM, 64 * 1024)
    digest = hashlib.sha256(wasm).hexdigest().encode("ascii")
    declaration = source.replace(unsealed, b"const LOCAL_MCP_BEARER_SHA256 = '" + digest + b"';")
    require(wasm.startswith(b"\0asm\1\0\0\0") and len(wasm) > 8 and owner == declaration
            and list(asset.parent.iterdir()) == [asset],
            "The Mac release must contain only the digest-bound Rust local MCP bearer owner.")
    loader = "src/core/nativeConfiguredLocalBearer.js"
    require(measure_service_file(service_root, receipt, loader, 16 * 1024) == (REPO / loader).read_bytes(),
            "The Mac release changed the configured local MCP bearer loader.")


def verify_dashboard_catalog(service_root, receipt, *, release_input):
    surface = measure_service_file(service_root, receipt, DASHBOARD_CATALOG_OWNER, 16 * 1024)
    stock = (REPO / DASHBOARD_CATALOG_OWNER).read_bytes()
    asset = service_root / DASHBOARD_CATALOG_WASM
    if not release_input:
        require(surface == stock and not os.path.lexists(asset.parent),
                "Candidate Dashboard tool catalog must remain unselected.")
        return
    wasm = measure_service_file(service_root, receipt, DASHBOARD_CATALOG_WASM, MAX_PUBLIC_CATALOG_WASM)
    digest = hashlib.sha256(wasm).hexdigest().encode("ascii")
    # Only getToolMetadata is replaced; require the exact generated reader
    # after removing its per-build digest and retain the other stock exports.
    prefix = stock[:stock.index(b"function getToolMetadata() {")]
    suffix = stock[stock.index(b"function getToolSurfaceManifest() {"):]
    loader = surface[len(prefix):-len(suffix)]
    require(wasm.startswith(b"\0asm\1\0\0\0") and len(wasm) > 8 and list(asset.parent.iterdir()) == [asset]
            and surface.startswith(prefix) and surface.endswith(suffix) and loader.count(digest) == 1
            and hashlib.sha256(loader.replace(digest, b"0" * 64)).hexdigest()
                == "9c08b6fc42ecea404883c96fafd75f18b4823c78d25712a384ac689b53868c3b",
            "The native Mac Dashboard must use the sole sealed Rust metadata reader.")
    for relative in ("src/bridge/packagedProjection.js", "src/core/dashboard-runtime.ts", "src/http/dashboard.ts"):
        require(measure_service_file(service_root, receipt, relative, 64 * 1024) == (REPO / relative).read_bytes(),
                "The Mac Dashboard catalog changed a stock loader or handler.")


def verify_public_catalog(service_root, receipt, *, release_input):
    owner = measure_service_file(service_root, receipt, PUBLIC_CATALOG_OWNER, 4096)
    source = (REPO / PUBLIC_CATALOG_OWNER).read_bytes()
    asset = service_root / PUBLIC_CATALOG_WASM
    if not release_input:
        require(owner == source and not os.path.lexists(asset.parent)
                and measure_service_file(service_root, receipt, PUBLIC_CATALOG_RETIRED, 64 * 1024)
                    == (REPO / PUBLIC_CATALOG_RETIRED).read_bytes(),
                "Candidate public tool catalog must remain unselected.")
        return
    wasm = measure_service_file(service_root, receipt, PUBLIC_CATALOG_WASM, MAX_PUBLIC_CATALOG_WASM)
    digest = hashlib.sha256(wasm).hexdigest().encode("ascii")
    require(wasm.startswith(b"\0asm\1\0\0\0") and len(wasm) > 8 and owner != source
            and b"loadPackagedProjection('public-tool-catalog', abi" in owner
            and owner.count(b"'" + digest + b"'") == 1
            and list(asset.parent.iterdir()) == [asset]
            and not os.path.lexists(service_root / PUBLIC_CATALOG_RETIRED)
            and all(row.get("path") != PUBLIC_CATALOG_RETIRED for row in receipt["files"] if isinstance(row, dict)),
            "The Mac release must contain the digest-bound Rust public catalog without the Node compactor.")
    for relative in ("src/tools/schema.js", "src/tools/schema.ts"):
        require(measure_service_file(service_root, receipt, relative, 32 * 1024) == (REPO / relative).read_bytes(),
                "The Mac public tool catalog changed the normal SDK schema registration.")


def verify_desktop_bridges(service_root, receipt, *, release_input):
    for relative, role, limit in (
        (DESKTOP_GIT_BRIDGE, "Git bridge", 16 * 1024),
        (DESKTOP_PROJECT_BRIDGE, "Projects bridge", 16 * 1024),
        (ELECTRON_IPC_CONTRACT, "IPC registry", 32 * 1024),
        (ELECTRON_DESKTOP_OPERATIONS, "operations adapter", 16 * 1024),
        *((relative, "Windows-only Computer helper", 32 * 1024) for relative in MAC_WINDOWS_COMPUTER_HELPERS),
    ):
        if release_input:
            require(not os.path.lexists(service_root / relative)
                    and all(row.get("path") != relative for row in receipt["files"] if isinstance(row, dict)),
                    f"The native Mac release must omit the legacy desktop {role} from the bundle and receipt.")
        else:
            require(os.path.lexists(service_root / relative)
                    and measure_service_file(service_root, receipt, relative, limit)
                    == (REPO / relative).read_bytes(),
                    f"The unselected Mac candidate changed the legacy desktop {role}.")
    dispatcher = measure_service_file(service_root, receipt, DESKTOP_DISPATCH, 16 * 1024)
    if release_input:
        require(hashlib.sha256(dispatcher).hexdigest() == NATIVE_DISPATCH_SHA256,
                "The Mac release changed the native desktop operations dispatcher.")
    else:
        require(dispatcher == (REPO / DESKTOP_DISPATCH).read_bytes(),
                "The unselected Mac candidate changed the desktop operations dispatcher.")
    barrel = measure_service_file(service_root, receipt, CORE_BARREL, 4096)
    metadata = measure_service_file(service_root, receipt, CORE_PACKAGE, 4096)
    stock_barrel, stock_metadata = ((REPO / relative).read_bytes() for relative in (CORE_BARREL, CORE_PACKAGE))
    if not release_input:
        require(barrel == stock_barrel and metadata == stock_metadata,
                "The unselected Mac candidate changed the desktop operations registrations.")
        return
    expected_barrel = (b"export { createRelaiCoreRuntime } from './runtime.ts';\n"
                       b"export type { CoreShutdownResult, RelaiCoreRuntime, RelaiCoreRuntimeOptions } from './runtime.ts';\n")
    info = json.loads(stock_metadata)
    exports = info.get("exports", {})
    require(barrel == expected_barrel and stock_barrel.startswith(expected_barrel)
            and exports.pop("./desktop-operations", None) == "./desktop-operations.ts",
            "The native Mac release did not remove only the desktop operations barrel export.")
    expected_metadata = (json.dumps(info, indent=2, ensure_ascii=False) + "\n").encode("utf-8")
    require(metadata == expected_metadata,
            "The native Mac release changed the legacy desktop operations package registration.")


def verify_windows_job_artifacts(service_root, receipt, *, release_input):
    for relative in (
        "src/windows-process-job-host.exe",
        "src/windows-process-job.ps1",
        "src/windows-process-job-host.cs",
        "src/windows-process-job-host.csproj",
        "src/windows-process-job-host.manifest.json",
    ):
        if release_input:
            require(not os.path.lexists(service_root / relative)
                    and all(row.get("path") != relative for row in receipt["files"] if isinstance(row, dict)),
                    "The native Mac release must omit the Windows job inputs from the bundle and receipt.")
        else:
            require(measure_service_file(service_root, receipt, relative, 4 * 1024 * 1024)
                    == (REPO / relative).read_bytes(),
                    "The unselected Mac candidate changed the Windows job inputs.")


def service_expected_files(app, *, verify=True, release_input=False):
    service_root = app / SERVICE_ROOT
    if verify:
        verify_service(service_root)
    try:
        receipt = json.loads((service_root / "relai-service-runtime.json").read_text())
    except (OSError, ValueError, TypeError):
        raise SystemExit("The packaged service receipt is not valid JSON.") from None
    require(isinstance(receipt, dict), "The packaged service receipt is not an object.")
    verify_windows_job_artifacts(service_root, receipt, release_input=release_input)
    verify_workspace_queue(service_root, receipt, release_input=release_input)
    verify_mutation_health(service_root, receipt, release_input=release_input)
    verify_local_setup_owner(service_root, receipt, release_input=release_input)
    verify_connector_publish_owner(service_root, receipt, release_input=release_input)
    verify_dashboard_bootstrap_owner(service_root, receipt, release_input=release_input)
    verify_local_bearer(service_root, receipt, release_input=release_input)
    verify_public_catalog(service_root, receipt, release_input=release_input)
    verify_dashboard_catalog(service_root, receipt, release_input=release_input)
    verify_desktop_bridges(service_root, receipt, release_input=release_input)
    verify_runtime_build_identity(service_root, receipt, release_input=release_input)
    expected = {SERVICE_RECEIPT}
    for item in receipt.get("files", []):
        require(isinstance(item, dict) and isinstance(item.get("path"), str),
                "The packaged service receipt contains a malformed file entry.")
        relative = Path(str(item.get("path", "")))
        require(relative != Path(".") and not relative.is_absolute() and ".." not in relative.parts,
                "The packaged service receipt contains an unsafe relative path.")
        expected.add(SERVICE_ROOT / relative)
    require(expected != {SERVICE_RECEIPT}, "The packaged service receipt has no owned files.")
    return expected


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def inspect_binary(path, *, desktop=True):
    data = path.read_bytes()
    require(not any(marker in data for marker in (
        b"RELAI_NATIVE_DESKTOP_SMOKE_READY", b"RELAI_NATIVE_SINGLE_INSTANCE_RESTORED",
        b"relai-native-smoke:healthy:", b"REL_AI_DESKTOP_SMOKE_HOME"
    )), "Refusing to package an instrumented desktop binary.")
    require(run("/usr/bin/lipo", "-archs", path, capture=True).stdout.strip() == platform.machine(),
            "Packaged executable is not a Mach-O for this runner's architecture.")
    links = run("/usr/bin/otool", "-L", path, capture=True).stdout.splitlines()[1:]
    paths = [line.strip().partition(" (")[0] for line in links if line.strip()]
    webview = any(dep.startswith("/System/Library/Frameworks/WebKit.framework/") for dep in paths)
    if desktop:
        require(webview, "Packaged application has no system WKWebView linkage.")
    else:
        require(not webview and not any(
            dep.startswith(("/System/Library/Frameworks/AppKit.framework/",
                            "/System/Library/Frameworks/Cocoa.framework/",
                            "/System/Library/Frameworks/SwiftUI.framework/")) for dep in paths
        ), "Packaged stdio MCP is not headless.")
    require(all(dep.startswith(("/usr/lib/", "/System/Library/")) for dep in paths),
            "Packaged application links a non-system dependency.")
    require(not any(any(name in dep.lower() for name in ("electron", "chromium", "libnode")) for dep in paths),
            "Packaged application links a prohibited runtime.")
    for dep in sorted(paths):
        print("Mach-O linked:", dep, flush=True)


def inspect_app(app, expected_sha, expected_plist=None, *, mcp_sha, release_input=False,
                sealed=False, verify_service_resources=True):
    require(app.is_dir() and not app.is_symlink(), "Missing expected app bundle.")
    all_paths = list(app.rglob("*"))
    require(not any(p.is_symlink() or not (p.is_file() or p.is_dir()) for p in all_paths),
            "App contains a symlink or special file.")
    service_files = service_expected_files(app, verify=verify_service_resources, release_input=release_input)
    expected_files = (EXPECTED_FILES | service_files |
                      ({Path("Contents/_CodeSignature/CodeResources")} if sealed else set()))
    require({p.relative_to(app) for p in all_paths if p.is_file()} == expected_files,
            "App contains an unexpected runtime or is missing a required file.")
    executable = app / APP_BINARY
    require(os.access(executable, os.X_OK) and sha(executable) == expected_sha,
            "Exact production Mach-O was not preserved.")
    mcp = app / MCP_BINARY
    require(os.access(mcp, os.X_OK) and sha(mcp) == mcp_sha,
            "Exact canonical stdio MCP Mach-O was not preserved.")
    info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
    require(info["CFBundlePackageType"] == "APPL" and
            info["CFBundleExecutable"] == APP_BINARY.name and info["CFBundleIconFile"] == ICON.name and
            info["CFBundleIdentifier"] == ("com.relai.mcp" if release_input else "com.relai.mcp.native.candidate"),
            "App manifest does not describe the expected bundle identity.")
    if expected_plist is not None:
        require(info == expected_plist, "App manifest changed after packaging.")
    require((app / ICON).read_bytes()[:4] == b"icns", "Missing valid macOS app icon container.")
    for item in LEGAL:
        require(sha(app / "Contents/Resources" / item) == sha(REPO / item),
                "A bundled notice does not match the source.")
    return executable


def app_info(*, release_input=False):
    config = json.loads((REPO / "crates/relai-desktop/tauri.conf.json").read_text())
    product = config["productName"]
    require(product == "Rel.AI MCP" and config["identifier"] == "com.relai.mcp",
            "Recheck the candidate's product identity.")
    if release_input:
        # The bundle identity above is fixed; the version comes from the
        # application release manifest, not from the Electron build directory.
        release = json.loads((REPO / "release-manifest.json").read_text())
        require(release.get("applicationVersion") == config["version"]
                and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", config["version"]),
                "Native release-input version does not match the application release manifest.")
    return product + ".app", {
        "CFBundleName": product,
        "CFBundleDisplayName": product,
        "CFBundleIdentifier": config["identifier"] if release_input else config["identifier"] + ".native.candidate",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundleVersion": config["version"],
        "CFBundleShortVersionString": config["version"],
        "CFBundlePackageType": "APPL",
        "CFBundleExecutable": APP_BINARY.name,
        "CFBundleIconFile": ICON.name,
        "NSHighResolutionCapable": True,
    }


@contextmanager
def mounted(work, dmg=DMG):
    mount = work / "mount"
    mount.mkdir(exist_ok=False)
    run("/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
        "-mountpoint", mount, work / dmg)
    try:
        yield mount
    finally:
        run("/usr/bin/hdiutil", "detach", mount)
        mount.rmdir()


def verify_release_seal(app):
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", "--verbose=2", app)
    details = run("/usr/bin/codesign", "--display", "--verbose=4", app)
    fields = details.stdout.splitlines() + details.stderr.splitlines()
    seal = sorted(field for field in fields if field.startswith(
        ("Identifier=", "Signature=", "Signature size=", "Authority=")))
    require(seal == ["Identifier=com.relai.mcp", "Signature=adhoc"],
            "The release input is not sealed with the stock identifier and ad-hoc integrity policy.")


def stage_native_inputs(work, exact_binary, exact_mcp, desktop_sha, mcp_sha):
    require(exact_binary.name == "relai-desktop" and exact_mcp.name == "relai-mcp"
            and exact_binary.parent == exact_mcp.parent,
            "Use the two matching native Cargo release outputs.")
    arch = native_node_arch()
    result = run("cargo", "+1.95.0", "run", "--quiet", "--release", "--locked", "--offline",
                 "--manifest-path", REPO / "crates/relai-appimage-feed/Cargo.toml", "--",
                 "--mac-dmg-stage", work, exact_binary.parent, arch, desktop_sha, mcp_sha,
                 cwd=REPO, stdin=subprocess.DEVNULL)
    marker = (f"RELAI_MACOS_NATIVE_PAYLOAD_STAGED=rust arch={arch} "
              f"desktop={desktop_sha} mcp={mcp_sha} notices=3")
    require(result.stdout == marker + "\n", "The native macOS payload staging receipt did not match.")
    print(marker, flush=True)


def package(work, exact_binary, exact_mcp, *, release_input=False):
    inspect_binary(exact_binary)
    expected_sha = sha(exact_binary)
    inspect_binary(exact_mcp, desktop=False)
    mcp_sha = sha(exact_mcp)
    name, info = app_info(release_input=release_input)
    staging = work / "image"
    app = staging / name
    stage_native_inputs(work, exact_binary, exact_mcp, expected_sha, mcp_sha)
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
    run("/usr/bin/plutil", "-lint", app / "Contents/Info.plist")
    iconset = work / "RelAI.iconset"
    iconset.mkdir()
    for size in (16, 32, 128, 256, 512):
        for scale in (1, 2):
            suffix = "@2x" if scale == 2 else ""
            run("/usr/bin/sips", "-z", str(size * scale), str(size * scale),
                REPO / "public/assets/favicon.png", "--out",
                iconset / f"icon_{size}x{size}{suffix}.png", capture=True)
    run("/usr/bin/iconutil", "-c", "icns", iconset, "-o", app / ICON)
    # Bind the Rust service receipt to the image, independently of the JS
    # verifier for the pinned runtime and generic dependency closure.
    staged_binding = stage_service(app)
    inspect_app(app, expected_sha, info, mcp_sha=mcp_sha, release_input=release_input,
                verify_service_resources=False)
    dmg, volume, sealed_sha = DMG, "Rel.AI MCP Native Candidate", expected_sha
    sealed_mcp_sha = mcp_sha
    if release_input:
        # Seal only the new bundle. Preserve the ARM64 helper's linker
        # signature; apply an ad-hoc signature to the copied Intel helper.
        if native_node_arch() == "x64":
            run("/usr/bin/codesign", "--force", "--sign", "-", "--timestamp=none", app / MCP_BINARY)
        run("/usr/bin/codesign", "--verify", "--strict", app / MCP_BINARY)
        sealed_mcp_sha = sha(app / MCP_BINARY)
        run("/usr/bin/codesign", "--force", "--sign", "-", "--timestamp=none", app)
        verify_release_seal(app)
        verify_service(app / SERVICE_ROOT)
        sealed_sha = sha(app / APP_BINARY)
        volume = info["CFBundleName"]
        dmg = f"Rel.AI-MCP-{info['CFBundleShortVersionString']}-mac-{native_node_arch()}.dmg"
        inspect_app(app, sealed_sha, info, mcp_sha=sealed_mcp_sha, release_input=True, sealed=True,
                    verify_service_resources=False)
    run("/usr/bin/hdiutil", "create", "-srcfolder", staging, "-format", "UDZO",
        "-volname", volume, work / dmg)
    run("/usr/bin/hdiutil", "verify", work / dmg)
    with mounted(work, dmg) as mount:
        inspect_app(mount / name, sealed_sha, info, mcp_sha=sealed_mcp_sha,
                    release_input=release_input, sealed=release_input)
        require(service_binding(mount / name / SERVICE_ROOT, native_node_arch()) == staged_binding,
                "The mounted Mac service receipt changed after staging.")
        if release_input:
            verify_release_seal(mount / name)
            verify_service(mount / name / SERVICE_ROOT)
        verify_mounted_archive_tool(work, mount / name / SERVICE_ROOT, native_node_arch())
    if release_input:
        require(sha(exact_binary) == expected_sha and sha(exact_mcp) == mcp_sha,
                "Building the release input modified a Cargo output.")
        image_sha = sha(work / dmg)
        print(f"RELAI_MACOS_{native_node_arch().upper()}_RELEASE_INPUT_VERIFIED "
              f"id={info['CFBundleIdentifier']} signing=adhoc sourceDesktop={expected_sha} "
              f"sealedDesktop={sealed_sha} sourceMcp={mcp_sha} mcp={sealed_mcp_sha} "
              f"dmg={image_sha}", flush=True)
        return dmg, sealed_sha, sealed_mcp_sha, staged_binding, image_sha
    print(f"RELAI_MACOS_CANDIDATE_PACKAGE_VERIFIED binarySha256={expected_sha} "
          f"dmgSha256={sha(work / DMG)}", flush=True)
    print(f"RELAI_MACOS_CANDIDATE_MCP_PAYLOAD_VERIFIED arch={platform.machine()} sha256={mcp_sha}", flush=True)


def port_closed(port):
    client = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    client.settimeout(0.5)
    try:
        client.connect(("127.0.0.1", port))
        return False
    except OSError as error:
        # A refused loopback connect is the only proof that no listener owns
        # the port.  Timeout/reset/other errors remain inconclusive.
        return error.errno == errno.ECONNREFUSED
    finally:
        client.close()


def local_service_request(method, route, *, token=None, payload=None, response_limit=None):
    headers = {"Accept": "application/json, text/event-stream"}
    if token is not None:
        headers["Authorization"] = f"Bearer {token}"
    body = None
    if payload is not None:
        body = json.dumps(payload, separators=(",", ":")).encode()
        headers.update({
            "Content-Type": "application/json",
            "MCP-Method": payload["method"],
            "MCP-Protocol-Version": "2026-07-28",
        })
    connection = HTTPConnection("127.0.0.1", SERVICE_PORT, timeout=5)
    try:
        connection.request(method, route, body=body, headers=headers)
        response = connection.getresponse()
        body = response.read() if response_limit is None else response.read(response_limit + 1)
        return response.status, body
    except (HTTPException, OSError):
        return None, None
    finally:
        connection.close()


def decode_mcp_body(body):
    if not body:
        return None
    try:
        text = body.decode("utf-8").strip()
    except UnicodeDecodeError:
        return None
    data_lines = [line[5:].strip() for line in text.splitlines() if line.startswith("data:")]
    if data_lines:
        if len(data_lines) != 1:
            return None
        text = data_lines[0]
    if not text:
        return None
    try:
        return json.loads(text)
    except (ValueError, TypeError):
        return None


def direct_children(parent_pid):
    try:
        result = run("/usr/bin/pgrep", "-P", str(parent_pid))
    except subprocess.CalledProcessError as error:
        if error.returncode == 1:
            return []
        raise
    children = []
    for line in result.stdout.splitlines():
        value = line.strip()
        if value.isdecimal() and int(value) > 1:
            children.append(int(value))
    return children


def process_command(pid):
    try:
        return run("/bin/ps", "-ww", "-p", str(pid), "-o", "command=").stdout.strip()
    except subprocess.CalledProcessError:
        return ""


def process_image(pid):
    """Return the kernel-reported image for a live macOS process."""
    if platform.system() != "Darwin":
        return None
    try:
        libproc = ctypes.CDLL("/usr/lib/libproc.dylib")
        libproc.proc_pidpath.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_uint32]
        libproc.proc_pidpath.restype = ctypes.c_int
        buffer = ctypes.create_string_buffer(4096)
        length = libproc.proc_pidpath(pid, buffer, len(buffer))
        if length <= 0:
            return None
        return Path(os.fsdecode(buffer.value)).resolve(strict=False)
    except (OSError, AttributeError, ValueError):
        return None


def owned_service_children(parent_pid, node, entry, *, forbidden=None, expected_pid=None):
    node_text = str(node.resolve(strict=True))
    entry_text = str(entry.resolve(strict=True))
    node_image = node.resolve(strict=True)
    children = []
    expected_state = "not-enumerated"
    for child_pid in direct_children(parent_pid):
        image = process_image(child_pid)
        if image != node_image:
            if child_pid == expected_pid:
                expected_state = "image-unavailable" if image is None else "image-mismatch"
            continue
        command = process_command(child_pid)
        if child_pid == expected_pid:
            expected_state = "command-mismatch" if command else "command-unavailable"
        # The native owner must exec the pinned absolute Node path directly.
        # A shell, PATH-resolved node, auth bypass, or different entry is not
        # an acceptable replacement for the installed service.
        if (command.startswith(f"{node_text} ") and entry_text in command and
                "--allow-no-auth" not in command):
            require(command.endswith(" --no-profile-write"),
                    "The installed native service was not started with its existing no-profile-write restriction.")
            require(forbidden is None or forbidden not in command,
                    "The installed service exposed the synthetic bearer in its command line.")
            children.append(child_pid)
            if child_pid == expected_pid:
                expected_state = "matched"
    if expected_pid is not None and children != [expected_pid]:
        # Label only the observations already used by this fail-closed check.
        # No additional process probes, PID, command, or path reaches the log.
        matches = "multiple" if len(children) > 1 else "different" if children else "none"
        raise SystemExit(
            "The installed service changed during state verification. "
            "RELAI_MACOS_INSTALLED_SERVICE_STATE_EVIDENCE="
            f"expected-{expected_state} matches-{matches}"
        )
    return children


def verify_node_pty(node, service_root, arch):
    package = service_root / "node_modules/node-pty"
    artifact = package / f"prebuilds/darwin-{arch}/pty.node"
    binding = service_binding(service_root, arch)
    probe = r"""
const p=require(process.argv[1]);
if(typeof p.spawn !== 'function')process.exit(1);
let finished=false;
const terminal=p.spawn('/bin/sh',['-c','printf RELAI_NODE_PTY_SPAWN_OK'],{
  name:'xterm',cols:80,rows:24,cwd:process.cwd(),env:{PATH:'/usr/bin:/bin',HOME:process.cwd()}
});
const finish=code=>{if(finished)return;finished=true;try{terminal.kill();}catch{};process.exit(code);};
const timer=setTimeout(()=>finish(1),5000);
let tail='';
terminal.onData(data=>{
  tail=(tail+data).slice(-1024);
  if(tail.includes('RELAI_NODE_PTY_SPAWN_OK')){
    clearTimeout(timer);
    const loaded=Object.keys(require.cache).filter(file=>file.endsWith('/pty.node'));
    finish(loaded.length===1 && loaded[0]===process.argv[2] ? 0 : 1);
  }
});
"""
    try:
        run(node, "-e", probe, package, artifact.resolve(strict=True), cwd=service_root,
            env={"PATH": "/usr/bin:/bin", "HOME": str(service_root)}, timeout=8)
    except subprocess.SubprocessError:
        raise SystemExit("The pinned macOS Node runtime could not load and spawn through node-pty.") from None
    require(service_binding(service_root, arch) == binding, "The installed Mac service changed during PTY spawn.")
    print(f"RELAI_MACOS_INSTALLED_PTY_RECEIPT={binding}", flush=True)
    print("RELAI_MACOS_INSTALLED_NODE_PTY=loaded-and-spawned-by-bundled-node", flush=True)


def classify_desktop_setup(log_path):
    # The Rust supervisor does not forward arbitrary child stderr on Mac.
    # Only the two pre-existing desktop captures can contain this outer
    # Tauri setup failure. Do not send any captured bytes to CI logs.
    limit = 16 * 1024
    try:
        with open(log_path, "rb", opener=lambda path, flags: os.open(
                path, flags | os.O_NOFOLLOW | os.O_NONBLOCK)) as log:
            if not stat.S_ISREG(os.fstat(log.fileno()).st_mode):
                return "unknown", None, None
            captured = log.read(limit + 1)
    except OSError:
        return "unknown", None, None
    prefix = b"Failed to setup app: error encountered during setup hook: "
    if len(captured) > limit or not captured.endswith(b"\n") or captured.count(prefix) != 1:
        return "unknown", None, None
    failures = {
        b"HTTP service could not start": "child-spawn-failed",
        b"HTTP service exited before becoming ready": "child-exited-before-ready",
        b"HTTP service did not become ready": "child-ready-deadline",
        b"HTTP service readiness monitor stopped": "readiness-monitor-stopped",
        b"HTTP service health check failed": "owner-health-check-failed",
    }
    lines = captured.split(b"\n")
    for line in lines:
        if line.startswith(prefix):
            setup = failures.get(line[len(prefix):], "unknown")
            break
    else:
        return "unknown", None, None
    probe = outcome = None
    marker = b"RELAI_MACOS_SERVICE_OWNER_HEALTH_PROBE="
    if setup == "owner-health-check-failed" and captured.count(marker) == 1:
        line = next((line[len(marker):] for line in lines if line.startswith(marker)), b"")
        detail = re.fullmatch(
            rb"(not-probed|health|unauthenticated-mcp|authenticated-mcp)"
            rb"(?: last-outcome=(not-probed|no-address|connect-refused|connect-timeout|connect-error"
            rb"|write-error|read-timeout|read-error|response-eof|status-unparsed|unexpected-status))?",
            line,
        )
        if detail:
            probe = detail[1].decode("ascii")
            outcome = detail[2].decode("ascii") if detail[2] is not None else None
    return setup, probe, outcome


def report_service_startup_evidence(desktop_process, *, bundled_observed,
                                    authenticated_ready, category, phase,
                                    last_health, desktop_log):
    # This runs only after the original bounded readiness window.  Popen.poll()
    # is a passive one-shot observation; no polling or proof branch is changed.
    if desktop_process is None:
        desktop = "unknown"
    else:
        desktop = "exited" if desktop_process.poll() is not None else "alive"
    bundled = "observed" if bundled_observed else "not-observed"
    readiness = "reached" if authenticated_ready else "not-reached"
    setup, probe, outcome = ("not-captured", None, None) if desktop_log is None else (
        classify_desktop_setup(desktop_log) if desktop == "exited" else ("unknown", None, None))
    probe_detail = f" owner-health-probe={probe}" if probe else ""
    if outcome:
        probe_detail += f" owner-health-last-outcome={outcome}"
    raise SystemExit(
        "The installed desktop did not start its exact bundled local service. "
        "RELAI_MACOS_INSTALLED_SERVICE_STARTUP_EVIDENCE="
        f"desktop-{desktop} bundled-process-{bundled} "
        f"authenticated-readiness-{readiness} category-{category} "
        f"phase={phase} last-health={last_health} desktop-setup={setup}{probe_detail}"
    )


def prove_owned_http_service(parent_pid, node, entry, service_root, arch, token,
                             *, phase, desktop_process=None, selected_bearer=False, desktop_log=None):
    deadline = time.monotonic() + 35
    bundled_observed = False
    authenticated_ready = False
    category = "bundled-process-not-observed"
    last_health = "not-probed"
    while time.monotonic() < deadline:
        if parent_pid <= 1:
            category = "desktop-exited-before-readiness"
            break
        children = owned_service_children(parent_pid, node, entry, forbidden=token)
        if len(children) > 1:
            raise SystemExit("The installed desktop started more than one bundled local service.")
        if len(children) == 1:
            bundled_observed = True
            category = "bundled-process-not-health-ready"
            health_status, health_body = local_service_request("GET", "/health")
            health = decode_mcp_body(health_body)
            if health_status == 200 and isinstance(health, dict) and health.get("auth") == "bearer":
                authenticated_ready = True
                category = "authenticated-readiness-reached"
                discovery = {
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "server/discover",
                    "params": {"_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                        "io.modelcontextprotocol/clientInfo": {
                            "name": "native-installed-mac-fixture", "version": "1.0.0"
                        },
                        "io.modelcontextprotocol/clientCapabilities": {},
                    }},
                }
                denied_status, _ = local_service_request("POST", "/mcp", payload=discovery)
                require(denied_status == 401,
                        "The installed macOS service accepted an unauthenticated MCP request.")
                if selected_bearer:
                    wrong_token = token[:-1] + ("a" if token[-1] != "a" else "b")
                    wrong_status, _ = local_service_request("POST", "/mcp", token=wrong_token, payload=discovery)
                    require(wrong_status == 401, "The installed Rust bearer route accepted the wrong credential.")
                admitted_status, admitted_body = local_service_request(
                    "POST", "/mcp", token=token, payload=discovery)
                result = decode_mcp_body(admitted_body)
                require(admitted_status == 200 and isinstance(result, dict) and result.get("id") == 1 and
                        isinstance(result.get("result"), dict) and
                        isinstance(result["result"].get("capabilities"), dict) and
                        "tools" in result["result"]["capabilities"],
                        "The installed macOS service did not complete authorized MCP discovery.")
                verify_node_pty(node, service_root, arch)
                print("RELAI_MACOS_INSTALLED_NATIVE_SERVICE=owned-bundled-node "
                      "bearer-required mcp-discover", flush=True)
                return children[0]
            # Report only the latest existing observation; a missing response
            # does not distinguish a refused socket, timeout, or invalid HTTP.
            if health_status is None:
                last_health = "no-http-response"
            elif health_status != 200:
                last_health = "non-200-http"
            elif not isinstance(health, dict):
                last_health = "invalid-health-body"
            else:
                last_health = "not-bearer-health"
        time.sleep(0.2)
    report_service_startup_evidence(
        desktop_process,
        bundled_observed=bundled_observed,
        authenticated_ready=authenticated_ready,
        category=category,
        phase=phase,
        last_health=last_health,
        desktop_log=desktop_log,
    )


def prove_owned_public_catalog(parent, service, node, entry, service_root, token, env):
    # Compare with the same stock projection used by the npm and Debian
    # protocol gates. No schema data or credentials appear in the evidence.
    program = """
import {pathToFileURL} from 'node:url';
import {getPublicToolSchemas} from './src/tools/schema.js';
const installed = await import(pathToFileURL(process.argv[1] + '/src/tools/schema.js'));
const expected = getPublicToolSchemas(), owned = installed.getPublicToolSchemas();
const reference = JSON.stringify(expected);
if (!Array.isArray(expected) || !expected.length || expected.length > 64
    || Buffer.byteLength(reference) > 64 * 1024
    || installed.getPublicToolSchemas() !== owned
    || JSON.stringify(owned) !== reference) process.exit(1);
process.stdout.write(reference);
"""
    measured = run(node, "--input-type=module", "--eval", program, service_root,
                   env=env, cwd=REPO, stdin=subprocess.DEVNULL, timeout=12).stdout
    catalog_bytes = len(measured.encode("utf-8"))
    require(2 < catalog_bytes <= MAX_PUBLIC_CATALOG_JSON, "The expected Mac tool catalog exceeds its bound.")
    expected = decode_mcp_body(measured.encode("utf-8"))
    require(isinstance(expected, list) and 0 < len(expected) <= 64,
            "The expected Mac tool catalog is unavailable.")
    payload = {"jsonrpc": "2.0", "id": 3101, "method": "tools/list", "params": {"_meta": {
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientInfo": {"name": "native-installed-mac-fixture", "version": "1.0.0"},
        "io.modelcontextprotocol/clientCapabilities": {},
    }}}
    # Allow only the bounded ordered catalog plus the JSON-RPC/SSE envelope.
    limit = MAX_PUBLIC_CATALOG_JSON + 4096
    denied, _ = local_service_request("POST", "/mcp", payload=payload, response_limit=limit)
    require(denied == 401, "The app-owned Mac tool catalog accepted an unauthenticated request.")
    status, body = local_service_request("POST", "/mcp", token=token, payload=payload, response_limit=limit)
    require(status == 200 and body and len(body) <= limit,
            "The app-owned Mac tool catalog did not return a bounded authenticated response.")
    message = decode_mcp_body(body)
    require(isinstance(message, dict) and message.get("id") == 3101 and "error" not in message
            and isinstance(message.get("result"), dict) and isinstance(message["result"].get("tools"), list)
            and json.dumps(message["result"]["tools"], sort_keys=True) == json.dumps(expected, sort_keys=True)
            and owned_service_children(parent, node, entry, forbidden=token) == [service],
            "The app-owned Mac HTTP catalog differs from the exact ordered public schema.")
    return catalog_bytes, len(expected)


def prove_owned_dashboard_browser_session(token, expected_tools, *, port=SERVICE_PORT):
    """Use only the disposable saved-profile bearer against the existing loopback child."""
    require(re.fullmatch(r"[0-9a-f]{64}", token), "Expected a disposable dashboard bearer fixture.")

    def request(path, *, cookie=None):
        headers = {"Cookie": cookie} if cookie is not None else {}
        connection = HTTPConnection("127.0.0.1", port, timeout=5)
        try:
            connection.request("GET", path, headers=headers)
            response = connection.getresponse()
            if path == "/api/tools" and cookie is not None:
                require(response.status == 200 and response.read(MAX_PUBLIC_CATALOG_JSON + 2) == expected_tools + b"\n",
                        "The app-owned Dashboard did not return the complete, ordered stock tool metadata.")
            return response.status, response.getheader("Set-Cookie")
        except (HTTPException, OSError):
            raise SystemExit("The installed browser dashboard did not answer its private probe.") from None
        finally:
            connection.close()

    # A request presenting the removed launcher input must not mint a new
    # session even when paired with the otherwise valid fixture bearer.
    for path in ("/dashboard", "/dashboard?bootstrap=retired&token=" + token,
                 "/api/onboarding/status?token=" + token, "/api/tools", "/api/tools?token=" + token):
        require(request(path) == (401, None),
                "The installed browser dashboard admitted an unauthorized session request.")
    status, cookie = request("/dashboard?token=" + token)
    require(status == 200 and isinstance(cookie, str) and len(cookie) < 256 and re.fullmatch(
                r"relai_dashboard_session=[A-Za-z0-9_-]{43}; HttpOnly; SameSite=Strict; Path=/; Max-Age=43200",
                cookie),
            "The installed browser dashboard did not preserve its local token-to-cookie session.")
    require(request("/api/onboarding/status", cookie=cookie.split(";", 1)[0])[0] == 200,
            "The installed browser dashboard did not accept its own session cookie.")
    request("/api/tools", cookie=cookie.split(";", 1)[0])


def prove_dashboard_catalog_owner_withheld(work, node, service_root, env):
    """The stopped disposable service must not regenerate the catalog in Node."""
    asset = service_root / DASHBOARD_CATALOG_WASM
    held = work / "withheld-dashboard-tool-catalog.wasm"
    require(not os.path.lexists(held) and port_closed(SERVICE_PORT),
            "Expected a stopped disposable Mac service before the Dashboard owner-loss check.")
    original = asset.lstat()
    asset.rename(held)
    try:
        program = """
import assert from 'node:assert/strict';
import { getToolMetadata } from './src/tools/surface.js';
assert.throws(() => getToolMetadata(), {message:'Installed dashboard tool catalog unavailable.'});
"""
        run(node, "--input-type=module", "--eval", program, cwd=service_root, env=env,
            stdin=subprocess.DEVNULL, timeout=12)
    finally:
        held.rename(asset)
    require(os.path.samestat(original, asset.lstat()),
            "The installed Mac Dashboard owner changed during restoration.")


def prove_local_bearer_owner_withheld(work, node, entry, service_root, env):
    """Use only the stopped disposable install; the original sealed DMG is never altered."""
    asset = service_root / LOCAL_BEARER_WASM
    held = work / "withheld-local-mcp-bearer.wasm"
    require(not os.path.lexists(held) and port_closed(SERVICE_PORT),
            "Expected a stopped disposable Mac service before the bearer owner-loss check.")
    original = asset.lstat()
    asset.rename(held)
    try:
        result = subprocess.run([node, entry, "--host", "127.0.0.1", "--no-profile-write"],
                                cwd=service_root, env=env, stdin=subprocess.DEVNULL,
                                capture_output=True, timeout=8)
        diagnostic = b"[rel-ai-mcp-http] fatal: Error: Installed local MCP bearer owner unavailable."
        require(result.returncode == 1 and not result.stdout
                and len(result.stderr) <= 16 * 1024 and diagnostic in result.stderr.splitlines()
                and port_closed(SERVICE_PORT),
                "The installed Mac HTTP launcher did not fail closed without the Rust bearer owner.")
    finally:
        held.rename(asset)
    require(os.path.samestat(original, asset.lstat()),
            "The installed Mac bearer file changed identity during restoration.")


def service_process_alive(pid, node, entry):
    if process_image(pid) != node.resolve(strict=True):
        return False
    command = process_command(pid)
    return command.startswith(f"{node.resolve(strict=True)} ") and str(entry.resolve(strict=True)) in command


def wait_service_stopped(node, entry, service_pid):
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        # The app exits before its child is necessarily reaped, so retain the
        # observed PID and inspect that exact process after normal Close.  The
        # parent-child query alone would falsely pass after reparenting.
        if not service_process_alive(service_pid, node, entry) and port_closed(SERVICE_PORT):
            print("RELAI_MACOS_INSTALLED_NATIVE_SERVICE_DRAIN=child-gone port-released", flush=True)
            return
        time.sleep(0.2)
    raise SystemExit("The normal macOS desktop close did not release its bundled service and loopback port.")


def developer_git_identity():
    # The /usr/bin launcher can prompt for an installation. Inspect only the
    # already-installed CLT executable, never PATH or an active Xcode override.
    try:
        for item in reversed(DEVELOPER_GIT.parents):
            meta = item.lstat()
            require(stat.S_ISDIR(meta.st_mode) and meta.st_uid == 0 and not meta.st_mode & 0o022,
                    "Hosted developer tool root is not a trusted directory.")
        meta = DEVELOPER_GIT.lstat()
        require(stat.S_ISREG(meta.st_mode) and meta.st_uid == 0 and not meta.st_mode & 0o6022
                and os.access(DEVELOPER_GIT, os.X_OK), "Hosted developer Git is not a trusted executable.")
        with DEVELOPER_GIT.open("rb") as binary:
            require(binary.read(4) in (b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"),
                    "Hosted developer Git is not a native executable.")
        return meta.st_dev, meta.st_ino, meta.st_ctime_ns, sha(DEVELOPER_GIT)
    except OSError:
        raise SystemExit("The hosted fixed developer Git is unavailable.") from None


def completed_desktop_actions(log_path, marker):
    with log_path.open("rb") as output:
        evidence = output.read(64 * 1024 + 1)
    require(len(evidence) <= 64 * 1024, "Cannot bound installed native action evidence.")
    lines = evidence.split(b"\n")[:-1]
    occurrences = lines.count(marker)
    require(evidence.count(marker) == occurrences, "The installed app emitted ambiguous native action evidence.")
    return occurrences


def completed_git_checks(log_path):
    return completed_desktop_actions(log_path, GIT_CHECKED)


def prove_installed_project_folder(child, probe, log_path):
    require(child.poll() is None and completed_desktop_actions(log_path, PROJECT_FOLDER_ACCEPTED) == 0,
            "The installed app is not ready for its configured project folder check.")
    proof = run(*probe, str(child.pid), "project-folder", timeout=55)
    require(proof.stdout.strip() == "RELAI_MACOS_INSTALLED_PROJECT_FOLDER_PRESSED",
            "The installed app did not supply the expected Projects AX evidence.")
    deadline = time.monotonic() + 10
    while True:
        completed = completed_desktop_actions(log_path, PROJECT_FOLDER_ACCEPTED)
        require(child.poll() is None and completed <= 1 and time.monotonic() < deadline,
                "The native project folder opener did not accept exactly one selected project.")
        if completed == 1:
            return
        time.sleep(0.1)


def prove_installed_git_and_close(child, probe, log_path, identity):
    def press(expected, *mode):
        require(child.poll() is None, "The installed app exited during the Git check.")
        proof = run(*probe, str(child.pid), *mode, timeout=55)
        require(proof.stdout.strip() == expected, "The installed app did not supply the expected AX evidence.")

    def wait_completed(count):
        deadline = time.monotonic() + 10
        while True:
            found = completed_git_checks(log_path)
            require(child.poll() is None and found <= count and time.monotonic() < deadline,
                    "The installed Git check did not complete exactly once per action.")
            if found == count:
                return
            time.sleep(0.1)

    press("RELAI_MACOS_INSTALLED_PROJECTS_VERIFIED")
    require(completed_git_checks(log_path) == 0, "The desktop ran a Git check before Troubleshooting.")
    press("RELAI_MACOS_INSTALLED_GIT_OPENED", "git-open")
    wait_completed(1)
    require(developer_git_identity() == identity, "The developer Git changed during the check.")
    try:
        observed = subprocess.run([DEVELOPER_GIT, "--version"], cwd="/", env={}, stdin=subprocess.DEVNULL,
                                  capture_output=True, timeout=3)
    except OSError:
        raise SystemExit("The hosted developer Git could not be observed.") from None
    matched = re.fullmatch(rb"(git version [0-9]{1,4}\.[0-9]{1,4}\.[0-9]{1,4}(?:\.(?:rc)?[0-9]{1,4})?)"
                           rb" \(Apple Git-[0-9]{1,4}(?:\.[0-9]{1,4}){0,2}\)\n", observed.stdout)
    require(observed.returncode == 0 and not observed.stderr and matched,
            "The hosted developer Git did not supply an exact version.")
    expected = matched[1].decode("ascii")
    press("RELAI_MACOS_INSTALLED_GIT_RECHECK_PRESSED", "git-again", expected)
    wait_completed(2)
    press("RELAI_MACOS_INSTALLED_GIT_VERIFIED_AND_CLOSED", "git-close", expected)


def prove_node_local_setup_absent(node, entry, env, home, state):
    require(not os.path.lexists(state), "The disposable bootstrap refusal fixture is not pristine.")
    for flag in ("--initialize-local", "--fresh-work-writer"):
        attempt = subprocess.run([node, entry, flag], cwd=home, env=env,
                                 stdin=subprocess.DEVNULL, capture_output=True, timeout=8, check=False)
        expected = f"error: unknown option '{flag}'".encode("ascii")
        require(attempt.returncode == 1 and not attempt.stdout and len(attempt.stderr) < 16 * 1024
                and attempt.stderr.splitlines()[:1] == [expected]
                and not os.path.lexists(state) and port_closed(SERVICE_PORT),
                "The installed Mac HTTP CLI did not refuse a retired bootstrap flag without changing state.")


# Keep the original AX-to-initial-files window. Once Rust publishes its
# private config/credential pair, its child may take READY_TIMEOUT (60 s)
# plus HEALTH_TIMEOUT (3 s). Round up for the owner/probe polling interval.
PRISTINE_PAIR_TIMEOUT = 25
PRISTINE_SERVICE_TIMEOUT = 64


def wait_for_pristine_connector_profile(child, config, credentials, profile, node, entry):
    def private_file(path):
        try:
            info = path.lstat()
        except FileNotFoundError:
            return False
        return stat.S_ISREG(info.st_mode) and info.st_mode & 0o777 == 0o600 and info.st_uid == os.getuid()

    deadline = time.monotonic() + PRISTINE_PAIR_TIMEOUT
    pair_observed = False
    while not profile.is_file():
        alive = child.poll() is None
        now = time.monotonic()
        if not alive or now >= deadline:
            desktop = "alive" if alive else "exited"
            pair = "observed" if pair_observed else "not-observed"
            bundled = "not-probed"
            if alive and pair_observed:
                children = owned_service_children(child.pid, node, entry)
                bundled = "multiple" if len(children) > 1 else "observed" if children else "not-observed"
            raise SystemExit(
                "The installed app did not write a pristine connector profile after Start. "
                "RELAI_MACOS_PRISTINE_START_EVIDENCE="
                f"desktop-{desktop} initial-pair-{pair} bundled-process-{bundled}"
            )
        if not pair_observed and private_file(config) and private_file(credentials):
            # Files were absent before the owned dashboard's AX press.
            # Do not grant the supervisor budget for an unobserved Start.
            pair_observed = True
            deadline = now + PRISTINE_SERVICE_TIMEOUT
        time.sleep(0.2)


def prove_pristine_local_setup(work, executable, service_root, probe, *, release_input):
    home = (work / "pristine-profile").resolve()
    home.mkdir(mode=0o700)
    tmp = home / "tmp"
    tmp.mkdir(mode=0o700)
    state = home / ".rel-ai-mcp"
    config, credentials, profile = (state / name for name in ("config.json", ".env", "connection.json"))
    env = {
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
        "HOME": str(home),
        "TMPDIR": str(tmp),
        "REL_AI_MCP_CONFIG": str(config),
        "REL_AI_MCP_STATE_DIR": str(state),
    }
    service_node = service_root / "node-runtime/node"
    service_entry = service_root / "bin/rel-ai-mcp-http.js"
    require(port_closed(SERVICE_PORT), "The disposable pristine service port is already occupied.")
    if release_input:
        prove_node_local_setup_absent(service_node, service_entry, env, home, state)
    log_path = work / "pristine-stderr.log"
    with log_path.open("w") as app_log:
        child = subprocess.Popen([executable], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                 stdout=app_log, stderr=subprocess.STDOUT)
        try:
            ready = run(*probe, str(child.pid), "start-ready", timeout=45)
            require(ready.stdout.strip() == "RELAI_MACOS_PRISTINE_START_VISIBLE",
                    "The pristine installed app did not show Start local service.")
            require(port_closed(SERVICE_PORT) and
                    not any(os.path.lexists(path) for path in (config, credentials, profile)),
                    "The pristine macOS launch wrote local setup files or started a listener before consent.")
            start = run(*probe, str(child.pid), "start-local", timeout=45)
            require(start.stdout.strip() == "RELAI_MACOS_PRISTINE_START_PRESSED",
                    "The installed macOS app did not accept its native Start action.")
            wait_for_pristine_connector_profile(child, config, credentials, profile,
                                                service_node, service_entry)
            for path in (config, credentials, profile):
                require(path.is_file() and not path.is_symlink() and path.stat().st_mode & 0o777 == 0o600,
                        "The installed local setup did not create private regular files.")
            saved = json.loads(profile.read_text())
            require(saved.get("host") == "127.0.0.1" and saved.get("port") == SERVICE_PORT and
                    saved.get("configPath") == str(config) and not saved.get("tunnelId"),
                    "The installed local setup did not record the owned loopback service.")
            if release_input:
                require(saved == {"host": "127.0.0.1", "port": SERVICE_PORT, "tunnelId": "",
                                  "tunnelProvider": "openai-secure-mcp", "configPath": str(config)},
                        "The connector profile was not the native first-run publication.")
                controls = {path: (path.lstat(), sha(path)) for path in (config, credentials, profile)}

                def verify_pristine_controls():
                    for path, (info, digest) in controls.items():
                        current = path.lstat()
                        require(os.path.samestat(current, info) and current.st_mode == info.st_mode
                                and current.st_uid == info.st_uid and sha(path) == digest,
                                "Native local-service controls replaced or changed a saved file.")
                    require(not any(os.path.lexists(path.with_name(path.name + ".bak"))
                                    for path in (credentials, profile)),
                            "Native local-service controls backed up connection data.")

                verify_pristine_controls()
            secret = credentials.read_text()
            match = re.search(r'^REL_AI_MCP_TOKEN="?([A-Za-z0-9_-]{43})"?$', secret, re.M)
            require(match is not None and "REL_AI_MCP_LOCAL_ONLY=1" in secret.splitlines(),
                    "The installed local setup did not save a private local-only bearer.")
            service_pid = prove_owned_http_service(child.pid, service_node, service_entry, service_root,
                                                   native_node_arch(), match[1], phase="pristine",
                                                   desktop_process=child, selected_bearer=release_input,
                                                   desktop_log=log_path)
            if release_input:
                stop = run(*probe, str(child.pid), "stop-local", timeout=45)
                require(stop.stdout.strip() == "RELAI_MACOS_PRISTINE_STOP_PRESSED",
                        "The installed macOS app did not accept native Stop.")
                wait_service_stopped(service_node, service_entry, service_pid)
                require(child.poll() is None, "Native Stop must leave the dashboard open.")
                verify_pristine_controls()
                ready = run(*probe, str(child.pid), "start-ready", timeout=45)
                require(ready.stdout.strip() == "RELAI_MACOS_PRISTINE_START_VISIBLE",
                        "The drained native app did not return to Start.")
                restarted = run(*probe, str(child.pid), "start-local", timeout=45)
                require(restarted.stdout.strip() == "RELAI_MACOS_PRISTINE_START_PRESSED",
                        "The drained native app did not admit a normal restart.")
                service_pid = prove_owned_http_service(child.pid, service_node, service_entry, service_root,
                                                       native_node_arch(), match[1], phase="pristine-restart",
                                                       desktop_process=child, selected_bearer=True, desktop_log=log_path)
                verify_pristine_controls()
            closed = run(*probe, str(child.pid), "close-running", timeout=45)
            require(closed.stdout.strip() == "RELAI_MACOS_PRISTINE_RUNNING_AND_CLOSED" and
                    child.wait(timeout=12) == 0,
                    "The installed macOS app did not show Running and close normally.")
            wait_service_stopped(service_node, service_entry, service_pid)
            if release_input:
                verify_pristine_controls()
            require(completed_git_checks(log_path) == 0, "Pristine local setup performed an unsolicited Git check.")
            with log_path.open("rb") as output:
                owner_marker = b"[relai-desktop] pristine local setup committed by Rust"
                require(output.read(64 * 1024).splitlines().count(owner_marker) == 1,
                        "The installed macOS app did not use its Rust first-run transaction.")
        except subprocess.CalledProcessError as error:
            report_ax_error(error)
            raise SystemExit(f"Installed pristine WKWebView evidence failed (AX exit {error.returncode}).") from None
        finally:
            if child.poll() is None:
                # Failure cleanup only; success always uses the native Close button.
                child.kill()
                child.wait(timeout=5)
    print("RELAI_MACOS_INSTALLED_PRISTINE_LOCAL_SETUP=explicit-start rust-bootstrap bearer-required exit=0",
          flush=True)
    if release_input:
        print(f"RELAI_MACOS_INSTALLED_NODE_LOCAL_SETUP=absent arch={native_node_arch()} "
              f"entrySha256={sha(service_entry)} node-flags-refused no-profile-writes rust-start-preserved "
              "initializer-modules-absent shared-state-claim-retained",
              flush=True)
        print(f"RELAI_MACOS_INSTALLED_NATIVE_SERVICE_CONTROL=rust arch={native_node_arch()} "
              "native-stop drained same-bearer-restart native-close connector-and-credentials-unchanged "
              "electron-logout-handler-absent", flush=True)


def inspect_electron_stock_bundle(bundle, version, description):
    require(bundle.is_dir() and not bundle.is_symlink(), f"Missing {description} macOS bundle.")
    info = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())
    require(info.get("CFBundleIdentifier") == "com.relai.mcp"
            and info.get("CFBundleShortVersionString") == version
            and info.get("CFBundleExecutable") == "Rel.AI MCP"
            and (bundle / "Contents/Resources/app.asar").is_file()
            and (bundle / "Contents/Frameworks/Electron Framework.framework").is_dir(),
            f"The {description} macOS disk image does not contain the expected Electron release.")
    executable = bundle / "Contents/MacOS/Rel.AI MCP"
    require(executable.is_file() and not executable.is_symlink(),
            f"The {description} Electron executable is not a regular file.")
    # cctools lipo consumes every argument after -verify_arch as an
    # architecture name; the input file must precede that option.
    run("/usr/bin/lipo", executable, "-verify_arch", platform.machine())
    return sha(executable)


def install_public_latest_mac_fixture(work, app):
    arch = native_node_arch()
    dmg_name = f"Rel.AI-MCP-{PUBLIC_MAC_VERSION}-mac-{arch}.dmg"
    metadata = work / f"latest-mac-{PUBLIC_MAC_VERSION}.yml"
    run("/usr/bin/curl", "--fail", "--silent", "--show-error", "--location",
        "--proto", "=https", "--proto-redir", "=https", "--max-time", "60",
        "--max-filesize", "16384", "--output", metadata,
        f"{PUBLIC_MAC_RELEASE}/latest-mac.yml", timeout=70)
    require(metadata.is_file() and not metadata.is_symlink() and sha(metadata) == PUBLIC_MAC_METADATA_SHA,
            "The public macOS metadata did not match its pinned published checksum.")
    metadata_text = metadata.read_text()
    for expected in (
        f"version: {PUBLIC_MAC_VERSION}",
        f"  - url: {dmg_name}",
        f"    sha512: {PUBLIC_MAC_DMG_SHA512[arch]}",
        f"    size: {PUBLIC_MAC_DMG_SIZE[arch]}",
    ):
        require(expected in metadata_text,
                "The public macOS metadata does not describe the pinned architecture artifact.")
    # Keep the public predecessor beside, not over, the native release DMG
    # created by package(). Both are 1.3.0 architecture-named archives.
    dmg = work / f"public-{dmg_name}"
    run("/usr/bin/curl", "--fail", "--silent", "--show-error", "--location",
        "--proto", "=https", "--proto-redir", "=https", "--max-time", "240",
        "--max-filesize", "230000000", "--output", dmg,
        f"{PUBLIC_MAC_RELEASE}/{dmg_name}", timeout=250)
    require(dmg.is_file() and not dmg.is_symlink()
            and dmg.stat().st_size == PUBLIC_MAC_DMG_SIZE[arch]
            and sha(dmg) == PUBLIC_MAC_DMG_SHA[arch],
            "The public macOS disk image did not match its pinned published archive.")
    with mounted(work, dmg.name) as mount:
        public_app = mount / app.name
        stock_sha = inspect_electron_stock_bundle(public_app, PUBLIC_MAC_VERSION, "public latest")
        # Never launch or register the public archive. Copy it only into the
        # existing private profile before the native replacement operation.
        run("/usr/bin/ditto", public_app, app)
    require(inspect_electron_stock_bundle(app, PUBLIC_MAC_VERSION, "public latest") == stock_sha,
            "The public executable changed during private fixture copy.")
    metadata.unlink()
    dmg.unlink()
    print(f"RELAI_MACOS_PUBLIC_LATEST_STOCK=version={PUBLIC_MAC_VERSION} arch={arch} "
          f"sha256={PUBLIC_MAC_DMG_SHA[arch]} profile=private same-id no-launch electron-legacy",
          flush=True)
    return stock_sha


def install_mac_stock_fixture(work, app):
    arch = native_node_arch()
    dmg_name = f"Rel.AI-MCP-{STOCK_VERSION}-mac-{arch}.dmg"
    dmg = work / dmg_name
    run("/usr/bin/curl", "--fail", "--silent", "--show-error", "--location",
        "--proto", "=https", "--proto-redir", "=https", "--max-time", "180",
        "--max-filesize", "230000000", "--output", dmg, f"{STOCK_RELEASE}/{dmg_name}",
        timeout=190)
    require(dmg.is_file() and not dmg.is_symlink() and sha(dmg) == STOCK_DMG_SHA[arch],
            "The historical macOS disk image did not match its pinned published checksum.")

    with mounted(work, dmg_name) as mount:
        stock_sha = inspect_electron_stock_bundle(mount / app.name, STOCK_VERSION, "historical")
        run("/usr/bin/ditto", mount / app.name, app)
    require(inspect_electron_stock_bundle(app, STOCK_VERSION, "historical") == stock_sha,
            "The historical executable changed during copy.")
    dmg.unlink()
    return stock_sha


def check_saved_service_state(roots, controls, selected=None):
    """Check private database placement by header only, never profile data or SQLite rows."""
    database = "durable-state.sqlite"
    observed = None
    try:
        for root, identity in roots.items():
            directory = os.open(root, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
            try:
                info = os.fstat(directory)
                require(os.path.samestat(info, identity) and info.st_uid == os.geteuid()
                        and stat.S_IMODE(info.st_mode) == 0o700, "Saved service fixture root changed.")
                names = os.listdir(directory)
                if root != controls:
                    require(not {".env", "config.json", "connection.json"}.intersection(names),
                            "Service controls appeared outside the selected profile.")
                if root != selected:
                    require(not any(name.startswith(database) for name in names),
                            "Durable state appeared in an unselected root.")
                    continue
                before = os.stat(database, dir_fd=directory, follow_symlinks=False)
                require(stat.S_ISREG(before.st_mode), "Expected a regular durable state database.")
                descriptor = os.open(database, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=directory)
                with os.fdopen(descriptor, "rb", buffering=0) as opened:
                    meta = os.fstat(opened.fileno())
                    observed = (meta.st_dev, meta.st_ino)
                    require(observed == (before.st_dev, before.st_ino) and stat.S_ISREG(meta.st_mode)
                            and meta.st_uid == os.geteuid() and meta.st_nlink == 1
                            and stat.S_IMODE(meta.st_mode) == 0o600 and meta.st_size >= 100
                            and opened.read(16) == b"SQLite format 3\x00",
                            "Expected private SQLite bytes in the selected state root.")
            finally:
                os.close(directory)
        require(selected is None or observed is not None, "Missing expected state root.")
        return observed
    except OSError:
        raise SystemExit("Could not verify private durable state placement.") from None


MUTATION_HEALTH_INDEPENDENT = """
import assert from 'node:assert/strict';
import {writeSync} from 'node:fs';
import {doctorFix, healthMonitorIndependent} from './src/productUx.js';
import {readConfig} from './src/config.js';
const [mode, state] = process.argv.slice(1);
if (mode === 'active') {
  // Imports are ready, but no config or health observation has run. The
  // private verifier sends this one-shot command only with a held record.
  writeSync(1, 'independent-ready\\n');
  let go = '';
  for await (const chunk of process.stdin) {
    assert(go.length + chunk.length <= 8);
    go += chunk.toString('latin1');
  }
  assert.equal(go, 'observe\\n');
}
const config = readConfig();
assert.equal(config.stateDir, state);
if (mode === 'withheld') {
  assert.throws(() => healthMonitorIndependent(config), {code:'MUTATION_HEALTH_PROJECTION_UNAVAILABLE'});
  assert.deepEqual(await doctorFix(config), {
    ok:true, fixes:[{path:state,action:'ensured stateDir'}], message:'Doctor fixes completed.'
  });
  process.stdout.write('refused-fix-unchanged');
} else {
  assert.equal(mode,'active');
  const health = healthMonitorIndependent(config);
  const blocked = health.findings.filter(row => row.code === 'workspace_mutation_blocked' && row.workspace === 'MacQueueProof');
  assert.equal(health.ok,false);
  assert.equal(blocked.length,1);
  assert.equal(blocked[0].mutationBlock.code,'WORKSPACE_MUTATION_TERMINATION_UNCERTAIN');
  for (const key of ['pid','file','runtimeId','operationId','authority']) {
    assert(!Object.hasOwn(blocked[0].mutationBlock,key),'Independent health disclosed private ownership.');
  }
  process.stdout.write('independent-recovery');
}
"""


def prove_mutation_health_owner_withheld(work, node, service_root, env, store):
    # Only the stopped disposable copy is used. Never touch the signed input
    # DMG or start a second service. Restore the exact member for seal checks.
    require(port_closed(SERVICE_PORT), "The Mac mutation health owner-loss proof requires a drained service.")
    asset = service_root / MUTATION_HEALTH_WASM
    digest = sha(asset)
    held = work / "withheld-mutation-health.wasm"
    require(not os.path.lexists(held), "Unexpected preexisting mutation health fixture.")
    asset.rename(held)
    try:
        attempt = run(node, "--input-type=module", "--eval", MUTATION_HEALTH_INDEPENDENT, "withheld", store,
                      cwd=service_root, env=env, stdin=subprocess.DEVNULL, timeout=10)
        require(attempt.stdout == "refused-fix-unchanged",
                "The installed Mac mutation health classifier did not refuse without its Rust owner.")
    finally:
        held.rename(asset)
    require(sha(asset) == digest and port_closed(SERVICE_PORT),
            "The Mac mutation health check did not restore the selected owner.")


QUEUE_CLIENT_PREFIX = "RELAI_MACOS_QUEUE_CLIENT_FAILURE="
QUEUE_CLIENT_DIAGNOSTIC = re.compile(
    r"(?m)^RELAI_MACOS_QUEUE_CLIENT_FAILURE=(mcp-session|dashboard-login|dashboard-denial|"
    r"connection-read|connection-write-denial|warm-health|independent-ready|queue-admission|held-record|"
    r"held-overview|held-diagnostics|held-independent|held-record-recheck|queue-cancel-drain|"
    r"queue-receipt):(assertion|deadline|other)\n"
)


def classify_queue_client_failure(stderr):
    if not isinstance(stderr, str) or len(stderr) > 4096 or stderr.count(QUEUE_CLIENT_PREFIX) != 1:
        return "unreported:other"
    marker = QUEUE_CLIENT_DIAGNOSTIC.search(stderr)
    return f"{marker[1]}:{marker[2]}" if marker else "unreported:other"


def prove_installed_workspace_queue(work, executable, service_root, probe, staged_binding):
    """The one-project UI and pristine proofs stay intact. This separate home needs two aliases."""
    home = work / "queue-profile"
    state, store, project, tmp = (home / name for name in (".rel-ai-mcp", "store", "project", "tmp"))
    for directory in (home, state, store, project, tmp):
        directory.mkdir(mode=0o700)
    roots = {root: root.lstat() for root in (state, store)}
    token = secrets.token_hex(32)
    config = state / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(store),
        "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""},
        "workspaces": {name: {"path": str(project)} for name in ("MacQueueProof", "MacQueueAlias")},
    }))
    (state / ".env").write_text(f"REL_AI_MCP_TOKEN={token}\nREL_AI_MCP_LOCAL_ONLY=1\n")
    # Historical tunnel metadata is inert: this service is local-only and
    # still has to report the saved identifier without exposing its bearer.
    (state / "connection.json").write_text(json.dumps({
        "host": "127.0.0.1", "port": SERVICE_PORT, "tunnelId": "MacHistoricalTunnelFixture",
        "tunnelProvider": "openai-secure-mcp", "configPath": str(config),
    }))
    controls = {path: sha(path) for path in state.iterdir()}
    env = {"PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": str(home), "TMPDIR": str(tmp),
           "REL_AI_MCP_CONFIG": str(config)}
    node, entry = service_root / "node-runtime/node", service_root / "bin/rel-ai-mcp-http.js"
    arch = native_node_arch()
    require(service_binding(service_root, arch) == staged_binding and port_closed(SERVICE_PORT),
            "The Mac queue fixture does not have the original service and an unused loopback port.")
    receipt = json.loads((service_root / SERVICE_RECEIPT.name).read_bytes())
    digest = verify_workspace_queue(service_root, receipt, release_input=True)
    mutation_health_digest = verify_mutation_health(service_root, receipt, release_input=True)
    check_saved_service_state(roots, state)
    child = subprocess.Popen([executable], cwd=home, env=env,
                             stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        service = prove_owned_http_service(child.pid, node, entry, service_root, arch, token,
                                           phase="workspace-queue", desktop_process=child)
        database = check_saved_service_state(roots, state, store)
        # The test client only calls the app's authenticated endpoint. The
        # shared fixture's process.execPath pins the guest to the bundled Node.
        client = """
import assert from 'node:assert/strict';
import {lstatSync, readFileSync, readdirSync, writeSync} from 'node:fs';
import {spawn} from 'node:child_process';
import {join} from 'node:path';
import {checkAliasQueue} from './test/helpers/installed-workspace-queue.mjs';
import {createHttpMcpSession} from './test/helpers/http-mcp.mjs';
const token = readFileSync(0,'utf8');
const [port, project, store, pkg, independent] = process.argv.slice(1);
const base = 'http://127.0.0.1:' + port;
const workspace = 'MacQueueProof';
const INDEPENDENT_READY = 'independent-ready\\n';
const INDEPENDENT_DONE = INDEPENDENT_READY + 'independent-recovery';
let stage = 'mcp-session';

async function bounded(operation, ms) {
  let timer;
  try {
    const expire = new Promise((_,reject) => {
      timer = setTimeout(() => reject(new DOMException('Queue probe deadline.', 'TimeoutError')),ms);
    });
    return await Promise.race([operation,expire]);
  } finally {
    clearTimeout(timer);
  }
}

async function withIndependentProbe(verify) {
  // Separate, one-shot bundled Node: absorb the cold module import before
  // starting the 15 s guest. Its first profile access and only health read
  // still happen on Go, with no shared cache or active-record custody.
  const child = spawn(process.execPath,['--input-type=module','--eval',independent,'active',store],
    {cwd:pkg,stdio:['pipe','pipe','ignore']});
  const ready = Promise.withResolvers();
  const closed = new Promise(resolve => child.once('close', (code, signal) => resolve([code,signal])));
  child.once('error',() => ready.resolve(false));
  child.stdin.on('error',() => ready.resolve(false));
  let output = '';
  child.stdout.on('data', bytes => {
    if (output.length + bytes.length > INDEPENDENT_DONE.length) {
      child.kill('SIGKILL');
      ready.resolve(false);
      return;
    }
    output += bytes.toString('latin1');
    if (output === INDEPENDENT_READY) ready.resolve(true);
  });
  try {
    const started = await bounded(Promise.race([ready.promise,closed.then(() => false)]),10_000);
    assert(started && output === INDEPENDENT_READY && child.exitCode === null && child.signalCode === null);
    return await verify(async () => {
      assert.equal(output,INDEPENDENT_READY);
      child.stdin.end('observe\\n');
      assert.deepEqual(await bounded(closed,4500),[0,null]);
      assert.equal(output,INDEPENDENT_DONE);
    });
  } finally {
    // An earlier fixture failure never grants Go; always join the child.
    if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
    await closed;
  }
}

class HeldProbeFailure extends Error {
  constructor(phase, cause) {
    super('Held health probe failed.', {cause});
    this.phase = phase;
  }
}
const classifyHeldProbe = async (phase, run) => {
  try { return await run(); }
  catch (error) { throw new HeldProbeFailure(phase,error); }
};
async function verifyQueueFixture() {
  const session = await createHttpMcpSession(base,{token});
  stage = 'dashboard-login';
  const boot = await fetch(base + '/dashboard?token=' + encodeURIComponent(token),{
    redirect:'error',signal:AbortSignal.timeout(4500)
  });
  assert.equal(boot.status,200);
  await boot.body?.cancel();
  const cookie = boot.headers.getSetCookie().map(value => value.split(';',1)[0])
    .find(value => /^relai_dashboard_session=[A-Za-z0-9_-]{43}$/u.test(value));
  assert(cookie,'the installed dashboard must issue an authenticated session');
  const routes = ['/api/dashboard/v10','/api/diagnostics?workspace=' + workspace];
  const readHealth = async (route, authorized) => {
    const response = await fetch(base + route,{
      headers:authorized ? {cookie,connection:'close'} : {connection:'close'},
      redirect:'error',signal:AbortSignal.timeout(4500)
    });
    assert.equal(response.status,authorized ? 200 : 401);
    return response.json();
  };
  stage = 'dashboard-denial';
  await Promise.all([...routes,'/api/connection'].map(route => readHealth(route,false)));
  stage = 'connection-read';
  const connection = await readHealth('/api/connection',true);
  assert(connection.ok === true && connection.tunnelId === 'MacHistoricalTunnelFixture'
    && connection.token === 'set' && connection.localMcpUrl === base + '/mcp'
    && !JSON.stringify(connection).includes(token),
    'the authenticated Connection view must read the saved profile without exposing its credential');
  stage = 'connection-write-denial';
  const unsupportedWrite = await fetch(base + '/api/connection',{
    method:'POST',headers:{cookie,'content-type':'application/json',connection:'close'},
    body:'{}',redirect:'error',signal:AbortSignal.timeout(4500)
  });
  assert.equal(unsupportedWrite.status,404,'the signed local service has no Connection mutation route');
  await unsupportedWrite.body?.cancel();
  // Warm the same authenticated routes before starting the bounded Exec.
  stage = 'warm-health';
  const [overview] = await Promise.all(routes.map(route => readHealth(route,true)));
  const identity = overview.runtime?.buildIdentity;
  assert(identity?.state === 'unavailable'
    && ['buildId','sourceRevision','sourceFingerprint','dirty','builtAt','provenanceSchemaVersion']
      .every(key => identity[key] === null)
    && Number.isFinite(Date.parse(identity.startedAt))
    && typeof identity.schemaDigest === 'string' && identity.schemaDigest.length > 0
    && overview.runtimeCompatibility?.sourceParity?.status === 'unknown',
    'signed Mac Dashboard must preserve unavailable build identity without inferring source parity');
  stage = 'independent-ready';
  return withIndependentProbe(observe => verifyHeldQueue(session, routes, readHealth, observe));
}

async function verifyHeldQueue(session, routes, readHealth, observeIndependent) {
  let observed = false;
  const observeHeld = async ({workId}) => {
    stage = 'held-record';
    const root = join(store,'active-mutations-v3');
    const dirs = readdirSync(root,{withFileTypes:true});
    assert(dirs.length > 0 && dirs.length <= 4);
    const owned = [];
    for (const dir of dirs) {
      assert(dir.isDirectory() && /^[a-f0-9]{64}$/u.test(dir.name));
      const files = readdirSync(join(root,dir.name),{withFileTypes:true});
      assert(files.length <= 8);
      for (const file of files) {
        const pathname = join(root,dir.name,file.name);
        const st = lstatSync(pathname);
        assert(file.isFile() && file.name.endsWith('.json') && st.nlink === 1 && st.size <= 65536);
        const bytes = readFileSync(pathname);
        const row = JSON.parse(bytes);
        if (row.workspace === workspace && row.taskId === workId && row.phase === 'active') {
          assert(Number.isSafeInteger(row.pid) && row.pid > 1);
          owned.push({pathname,bytes,dev:st.dev,ino:st.ino});
        }
      }
    }
    assert.equal(owned.length,1,'the real held Work turn must own a single durable marker');
    const [overview, diagnostics] = await Promise.all([
      classifyHeldProbe('held-overview',() => readHealth(routes[0],true)),
      classifyHeldProbe('held-diagnostics',() => readHealth(routes[1],true)),
      classifyHeldProbe('held-independent',observeIndependent)
    ]);
    stage = 'held-overview';
    assert.equal(overview.health?.workspaces?.find(row => row.alias === workspace)?.mutationBlock,null);
    stage = 'held-diagnostics';
    assert.equal(diagnostics.scope?.workspace,workspace);
    assert(Array.isArray(diagnostics.findings) && !diagnostics.findings.some(row => row.code === 'workspace_mutation_blocked'));
    stage = 'held-record-recheck';
    const {pathname,bytes,dev,ino} = owned[0];
    const after = lstatSync(pathname);
    assert(after.isFile() && after.nlink === 1 && after.dev === dev && after.ino === ino
      && after.size === bytes.length && readFileSync(pathname).equals(bytes),'health probes changed the owned record');
    observed = true;
    stage = 'queue-cancel-drain';
  };
  stage = 'queue-admission';
  const ok = await checkAliasQueue({workspace,alias:'MacQueueAlias',project,transport:'http',observeHeld,
    call:async (method, params) => {
      const {response, body} = await session.request(method, params);
      assert.equal(response.status,200);
      return body;
    }});
  stage = 'queue-receipt';
  assert.equal(ok,true);
  assert.equal(observed,true);
  console.log('RELAI_MACOS_QUEUE_CALLS_AND_MUTATION_HEALTH_OK');
}
try {
  await verifyQueueFixture();
} catch (failure) {
  const phase = failure instanceof HeldProbeFailure ? failure.phase : stage;
  const error = failure instanceof HeldProbeFailure ? failure.cause : failure;
  const deadline = error?.name === 'TimeoutError' || error?.code === 'ETIMEDOUT';
  const kind = error?.code === 'ERR_ASSERTION' ? 'assertion' : deadline ? 'deadline' : 'other';
  // Never forward raw output, paths, error messages, or the input credential.
  writeSync(2, 'RELAI_MACOS_QUEUE_CLIENT_FAILURE=' + phase + ':' + kind + '\\n');
  process.exit(1);
}
"""
        try:
            result = run(node, "--input-type=module", "--eval", client, str(SERVICE_PORT), project, store, service_root,
                         MUTATION_HEALTH_INDEPENDENT, input=token, env=env, cwd=REPO, timeout=45)
        except subprocess.CalledProcessError as error:
            category = classify_queue_client_failure(error.stderr)
            raise SystemExit(f"Installed Mac queue client failed (exit {error.returncode}). "
                             f"RELAI_MACOS_QUEUE_CLIENT_EVIDENCE={category}") from None
        except subprocess.TimeoutExpired:
            raise SystemExit("Installed Mac queue client exceeded its existing deadline. "
                             "RELAI_MACOS_QUEUE_CLIENT_EVIDENCE=unreported:outer-deadline") from None
        require(result.stdout == "RELAI_MACOS_QUEUE_CALLS_AND_MUTATION_HEALTH_OK\n"
                and owned_service_children(child.pid, node, entry, forbidden=token) == [service],
                "The installed Mac queue calls did not retain the original app-owned service.")
        try:
            closed = run(*probe, str(child.pid), "queue-close", timeout=45)
        except subprocess.CalledProcessError as error:
            report_ax_error(error)
            raise SystemExit(f"Installed queue WKWebView evidence failed (AX exit {error.returncode}).") from None
        require(closed.stdout.strip() == "RELAI_MACOS_QUEUE_PROJECTS_VERIFIED_AND_CLOSED"
                and child.wait(timeout=12) == 0, "Mac queue proof did not exit through native Close.")
        wait_service_stopped(node, entry, service)
    finally:
        if child.poll() is None:  # failure cleanup only
            child.kill()
            child.wait(timeout=5)
    prove_mutation_health_owner_withheld(work, node, service_root, env, store)
    require(check_saved_service_state(roots, state, store) == database
            and all(sha(path) == digest_before for path, digest_before in controls.items())
            and not os.path.lexists(project / "queue-http-cancelled-effect")
            and service_binding(service_root, arch) == staged_binding,
            "Mac workspace queue changed the service, profile controls, database or cancelled effect on close.")
    return digest, mutation_health_digest


def installed_smoke(work, exact_binary, exact_mcp, *, release_receipt=None,
                    public_stock_replacement=False):
    release_input = release_receipt is not None
    if release_input:
        dmg, expected_sha, mcp_sha, staged_binding, image_sha = release_receipt
        require(sha(work / dmg) == image_sha, "Mac release image changed before private installation.")
    else:
        dmg, expected_sha, mcp_sha = DMG, sha(exact_binary), sha(exact_mcp)
    probe = ("/usr/bin/osascript", "-l", "JavaScript", PACKAGING / "installed-dashboard-ax.js")
    # This preflight must not request permission or change settings. Package
    # inspection already succeeded in its own step; do not credit blocked GUI.
    try:
        preflight = run(*probe, "preflight", timeout=10)
        require(preflight.stdout.strip() == "RELAI_MACOS_EXISTING_AX_AUTHORIZED",
                "Installed WKWebView proof blocked: Accessibility preflight produced no receipt.")
    except subprocess.CalledProcessError as error:
        report_ax_error(error)
        raise SystemExit("Installed WKWebView proof blocked: hosted Accessibility preflight failed.") from None
    name, info = app_info(release_input=release_input)
    home = work / "fixture-profile"
    applications = home / "Applications"
    applications.mkdir(parents=True, exist_ok=False)
    copied_app = applications / name
    state, project, tmp = home / ".rel-ai-mcp", home / "project", home / "tmp"
    configured = home / "configured-store"
    for directory in (state, project, tmp, configured):
        directory.mkdir(mode=0o700)
    roots = {root: root.lstat() for root in (state, configured)}
    config = state / "config.json"
    config.write_text(json.dumps({"version": 7, "stateDir": str(configured),
                                  "projectAccess": {"directFilesystem": False},
                                  "workspaces": {"MacHostedInstallProof": {"path": str(project)}}}))
    config.chmod(0o600)
    config_sha = sha(config)
    env_file = state / ".env"
    token = secrets.token_hex(32)
    env_file.write_text(f"REL_AI_MCP_TOKEN={token}\nREL_AI_MCP_LOCAL_ONLY=1\n")
    env_file.chmod(0o600)
    env_sha = sha(env_file)
    env_identity = env_file.lstat()
    connection_profile = state / "connection.json"
    if release_input:
        connection_profile.write_text(json.dumps({
            "host": "127.0.0.1", "port": SERVICE_PORT, "tunnelId": "",
            "tunnelProvider": "openai-secure-mcp", "configPath": str(config),
        }))
        connection_profile.chmod(0o600)
    connection_profile_existed = os.path.lexists(connection_profile)
    require(not connection_profile_existed or
            (connection_profile.is_file() and not connection_profile.is_symlink()),
            "The disposable connector profile fixture is not a regular file.")
    connection_profile_sha = sha(connection_profile) if connection_profile_existed else None
    connection_profile_identity = connection_profile.lstat() if connection_profile_existed else None

    def verify_saved_profile():
        require(sha(config) == config_sha, "The installed desktop changed the read-only config fixture.")
        require(sha(env_file) == env_sha, "The installed desktop changed the seeded bearer fixture.")
        require(os.path.lexists(connection_profile) == connection_profile_existed and
                (not connection_profile_existed or sha(connection_profile) == connection_profile_sha),
                "The installed desktop changed the connector profile fixture.")
        if release_input:
            require(os.path.samestat(env_file.lstat(), env_identity)
                    and not os.path.lexists(env_file.with_name(".env.bak")),
                    "Configured startup or Close replaced or backed up the saved launch credentials.")
            require(connection_profile_identity is not None
                    and os.path.samestat(connection_profile.lstat(), connection_profile_identity)
                    and not os.path.lexists(connection_profile.with_suffix(".json.bak")),
                    "Configured startup or Close replaced or backed up the saved connector profile.")

    def inspect_native(app, **options):
        return inspect_app(app, expected_sha, info, mcp_sha=mcp_sha,
                           release_input=release_input, sealed=release_input, **options)
    if release_input:
        stock_sha = (install_public_latest_mac_fixture(work, copied_app)
                     if public_stock_replacement else install_mac_stock_fixture(work, copied_app))
        staged = applications / "native-staged.app"
        previous = applications / "electron-previous.app"
        require(not os.path.lexists(previous), "The disposable replacement path is not fresh.")
    else:
        staged = copied_app
    with mounted(work, dmg) as mount:
        inspect_native(mount / name)
        mounted_binding = service_binding(mount / name / SERVICE_ROOT, native_node_arch())
        require(not release_input or mounted_binding == staged_binding,
                "The mounted Mac service does not match the staged release input.")
        run("/usr/bin/ditto", mount / name, staged)
    inspect_native(staged)
    if release_input:
        verify_release_seal(staged)
        # Replace the entire bundle in this private fixture rather than merge
        # contents. Never execute or register the historical app.
        copied_app.rename(previous)
        try:
            staged.rename(copied_app)
        except OSError:
            previous.rename(copied_app)
            raise
        require(sha(previous / "Contents/MacOS/Rel.AI MCP") == stock_sha,
                "The inactive historical bundle changed during replacement.")
        require(not (copied_app / "Contents/Resources/app.asar").exists()
                and not (copied_app / "Contents/Frameworks/Electron Framework.framework").exists(),
                "The native installed app still contains Electron.")
    executable = inspect_native(copied_app, verify_service_resources=False)
    service_root = copied_app / SERVICE_ROOT
    require(service_binding(service_root, native_node_arch()) == mounted_binding,
            "The installed Mac service receipt differs from the mounted bundle.")
    service_node = service_root / "node-runtime/node"
    service_entry = service_root / "bin/rel-ai-mcp-http.js"
    require(service_node.is_file() and os.access(service_node, os.X_OK) and service_entry.is_file(),
            "The installed app is missing its receipt-owned local service entry.")
    env = {
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin",
        "HOME": str(home),
        "TMPDIR": str(tmp),
        "REL_AI_MCP_CONFIG": str(config),
    }
    # The explicit candidate override equals the default profile on purpose.
    # Only the ordinary sealed input must honor config.stateDir for data.
    if not release_input:
        env["REL_AI_MCP_STATE_DIR"] = str(state)
    selected = configured if release_input else state
    check_saved_service_state(roots, state)
    require(port_closed(SERVICE_PORT), "The hosted macOS runner already has the service loopback port in use.")
    git_identity = developer_git_identity()
    log_path = work / "installed-stderr.log"
    with log_path.open("w") as app_log:
        child = subprocess.Popen([executable], cwd=home, env=env, stdin=subprocess.DEVNULL,
                                 stdout=app_log, stderr=subprocess.STDOUT)
        try:
            # Prove the private packaged service while the app is still alive;
            # the existing AX probe below then presses the real native Close
            # button and the drain proof confirms ownership ended normally.
            service_pid = prove_owned_http_service(child.pid, service_node, service_entry, service_root,
                                                   native_node_arch(), token,
                                                   phase="release-saved-profile" if release_input else "candidate-saved-profile",
                                                   desktop_process=child, selected_bearer=release_input,
                                                   desktop_log=log_path)
            if release_input:
                catalog_bytes, catalog_count = prove_owned_public_catalog(
                    child.pid, service_pid, service_node, service_entry, service_root, token, env)
                # Measure the unmodified source, not the staged package or its receipt.
                program = ("import { getToolMetadata } from './src/tools/surface.js';"
                           "process.stdout.write(JSON.stringify(getToolMetadata()));")
                dashboard_tools = run(service_node, "--input-type=module", "--eval", program, cwd=REPO, env=env,
                                      stdin=subprocess.DEVNULL, timeout=12).stdout.encode("utf-8")
                require(2 < len(dashboard_tools) <= MAX_PUBLIC_CATALOG_JSON
                        and len(json.loads(dashboard_tools)) == catalog_count,
                        "Invalid reference Dashboard tool metadata.")
                prove_owned_dashboard_browser_session(token, dashboard_tools)
            database = check_saved_service_state(roots, state, selected)
            owned_service_children(child.pid, service_node, service_entry,
                                   forbidden=token, expected_pid=service_pid)
            if release_input:
                prove_installed_project_folder(child, probe, log_path)
            prove_installed_git_and_close(child, probe, log_path, git_identity)
            require(child.wait(timeout=12) == 0, "The native Close button did not produce a clean exit.")
            wait_service_stopped(service_node, service_entry, service_pid)
            require(check_saved_service_state(roots, state, selected) == database,
                    "The selected durable state changed identity on close.")
            verify_saved_profile()
            require(sha(executable) == expected_sha, "The installed Mach-O changed while running.")
            require(completed_git_checks(log_path) == 2 and developer_git_identity() == git_identity,
                    "The installed app did not verify the same developer Git exactly twice.")
            if release_input:
                require(completed_desktop_actions(log_path, PROJECT_FOLDER_ACCEPTED) == 1,
                        "The installed app did not accept one configured project folder before Close.")
            verify_service(service_root)
            require(service_binding(service_root, native_node_arch()) == mounted_binding,
                    "The installed Mac service receipt changed during use.")
            inspect_native(copied_app, verify_service_resources=False)
        except subprocess.CalledProcessError as error:
            report_ax_error(error)
            raise SystemExit(f"Installed WKWebView evidence failed (AX exit {error.returncode}).") from None
        finally:
            if child.poll() is None:
                # Failure cleanup only. This is never the success/close path.
                child.kill()
                child.wait(timeout=5)
    origin = "config" if release_input else "explicit-override"
    print(f"RELAI_MACOS_INSTALLED_STATE={origin} private-sqlite profile-unchanged drained", flush=True)
    print("RELAI_MACOS_INSTALLED_NATIVE_UI=healthy projects=1 exit=0", flush=True)
    print(f"RELAI_MACOS_INSTALLED_NATIVE_GIT=git-cli passed rechecked arch={native_node_arch()} "
          f"desktop={expected_sha} command={git_identity[-1]}", flush=True)
    # Also exercise the exact sealed release bundle on a separate, pristine
    # profile before it can be exported. The stock replacement above still
    # verifies that its original, separately seeded profile stays unchanged.
    prove_pristine_local_setup(work, executable, service_root, probe, release_input=release_input)
    if release_input:
        queue_digest, mutation_health_digest = prove_installed_workspace_queue(
            work, executable, service_root, probe, staged_binding)
        prove_dashboard_catalog_owner_withheld(work, service_node, service_root, env)
        prove_local_bearer_owner_withheld(work, service_node, service_entry, service_root, env)
        require(check_saved_service_state(roots, state, selected) == database,
                "The bearer owner-loss check changed the installed Mac service state identity.")
        verify_release_seal(copied_app)
        inspect_native(copied_app)
        require(service_binding(service_root, native_node_arch()) == staged_binding and sha(work / dmg) == image_sha,
                "Mac release image or service receipt changed during installed verification.")
    verify_saved_profile()
    verify_installed_mcp(work, copied_app / MCP_BINARY, mcp_sha)
    if release_input:
        print(f"RELAI_MACOS_INSTALLED_NATIVE_PROJECTS=file-access-off folder-accepted no-electron-bridge "
              f"arch={native_node_arch()} desktop={expected_sha} "
              f"service={sha(copied_app / SERVICE_RECEIPT)} dmg={image_sha}", flush=True)
        print(f"RELAI_MACOS_INSTALLED_ELECTRON_IPC_REGISTRY=absent-from-bundle-and-receipt "
              f"arch={native_node_arch()} service={sha(copied_app / SERVICE_RECEIPT)} dmg={image_sha}", flush=True)
        print(f"RELAI_MACOS_INSTALLED_DASHBOARD_BOOTSTRAP=retired arch={native_node_arch()} dmg={image_sha} "
              "native-webview-ready exact-sealed-omission old-bootstrap-denied local-browser-cookie-preserved",
              flush=True)
        print(f"RELAI_MACOS_INSTALLED_DASHBOARD_TOOLS=rust-wasm arch={native_node_arch()} "
              f"sha256={sha(service_root / DASHBOARD_CATALOG_WASM)} dmg={image_sha} "
              f"catalogBytes={len(dashboard_tools)} tools={catalog_count} "
              "cookie-authorized exact-stock-rows absent-cookie-denied withheld-reader-refused", flush=True)
        catalog_asset = service_root / PUBLIC_CATALOG_WASM
        print(f"RELAI_MACOS_INSTALLED_PUBLIC_TOOL_CATALOG=rust-wasm arch={native_node_arch()} "
              f"sha256={sha(catalog_asset)} wasmBytes={catalog_asset.stat().st_size} "
              f"catalogBytes={catalog_bytes} tools={catalog_count} "
              "app-owned-http-tools-list stock-schema-parity absent-bearer-refused node-compactor-absent",
              flush=True)
        bearer_digest = sha(service_root / LOCAL_BEARER_WASM)
        print(f"RELAI_MACOS_INSTALLED_LOCAL_MCP_BEARER=rust-wasm arch={native_node_arch()} sha256={bearer_digest} "
              "app-owned-discovery correct-bearer-admitted wrong-and-absent-bearer-refused cli-withheld-owner-refused",
              flush=True)
        print(f"RELAI_MACOS_INSTALLED_WORKSPACE_QUEUE=rust-wasm arch={native_node_arch()} sha256={queue_digest} "
              "bearer-required http same-root-two-aliases queued cancelled-no-execution completed native-close drained",
              flush=True)
        print(f"RELAI_MACOS_INSTALLED_MUTATION_HEALTH=rust-wasm arch={native_node_arch()} "
              f"sha256={mutation_health_digest} dmg={image_sha} "
              "dashboard-and-diagnostics-authenticated owned-healthy independent-recovery "
              "record-unchanged withheld-owner-refused fix-unchanged node-classifier-absent",
              flush=True)
        print(f"RELAI_MACOS_INSTALLED_CONNECTOR_PUBLISH=rust-only arch={native_node_arch()} "
              f"dmg={image_sha} native-first-write saved-profile-unchanged node-publisher-absent", flush=True)
        print(f"RELAI_MACOS_INSTALLED_LAUNCH_CREDENTIAL_WRITER=absent arch={native_node_arch()} "
              f"dmg={image_sha} rust-first-write env-unchanged historical-profile-read connection-get-only",
              flush=True)
        print(f"RELAI_MACOS_PRIVATE_BUNDLE_REPLACEMENT=stock-{STOCK_VERSION}-to-native "
              f"arch={native_node_arch()} same-bundle-id profile-unchanged authorized-mcp "
              "no-electron-in-active-bundle", flush=True)


def verify_installed_mcp(work, mcp, expected_sha):
    require(sha(mcp) == expected_sha, "Installed MCP executable changed before wire verification.")
    # Reuse the bounded, pipe-only JSON-RPC exchange (not the Linux fixture).
    wire = runpy.run_path(str(REPO / "rust-port/backend/tests/backend-smoke.py"))
    exchange, snapshot = wire["exchange"], wire["snapshot"]
    with tempfile.TemporaryDirectory(prefix="installed-mcp-", dir=work) as directory:
        root = Path(directory).resolve(strict=True)
        project, cwd = root / "project", root / "cwd"
        for path in (project / "docs", cwd / "docs"):
            path.mkdir(parents=True)
        owned = project / "docs/owned.txt"
        owned.write_bytes(b"header\r\nexact installed macOS file\r\n")
        (project / "ungranted.txt").write_bytes(b"ungranted-sentinel\n")
        (cwd / "docs/owned.txt").write_bytes(b"cwd-decoy\n")
        config = root / "config.json"
        alias = "installed"
        config.write_text(json.dumps({"version": 7, "workspaces": {alias: {"path": str(project)}}}))
        config.chmod(0o600)
        before = snapshot(root)

        def read(label):
            return ("tools/call", {"name": "relai_read", "arguments": {
                "workspace": alias, "paths": [label], "startLine": 2, "endLine": 2,
                "maxBytes": 1000, "guidanceMode": "none",
            }})

        # Do not inherit any user profile, token, grant, network client or shell.
        env = {"HOME": str(root)}
        lists = [("tools/list", {}), ("resources/list", {})]
        label = "docs/owned.txt"
        scoped_snapshot = ("tools/call", {"name": "relai_snapshot", "arguments": {
            "workspace": alias, "includeFiles": True,
        }})
        try:
            empty = exchange(mcp, config, cwd, env, [*lists, read(label)], {
                "tools/call": {"code": -32602, "message": "No exact file read grant is available."},
            })
            require(empty["tools/list"]["tools"] == [] and empty["resources/list"]["resources"] == [],
                    "Installed no-grant MCP advertised unexpected authority.")
            exchange(mcp, config, cwd, env, [scoped_snapshot], {
                "tools/call": {"code": -32602, "message": "No file read grant is configured."},
            })
            grant = {**env, "REL_AI_MCP_READ_WORKSPACE": alias,
                     "REL_AI_MCP_READ_PATHS": json.dumps([label])}
            result = exchange(mcp, config, cwd, grant, [*lists, read(label)])
            require([row["name"] for row in result["tools/list"]["tools"]] == ["relai_snapshot", "relai_read"]
                    and result["resources/list"]["resources"] == [],
                    "Installed exact grant announced an unexpected tool or resource.")
            reply = result["tools/call"]
            items = reply.get("structuredContent", {}).get("items", [])
            require(reply.get("isError") is False and len(items) == 1
                    and items[0].get("path") == label
                    and items[0].get("content") == "exact installed macOS file\r\n"
                    and items[0].get("sha256") == sha(owned)
                    and items[0].get("lineRange") == {"startLine": 2, "endLine": 2, "totalLines": 3},
                    "Installed MCP did not return the exact owner-granted file line.")
            exchange(mcp, config, cwd, grant, [read("ungranted.txt")], {
                "tools/call": {"code": -32602, "message": "Read denied or file unavailable."},
            })
            observed = exchange(mcp, config, cwd, grant, [scoped_snapshot])["tools/call"]
            inventory = observed.get("structuredContent", {})
            require(observed.get("isError") is False and inventory.get("coverage") == "explicitFileGrant"
                    and inventory.get("files") == [label] and inventory.get("fileCount") == 1
                    and inventory.get("unavailableFiles") == 0 and not inventory.get("manifestContents")
                    and "ungranted" not in json.dumps(observed) and "exact installed macOS file" not in json.dumps(observed),
                    "Installed Snapshot did not project just the owner-granted primary file.")
        except (KeyError, ValueError, TypeError, OSError, subprocess.SubprocessError):
            raise SystemExit("Installed macOS MCP did not verify the scoped pipe exchange.") from None
        require(snapshot(root) == before, "Installed MCP modified the isolated read-only fixture.")
    require(sha(mcp) == expected_sha, "Installed MCP executable changed during wire verification.")
    print("RELAI_MACOS_INSTALLED_MCP_STDIO=metadata:ok no-grant:denied "
          f"exact-file:ok snapshot:exact-primary ungranted:denied arch={platform.machine()} mcpSha256={expected_sha}", flush=True)



def report_ax_error(error):
    # Keep logs to fixed diagnostics; never emit retrieved accessibility text,
    # process credentials, file paths or arbitrary stderr from the application.
    for message in AX_ALLOWED_DIAGNOSTICS:
        if message in (error.stderr or ""):
            print(message, file=sys.stderr)

@contextmanager
def release_input_workspace(work, prefix):
    """Retain the normal cleanup; recover only a late file in the verified outer root."""
    flags = os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW

    def checked(path, descriptor):
        snapshot = path.lstat()
        require(path.resolve(strict=True) == path and stat.S_ISDIR(snapshot.st_mode)
                and snapshot.st_uid == os.getuid() and snapshot.st_mode & 0o077 == 0
                and os.path.samestat(snapshot, os.fstat(descriptor)),
                "The private macOS release-input cleanup directory changed.")
        return snapshot

    def late_file(name, root_fd, root_device):
        witness = os.stat(name, dir_fd=root_fd, follow_symlinks=False)
        require(stat.S_ISREG(witness.st_mode) and witness.st_nlink == 1
                and witness.st_uid == os.getuid() and witness.st_dev == root_device,
                "Unexpected entry in the private macOS release-input cleanup directory.")
        return witness

    with ExitStack() as held:
        parent_fd = os.open(work, flags)
        held.callback(os.close, parent_fd)
        checked(work, parent_fd)
        temporary = tempfile.TemporaryDirectory(prefix=prefix, dir=work)
        complete = False
        try:
            with temporary as isolated:
                private = Path(isolated)
                require(private.parent == work, "Unexpected private macOS release-input cleanup path.")
                root_fd = os.open(private.name, flags, dir_fd=parent_fd)
                held.callback(os.close, root_fd)
                checked(private, root_fd)
                yield private
                complete = True
        except OSError as error:
            if not complete or error.errno != errno.ENOTEMPTY or error.filename != os.fspath(private):
                raise
            # The original fd-based rmtree reached the outer rmdir after
            # normal application drain and DMG detach. Never reenter a
            # directory, bypass a failed body, or repeat the installed test.
            try:
                checked(work, parent_fd)
                device = checked(private, root_fd).st_dev
                residual = []
                with os.scandir(root_fd) as entries:
                    for entry in entries:
                        require(len(residual) < 16, "Too many late entries in the private macOS release-input cleanup directory.")
                        residual.append((entry.name, late_file(entry.name, root_fd, device)))
                for name, previous in residual:
                    require(os.path.samestat(previous, late_file(name, root_fd, device)),
                            "An entry in the private macOS release-input cleanup directory changed.")
                    os.unlink(name, dir_fd=root_fd)
                checked(work, parent_fd)
                checked(private, root_fd)
                os.rmdir(private.name, dir_fd=parent_fd)
            except OSError:
                raise SystemExit("The private macOS release-input cleanup did not complete.") from None
        checked(work, parent_fd)
        try:
            os.stat(private.name, dir_fd=parent_fd, follow_symlinks=False)
        except FileNotFoundError:
            pass
        else:
            raise SystemExit("The private macOS release-input cleanup directory still exists.")


def export_verified_dmg(work, private, receipt, output):
    """Expose only the exact DMG exercised by the installed smoke, without replacing prior output."""
    name, _, _, _, image_sha = receipt
    require(output.parent.resolve(strict=True) == work and output.name == name,
            "Release DMG output must use the verified filename in the private work directory.")
    image = private / name
    require(image.is_file() and not image.is_symlink() and sha(image) == image_sha,
            "The tested native DMG changed before export.")
    # A fresh source/copy match alone could certify a replacement after the
    # installed checks. Stage privately and link only the receipt-bound copy.
    with tempfile.TemporaryDirectory(dir=work) as stage:
        staged = Path(stage) / name
        shutil.copyfile(image, staged, follow_symlinks=False)
        require(staged.is_file() and not staged.is_symlink() and sha(staged) == image_sha
                and not image.is_symlink() and sha(image) == image_sha,
                "The tested native DMG changed during export.")
        os.link(staged, work / name)


def hdiutil_failure_message(error, mode):
    # Never include argv paths or raw subprocess output. An incomplete or
    # ambiguous capture cannot identify a create-failure reason.
    phase = error.cmd[1] if len(error.cmd) > 1 else None
    if phase not in ("create", "verify", "attach", "detach"):
        phase = "unknown"
    detail = ""
    if phase == "create":
        reason = "unknown"
        stderr = error.stderr
        if isinstance(stderr, str) and len(stderr) <= 4096 and stderr.isascii() and stderr.endswith("\n"):
            lines = [line for line in stderr.split("\n") if "hdiutil: create failed" in line]
            if len(lines) == 1:
                reason = {
                    "hdiutil: create failed - Resource busy": "resource-busy",
                    "hdiutil: create failed - No child processes": "no-child-processes",
                    "hdiutil: create failed - No space left on device": "no-space",
                }.get(lines[0], "unknown")
        detail = f", reason={reason}"
    return f"macOS candidate tool hdiutil failed (mode={mode}, phase={phase}, exit {error.returncode}{detail})."


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("package", "installed-smoke", "release-input"))
    parser.add_argument("work", type=Path)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--mcp-binary", type=Path, required=True)
    parser.add_argument("--output-dmg", type=Path,
                        help="Copy the verified release-input DMG to this path before the private fixture is removed.")
    args = parser.parse_args()
    require(sys.platform == "darwin" and os.environ.get("GITHUB_ACTIONS") == "true" and
            os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted" and
            os.environ.get("GITHUB_REF") in ("refs/heads/rust-port", "refs/heads/main"),
            "Use this gate only on the disposable hosted macOS rust-port job.")
    temp = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True)
    work, binary = args.work.resolve(strict=True), args.binary.resolve(strict=True)
    require(work != temp and work.is_relative_to(temp) and binary.is_relative_to(temp),
            "Candidate work and binaries must stay inside the hosted runner's temporary directory.")
    require(work.is_dir() and work.stat().st_uid == os.getuid() and work.stat().st_mode & 0o077 == 0,
            "Candidate work directory must be private and owned by the runner.")
    require(binary.is_file(), "Missing the Cargo-built production binary.")
    mcp = args.mcp_binary.resolve(strict=True)
    require(platform.machine() in ("arm64", "x86_64") and mcp.is_relative_to(temp) and mcp.is_file()
            and mcp.name == "relai-mcp" and not mcp.samefile(binary),
            "Use the separate native Cargo MCP binary inside the hosted temporary directory.")
    os.umask(0o077)
    try:
        if args.mode == "release-input":
            candidate_workflow = (
                "Kyne0328/rel-ai-chatgpt-web-harness/.github/workflows/rust-native-desktop-macos-package.yml@refs/heads/rust-port"
            )
            release_workflow = (
                "Kyne0328/rel-ai-chatgpt-web-harness/.github/workflows/release.yml@refs/heads/rust-port"
            )
            release_workflow_main = (
                "Kyne0328/rel-ai-chatgpt-web-harness/.github/workflows/release.yml@refs/heads/main"
            )
            workflow_ref = os.environ.get("GITHUB_WORKFLOW_REF", "")
            candidate_gate = os.environ.get("GITHUB_EVENT_NAME") == "push" and workflow_ref == candidate_workflow
            ordinary_release = (
                os.environ.get("GITHUB_EVENT_NAME") == "workflow_dispatch"
                and workflow_ref in (release_workflow, release_workflow_main)
            )
            built = temp / (
                "relai-native-macos-package-target" if candidate_gate
                else "relai-native-macos-release-target"
            ) / "release"
            require((candidate_gate or ordinary_release)
                    and re.fullmatch(r"[a-f0-9]{40}", os.environ.get("GITHUB_SHA", ""))
                    and (ordinary_release or os.environ.get("GITHUB_WORKFLOW_SHA") == os.environ["GITHUB_SHA"])
                    and os.environ.get("RELAI_BUILD_MACOS_RELEASE_INPUT") == "1"
                    and os.environ.get("EXPECTED_MACHINE") == platform.machine()
                    and binary == built / "relai-desktop" and mcp == built / "relai-mcp",
                    "Release-input mode requires the exact native hosted workflow and its direct Cargo outputs.")
            public_stock_replacement = os.environ.get("RELAI_MACOS_PUBLIC_STOCK_REPLACEMENT") == "1"
            require(public_stock_replacement == candidate_gate,
                    "Only the hosted candidate replacement gate may use the pinned public 1.3.0 stock archive.")
            require((args.output_dmg is None) == candidate_gate,
                    "Only the ordinary release workflow may export a native DMG artifact.")
            # Same-ID artifacts stay within this private fixture. Never copy
            # to host Applications, register with Finder, or publish them.
            with release_input_workspace(work, f"{native_node_arch()}-release-input-") as private:
                receipt = package(private, binary, mcp, release_input=True)
                image_sha = sha(private / receipt[0]) if candidate_gate else None
                installed_smoke(private, binary, mcp, release_receipt=receipt,
                               public_stock_replacement=public_stock_replacement)
                if candidate_gate:
                    # Run the ordinary producer on the same sealed image before
                    # its private directory disappears. Neither file is exported.
                    image = private / receipt[0]
                    sbom = image.with_suffix(".sbom.cdx.json")
                    version = app_info(release_input=True)[1]["CFBundleShortVersionString"]
                    arch = native_node_arch()
                    verified = run(sys.executable, REPO / "scripts/native-macos-dmg-sbom.py",
                                   "--dmg", image, "--output", sbom, "--version", version, "--arch", arch)
                    require(sbom.is_file() and not sbom.is_symlink(), "Invalid private macOS inventory file.")
                    marker = (f"RELAI_MACOS_NATIVE_SBOM_VERIFIED file={image.name} sha256={image_sha} "
                              f"arch={arch} inventoryComplete=false sbomSha256={sha(sbom)}")
                    require(verified.stdout == marker + "\n" and sha(image) == image_sha
                            and sbom.stat().st_size > 0
                            and sbom.stat().st_mode & 0o077 == 0,
                            "Private macOS release-input inventory did not match the installed image.")
                    print(marker, flush=True)
                if args.output_dmg is not None:
                    export_verified_dmg(work, private, receipt, args.output_dmg)
        else:
            (package if args.mode == "package" else installed_smoke)(work, binary, mcp)
    except subprocess.CalledProcessError as error:
        if error.cmd[0] == "/usr/bin/hdiutil":
            raise SystemExit(hdiutil_failure_message(error, args.mode)) from None
        tool = Path(error.cmd[0]).name
        raise SystemExit(f"macOS candidate tool {tool} failed (exit {error.returncode}).") from None
    except subprocess.TimeoutExpired:
        raise SystemExit(f"macOS candidate timed out during {args.mode} (no verified receipt).") from None


if __name__ == "__main__":
    main()

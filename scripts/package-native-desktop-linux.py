#!/usr/bin/env python3
"""Build and inspect the amd64 Debian release or development candidate without installing it."""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "crates/relai-desktop"
APP_ID = "com.relai.mcp"
BINARY = "usr/bin/relai-desktop"
PACKAGE = "relai-mcp-native-cutover"
LAUNCHER = f"{APP_ID}.Native"
MCP_BINARY = f"usr/libexec/{PACKAGE}/relai-mcp"
HEADLESS_LIBS = {
    "ld-linux-x86-64.so.2", "libc.so.6", "libm.so.6", "libpthread.so.0",
    "libdl.so.2", "librt.so.1", "libgcc_s.so.1",
}
DOC = f"usr/share/doc/{PACKAGE}"
RESOURCE_ROOT = f"usr/libexec/{PACKAGE}/resources"
RESOURCE_STAGE_SCRIPT = ROOT / "scripts/stage-node-service-resources.mjs"
RESOURCE_VERIFY_SCRIPT = ROOT / "scripts/verify-node-service-resources.mjs"
DOCTOR_COMMAND = "usr/bin/relai-mcp-config"
DOCTOR_CRATE = ROOT / "crates/relai-config-doctor"
DOCTOR_BINARY = "relai-mcp-config-doctor"
DOCTOR_TARGET = "x86_64-unknown-linux-gnu"

# Named runtime packages available on the explicitly supported Ubuntu 24.04
# candidate target. Check every directly needed ELF library against this map.
SYSTEM_LIBS = {
    "ld-linux-x86-64.so.2": "libc6",
    "libc.so.6": "libc6",
    "libm.so.6": "libc6",
    "libpthread.so.0": "libc6",
    "libdl.so.2": "libc6",
    "librt.so.1": "libc6",
    "libgcc_s.so.1": "libgcc-s1",
    "libatomic.so.1": "libatomic1",
    "libstdc++.so.6": "libstdc++6",
    "libX11.so.6": "libx11-6",
    "libXtst.so.6": "libxtst6",
    "libXext.so.6": "libxext6",
    "libxcb.so.1": "libxcb1",
    "libXau.so.6": "libxau6",
    "libXdmcp.so.6": "libxdmcp6",
    "libresolv.so.2": "libc6",
    "libfreerdp3.so.3": "libfreerdp3-3",
    "libwinpr3.so.3": "libwinpr3-3",
    "libgtk-3.so.0": "libgtk-3-0t64",
    "libgdk-3.so.0": "libgtk-3-0t64",
    "libgdk_pixbuf-2.0.so.0": "libgdk-pixbuf-2.0-0",
    "libgobject-2.0.so.0": "libglib2.0-0t64",
    "libglib-2.0.so.0": "libglib2.0-0t64",
    "libgio-2.0.so.0": "libglib2.0-0t64",
    "libcairo.so.2": "libcairo2",
    "libsoup-3.0.so.0": "libsoup-3.0-0",
    "libwebkit2gtk-4.1.so.0": "libwebkit2gtk-4.1-0",
    "libjavascriptcoregtk-4.1.so.0": "libjavascriptcoregtk-4.1-0",
}


def run(*args):
    return subprocess.check_output(args, encoding="utf-8", env={**os.environ, "LC_ALL": "C"})


def require(value, message):
    if not value:
        raise SystemExit(message)


def sha256(file):
    with file.open("rb") as body:
        return hashlib.file_digest(body, "sha256").hexdigest()


def dependencies(binary, *, desktop, headless_role="The canonical stdio executable"):
    header = run("readelf", "-hW", binary)
    require("Advanced Micro Devices X86-64" in header and "ELF64" in header,
            "Linux package expects the native x86-64 ELF executable.")
    dynamic = run("readelf", "-dW", binary)
    require("(RPATH)" not in dynamic and "(RUNPATH)" not in dynamic,
            "Package executable cannot search application-relative library paths.")
    required = set(re.findall(r"Shared library: \[([^]]+)\]", dynamic))
    unknown = required - SYSTEM_LIBS.keys()
    require(not unknown, f"Unmapped Linux runtime dependencies: {sorted(unknown)}.")
    if desktop:
        require("libwebkit2gtk-4.1.so.0" in required, "Desktop must use the system WebKitGTK.")
    else:
        require(required <= HEADLESS_LIBS, f"{headless_role} must not link a GUI runtime.")
    # Absence of the separate feature-gated smoke entry, in addition to the
    # workflow building from scratch with only custom-protocol enabled.
    data = binary.read_bytes()
    require(not any(n in data for n in [
        b"REL_AI_DESKTOP_SMOKE_HOME", b"RELAI_NATIVE_DESKTOP_SMOKE_READY", b"relai-native-smoke:",
    ]), "Refusing to package the instrumented smoke executable.")
    versions = re.findall(r"Name: GLIBC_([0-9.]+)", run("readelf", "--version-info", binary))
    require(versions, "Could not determine the minimum glibc version.")
    glibc = max(versions, key=lambda v: tuple(map(int, v.split("."))))
    packages = {SYSTEM_LIBS[lib] for lib in required} - {"libc6"}
    return glibc, packages


def resource_elf_requirements(sources, resource_root):
    """Return the libc floor and Debian packages needed by bundled ELF resources."""
    resource_files = {
        source.name for relative, source in sources.items()
        if relative.startswith(f"{resource_root}/")
    }
    packages = set()
    floors = []
    for relative, source in sources.items():
        if not relative.startswith(f"{resource_root}/"):
            continue
        header = subprocess.run(
            ["readelf", "-hW", source], encoding="utf-8", stdout=subprocess.PIPE,
            stderr=subprocess.PIPE, check=False
        )
        if header.returncode != 0 or "ELF" not in header.stdout:
            continue
        dynamic = run("readelf", "-dW", source)
        required = set(re.findall(r"Shared library: \[([^]]+)\]", dynamic))
        internal = {name for name in required if name in resource_files}
        unknown = required - internal - SYSTEM_LIBS.keys()
        require(not unknown, f"Unmapped native service dependencies in {relative}: {sorted(unknown)}")
        packages.update(SYSTEM_LIBS[name] for name in required - internal)
        versions = re.findall(r"Name: GLIBC_([0-9.]+)", run("readelf", "--version-info", source))
        if versions:
            floors.append(max(versions, key=lambda value: tuple(map(int, value.split(".")))) )
    floor = max(floors, key=lambda value: tuple(map(int, value.split(".")))) if floors else None
    return floor, packages - {"libc6"}


def selected_read_effects():
    """Reuse the npm packer's exact tripwires; no product process is started."""
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = (
        "import { SELECTED_READ_EFFECTS } from " + json.dumps(source) + ";"
        "process.stdout.write(JSON.stringify(SELECTED_READ_EFFECTS.map(effect => ({"
        "path: effect.sourcePath || effect.modulePath, contents: effect.contents}))));"
    )
    effects = json.loads(run("node", "--input-type=module", "--eval", program))
    require(isinstance(effects, list) and len(effects) == 2
            and all(isinstance(effect, dict) and set(effect) == {"path", "contents"}
                    and isinstance(effect["path"], str) and isinstance(effect["contents"], str)
                    for effect in effects), "Selected Read effect declarations are invalid.")
    replacements = {effect["path"]: effect["contents"].encode("utf-8") for effect in effects}
    require(set(replacements) == {"src/bridge/legacyRead.ts", "src/artifactResources.js"}
            and all(0 < len(data) <= 4096 and not re.search(rb"\bimport\s*(?:[('\"{*]|[A-Za-z_$])", data)
                    for data in replacements.values()),
            "Selected Read effects must be the exact import-free package tripwires.")
    return replacements


def selected_exec_effects():
    """Use the npm producer's exact Exec bodies, preserving the host's setup/cleanup."""
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = (
        "import { selectedExecEffects } from " + json.dumps(source) + ";"
        "process.stdout.write(JSON.stringify(selectedExecEffects()));"
    )
    effects = json.loads(run("node", "--input-type=module", "--eval", program))
    require(isinstance(effects, list) and len(effects) == 3
            and all(isinstance(row, dict) and set(row) == {"modulePath", "contents"}
                    and isinstance(row["modulePath"], str) and isinstance(row["contents"], str)
                    for row in effects), "Selected Exec effect declarations are invalid.")
    replacements = {row["modulePath"]: row["contents"].encode("utf-8") for row in effects}
    require(set(replacements) == {"src/bridge/execOwner.js", "src/isolatedExecution.js",
                                   "src/tools/workHistoryProjection.js"}
            and all(0 < len(data) <= 16384 for data in replacements.values())
            and replacements["src/bridge/execOwner.js"] ==
                b"export { executeCommand, projectReceipt } from '../mcp/installedExec.js';\n",
            "Selected Exec must use only the canonical action owner.")
    return replacements


READ_REMOVED_MODULES = ("src/bridge/readCursor.js", "src/bridge/readSelection.js", "src/budgetResolver.ts")
READ_FORBIDDEN_COMPILED = ("src/bridge/legacyRead.runtime.js", "src/budgetResolver.runtime.js")
READ_PROJECTION = "bin/relai-native/read-selection/project.wasm"
READ_MODULE = "src/mcp/installedReadOwnership.js"
DEB_READ = b"export const INSTALLED_READ_OWNER = 'linux-x64-deb-rust';\n"


SEARCH_MODULE = "src/mcp/installedSearchOwnership.js"
SEARCH_RANKING = "bin/relai-native/search-ranking/project.wasm"
SEARCH_BRIDGES = (
    "src/bridge/search.js", "src/bridge/searchPlanner.js", "src/bridge/searchContext.js",
    "src/bridge/searchRankingProjection.js", "src/bridge/filesystemSearchCollectorWorker.js",
)


SEMANTIC_SEARCH_BRIDGE = "src/bridge/semanticSearch.js"
SEARCH_BATCH_HOST = "src/bridge/queryBatch.js"


def semantic_search_host_modules():
    bridge = (ROOT / SEMANTIC_SEARCH_BRIDGE).read_bytes()
    batch = (ROOT / SEARCH_BATCH_HOST).read_bytes()
    canonical = (ROOT / "src/mcp/installedSemanticSearch.js").read_bytes()
    require(0 < len(bridge) <= 8 * 1024 and 0 < len(batch) <= 16 * 1024
            and canonical.count(b"import { compactBatchResult, runQueryBatch } from '../bridge/queryBatch.js';") == 1
            and canonical.count(b"async function runSemanticSearch(workspace,config,args,context)") == 1,
            "The selected Semantic Search dependency boundary changed.")
    for old, new in (
        (b"import * as batchTools from './queryBatch.js';\n", b""),
        (b"signal: deadline.signal }, batchTools);", b"signal: deadline.signal });"),
    ):
        require(bridge.count(old) == 1, "The stock Semantic Search deadline boundary changed.")
        bridge = bridge.replace(old, new, 1)
    # Text Search no longer loads JS. Semantic Search still uses these original
    # two host functions for admitted query scheduling and small result shaping.
    for start, end in (
        (b"\nfunction resolveQueryTerms(", b"\nfunction compactBatchResult("),
        (b"\nfunction enforceBatchBudgets(", b"\nfunction queryBatchAbortError("),
    ):
        require(batch.count(start) == batch.count(end) == 1 and batch.index(start) < batch.index(end),
                "The stock Search batch boundary changed.")
        batch = batch[:batch.index(start)] + batch[batch.index(end):]
    exports = (b"export {\n  compactBatchResult,\n  enforceBatchBudgets,\n  resolveBatchLimit,\n"
               b"  resolveQueryTerms,\n  runQueryBatch,\n  splitBatchLimit,\n  summarizeBatchResults\n};\n")
    require(batch.count(exports) == 1, "The stock Search batch exports changed.")
    batch = batch.replace(exports, b"export { compactBatchResult, runQueryBatch };\n", 1)
    require(b"batchTools" not in bridge
            and not re.search(rb"\b(?:resolveQueryTerms|resolveBatchLimit|splitBatchLimit|enforceBatchBudgets|"
                              rb"summarizeBatchResults|stripContext)\b", batch),
            "The installed Search host retained an obsolete Node batch policy.")
    return {SEMANTIC_SEARCH_BRIDGE: bridge, SEARCH_BATCH_HOST: batch}


def selected_search_modules():
    """Use the common Rust Text declaration plus the Debian-specific host projection."""
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = (
        "import { SELECTED_SEARCH_REMOVED_BRIDGES, selectedSearchOwnership } from " + json.dumps(source) + ";"
        "process.stdout.write(JSON.stringify([SELECTED_SEARCH_REMOVED_BRIDGES,"
        "selectedSearchOwnership('linux-x64-deb-rust')]));"
    )
    bridges, contents = json.loads(run("node", "--input-type=module", "--eval", program))
    require(bridges == list(SEARCH_BRIDGES) and isinstance(contents, str) and len(contents) <= 4096
            and contents.startswith("export const INSTALLED_SEARCH_OWNER = 'linux-x64-deb-rust';\n")
            and "LEGACY_SEARCH_OWNER_REMOVED" in contents and not re.search(r"\b(?:import|require)\b", contents),
            "Invalid installed text Search owner or retirement set.")
    return {SEARCH_MODULE: contents.encode("utf-8"), **dict.fromkeys((*SEARCH_BRIDGES, SEARCH_RANKING)),
            **semantic_search_host_modules()}


def verify_released_search_payload(resources):
    selected = selected_search_modules()
    file = resources / SEARCH_MODULE
    require(file.is_file() and not file.is_symlink() and file.read_bytes() == selected[SEARCH_MODULE]
            and not any(os.path.lexists(resources / name) for name in (*SEARCH_BRIDGES, Path(SEARCH_RANKING).parent)),
            "The extracted text Search owner is invalid or retained its legacy owner.")
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    for relative in (SEMANTIC_SEARCH_BRIDGE, SEARCH_BATCH_HOST):
        data = selected[relative]
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.stat().st_nlink == 1
                and not target.stat().st_mode & 0o111 and target.resolve(strict=True) == target
                and target.read_bytes() == data and [row for row in rows if row.get("path") == relative] == [
                    {"path": relative, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                     "executable": False}],
                "The installed Semantic Search host does not match its sealed batch interface.")


def verify_released_read_payload(resources):
    """Reopen the extracted archive, not the sources used to stage it."""
    retired = (*READ_REMOVED_MODULES, *READ_FORBIDDEN_COMPILED, Path(READ_PROJECTION).parent.as_posix())
    require(not any(os.path.lexists(resources / item) for item in retired),
            "The release archive still includes a retired Node Read payload.")
    for name, expected in {READ_MODULE: DEB_READ, **selected_read_effects(), **selected_exec_effects()}.items():
        path = resources / name
        require(path.is_file() and not path.is_symlink() and path.read_bytes() == expected,
                "The release archive did not contain only the selected Rust Read owner and exact tripwires.")


def declare_installed_read_owner(directory, resource_root, owner, binary=None, receipt=None):
    """Select the ordinary release DEB; preserve all unrelated package roles."""
    if owner is None:
        return
    require(owner == "rust" and resource_root == release_contract()["resource_root"],
            "Installed Read ownership is only supported by the explicit release DEB role.")
    require(binary is not None and receipt is not None and binary.is_file()
            and not binary.is_symlink() and binary.name == "relai-mcp"
            and receipt.is_file() and not receipt.is_symlink(),
            "Selected Read requires the separate canonical executable and its custody seal.")
    require(0 < binary.stat().st_size <= 32 * 1024 * 1024 and
            json.loads(receipt.read_bytes()) == {
                "schemaVersion": 1, "platform": "linux", "arch": "x64",
                "binary": "relai-mcp", "protocol": 2, "sha256": sha256(binary),
                "size": binary.stat().st_size,
            }, "Selected Read canonical executable does not match its custody seal.")
    root = Path(directory).resolve(strict=True)
    module = root / READ_MODULE
    expected = b"export const INSTALLED_READ_OWNER = 'unselected';\n"
    require(module.is_file() and not module.is_symlink() and module.resolve(strict=True) == module
            and module.read_bytes() == expected,
            "The staged Read ownership declaration must be regular and unselected.")
    runtime_path = root / "relai-service-runtime.json"
    require(runtime_path.is_file() and not runtime_path.is_symlink(),
            "The staged service resource receipt is missing.")
    runtime = json.loads(runtime_path.read_bytes())
    require(isinstance(runtime, dict) and runtime.get("schemaVersion") == 1
            and runtime.get("packageIdentity") == APP_ID and runtime.get("platform") == "linux"
            and runtime.get("arch") == "x64" and isinstance(runtime.get("files"), list),
            "The staged service resource receipt is not for the release DEB target.")
    require(not any(os.path.lexists(root / item) for item in READ_FORBIDDEN_COMPILED),
            "Selected DEB cannot retain a second compiled legacy Read body.")
    # Only the retired Node owner used these modules and their WASM projection.
    # Other release roles still stage the ordinary, unmodified sources.
    removals = (*READ_REMOVED_MODULES, READ_PROJECTION)
    replacements = {READ_MODULE: DEB_READ, **selected_read_effects(), **selected_exec_effects(), **dict.fromkeys(removals)}
    changes = []
    for relative, data in replacements.items():
        file = root / relative
        require(file.is_file() and not file.is_symlink() and file.resolve(strict=True) == file
                and not file.stat().st_mode & 0o111,
                "Selected Read requires regular nonexecutable staged owner modules.")
        before = file.read_bytes()
        if relative == READ_PROJECTION:
            # Unlike the checked-in JS, this input is generated at build time.
            require(before.startswith(b"\0asm\1\0\0\0")
                    and list(file.parent.iterdir()) == [file],
                    "Expected only the generated Read projection in the private stage.")
        else:
            require(before == (ROOT / relative).read_bytes(),
                    "The staged unselected Read owner differs from the source input.")
        entries = [entry for entry in runtime["files"] if isinstance(entry, dict)
                   and entry.get("path") == relative]
        require(len(entries) == 1 and entries[0].get("bytes") == len(before)
                and entries[0].get("sha256") == hashlib.sha256(before).hexdigest()
                and entries[0].get("executable") is False,
                "The unselected Read owner does not match its staged receipt.")
        changes.append((file, entries[0], data))
    # Preflight every original before editing this private stage. Raw .ts is
    # the desktop import target, so keep the target but remove its effect body.
    # The unchanged verifier below checks the entire re-sealed inventory.
    for file, entry, data in changes:
        if data is None:
            file.unlink()
            runtime["files"].remove(entry)
        else:
            file.write_bytes(data)
            entry.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
    (root / READ_PROJECTION).parent.rmdir()
    runtime_path.write_text(json.dumps(runtime, indent=2) + "\n", encoding="utf-8")


LOCAL_SETUP_HTTP_ENTRY = "bin/rel-ai-mcp-http.js"
NODE_LOCAL_SETUP_MODULES = (
    "src/localSetup.js", "src/localSetupOwner.js", "src/mcp/installedPlainLocalSetup.js",
)
LOCAL_SETUP_HTTP_LIMIT = 32 * 1024
LOCAL_SETUP_MARKERS = (b"legacy-local-setup", b"initializeLocal", b"initializePlainLocalHttpSetup",
                       b"--initialize-local", b"--fresh-work-writer", b"localSetup.js",
                       b"localSetupOwner.js", b"installedPlainLocalSetup.js")


def released_deb_http_entry():
    stock = (ROOT / LOCAL_SETUP_HTTP_ENTRY).read_bytes()
    selected, count = re.subn(
        rb"(?ms)^ *// relai-package: legacy-local-setup begin\n.*?^ *// relai-package: legacy-local-setup end\n",
        b"", stock)
    require(count == 3 and 0 < len(selected) < len(stock) <= LOCAL_SETUP_HTTP_LIMIT
            and not any(value in selected for value in LOCAL_SETUP_MARKERS),
            "The release HTTP entry may omit only the three marked Node bootstrap blocks.")
    return selected


def released_deb_local_setup_modules():
    # The regular HTTP listener has no bootstrap entry or npm setup adapter.
    # Keep localSetupClaim.js: the live state database still imports it.
    return {LOCAL_SETUP_HTTP_ENTRY: released_deb_http_entry(), **dict.fromkeys(NODE_LOCAL_SETUP_MODULES)}


def verify_released_local_setup_payload(resources):
    entry = resources / LOCAL_SETUP_HTTP_ENTRY
    info = entry.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and entry.resolve(strict=True) == entry and 0 < info.st_size <= LOCAL_SETUP_HTTP_LIMIT,
            "The release HTTP entry must be a bounded regular file.")
    payload = entry.read_bytes()
    receipt = json.loads((resources / "relai-service-runtime.json").read_bytes())
    rows = receipt.get("files")
    sha = hashlib.sha256(payload).hexdigest()
    retired = (*NODE_LOCAL_SETUP_MODULES, "src/localSetup.runtime.js")
    require(isinstance(rows, list) and payload == released_deb_http_entry() and len(payload) == info.st_size
            and not any(os.path.lexists(resources / relative) for relative in retired)
            and all(row.get("path") not in retired for row in rows)
            and [row for row in rows if row.get("path") == LOCAL_SETUP_HTTP_ENTRY] == [
                {"path": LOCAL_SETUP_HTTP_ENTRY, "bytes": len(payload), "sha256": sha, "executable": False}],
            "The release Debian archive retains a Node bootstrap owner or changes unrelated HTTP CLI code.")
    return sha


DOCTOR_PRODUCT_UX = "src/productUx.js"
NODE_DOCTOR_CLI = "bin/relai-mcp-config.js"
DOCTOR_PRODUCT_UX_LIMIT = 32 * 1024


def released_deb_product_ux():
    """Drop the omitted npm Doctor CLI's bodies, not dashboard health or other config code."""
    stock = (ROOT / DOCTOR_PRODUCT_UX).read_bytes()
    selected = stock
    for before, after in (
        (b"import { workspaceMutationSafetySummary, workspaceMutationSafetySummaryIndependent }",
         b"import { workspaceMutationSafetySummary }"),
        (b'import { runProcess, summarizeCommand } from "./process.js";\n', b""),
        (b"export { dashboardData, liveLogTail, healthMonitorLive, healthMonitorIndependent,\n"
         b"  cautionSummary, doctorFix, setupWizard, stateExport, stateImport };\n",
         b"export { dashboardData, liveLogTail, healthMonitorLive,\n"
         b"  cautionSummary, setupWizard, stateExport, stateImport };\n"),
    ):
        require(selected.count(before) == 1, "Unexpected stock Doctor-only bindings.")
        selected = selected.replace(before, after, 1)
    for signature in (
        b"function healthMonitorIndependent(config) {",
        b"async function doctorFix(config, args = {}) {",
        b"function existingDirectoryPath(rawPath, label, baseDir = process.cwd()) {",
    ):
        pattern = rb"(?ms)^" + re.escape(signature) + rb"\n.*?^\}\n\n"
        selected, count = re.subn(pattern, b"", selected)
        require(count == 1, "Unexpected stock Doctor-only function.")
    require(0 < len(selected) < len(stock) <= DOCTOR_PRODUCT_UX_LIMIT
            and not re.search(rb"\b(?:healthMonitorIndependent|workspaceMutationSafetySummaryIndependent|"
                              rb"doctorFix|existingDirectoryPath|runProcess|summarizeCommand)\b", selected),
            "The Debian dashboard still contains a stock Doctor-only dependency.")
    return selected


def verify_released_doctor_product_ux(resources):
    module = resources / DOCTOR_PRODUCT_UX
    expected = released_deb_product_ux()
    have = module.lstat()
    digest = hashlib.sha256(expected).hexdigest()
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes()).get("files")
    require(stat.S_ISREG(have.st_mode) and have.st_nlink == 1 and not have.st_mode & 0o111
            and module.resolve(strict=True) == module and have.st_size == len(expected)
            and module.read_bytes() == expected and isinstance(rows, list)
            and not os.path.lexists(resources / NODE_DOCTOR_CLI)
            and all(isinstance(row, dict) and row.get("path") != NODE_DOCTOR_CLI for row in rows)
            and [row for row in rows if row.get("path") == DOCTOR_PRODUCT_UX] == [
                {"path": DOCTOR_PRODUCT_UX, "bytes": len(expected), "sha256": digest, "executable": False}],
            "The release DEB retained the npm Doctor CLI or changed the shared dashboard code.")
    return digest


DEB_HTTP_SERVER = "src/httpServer.ts"
NODE_CONNECTOR_PUBLISH = {DEB_HTTP_SERVER: 3, "src/connectionProfile.js": 2}
DEB_ELECTRON_HTTP_ENTRY = (
    b"function startHttpServer(options: HttpServerOptions = {}): RelaiHttpServer {\n"
    b"  return createHttpServer(options,false);\n"
    b"}\n\n"
)
DEB_ELECTRON_HTTP_EXPORT = b"export { resolveHttpRequestTimeoutMs, startHttpServer, startStandaloneHttpServer };\n"
CONNECTOR_PUBLISH_LIMIT = 64 * 1024
CONNECTOR_PUBLISH_MARKERS = (b"legacy-connection-publish", b"writeConnectionProfile", b"const writeProfile")


def released_deb_connector_publish_modules():
    # The publication cut matches the signed Mac transformation. Retain
    # the historical readers and the exact standalone listener behavior.
    selected = {}
    for relative, expected in NODE_CONNECTOR_PUBLISH.items():
        stock = (ROOT / relative).read_bytes()
        payload, count = re.subn(
            rb"(?ms)^ *// relai-package: legacy-connection-publish begin\n"
            rb".*?^ *// relai-package: legacy-connection-publish end\n", b"", stock)
        require(count == expected and 0 < len(payload) < len(stock) <= CONNECTOR_PUBLISH_LIMIT
                and not any(value in payload for value in CONNECTOR_PUBLISH_MARKERS),
                "The release may omit only the marked Node connector publication code.")
        if relative == DEB_HTTP_SERVER:
            # Native Debian supervises the standalone CLI, never Electron's
            # in-process listener. Do not change shared HTTP/Work ownership.
            require(payload.count(DEB_ELECTRON_HTTP_ENTRY) == 1
                    and payload.count(DEB_ELECTRON_HTTP_EXPORT) == 1,
                    "The selected Debian HTTP entry changed its stock Electron entry points.")
            payload = payload.replace(DEB_ELECTRON_HTTP_ENTRY, b"", 1).replace(
                DEB_ELECTRON_HTTP_EXPORT,
                b"export { resolveHttpRequestTimeoutMs, startStandaloneHttpServer };\n", 1)
            require(not re.search(rb"\bstartHttpServer\b", payload),
                    "The Debian service retained the Electron HTTP constructor.")
        selected[relative] = payload
    return selected


def verify_released_connector_publish_payload(resources):
    receipt = json.loads((resources / "relai-service-runtime.json").read_bytes())
    rows = receipt.get("files")
    require(isinstance(rows, list), "The release connector publication inventory is unavailable.")
    digests = {}
    for relative, expected in released_deb_connector_publish_modules().items():
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and 0 < info.st_size <= CONNECTOR_PUBLISH_LIMIT,
                "The release connector publication resource must be a bounded regular file.")
        payload = file.read_bytes()
        sha = hashlib.sha256(payload).hexdigest()
        require(payload == expected and len(payload) == info.st_size
                and [row for row in rows if row.get("path") == relative] == [
                    {"path": relative, "bytes": len(payload), "sha256": sha, "executable": False}],
                "The release retained a Node connector publisher or Electron HTTP entry, or altered unrelated HTTP/profile code.")
        digests[relative] = sha
    return digests


NODE_STDIO_MODULES = {"src/core/mcp-runtime.ts": 6, "src/mcp/transportFallback.ts": 4}
NODE_STDIO_ENTRIES = ("src/server.js", "src/server.ts")
NODE_STDIO_FORBIDDEN = (*NODE_STDIO_ENTRIES, "bin/rel-ai-mcp.js", "src/server.runtime.js",
                        "src/core/mcp-runtime.runtime.js", "src/mcp/transportFallback.runtime.js")
NODE_STDIO_LIMIT = 64 * 1024
NODE_STDIO_MARKERS = (b"legacy-node-stdio", b"startMcpStdio", b"serveStdio", b"StdioServerTransport",
                      b"createFallbackAwareStdioTransport", b"@modelcontextprotocol/server/stdio")


def released_deb_node_stdio_modules():
    # Rust owns installed Debian stdio. Keep HTTP's SDK, principal binding,
    # HTTP request routing and shutdown; omit only the old Node entry.
    selected = dict.fromkeys(NODE_STDIO_ENTRIES)
    for relative, expected in NODE_STDIO_MODULES.items():
        stock = (ROOT / relative).read_bytes()
        payload, count = re.subn(
            rb"(?ms)^ *// relai-package: legacy-node-stdio begin\n"
            rb".*?^ *// relai-package: legacy-node-stdio end\n", b"", stock)
        require(count == expected and 0 < len(payload) < len(stock) <= NODE_STDIO_LIMIT
                and not any(marker in payload for marker in NODE_STDIO_MARKERS),
                "The release may omit only the marked Node stdio code.")
        selected[relative] = payload
    return selected


def verify_released_node_stdio_payload(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes()).get("files")
    require(isinstance(rows, list)
            and all(not os.path.lexists(resources / relative) for relative in NODE_STDIO_FORBIDDEN)
            and not any(row.get("path") in NODE_STDIO_FORBIDDEN for row in rows),
            "The Debian archive retained a Node stdio entry.")
    for relative, expected in released_deb_node_stdio_modules().items():
        if expected is None:
            continue
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and info.st_size == len(expected)
                and file.read_bytes() == expected
                and [row for row in rows if row.get("path") == relative] == [
                    {"path": relative, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                     "executable": False}],
                "The Debian archive retained Node stdio code or changed its HTTP transport.")


def _linux_service_inventory(directory):
    root = Path(directory).resolve(strict=True)
    inventory = root / "relai-service-runtime.json"
    require(inventory.is_file() and not inventory.is_symlink() and inventory.stat().st_nlink == 1,
            "Missing private Linux release service inventory.")
    runtime = json.loads(inventory.read_bytes())
    require(isinstance(runtime, dict) and runtime.get("schemaVersion") == 1 and runtime.get("packageIdentity") == APP_ID
            and runtime.get("platform") == "linux" and runtime.get("arch") == "x64"
            and isinstance(runtime.get("files"), list), "Wrong Linux release service inventory.")
    return root, inventory, runtime


def _staged_service_row(runtime, relative, previous):
    matches = [entry for entry in runtime["files"] if isinstance(entry, dict) and entry.get("path") == relative]
    require(len(matches) == 1 and matches[0].get("bytes") == len(previous)
            and matches[0].get("sha256") == hashlib.sha256(previous).hexdigest()
            and matches[0].get("executable") is False, "The staged action module differs from its receipt.")
    return matches[0]


def apply_release_action_modules(directory, resource_root, binary, receipt, replacements):
    """Preflight every changed release action module against its original sealed bytes."""
    require(resource_root == release_contract()["resource_root"] and binary is not None and receipt is not None
            and binary.is_file() and not binary.is_symlink() and binary.name == "relai-mcp"
            and receipt.is_file() and not receipt.is_symlink()
            and 0 < binary.stat().st_size <= 32 * 1024 * 1024
            and json.loads(receipt.read_bytes()) == {
                "schemaVersion": 1, "platform": "linux", "arch": "x64",
                "binary": "relai-mcp", "protocol": 2, "sha256": sha256(binary),
                "size": binary.stat().st_size,
            }, "The Linux release action requires its exact canonical executable and seal.")
    root, inventory, runtime = _linux_service_inventory(directory)
    changes = []
    for relative, data in replacements.items():
        file = root / relative
        generated = relative in ("bin/relai-native/search-ranking/project.wasm", REPLAY_PROJECTION)
        # The only admitted bin edit is the exact bootstrap-free entry.
        # This does not allow generic write access to packaged executables.
        http_entry = relative == LOCAL_SETUP_HTTP_ENTRY and data == released_deb_http_entry()
        connector = relative in NODE_CONNECTOR_PUBLISH
        if connector:
            require(data == released_deb_connector_publish_modules()[relative],
                    "The connector resource may only omit the exact stock publication blocks and Electron HTTP entry.")
        node_stdio = relative in NODE_STDIO_MODULES or relative in NODE_STDIO_ENTRIES
        if node_stdio:
            require(data == released_deb_node_stdio_modules()[relative],
                    "The Node stdio resource may only omit the exact stock stdio blocks.")
        doctor_product_ux = relative == DOCTOR_PRODUCT_UX
        if doctor_product_ux:
            require(data == released_deb_product_ux(),
                    "The dashboard resource may only omit the exact stock Doctor-only bodies.")
        git_version_callers = relative in SYSTEM_GIT_VERSION_CALLERS
        if git_version_callers:
            require(data == released_deb_system_git_version_callers()[relative],
                    "The diagnostic callers may only omit the exact Electron Git version injection.")
        core_desktop = relative in ELECTRON_CORE_DESKTOP
        if core_desktop:
            require(data == desktop_core_release_modules()[relative],
                    "The native core module may only omit the exact Electron desktop registration.")
        if relative == ELECTRON_UPDATER_VERSION_BRIDGE:
            require(data is None, "The Electron updater bridge may only be removed from Debian.")
        if relative == DESKTOP_PROJECT_HTTP_ACTIONS:
            require(data == desktop_project_http_release_module(),
                    "The desktop project handlers may only omit the exact Electron callbacks.")
        if relative in DEB_DASHBOARD_BOOTSTRAP_INPUTS:
            require(data == dashboard_bootstrap_release_modules()[relative],
                    "Only the exact Electron dashboard bootstrap may be removed.")
        browser_runtime = relative in (DEB_BROWSER_RUNTIME, DEB_BROWSER_PROFILE)
        if browser_runtime or relative in DEB_ELECTRON_BROWSER_FILES:
            require(data == browser_driver_release_modules()[relative],
                    "Only the exact Electron Browser bridge and unused profile controls may be removed.")
        core_metadata = core_desktop and relative == ELECTRON_CORE_METADATA
        changes_caller = relative in DEB_CHANGES_CALLERS
        if changes_caller:
            require(data == released_deb_changes_callers()[relative],
                    "Only the exact Node Changes fallbacks may be removed from a shared caller.")
        windows_uia = relative == DEB_WINDOWS_UIA
        if windows_uia:
            require(data == deb_windows_uia_module(),
                    "The Debian Computer adapter may preserve only its exact unsupported behavior.")
        windows_computer_helper = relative in DEB_WINDOWS_COMPUTER_HELPERS
        if windows_computer_helper:
            require(data is None, "The Windows-only Computer helper may only be removed from Debian.")
        windows_job_input = relative in DEB_WINDOWS_JOB_INPUTS
        if windows_job_input:
            require(data is None, "The Windows job controller inputs may only be removed from Debian.")
        process_read_host = relative == PROCESS_READ_HOST
        if process_read_host:
            require(data == selected_process_read_host(),
                    "Only the old Process Read action may be removed from the shared process manager.")
        replacement_limit = (LOCAL_SETUP_HTTP_LIMIT if http_entry else CONNECTOR_PUBLISH_LIMIT if connector else
                             PROCESS_READ_HOST_LIMIT if process_read_host else
                             DEB_CHANGES_CALLER_LIMIT if changes_caller else
                             DEB_BROWSER_RUNTIME_LIMIT if browser_runtime else
                             DEB_WINDOWS_UIA_LIMIT if windows_uia else
                             NODE_STDIO_LIMIT if node_stdio else DOCTOR_PRODUCT_UX_LIMIT if doctor_product_ux else
                             SYSTEM_GIT_VERSION_CALLER_LIMIT if git_version_callers else
                             WORK_STATUS_ADAPTER_LIMIT if relative == WORK_STATUS_ADAPTER else 4096)
        require(file.is_relative_to(root) and file.resolve(strict=True) == file and file.is_file()
                and file.stat().st_nlink == 1 and not file.stat().st_mode & 0o111
                and (not windows_job_input or 0 < file.stat().st_size <= 4 * 1024 * 1024)
                and (generated or http_entry or core_metadata or windows_computer_helper or windows_job_input
                     or (relative.startswith("src/") and file.suffix in (".js", ".ts")))
                and (data is None or isinstance(data, bytes) and 0 < len(data) <= replacement_limit),
                "Expected a regular staged action module.")
        previous = file.read_bytes()
        if generated:
            require(data is None and previous.startswith(b"\0asm\1\0\0\0")
                    and list(file.parent.iterdir()) == [file],
                    "Unexpected staged Replay projection." if relative == REPLAY_PROJECTION
                    else "Unexpected staged Search projection.")
        else:
            require(previous == (ROOT / relative).read_bytes(), "The staged action module differs from its source.")
        changes.append((file, _staged_service_row(runtime, relative, previous), data, generated))
    for file, entry, data, generated in changes:
        if data is None:
            file.unlink()
            runtime["files"].remove(entry)
            if generated:
                file.parent.rmdir()
        else:
            file.write_bytes(data)
            entry.update(bytes=len(data), sha256=hashlib.sha256(data).hexdigest())
    inventory.write_text(json.dumps(runtime, indent=2) + "\n", encoding="utf-8")


SNAPSHOT_MODULE = "src/mcp/installedSnapshotOwnership.js"
SNAPSHOT_MANIFESTS = "src/bridge/snapshotManifests.js"
SNAPSHOT_ADAPTER = "src/bridge/snapshot.js"
DEB_SNAPSHOT = b"export const INSTALLED_SNAPSHOT_OWNER = 'linux-x64-deb-rust';\n"


def snapshot_release_modules():
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = ("import { SELECTED_SNAPSHOT_EFFECT } from " + json.dumps(source) + ";"
               "process.stdout.write(JSON.stringify(SELECTED_SNAPSHOT_EFFECT));")
    stub = json.loads(run("node", "--input-type=module", "--eval", program))
    require(isinstance(stub, dict) and stub.get("modulePath") == SNAPSHOT_ADAPTER
            and isinstance(stub.get("contents"), str) and "import" not in stub["contents"]
            and "LEGACY_SNAPSHOT_OWNER_REMOVED" in stub["contents"], "Unexpected Snapshot package tripwire.")
    return {SNAPSHOT_MODULE: DEB_SNAPSHOT, SNAPSHOT_ADAPTER: stub["contents"].encode(), SNAPSHOT_MANIFESTS: None}


def declare_installed_snapshot_owner(directory, resource_root, binary, receipt):
    require((ROOT / SNAPSHOT_MODULE).read_bytes() == b"export const INSTALLED_SNAPSHOT_OWNER = 'unselected';\n",
            "Snapshot requires the unselected source declaration.")
    apply_release_action_modules(directory, resource_root, binary, receipt, snapshot_release_modules())


GOAL_STATUS_MODULE = "src/mcp/installedGoalStatusOwnership.js"
GOAL_STATUS_RETIRED = "src/tools/legacyGoalStatus.js"
DEB_GOAL_STATUS = (b"export const INSTALLED_GOAL_STATUS_OWNER = 'linux-x64-deb-rust';\n"
                   b"export async function goalStatus(config, args, context) {\n"
                   b"  const { invokeInstalledGoalStatus } = await import('./installedRustActions.ts');\n"
                   b"  return invokeInstalledGoalStatus(config, args, context);\n}\n")


def goal_status_release_modules():
    return {GOAL_STATUS_MODULE: DEB_GOAL_STATUS, GOAL_STATUS_RETIRED: None}


def verify_released_goal_status_payload(resources):
    marker = resources / GOAL_STATUS_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_GOAL_STATUS
            and not os.path.lexists(resources / GOAL_STATUS_RETIRED),
            "The extracted Goal Status package retained a superseded owner.")


GOAL_PAUSE_MODULE = "src/mcp/installedGoalPauseOwnership.js"
GOAL_PAUSE_RETIRED = "src/tools/legacyGoalPause.js"
DEB_GOAL_PAUSE = (b"export const INSTALLED_GOAL_PAUSE_OWNER = 'linux-x64-deb-rust';\n"
                   b"export async function pauseGoal(config, args, context) {\n"
                   b"  const { invokeInstalledGoalPause } = await import('./installedRustActions.ts');\n"
                   b"  return invokeInstalledGoalPause(config, args, context);\n}\n")


def goal_pause_release_modules():
    return {GOAL_PAUSE_MODULE: DEB_GOAL_PAUSE, GOAL_PAUSE_RETIRED: None}


def verify_released_goal_pause_payload(resources):
    marker = resources / GOAL_PAUSE_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_GOAL_PAUSE
            and not os.path.lexists(resources / GOAL_PAUSE_RETIRED),
            "The extracted Goal Pause package retained a superseded owner.")


GOAL_STOP_MODULE = "src/mcp/installedGoalStopOwnership.js"
GOAL_STOP_RETIRED = "src/tools/legacyGoalStop.js"
DEB_GOAL_STOP = (b"export const INSTALLED_GOAL_STOP_OWNER = 'linux-x64-deb-rust';\n"
                   b"export async function stopGoal(config, args, context) {\n"
                   b"  const { invokeInstalledGoalStop } = await import('./installedRustActions.ts');\n"
                   b"  return invokeInstalledGoalStop(config, args, context);\n}\n")


def goal_stop_release_modules():
    return {GOAL_STOP_MODULE: DEB_GOAL_STOP, GOAL_STOP_RETIRED: None}


def verify_released_goal_stop_payload(resources):
    marker = resources / GOAL_STOP_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_GOAL_STOP
            and not os.path.lexists(resources / GOAL_STOP_RETIRED),
            "The extracted Goal Stop package retained a superseded owner.")


GOAL_RESUME_MODULE = "src/mcp/installedGoalResumeOwnership.js"
GOAL_RESUME_RETIRED = "src/tools/legacyGoalResume.js"
DEB_GOAL_RESUME = (b"export const INSTALLED_GOAL_RESUME_OWNER = 'linux-x64-deb-rust';\n"
                   b"export async function resumeGoal(config, args, context) {\n"
                   b"  const { invokeInstalledGoalResume } = await import('./installedRustActions.ts');\n"
                   b"  return invokeInstalledGoalResume(config, args, context);\n}\n")


def goal_resume_release_modules():
    return {GOAL_RESUME_MODULE: DEB_GOAL_RESUME, GOAL_RESUME_RETIRED: None}


def verify_released_goal_resume_payload(resources):
    marker = resources / GOAL_RESUME_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_GOAL_RESUME
            and not os.path.lexists(resources / GOAL_RESUME_RETIRED),
            "The extracted Goal Resume package retained a superseded owner.")


GOAL_UPDATE_MODULE = "src/mcp/installedGoalUpdateOwnership.js"
GOAL_UPDATE_RETIRED = "src/tools/legacyGoalUpdate.js"
DEB_GOAL_UPDATE = (b"export const INSTALLED_GOAL_UPDATE_OWNER = 'linux-x64-deb-rust';\n"
                   b"export async function updateGoal(config, args, context) {\n"
                   b"  const { invokeInstalledGoalUpdate } = await import('./installedRustActions.ts');\n"
                   b"  return invokeInstalledGoalUpdate(config, args, context);\n}\n")


def goal_update_release_modules():
    return {GOAL_UPDATE_MODULE: DEB_GOAL_UPDATE, GOAL_UPDATE_RETIRED: None}


def verify_released_goal_update_payload(resources):
    marker = resources / GOAL_UPDATE_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_GOAL_UPDATE
            and not os.path.lexists(resources / GOAL_UPDATE_RETIRED),
            "The extracted Goal Update package retained a superseded owner.")


RESULT_MODULE = "src/mcp/installedWorkResultOwnership.js"
RESULT_RETIRED = "src/tools/legacyOperationResult.js"
DEB_RESULT = (b"export const INSTALLED_WORK_RESULT_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function operationResult(config, args, context) {\n"
              b"  const { invokeInstalledWorkResult } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkResult(config, args, context);\n}\n")


def result_release_modules():
    return {RESULT_MODULE: DEB_RESULT, RESULT_RETIRED: None}


def verify_released_result_payload(resources):
    marker = resources / RESULT_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_RESULT
            and not os.path.lexists(resources / RESULT_RETIRED),
            "The extracted Work Result package retained a superseded owner.")


WORK_STATUS_MODULE = "src/mcp/installedWorkStatusOwnership.js"
WORK_STATUS_RETIRED = "src/tools/legacyWorkStatus.js"
WORK_STATUS_ADAPTER = "src/nativeOrdinaryRead.js"
WORK_STATUS_ADAPTER_LIMIT = 128 * 1024
DEB_WORK_STATUS = (b"export const INSTALLED_WORK_STATUS_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function relaiStatus(config, args, context) {\n"
              b"  const { invokeInstalledWorkStatus } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkStatus(config, args, context);\n}\n")


def selected_work_status_adapter():
    # The native desktop loads source TypeScript directly, unlike compiled npm.
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = ("import { workStatusAdapterPayloads } from " + json.dumps(source) + ";"
               "process.stdout.write(JSON.stringify(workStatusAdapterPayloads({compiled:false}).selected));")
    contents = json.loads(run("node", "--input-type=module", "--eval", program))
    require(isinstance(contents, str), "Unexpected Work Status shared adapter.")
    data = contents.encode("utf-8")
    require(0 < len(data) <= WORK_STATUS_ADAPTER_LIMIT, "Unexpected Work Status shared adapter size.")
    # The Debian HTTP and Replay registrations no longer use these finite
    # stdio adapters. Keep shared Read and Process List custody byte-for-byte.
    for stock, selected in (
        (b"import { bindHealthProjection } from './bridge/legacyHttpHealth.js';\n", b""),
        (b"import { bindReplayProjection } from './bridge/legacyNativeReplay.js';\n", b""),
        (b"// The HTTP caller owns target permission, request, redirects and cancellation.\n"
         b"// The helper sees only an already-received, complete bounded response body.\n"
         b"function nativeHttpHealthAvailable(config, context) {\n"
         b"  return nativeReplayAvailable(config, context);\n}\n\n"
         b"const projectNativeHttpHealth = bindHealthProjection({\n"
         b"  VERSION, nativeHttpHealthAvailable, canAdmit: () => active < MAX_ACTIVE,\n"
         b"  takeSlot: () => { active++; }, releaseSlot: () => { active--; },\n"
         b"  assertLive, verifyPackagedHelper, runHelper, exactFields\n});\n\n", b""),
        (b"const projectNativeReplay = bindReplayProjection({\n"
         b"  VERSION, MAX_REPLAY_BYTES, nativeReplayAvailable, canAdmit: () => active < MAX_ACTIVE,\n"
         b"  takeSlot: () => { active++; }, releaseSlot: () => { active--; },\n"
         b"  assertLive, verifyPackagedHelper, runHelper, exactFields\n});\n\n", b""),
        (b"mountIdentity, nativeHttpHealthAvailable, listLegacyProcesses, nativeReplayAvailable, "
         b"projectNativeHttpHealth, projectNativeReplay,",
         b"mountIdentity, listLegacyProcesses, nativeReplayAvailable,"),
    ):
        require(data.count(stock) == 1, "Unexpected stock HTTP validation adapter boundary.")
        data = data.replace(stock, selected, 1)
    require(not re.search(rb"\b(?:bindHealthProjection|nativeHttpHealthAvailable|projectNativeHttpHealth)\b", data)
            and b"legacyHttpHealth.js" not in data,
            "A shared helper still refers to the retired HTTP validation projector.")
    require(not re.search(rb"\b(?:bindReplayProjection|projectNativeReplay)\b", data)
            and b"legacyNativeReplay.js" not in data,
            "A shared helper still refers to the retired finite Replay projector.")
    return data


def work_status_release_modules():
    return {WORK_STATUS_MODULE: DEB_WORK_STATUS, WORK_STATUS_RETIRED: None,
            WORK_STATUS_ADAPTER: selected_work_status_adapter()}


def verify_released_work_status_payload(resources):
    marker = resources / WORK_STATUS_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_STATUS
            and not os.path.lexists(resources / WORK_STATUS_RETIRED),
            "The extracted Work Status package retained a superseded owner.")
    adapter = resources / WORK_STATUS_ADAPTER
    expected = selected_work_status_adapter()
    require(adapter.is_file() and not adapter.is_symlink() and adapter.stat().st_size == len(expected)
            and adapter.read_bytes() == expected,
            "The extracted Work Status package must contain the exact shared helper without legacy Work Summary.")


WORK_BEGIN_MODULE = "src/mcp/installedWorkBeginOwnership.js"
WORK_BEGIN_RETIRED = "src/tools/legacyWorkBegin.js"
DEB_WORK_BEGIN = (b"export const INSTALLED_WORK_BEGIN_OWNER = 'linux-x64-deb-rust';\n"
                  b"export function consumeWorkBegin(_args, context) {\n"
                  b"  return context.requestTaskContext.consumeBegin(context);\n}\n")


def work_begin_release_modules():
    return {WORK_BEGIN_MODULE: DEB_WORK_BEGIN, WORK_BEGIN_RETIRED: None}


def verify_released_work_begin_payload(resources):
    marker = resources / WORK_BEGIN_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_BEGIN
            and not os.path.lexists(resources / WORK_BEGIN_RETIRED),
            "The extracted Work Begin package retained a superseded owner.")


WORK_PLAN_MODULE = "src/mcp/installedWorkPlanOwnership.js"
WORK_PLAN_RETIRED = "src/tools/legacyWorkPlan.js"
DEB_WORK_PLAN = (b"export const INSTALLED_WORK_PLAN_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function taskPlanHandler(config, args, context) {\n"
              b"  const { invokeInstalledWorkPlan } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkPlan(config, args, context);\n}\n")


def work_plan_release_modules():
    return {WORK_PLAN_MODULE: DEB_WORK_PLAN, WORK_PLAN_RETIRED: None}


def verify_released_work_plan_payload(resources):
    marker = resources / WORK_PLAN_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_PLAN
            and not os.path.lexists(resources / WORK_PLAN_RETIRED),
            "The extracted Work Plan package retained a superseded owner.")


WORK_CONTEXT_MODULE = "src/mcp/installedWorkContextOwnership.js"
WORK_CONTEXT_RETIRED = "src/tools/legacyWorkContext.js"
SKILL_DISCOVERY = "src/skillDiscovery.js"
DEB_WORK_CONTEXT = (b"export const INSTALLED_WORK_CONTEXT_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function taskContextHandler(config, args, context) {\n"
              b"  const { invokeInstalledWorkContext } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkContext(config, args, context);\n}\n")


def work_context_release_modules():
    return {WORK_CONTEXT_MODULE: DEB_WORK_CONTEXT, WORK_CONTEXT_RETIRED: None}


def verify_released_work_context_payload(resources):
    marker = resources / WORK_CONTEXT_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_CONTEXT
            and not os.path.lexists(resources / WORK_CONTEXT_RETIRED),
            "The extracted Work Context package retained a superseded owner.")


def verify_released_skill_discovery_payload(resources):
    require(not os.path.lexists(resources / SKILL_DISCOVERY),
            "The release archive still contains the retired Node skill discovery module.")


WORK_STOP_MODULE = "src/mcp/installedWorkStopOwnership.js"
WORK_STOP_RETIRED = "src/tools/legacyWorkStop.js"
DEB_WORK_STOP = (b"export const INSTALLED_WORK_STOP_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function stopTaskOperations(config, args, context) {\n"
              b"  const { invokeInstalledWorkStop } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkStop(config, args, context);\n}\n")


def work_stop_release_modules():
    return {WORK_STOP_MODULE: DEB_WORK_STOP, WORK_STOP_RETIRED: None}


def verify_released_work_stop_payload(resources):
    marker = resources / WORK_STOP_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_STOP
            and not os.path.lexists(resources / WORK_STOP_RETIRED),
            "The extracted Work Stop package retained a superseded owner.")


WORK_CANCEL_MODULE = "src/mcp/installedWorkCancelOwnership.js"
WORK_CANCEL_RETIRED = "src/tools/legacyWorkCancel.js"
DEB_WORK_CANCEL = (b"export const INSTALLED_WORK_CANCEL_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function cancelTask(config, args, context) {\n"
              b"  const { invokeInstalledWorkCancel } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkCancel(config, args, context);\n}\n")


def work_cancel_release_modules():
    return {WORK_CANCEL_MODULE: DEB_WORK_CANCEL, WORK_CANCEL_RETIRED: None}


def verify_released_work_cancel_payload(resources):
    marker = resources / WORK_CANCEL_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_CANCEL
            and not os.path.lexists(resources / WORK_CANCEL_RETIRED),
            "The extracted Work Cancel package retained a superseded owner.")


WORK_FINISH_MODULE = "src/mcp/installedWorkFinishOwnership.js"
WORK_FINISH_RETIRED = "src/tools/legacyWorkFinish.js"
DEB_WORK_FINISH = (b"export const INSTALLED_WORK_FINISH_OWNER = 'linux-x64-deb-rust';\n"
              b"export async function completeTask(config, args, context) {\n"
              b"  const { invokeInstalledWorkFinish } = await import('./installedRustActions.ts');\n"
              b"  return invokeInstalledWorkFinish(config, args, context);\n}\n")


def work_finish_release_modules():
    return {WORK_FINISH_MODULE: DEB_WORK_FINISH, WORK_FINISH_RETIRED: None}


def verify_released_work_finish_payload(resources):
    marker = resources / WORK_FINISH_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_WORK_FINISH
            and not os.path.lexists(resources / WORK_FINISH_RETIRED),
            "The extracted Work Finish package retained a superseded owner.")


HISTORY_MODULE = "src/mcp/installedWorkHistoryOwnership.js"
HISTORY_RETIRED = ("src/tools/history.ts", "src/tools/legacyHistoryProjection.js")
DEB_HISTORY = (b"export const INSTALLED_WORK_HISTORY_OWNER = 'linux-x64-deb-rust';\n"
               b"export async function workspaceHistory(config, args, context) {\n"
               b"  const { invokeInstalledWorkHistory } = await import('./installedRustActions.ts');\n"
               b"  return invokeInstalledWorkHistory(config, args, context);\n}\n")


def history_release_modules():
    return {HISTORY_MODULE: DEB_HISTORY, **dict.fromkeys(HISTORY_RETIRED)}


def verify_released_history_payload(resources):
    marker = resources / HISTORY_MODULE
    require(marker.is_file() and not marker.is_symlink() and marker.read_bytes() == DEB_HISTORY
            and not any(os.path.lexists(resources / file)
                        for file in (*HISTORY_RETIRED, "src/tools/history.runtime.js")),
            "The extracted Work history package retained a superseded owner.")


def verify_released_snapshot_payload(resources):
    for relative, expected in snapshot_release_modules().items():
        file = resources / relative
        if expected is None:
            require(not os.path.lexists(file), "The release archive still contains the old Snapshot manifest reader.")
        else:
            require(not file.is_symlink() and file.is_file() and file.read_bytes() == expected,
                    "The release archive does not contain the exact selected Snapshot module.")


DIAGNOSTICS_MODULE = "src/bridge/diagnosticsRunner.js"
DEB_DIAGNOSTICS = b"export { relaiDiagnosticsRun } from '../mcp/installedDiagnostics.js';\n"


def verify_released_diagnostics_payload(resources):
    target = resources / DIAGNOSTICS_MODULE
    require(target.is_file() and not target.is_symlink() and target.read_bytes() == DEB_DIAGNOSTICS,
            "The installed Diagnostics owner must be the canonical action.")


def draft_pr_release_modules():
    return {
        "src/repo/publicDraftPr.js": b"export { draftPr } from '../mcp/installedDraftPr.js';\n",
        "src/repo/draftDiffOwner.js": (
            b"export { executeDraftDiffUnit as runDraftDiffObservation, executeDraftRefUnit as runDraftRefObservation } from '../mcp/installedExec.js';\n"
        ),
    }


def verify_released_draft_pr_payload(resources):
    for relative, data in draft_pr_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed local PR draft owner must be the canonical action.")


def push_release_modules():
    return {
        "src/repo/publicPush.js": b"export { pushBranch } from '../mcp/installedPush.js';\n",
        "src/repo/pushEffectOwner.js": b"export { executePushCommand as runPushEffect, executePushRemoteNames as readPushRemoteNames, executePushRemoteUrls as readPushRemoteUrls, executePushReference as readPushReference } from '../mcp/installedExec.js';\n",
    }


def verify_released_push_payload(resources):
    for relative, data in push_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Git Push owner must be the canonical action.")


COMMIT_COMMAND_OWNER = "src/repo/commitCommandOwner.js"
DEB_COMMIT_COMMAND_REMOVED = (
    b"// Selected Debian uses only its pinned Rust Commit guest.\n"
    b"async function retired() {\n"
    b"  throw Object.assign(new Error('Legacy installed Commit commands were removed.'),\n"
    b"    {code:'LEGACY_COMMIT_COMMAND_REMOVED',retryable:false,executed:false});\n"
    b"}\n"
    b"export { retired as readLegacyCommitIndexLocation, retired as runLegacyCommitCommand };\n"
)


def commit_release_modules():
    return {"src/repo/publicCommit.js": b"export { commit } from '../mcp/installedCommit.js';\n",
            COMMIT_COMMAND_OWNER: DEB_COMMIT_COMMAND_REMOVED}


def verify_released_commit_payload(resources):
    for relative, data in commit_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The extracted Commit retained a superseded transaction command owner.")


def restore_release_modules():
    return {"src/bridge/restore.js": b"export { relaiRestorePaths } from '../mcp/installedRestore.js';\n"}


def verify_released_restore_payload(resources):
    for relative, data in restore_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Restore owner must be the canonical action.")


UNIFIED_PATCH_OWNER = "src/bridge/unifiedPatchOwner.js"
DEB_UNIFIED_PATCH_OWNER = (
    b"// Selected Debian has no stock Unified Edit Git commands.\n"
    b"async function retired() {\n"
    b"  throw Object.assign(new Error('Legacy Unified Edit ownership was removed.'),\n"
    b"    {code:'LEGACY_UNIFIED_EDIT_REMOVED',retryable:false,executed:false});\n"
    b"}\n"
    b"export { retired as authorizeStockUnifiedPatch, retired as inspectStockUnifiedPatch, retired as applyStockUnifiedPatch };\n"
)


def edit_release_modules():
    return {
        "src/bridge/editOwner.js": b"export { executeEdit } from '../mcp/installedEdit.js';\n",
        UNIFIED_PATCH_OWNER: DEB_UNIFIED_PATCH_OWNER,
    }


def verify_released_edit_payload(resources):
    for relative, data in edit_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Edit owner must be the canonical action.")


def ui_stop_release_modules():
    return {"src/computer/uiStopOwner.js": b"export { uiConsole, uiInteract, uiNavigate, uiNetwork, uiReload, uiScreenshot, uiSnapshot, uiStart, uiStop, uiViewport } from '../mcp/installedUiStop.js';\n"}


def verify_released_ui_stop_payload(resources):
    for relative, data in ui_stop_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed UI Stop owner must be the canonical action.")


DEB_BROWSER_RUNTIME = "src/browser/browserRuntime.ts"
DEB_BROWSER_PROFILE = "src/browser/browserProfile.ts"
DEB_PLAYWRIGHT_BROWSER_DRIVER = "src/browser/playwrightBrowserDriver.ts"
DEB_ELECTRON_BROWSER_FILES = ("src/browser/browserDriver.ts", "src/browser/nativeBridge.ts")
DEB_ELECTRON_BROWSER_FORBIDDEN = (*DEB_ELECTRON_BROWSER_FILES, "src/browser/browserDriver.runtime.js",
                                  "src/browser/nativeBridge.runtime.js", "src/browser/browserProfile.runtime.js")
DEB_BROWSER_RUNTIME_LIMIT = 64 * 1024


def browser_driver_release_modules():
    # Only Electron's utility supplied the private native bridge. The
    # standalone Debian service has always selected the local driver.
    stock = (ROOT / DEB_BROWSER_RUNTIME).read_bytes()
    before = (b"import { clearBrowserProfileSession, launchBrowserDriver, type BrowserPageDriver, "
              b"type BrowserPageResult, type LocalBrowserDriver, type StagedBrowserUpload } from './browserDriver.ts';\n")
    after = (b"import { launchLocalBrowserDriver as launchBrowserDriver, type BrowserPageDriver, "
             b"type BrowserPageResult, type LocalBrowserDriver, type StagedBrowserUpload } from './playwrightBrowserDriver.ts';\n")
    clear = b"      await clearBrowserProfileSession(directory);\n"
    require(stock.count(before) == stock.count(clear) == 1 and len(stock) <= DEB_BROWSER_RUNTIME_LIMIT,
            "The selected Debian Browser runtime changed its old Electron bridge seam.")
    runtime = stock.replace(before, after, 1).replace(clear, b"", 1)
    require(not re.search(rb"(?:\./browserDriver\.ts|\./nativeBridge\.ts|clearBrowserProfileSession)", runtime),
            "The Debian Browser runtime retained an Electron IPC dependency.")
    # These three bodies are reachable only from Electron desktop-host IPC.
    # Unlike the global Clear, Browser's per-principal clear_profile stays.
    profile = (ROOT / DEB_BROWSER_PROFILE).read_bytes()
    require(0 < len(profile) <= DEB_BROWSER_RUNTIME_LIMIT, "Invalid Browser profile module size.")
    body, separator, exports = profile.partition(b"\nexport {\n")
    require(separator and exports.endswith(b"};\nexport type { BrowserProfileMode };\n"),
            "The Debian Browser profile exports changed.")
    for name in (b"clearPersistentBrowserProfiles", b"persistentBrowserProfileDirectories", b"forgetPersistentBrowserSite"):
        declaration = rb"(?ms)^(?:async )?function " + name + rb"\([^\n]+\n.*?^}\n\n"
        body, declarations = re.subn(declaration, b"", body)
        exports, bindings = re.subn(rb"\b" + name + rb", ?", b"", exports)
        require(declarations == bindings == 1 and name not in body and name not in exports,
                "The Debian Browser profile controls no longer match the Electron-only bodies.")
    return {**dict.fromkeys(DEB_ELECTRON_BROWSER_FILES), DEB_BROWSER_RUNTIME: runtime,
            DEB_BROWSER_PROFILE: body + separator + exports}


def verify_released_browser_driver_payload(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not any(os.path.lexists(resources / path) for path in DEB_ELECTRON_BROWSER_FORBIDDEN)
            and all(row["path"] not in DEB_ELECTRON_BROWSER_FORBIDDEN for row in rows),
            "The Debian service retained an Electron Browser bridge resource.")
    driver = DEB_PLAYWRIGHT_BROWSER_DRIVER
    modules = browser_driver_release_modules()
    expected = {relative: modules[relative] for relative in (DEB_BROWSER_RUNTIME, DEB_BROWSER_PROFILE)}
    expected[driver] = (ROOT / driver).read_bytes()
    for relative, data in expected.items():
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and 0 < info.st_size == len(data) <= DEB_BROWSER_RUNTIME_LIMIT
                and file.read_bytes() == data and [row for row in rows if row["path"] == relative] == [
                    {"path": relative, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                     "executable": False}],
                "The Debian service changed the selected Browser runtime or its local driver.")


def browser_start_release_modules():
    return {"src/browser/startOwner.js": b"export { browserStart } from '../mcp/installedBrowserStart.js';\n"}


def verify_released_browser_start_payload(resources):
    for relative, data in browser_start_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Start owner must be the canonical action.")


def browser_download_release_modules():
    return {"src/browser/downloadOwner.js": b"export { browserDownload } from '../mcp/installedBrowserDownload.js';\n"}


def verify_released_browser_download_payload(resources):
    for relative, data in browser_download_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser download owner must be the canonical action.")


def browser_screenshot_release_modules():
    return {"src/browser/screenshotOwner.js": b"export { browserScreenshot } from '../mcp/installedBrowserScreenshot.js';\n"}


def verify_released_browser_screenshot_payload(resources):
    for relative, data in browser_screenshot_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser screenshot owner must be the canonical action.")


def browser_status_release_modules():
    return {"src/browser/statusOwner.js": b"export { browserStatus } from '../mcp/installedBrowserStatus.js';\n"}


def browser_stop_release_modules():
    return {"src/browser/stopOwner.js": b"export { browserStop } from '../mcp/installedBrowserStop.js';\n"}


def verify_released_browser_stop_payload(resources):
    for relative, data in browser_stop_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Stop owner must be the canonical action.")


def browser_interact_release_modules():
    return {"src/browser/interactOwner.js": b"export { browserInteract } from '../mcp/installedBrowserInteract.js';\n"}


def verify_released_browser_interact_payload(resources):
    for relative, data in browser_interact_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Interact owner must be the canonical action.")


def browser_tabs_release_modules():
    return {"src/browser/tabsOwner.js": b"export { browserTabs } from '../mcp/installedBrowserTabs.js';\n"}


def verify_released_browser_tabs_payload(resources):
    for relative, data in browser_tabs_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Tabs owner must be the canonical action.")


def browser_handoff_release_modules():
    return {"src/browser/handoffOwner.js": b"export { browserHandoff } from '../mcp/installedBrowserHandoff.js';\n"}


def verify_released_browser_handoff_payload(resources):
    for relative, data in browser_handoff_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Handoff owner must be the canonical action.")

def browser_navigate_release_modules():
    return {"src/browser/navigateOwner.js": b"export { browserNavigate } from '../mcp/installedBrowserNavigate.js';\n"}


def verify_released_browser_navigate_payload(resources):
    for relative, data in browser_navigate_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Navigate owner must be the canonical action.")

def browser_resume_release_modules():
    return {"src/browser/resumeOwner.js": b"export { browserResume } from '../mcp/installedBrowserResume.js';\n"}


def verify_released_browser_resume_payload(resources):
    for relative, data in browser_resume_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Resume owner must be the canonical action.")


def browser_snapshot_release_modules():
    return {"src/browser/snapshotOwner.js": b"export { browserSnapshot } from '../mcp/installedBrowserSnapshot.js';\n"}


def verify_released_browser_snapshot_payload(resources):
    for relative, data in browser_snapshot_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Snapshot owner must be the canonical action.")


def browser_open_tab_release_modules():
    return {"src/browser/openTabOwner.js": b"export { browserOpenTab } from '../mcp/installedBrowserOpenTab.js';\n"}


def verify_released_browser_open_tab_payload(resources):
    for relative, data in browser_open_tab_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Open Tab owner must be the canonical action.")

def browser_upload_release_modules():
    return {"src/browser/uploadOwner.js": b"export { browserUpload } from '../mcp/installedBrowserUpload.js';\n"}


def verify_released_browser_upload_payload(resources):
    for relative, data in browser_upload_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Upload owner must be the canonical action.")


def verify_released_browser_status_payload(resources):
    for relative, data in browser_status_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser status owner must be the canonical action.")


def browser_close_tab_release_modules():
    return {"src/browser/closeTabOwner.js": b"export { browserCloseTab } from '../mcp/installedBrowserCloseTab.js';\n"}


def verify_released_browser_close_tab_payload(resources):
    for relative, data in browser_close_tab_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Browser Close Tab owner must be the canonical action.")


REVEAL_OWNER = "src/desktop/revealPathOwner.js"
REVEAL_RETIRED = "src/desktop/legacyRevealPath.js"
REVEAL_HOST = "src/mcp/installedDesktopReveal.js"


def desktop_reveal_release_modules():
    return {
        REVEAL_OWNER: b"export { revealDesktopPath } from '../mcp/installedDesktopReveal.js';\n",
        REVEAL_RETIRED: None,
    }


def verify_released_desktop_reveal_payload(resources):
    verify_released_desktop_action_payload(resources, REVEAL_OWNER, REVEAL_HOST, REVEAL_RETIRED,
                                           desktop_reveal_release_modules(), "Reveal")


OPEN_PATH_OWNER = "src/desktop/openPathOwner.js"
OPEN_PATH_RETIRED = "src/desktop/legacyOpenPath.js"
OPEN_PATH_HOST = REVEAL_HOST


def desktop_open_path_release_modules():
    return {
        OPEN_PATH_OWNER: b"export { openDesktopPath } from '../mcp/installedDesktopReveal.js';\n",
        OPEN_PATH_RETIRED: None,
    }


def verify_released_desktop_open_path_payload(resources):
    verify_released_desktop_action_payload(resources, OPEN_PATH_OWNER, OPEN_PATH_HOST, OPEN_PATH_RETIRED,
                                           desktop_open_path_release_modules(), "Open Path")


OPEN_URI_OWNER = "src/desktop/openUriOwner.js"
OPEN_URI_RETIRED = "src/desktop/legacyOpenUri.js"
OPEN_URI_HOST = "src/mcp/installedDesktopOpenUri.js"


def desktop_open_uri_release_modules():
    return {
        OPEN_URI_OWNER: b"export { openDesktopUri } from '../mcp/installedDesktopOpenUri.js';\n",
        OPEN_URI_RETIRED: None,
    }


def verify_released_desktop_open_uri_payload(resources):
    verify_released_desktop_action_payload(resources, OPEN_URI_OWNER, OPEN_URI_HOST, OPEN_URI_RETIRED,
                                           desktop_open_uri_release_modules(), "URI")


APPLICATION_OWNER = "src/desktop/launchApplicationOwner.js"
APPLICATION_RETIRED = "src/desktop/legacyLaunchApplication.js"
APPLICATION_HOST = OPEN_URI_HOST


def desktop_application_release_modules():
    return {
        APPLICATION_OWNER: b"export { launchDesktopApplication } from '../mcp/installedDesktopOpenUri.js';\n",
        APPLICATION_RETIRED: None,
    }


def verify_released_desktop_application_payload(resources):
    verify_released_desktop_action_payload(resources, APPLICATION_OWNER, APPLICATION_HOST, APPLICATION_RETIRED,
                                           desktop_application_release_modules(), "Launch Application")


def verify_released_desktop_action_payload(resources, owner, host, retired, replacements, role):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    for relative, expected in (
        (owner, replacements[owner]),
        (host, (ROOT / host).read_bytes()),
    ):
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.resolve(strict=True) == target
                and target.stat().st_nlink == 1 and not target.stat().st_mode & 0o111
                and target.read_bytes() == expected
                and [entry for entry in rows if entry["path"] == relative] == [
                    {"path": relative, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                     "executable": False}],
                f"The release DEB {role} launcher does not bind the selected canonical action.")
    require(not os.path.lexists(resources / retired)
            and all(entry["path"] != retired for entry in rows),
            f"The release DEB still contains the legacy desktop {role} owner.")


def computer_displays_release_modules():
    return {
        "src/computer/displaysOwner.js": b"export { computerDisplays } from '../mcp/installedComputerDisplays.js';\n",
        "src/computer/batchOwner.js": b"export { computerBatch } from '../mcp/installedComputerBatch.js';\n",
    }


def verify_released_computer_displays_payload(resources):
    for relative, data in computer_displays_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Computer Displays or Batch owner must be the canonical action.")
    # The registration alone also matched the former Rust projector, which
    # still asked Node to run xrandr and supply stdout. Inspect the exact
    # extracted service modules, not merely their registration.
    for relative, retired in (
        ("src/mcp/installedComputerDisplays.js", (b"runReadOnlyProcess", b"/usr/bin/xrandr")),
        ("src/mcp/installedRustActions.ts", (b"computerDisplaysRequest",)),
    ):
        target = resources / relative
        require(target.is_file() and not target.is_symlink(),
                "The installed Computer Displays execution module is missing.")
        installed = target.read_bytes()
        require(installed == (ROOT / relative).read_bytes() and not any(token in installed for token in retired),
                "The installed Computer Displays action retained its superseded Node probe.")


def computer_status_release_modules():
    return {
        "src/computer/statusOwner.js": (
            b"export { computerStatus, computerStop, computerApp } from '../mcp/installedComputerStatus.js';\n"
            b"export async function renderComputerStatus() { throw new Error('LEGACY_COMPUTER_STATUS_OWNER_REMOVED'); }\n"
        ),
    }


def verify_released_computer_status_payload(resources):
    for relative, data in computer_status_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Computer status owner must be the canonical action.")


def compose_release_modules():
    return {"src/tools/composition.js": b"export { composeTools } from '../mcp/installedCompose.js';\n"}


def verify_released_compose_payload(resources):
    for relative, data in compose_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Compose owner must be the canonical action.")


def inspect_readiness_release_modules():
    return {
        "src/repository/intelligence/publicSymbol.js":
            b"export { inspectSymbol } from '../../mcp/installedInspectSymbol.js';\n",
        "src/repository/intelligence/publicTrace.js":
            b"export { inspectTrace } from '../../mcp/installedInspectTrace.js';\n",
        "src/repository/intelligence/publicHover.js":
            b"export { inspectHover } from '../../mcp/installedInspectHover.js';\n",
        "src/repository/intelligence/publicReferences.js":
            b"export { inspectReferences } from '../../mcp/installedInspectReferences.js';\n",
        "src/repository/intelligence/publicDefinition.js":
            b"export { inspectDefinition } from '../../mcp/installedInspectHover.js';\n",
        "src/repository/intelligence/publicImplementation.js":
            b"export { inspectImplementation } from '../../mcp/installedInspectHover.js';\n",
        "src/repository/intelligence/publicImpact.js":
            b"export { inspectImpact } from '../../mcp/installedInspectImpact.js';\n",
        "src/repository/intelligence/publicRelated.js":
            b"export { inspectRelated } from '../../mcp/installedInspectRelated.js';\n",
        "src/repository/intelligence/publicArchitecture.js":
            b"export { inspectArchitecture } from '../../mcp/installedInspectArchitecture.js';\n",
        "src/repository/intelligence/publicAudit.js":
            b"export { inspectAudit } from '../../mcp/installedInspectAudit.js';\n",
        "src/repository/intelligence/publicSemantic.js":
            b"export { runSemanticSearch } from '../../mcp/installedSemanticSearch.js';\n",
        "src/repository/intelligence/publicReadiness.js":
            b"export { inspectReadiness } from '../../mcp/installedInspectReadiness.js';\n",
    }


def verify_released_inspect_readiness_payload(resources):
    for relative, data in inspect_readiness_release_modules().items():
        target = resources / relative
        require(target.is_file() and not target.is_symlink() and target.read_bytes() == data,
                "The installed Inspect readiness owner must be the canonical action.")


HTTP_PROBE_MODULE = "src/bridge/httpProbe.js"
HTTP_PROBE_RETIRED = "src/bridge/legacyHttpHealth.js"


def http_probe_release_modules():
    return {
        HTTP_PROBE_MODULE: b"export { relaiHttpProbe } from '../mcp/installedHttpProbe.js';\n",
        HTTP_PROBE_RETIRED: None,
    }


def verify_released_http_probe_payload(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not os.path.lexists(resources / HTTP_PROBE_RETIRED)
            and all(row.get("path") != HTTP_PROBE_RETIRED for row in rows),
            "The release archive retained the superseded HTTP validation projector.")
    owners = {HTTP_PROBE_MODULE: http_probe_release_modules()[HTTP_PROBE_MODULE],
              WORK_STATUS_ADAPTER: selected_work_status_adapter()}
    for relative, data in owners.items():
        target = resources / relative
        require(not target.is_symlink() and target.is_file(),
                "The installed HTTP probe is missing its sealed canonical modules.")
        info = target.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and target.resolve(strict=True) == target and info.st_size == len(data)
                and target.read_bytes() == data and [row for row in rows if row.get("path") == relative] == [
                    {"path": relative, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                     "executable": False}],
                "The installed HTTP probe must use only the sealed canonical action.")


CHECKS_MODULE = "src/bridge/validation.js"
DEB_CHECKS = (b"export { relaiVerify } from '../mcp/installedChecks.js';\n"
              b"export { hasRequestedChecks } from './validationChecks.js';\n")


def verify_released_checks_payload(resources):
    target = resources / CHECKS_MODULE
    require(target.is_file() and not target.is_symlink() and target.read_bytes() == DEB_CHECKS,
            "The installed Checks owner must be the canonical action.")


PROCESS_LIST_MODULE = "src/mcp/installedProcessListOwnership.js"
PROCESS_LIST_ADAPTER = "src/bridge/legacyProcessList.js"
DEB_PROCESS_LIST = b"export const INSTALLED_PROCESS_LIST_OWNER = 'linux-x64-deb-rust';\n"
PROCESS_WRITE_MODULE = "src/mcp/installedProcessWriteOwnership.js"
PROCESS_WRITE_RETIRED = "src/bridge/legacyProcessWrite.js"
DEB_PROCESS_WRITE = (b"export const INSTALLED_PROCESS_WRITE_OWNER = 'linux-x64-deb-rust';\n"
                     b"export const legacyProcessWrite = undefined;\n")
PROCESS_START_MODULE = "src/mcp/installedProcessStartOwnership.js"
PROCESS_START_RETIRED = "src/bridge/legacyProcessStart.js"
DEB_PROCESS_START = (b"export const INSTALLED_PROCESS_START_OWNER = 'linux-x64-deb-rust';\n"
                     b"export const legacyProcessStart = undefined;\n")
PROCESS_STOP_MODULE = "src/mcp/installedProcessStopOwnership.js"
PROCESS_STOP_RETIRED = "src/bridge/legacyProcessStop.js"
DEB_PROCESS_STOP = (b"export const INSTALLED_PROCESS_STOP_OWNER = 'linux-x64-deb-rust';\n"
                     b"export const legacyProcessStop = undefined;\n")
PROCESS_READ_MODULE = "src/mcp/installedProcessReadOwnership.js"
PROCESS_READ_ADAPTER = "src/bridge/legacyProcessRead.js"
PROCESS_READ_HOST = "src/processManager.ts"
PROCESS_READ_HOST_LIMIT = 192 * 1024
DEB_PROCESS_READ = b"export const INSTALLED_PROCESS_READ_OWNER = 'linux-x64-deb-rust';\n"


def selected_process_read_host():
    selected = (ROOT / PROCESS_READ_HOST).read_bytes()
    require(0 < len(selected) <= PROCESS_READ_HOST_LIMIT, "Unexpected stock process manager size.")
    # Keep the canonical observation/lease and the authenticated dashboard's
    # separate log range entry point. Only the old public Process Read is gone.
    for legacy in (
        b"import { INSTALLED_PROCESS_READ_OWNER } from './mcp/installedProcessReadOwnership.js';\n",
        b"import { legacyProcessRead } from './bridge/legacyProcessRead.js';\n",
        b"function readManagedProcess(config: ManagedProcessConfig, args: ManagedProcessArgs = {}, "
        b"context: ManagedProcessContext = {}) {\n"
        b"  const record = requireProcess(config, args.processId);\n"
        b"  assertProcessAccess(config, record, args, context, { requireSession: false });\n"
        b"  return legacyProcessRead(record, args, { clampNumber, processMetadataRevision, readLogRange, processSnapshot });\n"
        b"}\n\n",
        b"  if (INSTALLED_PROCESS_READ_OWNER === 'unselected') return readManagedProcess(config,args,context);\n",
        b"  readManagedProcess,\n",
    ):
        require(selected.count(legacy) == 1, "The stock Process Read compatibility boundary changed.")
        selected = selected.replace(legacy, b"", 1)
    require(not re.search(rb"\b(?:legacyProcessRead|readManagedProcess|INSTALLED_PROCESS_READ_OWNER)\b", selected)
            and b"return invokeInstalledProcessRead(config, args, context, closed => "
                b"observeProcessRead(config,args,context,closed));" in selected,
            "The shared process manager retained the old Process Read or lost its selected route.")
    return selected


def process_release_modules():
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = ("import { SELECTED_PROCESS_LIST_EFFECT } from " + json.dumps(source) + ";"
               "process.stdout.write(JSON.stringify(SELECTED_PROCESS_LIST_EFFECT));")
    stub = json.loads(run("node", "--input-type=module", "--eval", program))
    require(isinstance(stub, dict) and stub.get("modulePath") == PROCESS_LIST_ADAPTER
            and isinstance(stub.get("contents"), str) and "import" not in stub["contents"]
            and "LEGACY_PROCESS_LIST_OWNER_REMOVED" in stub["contents"], "Unexpected Process List package tripwire.")
    return {PROCESS_LIST_MODULE: DEB_PROCESS_LIST, PROCESS_LIST_ADAPTER: stub["contents"].encode(),
            PROCESS_READ_MODULE: DEB_PROCESS_READ, PROCESS_READ_ADAPTER: None,
            PROCESS_READ_HOST: selected_process_read_host(),
            PROCESS_WRITE_MODULE: DEB_PROCESS_WRITE, PROCESS_WRITE_RETIRED: None,
            PROCESS_START_MODULE: DEB_PROCESS_START, PROCESS_START_RETIRED: None,
            PROCESS_STOP_MODULE: DEB_PROCESS_STOP, PROCESS_STOP_RETIRED: None}


def declare_installed_process_owners(directory, resource_root, binary, receipt):
    require((ROOT / PROCESS_LIST_MODULE).read_bytes() == b"export const INSTALLED_PROCESS_LIST_OWNER = 'unselected';\n",
            "Process List requires the unselected source declaration.")
    require((ROOT / PROCESS_READ_MODULE).read_bytes() == b"export const INSTALLED_PROCESS_READ_OWNER = 'unselected';\n",
            "Process Read requires the unselected source declaration.")
    require((ROOT / PROCESS_WRITE_MODULE).read_bytes() == (
                b"export const INSTALLED_PROCESS_WRITE_OWNER = 'unselected';\n"
                b"export { legacyProcessWrite } from '../bridge/legacyProcessWrite.js';\n"),
            "Process Write requires the unselected source declaration.")
    require((ROOT / PROCESS_START_MODULE).read_bytes() == (
                b"export const INSTALLED_PROCESS_START_OWNER = 'unselected';\n"
                b"export { legacyProcessStart } from '../bridge/legacyProcessStart.js';\n"),
            "Process Start requires the unselected source declaration.")
    require((ROOT / PROCESS_STOP_MODULE).read_bytes() == (
                b"export const INSTALLED_PROCESS_STOP_OWNER = 'unselected';\n"
                b"export { legacyProcessStop } from '../bridge/legacyProcessStop.js';\n"),
            "Process Stop requires the unselected source declaration.")
    apply_release_action_modules(directory, resource_root, binary, receipt, process_release_modules())


def verify_released_process_read_payload(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not os.path.lexists(resources / PROCESS_READ_ADAPTER)
            and all(row.get("path") != PROCESS_READ_ADAPTER for row in rows),
            "The release archive retained the superseded Node Process Read owner.")
    for relative, expected in ((PROCESS_READ_MODULE, DEB_PROCESS_READ),
                               (PROCESS_READ_HOST, selected_process_read_host())):
        file = resources / relative
        require(file.is_file() and not file.is_symlink() and file.resolve(strict=True) == file
                and file.stat().st_nlink == 1 and not file.stat().st_mode & 0o111
                and file.read_bytes() == expected and [row for row in rows if row.get("path") == relative] == [
                    {"path": relative, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                     "executable": False}],
                "The installed Process Read owner and shared host must match their exact sealed bytes.")


def verify_released_process_payload(resources):
    verify_released_process_read_payload(resources)
    for relative, expected in process_release_modules().items():
        if relative in (PROCESS_READ_MODULE, PROCESS_READ_HOST, PROCESS_READ_ADAPTER):
            continue
        file = resources / relative
        if expected is None:
            require(not os.path.lexists(file), "The release package retained a superseded public process owner.")
        else:
            require(not file.is_symlink() and file.is_file() and file.read_bytes() == expected,
                    "The release archive lacks an exact selected Process List, Read or Write module.")


REPLAY_MODULE = "src/mcp/installedReplayOwnership.js"
REPLAY_CHECKSUM = "src/bridge/reviewReplayChecksum.js"
REPLAY_PROJECTION = "bin/relai-native/review-replay/project.wasm"
CHECKPOINT_ISSUER = "src/reviewCheckpointIssuer.js"
PUBLIC_DIFF = "src/bridge/legacyPublicDiff.js"
TIDY_RUN = "src/bridge/legacyTidyRun.js"
TIDY_PLAN = "src/bridge/legacyTidyPlan.js"
TIDY_RETIRED = (TIDY_RUN, TIDY_PLAN)
DEB_CHANGES_RETIRED = (*TIDY_RETIRED, PUBLIC_DIFF, CHECKPOINT_ISSUER)
CHECKPOINT_BARREL = "src/reviewCheckpoints.js"
TIDY_OBSERVATIONS = "src/bridge/tidy.js"
TIDY_BARREL = "src/localRepoBridge.ts"
CHANGES_HANDLER = "src/tools/handlers.js"
DEB_CHANGES_CALLERS = (CHANGES_HANDLER, TIDY_BARREL, TIDY_OBSERVATIONS, CHECKPOINT_BARREL)
DEB_CHANGES_CALLER_LIMIT = 64 * 1024
REPLAY_FINITE_ADAPTER = "src/bridge/legacyNativeReplay.js"
REPLAY_EFFECTS = ("src/legacyReviewReplay.js", REPLAY_FINITE_ADAPTER, CHECKPOINT_ISSUER, PUBLIC_DIFF, TIDY_RUN, TIDY_PLAN)
DEB_REPLAY = b"export const INSTALLED_REPLAY_OWNER = 'linux-x64-deb-rust';\n"


def released_deb_changes_callers():
    selected = {}
    for relative in DEB_CHANGES_CALLERS:
        stock = (ROOT / relative).read_bytes()
        payload = stock
        def replace(before, after=b""):
            nonlocal payload
            require(payload.count(before) == 1, "Unexpected stock Tidy fallback boundary.")
            payload = payload.replace(before, after, 1)

        if relative == CHANGES_HANDLER:
            replace(b"import { legacyPublicDiff } from '../bridge/legacyPublicDiff.js';\n")
            replace(
                b"    if (isInstalledRustBinding('relai_changes', {action:'diff'})) {\n"
                b"      const { invokeInstalledDiff } = await import('../mcp/installedRustActions.ts');\n"
                b"      return invokeInstalledDiff(config, workspace, reviewArgs, context);\n"
                b"    }\n"
                b"    return legacyPublicDiff(workspace, config, reviewArgs, context);\n",
                b"    const { invokeInstalledDiff } = await import('../mcp/installedRustActions.ts');\n"
                b"    return invokeInstalledDiff(config, workspace, reviewArgs, context);\n",
            )
            replace(
                b"import { createReviewCheckpoint, replayReviewCheckpointAsync } from '../reviewCheckpoints.js';\n",
                b"import { replayReviewCheckpointAsync } from '../reviewCheckpoints.js';\n",
            )
            replace(
                b"    if (isInstalledRustBinding('relai_changes', {action:'checkpoint'})) {\n"
                b"      // Use only the caller's admitted, ownership-bounded arguments. The\n"
                b"      // checkpoint owner can request one Diff, never a different Git scope.\n"
                b"      const { invokeInstalledCheckpoint } = await import('../mcp/installedRustActions.ts');\n"
                b"      return invokeInstalledCheckpoint(config, workspace, args, context,\n"
                b"        signal => relaiDiff(workspace, config, reviewArgs, {...context,signal}));\n"
                b"    }\n"
                b"    const review = await relaiDiff(workspace, config, reviewArgs);\n"
                b"    return createReviewCheckpoint(workspace, config, review);\n",
                b"    // Use only the caller's admitted, ownership-bounded arguments. The\n"
                b"    // checkpoint owner can request one Diff, never a different Git scope.\n"
                b"    const { invokeInstalledCheckpoint } = await import('../mcp/installedRustActions.ts');\n"
                b"    return invokeInstalledCheckpoint(config, workspace, args, context,\n"
                b"      signal => relaiDiff(workspace, config, reviewArgs, {...context,signal}));\n",
            )
            replace(b", workspaceTidyPlan, workspaceTidyRun,", b",")
            for operation, binding in (("Plan", "plan"), ("Run", "run")):
                native = f"invokeInstalledTidy{operation}"
                fallback = f"workspaceTidy{operation}"
                replace((
                    f"    if (isInstalledRustBinding('relai_changes', {{action:'tidy_{binding}'}})) {{\n"
                    f"      const {{ {native} }} = await import('../mcp/installedRustActions.ts');\n"
                    f"      return {native}(config, workspace, args, context);\n"
                    "    }\n"
                    f"    return {fallback}(workspace, config, args, context);\n"
                ).encode(), (
                    f"    const {{ {native} }} = await import('../mcp/installedRustActions.ts');\n"
                    f"    return {native}(config, workspace, args, context);\n"
                ).encode())
        elif relative == CHECKPOINT_BARREL:
            replace(b"export { createReviewCheckpoint } from './reviewCheckpointIssuer.js';\n")
        elif relative == TIDY_BARREL:
            replace(b'import { workspaceTidyPlan, workspaceTidyRun as relaiWorkspaceTidyRun } from "./bridge/tidy.js";\n')
            replace(b", workspaceTidyPlan, relaiWorkspaceTidyRun as workspaceTidyRun")
        else:
            # The already-selected Rust turn imports readTidyFacts below.
            # Preserve that exact function and its Git and integrity imports.
            head, marker, rest = payload.partition(b"const TIDY_PLAN_ID_PATTERN")
            _, facts, rest = rest.partition(b"// The existing authenticated Git and task-integrity observations.")
            facts_body, legacy, tail = rest.partition(b"\nasync function readTidyOwnership(")
            require(all((marker, facts, legacy)) and tail.endswith(b"export { workspaceTidyPlan, workspaceTidyRun };\n"),
                    "The stock Tidy observation boundary changed.")
            payload = head + facts + facts_body
            replace(b"import { legacyTidyPlan } from './legacyTidyPlan.js';\n"
                    b"import { legacyTidyRun } from './legacyTidyRun.js';\n"
                    b'import * as path from "node:path";\n'
                    b"import { getStateDir } from '../statePaths.js';\n")
        require(0 < len(payload) < len(stock) <= DEB_CHANGES_CALLER_LIMIT
                and not re.search(rb"\b(?:legacyPublicDiff|legacyTidyPlan|legacyTidyRun|workspaceTidyPlan|"
                                  rb"workspaceTidyRun|readTidyOwnership|tidyPlanPath|validateTidyPlanId|"
                                  rb"createReviewCheckpoint|reviewCheckpointIssuer)\b", payload),
                "The Debian package retained a retired Node Changes fallback.")
        selected[relative] = payload
    return selected


def verify_released_changes_payload(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not any(os.path.lexists(resources / relative) for relative in DEB_CHANGES_RETIRED)
            and all(row.get("path") not in DEB_CHANGES_RETIRED for row in rows),
            "The release archive still contains a superseded Node Changes module.")
    for relative, expected in released_deb_changes_callers().items():
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and info.st_size == len(expected)
                and file.read_bytes() == expected and [row for row in rows if row.get("path") == relative] == [
                    {"path": relative, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                     "executable": False}],
                "The release archive changed a sealed canonical Changes caller.")


def replay_release_modules():
    source = (ROOT / "scripts/packaged-read-sidecar.mjs").as_uri()
    program = ("import { SELECTED_REPLAY_EFFECTS } from " + json.dumps(source) + ";"
               "process.stdout.write(JSON.stringify(SELECTED_REPLAY_EFFECTS));")
    stubs = json.loads(run("node", "--input-type=module", "--eval", program))
    require(isinstance(stubs, list) and len(stubs) == len(REPLAY_EFFECTS) and
            all(isinstance(item, dict) and item.get("modulePath") == path
                and isinstance(item.get("contents"), str) and "import" not in item["contents"]
                and ("LEGACY_TIDY_RUN_OWNER_REMOVED" if path == TIDY_RUN else
                     "LEGACY_TIDY_PLAN_OWNER_REMOVED" if path == TIDY_PLAN else
                     "LEGACY_PUBLIC_DIFF_OWNER_REMOVED" if path == PUBLIC_DIFF else
                     "LEGACY_CHECKPOINT_OWNER_REMOVED" if path == CHECKPOINT_ISSUER else
                     "LEGACY_REPLAY_OWNER_REMOVED") in item["contents"]
                for item, path in zip(stubs, REPLAY_EFFECTS)), "Unexpected Replay package tripwire.")
    return {REPLAY_MODULE: DEB_REPLAY, REPLAY_CHECKSUM: None, REPLAY_PROJECTION: None,
            **{item["modulePath"]: item["contents"].encode() for item in stubs
               if item["modulePath"] not in (*DEB_CHANGES_RETIRED, REPLAY_FINITE_ADAPTER)},
            **dict.fromkeys((*DEB_CHANGES_RETIRED, REPLAY_FINITE_ADAPTER)), **released_deb_changes_callers()}


def declare_installed_replay_owner(directory, resource_root, binary, receipt):
    require((ROOT / REPLAY_MODULE).read_bytes() == b"export const INSTALLED_REPLAY_OWNER = 'unselected';\n",
            "Replay requires the unselected source declaration.")
    apply_release_action_modules(directory, resource_root, binary, receipt, replay_release_modules())


def verify_released_finite_replay_absence(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not os.path.lexists(resources / REPLAY_FINITE_ADAPTER)
            and all(row.get("path") != REPLAY_FINITE_ADAPTER for row in rows),
            "The release archive retained the superseded finite Replay projector.")


def verify_released_replay_payload(resources):
    verify_released_changes_payload(resources)
    verify_released_finite_replay_absence(resources)
    require(not os.path.lexists((resources / REPLAY_PROJECTION).parent),
            "The release archive still contains the old Replay projection.")
    for relative, expected in replay_release_modules().items():
        file = resources / relative
        if expected is None:
            require(not os.path.lexists(file), "The release archive still contains a superseded Replay verifier.")
        else:
            require(not file.is_symlink() and file.is_file() and file.read_bytes() == expected,
                    "The release archive does not contain the exact selected Replay module.")


WORKSPACE_QUEUE_MODULE = "src/workspaceQueueState.js"
WORKSPACE_QUEUE_ARTIFACT = "bin/relai-native/workspace-queue/project.wasm"
WORKSPACE_QUEUE_DIRECTORY = str(Path(WORKSPACE_QUEUE_ARTIFACT).parent)


def stage_released_workspace_queue(directory, resource_root, binary, receipt):
    root = Path(directory).resolve(strict=True)
    require(resource_root == release_contract()["resource_root"]
            and (root / READ_MODULE).read_bytes() == DEB_READ
            and not os.path.lexists(root / WORKSPACE_QUEUE_DIRECTORY),
            "Queue ownership requires the selected release DEB with no prebuilt queue asset.")
    builder = (ROOT / "scripts/build-work-history-wasm.mjs").as_uri()
    program = (
        "import {buildWorkspaceQueueWasm,workspaceQueueOwnerDeclaration} from " + json.dumps(builder) + ";"
        "const receipt = buildWorkspaceQueueWasm({outputRoot:process.argv[1]});"
        "process.stdout.write(JSON.stringify({...receipt, declaration:workspaceQueueOwnerDeclaration(receipt.sha256)}));"
    )
    built = json.loads(run("node", "--input-type=module", "--eval", program, str(root)))
    asset = root / WORKSPACE_QUEUE_ARTIFACT
    info = asset.lstat()
    require(isinstance(built, dict) and set(built) == {"assetPath", "size", "sha256", "abiVersion", "declaration"}
            and built["assetPath"] == WORKSPACE_QUEUE_ARTIFACT and built["abiVersion"] == 1
            and stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and asset.resolve(strict=True) == asset and list(asset.parent.iterdir()) == [asset]
            and 8 < info.st_size == built["size"] <= 64 * 1024 and sha256(asset) == built["sha256"]
            and isinstance(built["declaration"], str) and built["sha256"] in built["declaration"],
            "The sealed release Workspace Queue build or registration differs from the measured bytes.")
    # Replace the sole stock admission implementation under the same release
    # role and original-source/inventory checks as the other selected modules.
    apply_release_action_modules(directory, resource_root, binary, receipt,
                                 {WORKSPACE_QUEUE_MODULE: built["declaration"].encode("utf-8")})
    inventory = root / "relai-service-runtime.json"
    runtime = json.loads(inventory.read_bytes())
    require(not any(row["path"] == WORKSPACE_QUEUE_ARTIFACT for row in runtime["files"]),
            "The unselected inventory already contains a queue owner.")
    runtime["files"].append({"path": WORKSPACE_QUEUE_ARTIFACT, "bytes": info.st_size,
                             "sha256": built["sha256"], "executable": False})
    runtime["files"].sort(key=lambda row: row["path"])
    inventory.write_text(json.dumps(runtime, indent=2) + "\n", encoding="utf-8")


def verify_released_workspace_queue_payload(resources, expected_module, expected_artifact):
    queue = resources / WORKSPACE_QUEUE_ARTIFACT
    owner = resources / WORKSPACE_QUEUE_MODULE
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())
    for relative, file, expected in ((WORKSPACE_QUEUE_MODULE, owner, expected_module),
                                     (WORKSPACE_QUEUE_ARTIFACT, queue, expected_artifact)):
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and file.read_bytes() == expected
                and [row for row in inventory["files"] if row["path"] == relative] == [
                    {"path": relative, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                     "executable": False}], "The release archive changed its sole Workspace Queue owner.")
    require(list(queue.parent.iterdir()) == [queue]
            and hashlib.sha256(expected_artifact).hexdigest().encode("ascii") in expected_module,
            "The release archive does not bind one Workspace Queue owner to its Rust asset.")


MUTATION_HEALTH_MODULE = "src/mutationHealthOwner.js"
MUTATION_HEALTH_LOADER = "src/bridge/diagnosticProjection.js"
MUTATION_HEALTH_WASM = "bin/relai-native/diagnostics/project.wasm"


def read_sealed_mutation_health_member(resources, rows, relative, cap):
    file = resources / relative
    info = file.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and file.resolve(strict=True) == file and 0 < info.st_size <= cap,
            "The release mutation health owner must be one bounded regular member.")
    payload = file.read_bytes()
    require(len(payload) == info.st_size
            and [row for row in rows if isinstance(row, dict) and row.get("path") == relative] == [
                {"path": relative, "bytes": info.st_size, "sha256": hashlib.sha256(payload).hexdigest(),
                 "executable": False}], "The release mutation health resource differs from its inventory.")
    return payload


def verify_released_mutation_health_payload(resources, expected_module, expected_asset):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    owner = read_sealed_mutation_health_member(resources, rows, MUTATION_HEALTH_MODULE, 4096)
    loader = read_sealed_mutation_health_member(resources, rows, MUTATION_HEALTH_LOADER, 32768)
    asset = read_sealed_mutation_health_member(resources, rows, MUTATION_HEALTH_WASM, 256 * 1024)
    asset_sha = hashlib.sha256(asset).hexdigest()
    artifact = resources / MUTATION_HEALTH_WASM
    require(owner == expected_module and asset == expected_asset
            and loader == (ROOT / MUTATION_HEALTH_LOADER).read_bytes()
            and list(artifact.parent.iterdir()) == [artifact] and asset.startswith(b"\0asm\1\0\0\0")
            and owner.startswith(b"// Selected Linux Debian: the legacy mutation health classifier is absent.\n")
            and (b"const DIAGNOSTICS_SHA256 = '" + asset_sha.encode("ascii") + b"';\n") in owner
            and b"projectWorkspaceMutationHealth" not in owner,
            "The release archive does not contain the sole digest-pinned Rust mutation health owner.")
    return asset_sha


def stage_released_mutation_health(directory, resource_root, binary, receipt):
    root = Path(directory).resolve(strict=True)
    require(resource_root == release_contract()["resource_root"] and (root / READ_MODULE).read_bytes() == DEB_READ,
            "Mutation health ownership requires the selected release DEB.")
    # This is the ordinary Diagnostics asset from build:desktop-runtime. Check
    # the already-staged bytes using the existing ABI verifier; don't rebuild.
    rows = json.loads((root / "relai-service-runtime.json").read_bytes())["files"]
    payload = read_sealed_mutation_health_member(root, rows, MUTATION_HEALTH_WASM, 256 * 1024)
    validator = (ROOT / "scripts/build-work-history-wasm.mjs").as_uri()
    owner = (ROOT / "scripts/packaged-mutation-health.mjs").as_uri()
    program = (
        "import {readFileSync} from 'node:fs';"
        "import {verifyDiagnosticsPresentationWasm} from " + json.dumps(validator) + ";"
        "import {MUTATION_HEALTH_OWNER,mutationHealthOwnerDeclaration} from " + json.dumps(owner) + ";"
        "const built = verifyDiagnosticsPresentationWasm(readFileSync(process.argv[1]));"
        "process.stdout.write(JSON.stringify({...built,owner:MUTATION_HEALTH_OWNER,"
        "declaration:mutationHealthOwnerDeclaration(built.sha256,'linux-x64-deb').toString('utf8')}));"
    )
    built = json.loads(run("node", "--input-type=module", "--eval", program, str(root / MUTATION_HEALTH_WASM)))
    require(isinstance(built, dict) and set(built) == {"assetPath", "size", "sha256", "abiVersion", "owner", "declaration"}
            and built["assetPath"] == MUTATION_HEALTH_WASM and built["owner"] == MUTATION_HEALTH_MODULE
            and built["abiVersion"] == 2 and 8 < built["size"] == len(payload)
            and built["sha256"] == hashlib.sha256(payload).hexdigest() and isinstance(built["declaration"], str),
            "Mutation health must use the exact staged Diagnostics ABI 2.")
    declaration = built["declaration"].encode("utf-8")
    apply_release_action_modules(directory, resource_root, binary, receipt, {MUTATION_HEALTH_MODULE: declaration})
    verify_released_mutation_health_payload(root, declaration, payload)


LOCAL_BEARER_MODULE = "src/http/configuredLocalBearerOwner.js"
LOCAL_BEARER_CORE = "src/core/nativeConfiguredLocalBearer.js"
LOCAL_BEARER_WASM = "bin/relai-native/local-mcp-bearer/project.wasm"
LOCAL_BEARER_DIRECTORY = str(Path(LOCAL_BEARER_WASM).parent)


def verify_released_local_bearer_payload(resources, expected_asset=None):
    owner, core, artifact = (resources / name for name in (LOCAL_BEARER_MODULE, LOCAL_BEARER_CORE, LOCAL_BEARER_WASM))
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())
    require(isinstance(inventory, dict) and inventory.get("schemaVersion") == 1
            and inventory.get("packageIdentity") == APP_ID and inventory.get("platform") == "linux"
            and inventory.get("arch") == "x64" and isinstance(inventory.get("files"), list),
            "The local Bearer owner requires the Linux service inventory.")
    for file, cap in ((owner, 4096), (core, 4096), (artifact, 64 * 1024)):
        require(file.is_file() and file.resolve(strict=True) == file and file.stat().st_nlink == 1
                and not file.stat().st_mode & 0o111 and 0 < file.stat().st_size <= cap,
                "The release archive lacks a regular bounded local Bearer owner.")
        require([row for row in inventory["files"] if isinstance(row, dict)
                 and row.get("path") == file.relative_to(resources).as_posix()] == [
                     {"path": file.relative_to(resources).as_posix(), "bytes": file.stat().st_size,
                      "sha256": sha256(file), "executable": False}],
                "The release archive changed its local Bearer owner or receipt.")
    payload = artifact.read_bytes()
    asset_sha = hashlib.sha256(payload).hexdigest()
    unsealed = (ROOT / LOCAL_BEARER_MODULE).read_bytes()
    sentinel = b"const LOCAL_MCP_BEARER_SHA256 = null;"
    require(list(artifact.parent.iterdir()) == [artifact] and 8 < len(payload)
            and payload.startswith(b"\0asm\1\0\0\0") and (expected_asset is None or payload == expected_asset)
            and unsealed.count(sentinel) == 1 and owner.read_bytes() == unsealed.replace(
                sentinel, b"const LOCAL_MCP_BEARER_SHA256 = '" + asset_sha.encode("ascii") + b"';")
            and core.read_bytes() == (ROOT / LOCAL_BEARER_CORE).read_bytes()
            and not os.path.lexists(resources / "src/http/nativeConfiguredLocalBearer.js"),
            "The release archive does not bind the exact Core local Bearer owner to its Rust asset.")
    return asset_sha


def stage_released_local_bearer(directory, resource_root, binary, receipt):
    root = Path(directory).resolve(strict=True)
    require(resource_root == release_contract()["resource_root"]
            and (root / READ_MODULE).read_bytes() == DEB_READ
            and not os.path.lexists(root / LOCAL_BEARER_DIRECTORY),
            "Local Bearer ownership requires the selected release DEB with no prebuilt bearer asset.")
    # Let the ordinary npm/macOS sealer perform the build/ABI check and derive
    # the single declaration. Commit its output here only through the DEB's
    # existing release source and resource-inventory checks.
    builder = (ROOT / "scripts/packaged-local-mcp-bearer.mjs").as_uri()
    program = (
        "import {stageConfiguredLocalBearer} from " + json.dumps(builder) + ";"
        "const {artifact, owner} = stageConfiguredLocalBearer(process.argv[1], {rootDir:process.argv[2]});"
        "process.stdout.write(JSON.stringify({asset:artifact.assetPath, size:artifact.size,"
        "sha256:artifact.sha256, abi:artifact.abiVersion, owner:owner.assetPath}));"
    )
    with tempfile.TemporaryDirectory(prefix="relai-deb-local-bearer-") as temporary:
        stage = Path(temporary).resolve(strict=True)
        declaration = stage / LOCAL_BEARER_MODULE
        declaration.parent.mkdir(parents=True)
        shutil.copyfile(root / LOCAL_BEARER_MODULE, declaration)
        built = json.loads(run("node", "--input-type=module", "--eval", program, str(stage), str(ROOT)))
        asset = stage / LOCAL_BEARER_WASM
        info = asset.lstat()
        require(isinstance(built, dict) and set(built) == {"asset", "size", "sha256", "abi", "owner"}
                and built["asset"] == LOCAL_BEARER_WASM and built["owner"] == LOCAL_BEARER_MODULE and built["abi"] == 1
                and stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and asset.resolve(strict=True) == asset and list(asset.parent.iterdir()) == [asset]
                and 8 < info.st_size == built["size"] <= 64 * 1024 and sha256(asset) == built["sha256"],
                "The sealed release local Bearer build differs from the measured bytes.")
        apply_release_action_modules(directory, resource_root, binary, receipt,
                                     {LOCAL_BEARER_MODULE: declaration.read_bytes()})
        inventory = root / "relai-service-runtime.json"
        runtime = json.loads(inventory.read_bytes())
        require(not any(row["path"] == LOCAL_BEARER_WASM for row in runtime["files"]),
                "The unselected inventory already contains a local Bearer asset.")
        dest = root / LOCAL_BEARER_WASM
        dest.parent.mkdir(mode=0o755)
        payload = asset.read_bytes()
        with dest.open("xb") as output:
            output.write(payload)
        runtime["files"].append({"path": LOCAL_BEARER_WASM, "bytes": info.st_size,
                                 "sha256": built["sha256"], "executable": False})
        runtime["files"].sort(key=lambda row: row["path"])
        inventory.write_text(json.dumps(runtime, indent=2) + "\n", encoding="utf-8")
        verify_released_local_bearer_payload(root, payload)


PUBLIC_CATALOG_MODULE = "src/tools/publicToolCatalog.js"
PUBLIC_CATALOG_RETIRED = "src/tools/publicSchema.js"
PUBLIC_CATALOG_WASM = "bin/relai-native/public-tool-catalog/project.wasm"
PUBLIC_CATALOG_DIRECTORY = str(Path(PUBLIC_CATALOG_WASM).parent)
DASHBOARD_CATALOG_MODULE = "src/tools/surface.js"
DASHBOARD_CATALOG_WASM = "bin/relai-native/dashboard-tool-catalog/project.wasm"
DASHBOARD_CATALOG_CALLERS = ("src/bridge/packagedProjection.js", "src/tools.js", "src/core/dashboard-runtime.ts",
                             "src/http/routes.ts", "src/http/dashboard.ts")


def verify_released_public_catalog_payload(resources, expected_module, expected_asset, *, dashboard=False):
    owner = resources / (DASHBOARD_CATALOG_MODULE if dashboard else PUBLIC_CATALOG_MODULE)
    artifact = resources / (DASHBOARD_CATALOG_WASM if dashboard else PUBLIC_CATALOG_WASM)
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())
    rows = inventory["files"]
    checks = [(owner, expected_module, 4096), (artifact, expected_asset, 128 * 1024)]
    if dashboard:
        checks.extend((resources / relative, (ROOT / relative).read_bytes(), 64 * 1024)
                      for relative in DASHBOARD_CATALOG_CALLERS)
    for file, expected, cap in checks:
        info = file.lstat()
        relative = file.relative_to(resources).as_posix()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and 0 < info.st_size == len(expected) <= cap
                and file.read_bytes() == expected and [row for row in rows if row["path"] == relative] == [
                    {"path": relative, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                     "executable": False}], "The release archive changed its sealed public tool catalog.")
    require(list(artifact.parent.iterdir()) == [artifact] and expected_asset.startswith(b"\0asm\1\0\0\0")
            and hashlib.sha256(expected_asset).hexdigest().encode("ascii") in expected_module
            and not os.path.lexists(resources / PUBLIC_CATALOG_RETIRED)
            and all(row["path"] != PUBLIC_CATALOG_RETIRED for row in rows),
            "The release archive retained the stock catalog or lost its Rust owner digest.")
    if dashboard:
        # The same reader as the Mac release. Only its digest varies; the
        # manifest, group and action metadata callers still need the rest.
        stock = (ROOT / DASHBOARD_CATALOG_MODULE).read_bytes()
        prefix = stock[:stock.index(b"function getToolMetadata() {")]
        suffix = stock[stock.index(b"function getToolSurfaceManifest() {"):]
        reader = expected_module[len(prefix):-len(suffix)]
        digest = hashlib.sha256(expected_asset).hexdigest().encode("ascii")
        require(expected_module.startswith(prefix) and expected_module.endswith(suffix) and reader.count(digest) == 1
                and hashlib.sha256(reader.replace(digest, b"0" * 64)).hexdigest()
                    == "9c08b6fc42ecea404883c96fafd75f18b4823c78d25712a384ac689b53868c3b",
                "The Debian Dashboard must use the sole sealed Rust metadata reader.")


def stage_released_public_catalog(directory, resource_root, binary, receipt, *, dashboard=False):
    root = Path(directory).resolve(strict=True)
    module = DASHBOARD_CATALOG_MODULE if dashboard else PUBLIC_CATALOG_MODULE
    wasm = DASHBOARD_CATALOG_WASM if dashboard else PUBLIC_CATALOG_WASM
    retired = [] if dashboard else [PUBLIC_CATALOG_RETIRED]
    stage = "stageDashboardToolCatalog" if dashboard else "stagePublicToolCatalog"
    require(resource_root == release_contract()["resource_root"] and (root / READ_MODULE).read_bytes() == DEB_READ
            and not os.path.lexists((root / wasm).parent),
            "Public tool catalog ownership requires the selected release DEB with no prebuilt catalog.")
    builder = (ROOT / "scripts/packaged-public-tool-catalog.mjs").as_uri()
    program = (
        "import {" + stage + " as build} from " + json.dumps(builder) + ";"
        "const {artifact, owner} = build(process.argv[1], {rootDir:process.argv[2]}, {prepareOnly:true});"
        "process.stdout.write(JSON.stringify({asset:artifact.assetPath, size:artifact.size, sha256:artifact.sha256,"
        "abi:artifact.abiVersion, owner:owner.assetPath, retired:owner.omitted, source:owner.bytes.toString('utf8')}));"
    )
    built = json.loads(run("node", "--input-type=module", "--eval", program, str(root), str(ROOT)))
    artifact = root / wasm
    info = artifact.lstat()
    require(isinstance(built, dict) and set(built) == {"asset", "size", "sha256", "abi", "owner", "retired", "source"}
            and built["asset"] == wasm and built["owner"] == module
            and built["retired"] == retired and built["abi"] == 1
            and stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and artifact.resolve(strict=True) == artifact and list(artifact.parent.iterdir()) == [artifact]
            and 8 < info.st_size == built["size"] <= 128 * 1024 and sha256(artifact) == built["sha256"]
            and isinstance(built["source"], str) and built["sha256"] in built["source"],
            "The sealed release public tool catalog differs from the measured bytes.")
    owner = built["source"].encode("utf-8")
    apply_release_action_modules(directory, resource_root, binary, receipt,
                                 {module: owner, **dict.fromkeys(retired)})
    inventory = root / "relai-service-runtime.json"
    runtime = json.loads(inventory.read_bytes())
    require(not any(row["path"] == wasm for row in runtime["files"]),
            "The unselected inventory already contains a public tool catalog asset.")
    runtime["files"].append({"path": wasm, "bytes": info.st_size,
                             "sha256": built["sha256"], "executable": False})
    runtime["files"].sort(key=lambda row: row["path"])
    inventory.write_text(json.dumps(runtime, indent=2) + "\n", encoding="utf-8")
    verify_released_public_catalog_payload(root, owner, artifact.read_bytes(), dashboard=dashboard)


ELECTRON_PROJECT_BRIDGE = "src/http/desktop-project-rust-bridge.js"
ELECTRON_GIT_VERSION_BRIDGE = "src/core/desktopGitVersionProbe.js"
# Only Electron's Windows/Linux ASAR injects the version verifier digest.
# The native DEB is updated by installing a new package, not by that bridge.
ELECTRON_UPDATER_VERSION_BRIDGE = "src/bridge/windowsUpdaterVersion.js"
ELECTRON_IPC_CONTRACT = "src/contracts/desktop.ts"
ELECTRON_CORE_ADAPTER = "src/core/desktop-operations.ts"
ELECTRON_CORE_BARREL = "src/core/index.ts"
ELECTRON_CORE_METADATA = "src/core/package.json"
ELECTRON_CORE_DESKTOP = (ELECTRON_CORE_ADAPTER, ELECTRON_CORE_BARREL, ELECTRON_CORE_METADATA)
ELECTRON_DESKTOP_BRIDGES = (ELECTRON_PROJECT_BRIDGE, ELECTRON_IPC_CONTRACT, ELECTRON_CORE_ADAPTER,
                            ELECTRON_UPDATER_VERSION_BRIDGE)
# The Windows transport and PowerShell resources have no Debian consumer.
# The narrow adapter below keeps only the existing non-Windows refusal surface.
DEB_WINDOWS_COMPUTER_HELPERS = (
    "src/computer/windows-app-capture.ps1",
    "src/computer/windows-app-targets.ps1",
    "src/computer/windows-graphics-capture.ps1",
    "src/computer/windows-uia-helper.ps1",
)


# The Windows controller is launched only on win32. Keep the portable
# receipt reader, its JS imports and both license notices on Debian.
DEB_WINDOWS_JOB_INPUTS = (
    "src/windows-process-job-host.exe",
    "src/windows-process-job.ps1",
    "src/windows-process-job-host.cs",
    "src/windows-process-job-host.csproj",
    "src/windows-process-job-host.manifest.json",
)


DEB_WINDOWS_UIA = "src/computer/windowsUiaAdapter.ts"
DEB_WINDOWS_UIA_SHA = "bdb192b411900de1e3948d275957545d329c9edd26f7b0790143fff46c07343a"
DEB_WINDOWS_UIA_LIMIT = 8192


def deb_windows_uia_module():
    stock = (ROOT / DEB_WINDOWS_UIA).read_bytes()
    require(hashlib.sha256(stock).hexdigest() == DEB_WINDOWS_UIA_SHA,
            "Reverify the Debian Computer refusal surface after changes to its stock Windows adapter.")
    _, type_start, rest = stock.partition(b"type SemanticSource =")
    types, type_end, _ = rest.partition(b"type RequestPayload =")
    _, deadline_start, rest = stock.partition(b"  async function withDeadline<T>")
    deadline, deadline_end, _ = rest.partition(b"  return Object.freeze({ engine:")
    require(all((type_start, type_end, deadline_start, deadline_end)),
            "Unexpected Windows adapter type or cancellation boundaries.")
    return (
        b"import type { AppTargetOptions, ResolvedAppTarget } from './appTarget.ts';\n"
        b"import type { ComputerAppImage, ComputerAppInputTarget, ComputerPixelProvenance } from './midsceneAdapter.ts';\n"
        b"import { appCaptureUnavailable, appInputTargetUnverified } from './appCapture.ts';\n\n"
        + type_start + types
        + b"// Selected Debian: preserve the original non-Windows replies without a Windows transport.\n"
        b"function createWindowsUiaAdapter(): ComputerSemanticAdapter {\n"
        b"  const timeoutMs = 5_000;\n"
        + deadline_start + deadline
        + b"  const adapter: ComputerSemanticAdapter = {\n"
        b"    engine: 'windows-uia',\n"
        b"    supported: () => false,\n"
        b"    async warmup(signal) {\n"
        b"      signal?.throwIfAborted?.();\n"
        b"      return { supported: false, available: false, ocrAvailable: false };\n"
        b"    },\n"
        b"    async resolveAppTarget() { throw appCaptureUnavailable('App target resolution is currently available only on Windows.'); },\n"
        b"    observe: (_app, _count, _perception, signal) => withDeadline(signal, async () =>\n"
        b"      ({ supported: false, available: false, reason: 'Windows UI Automation is available only on Windows.' })),\n"
        b"    screenshotApp: (_app, _displayId, options) => withDeadline(options?.signal, async () => {\n"
        b"      throw appCaptureUnavailable('App-only native capture is currently supported only on Windows.');\n"
        b"    }),\n"
        b"    async assertAppInputTarget() { throw appInputTargetUnverified(); },\n"
        b"    async activate() { return { supported: false, available: false, handled: false, reason: 'Windows UI Automation is available only on Windows.' }; },\n"
        b"    async setValue() { return { supported: false, available: false, handled: false, reason: 'Windows UI Automation is available only on Windows.' }; },\n"
        b"    async shutdown() {}\n"
        b"  };\n"
        b"  return Object.freeze(adapter);\n"
        b"}\n\n"
        b"export { createWindowsUiaAdapter };\n"
        b"export type { ComputerSemanticAdapter, SemanticPerception, SemanticTarget };\n"
    )


def verify_released_windows_uia_payload(resources):
    expected = deb_windows_uia_module()
    file = resources / DEB_WINDOWS_UIA
    info = file.lstat()
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not os.path.lexists(resources / "src/computer/windowsUiaAdapter.runtime.js")
            and all(row["path"] != "src/computer/windowsUiaAdapter.runtime.js" for row in rows)
            and stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and file.resolve(strict=True) == file and 0 < info.st_size == len(expected) <= DEB_WINDOWS_UIA_LIMIT
            and file.read_bytes() == expected and [row for row in rows if row["path"] == DEB_WINDOWS_UIA] == [
                {"path": DEB_WINDOWS_UIA, "bytes": len(expected), "sha256": hashlib.sha256(expected).hexdigest(),
                 "executable": False}],
            "The installed Debian Computer adapter did not retire its Windows transport.")


def desktop_core_release_modules():
    # Same cut as the signed native Mac bundle: the utility IPC adapter
    # has no consumer in this standalone HTTP/native dashboard role.
    barrel = (b"export { createRelaiCoreRuntime } from './runtime.ts';\n"
              b"export type { CoreShutdownResult, RelaiCoreRuntime, RelaiCoreRuntimeOptions } from './runtime.ts';\n")
    stock = (ROOT / ELECTRON_CORE_BARREL).read_bytes()
    require(stock.startswith(barrel) and re.fullmatch(
        rb"export \{\n(?:  [A-Za-z][A-Za-z0-9]*,?\n)+\} from '\./desktop-operations\.ts';\n",
        stock[len(barrel):]), "Expected only the stock Electron desktop operations barrel export.")
    metadata = json.loads((ROOT / ELECTRON_CORE_METADATA).read_bytes())
    require(isinstance(metadata, dict) and metadata.get("name") == "@rel-ai/core"
            and metadata.get("private") is True and metadata.get("type") == "module"
            and metadata.get("exports") == {".": "./index.ts", "./runtime": "./runtime.ts",
                                            "./desktop-operations": "./desktop-operations.ts"},
            "Expected only the stock Electron desktop operations package subpath.")
    del metadata["exports"]["./desktop-operations"]
    return {ELECTRON_CORE_ADAPTER: None, ELECTRON_CORE_BARREL: barrel,
            ELECTRON_CORE_METADATA: (json.dumps(metadata, indent=2, ensure_ascii=False) + "\n").encode("utf-8")}


DESKTOP_PROJECT_HTTP_ACTIONS = "src/http/dashboardActions.ts"
DESKTOP_PROJECT_HTTP_ACTIONS_SHA = "c5723e88cfd46eccc0686bfdf7ca9ae9ae9f3cb3530f7ff10927bd2de64aed10"


def desktop_project_http_release_module():
    # The installed Tauri Projects view reads native status and opens the
    # configured folder through its Rust commands, never through these hooks.
    stock = (ROOT / DESKTOP_PROJECT_HTTP_ACTIONS).read_bytes()
    require(hashlib.sha256(stock).hexdigest() == DESKTOP_PROJECT_HTTP_ACTIONS_SHA,
            "The selected Debian project handlers changed their verified stock inputs.")
    before, start, handlers = stock.partition(b"export async function handleProjectFileAccess(")
    _, end, after = handlers.partition(b"async function handleWorkspaceChecks(")
    require(start and end, "The selected Debian project handlers are unavailable.")
    # Keep the authenticated standalone dashboard's exact unsupported replies.
    return (before + start
            + b"ctx: HttpRouteContext): Promise<void> {\n"
              b"  if (ctx.parsed.search) { sendJson(ctx.res, 400, {state:'unavailable'}); return; }\n"
              b"  sendJson(ctx.res, 200, { state: 'unsupported' });\n"
              b"}\n\n"
              b"async function handleOpenFolder(ctx: HttpRouteContext): Promise<void> {\n"
              b"  sendJson(ctx.res, 200, { ok: false, unsupported: true,"
              b" error: 'Opening folders is only available in the Rel.AI desktop app.' });\n"
              b"}\n\n"
            + end + after)


DEB_DASHBOARD_AUTH = "src/http/auth.ts"
DEB_DASHBOARD_SESSIONS = "src/http/dashboardSessions.ts"
DEB_DASHBOARD_BOOTSTRAP_INPUTS = {
    DEB_DASHBOARD_AUTH: "de67c22dbf9ba34c0ec6cf0f643f1a96ad48d59f9aaabf0a1cb69f110e03f7bf",
    DEB_DASHBOARD_SESSIONS: "eccc1b68fae8a9027356280db1c952f2d5b739b56dafa2b652ed0205d816ebf4",
}


def dashboard_bootstrap_release_modules():
    # Native Dashboard uses the embedded WebView and local Tauri permission
    # grant. The standalone HTTP dashboard still owns its browser sessions.
    auth, sessions = ((ROOT / relative).read_bytes() for relative in DEB_DASHBOARD_BOOTSTRAP_INPUTS)
    require(all(hashlib.sha256(data).hexdigest() == expected
                for data, expected in zip((auth, sessions), DEB_DASHBOARD_BOOTSTRAP_INPUTS.values())),
            "The selected dashboard bootstrap inputs no longer match the known browser/session contract.")
    auth = auth.replace(
        b"  const bootstrap = parsed.searchParams.get('bootstrap');\n"
        b"  const queryToken = parsed.searchParams.get('token');\n"
        b"  const sessionId = bootstrap\n"
        b"    ? dashboardSessions.consumeDashboardBootstrap(bootstrap, options.token)\n"
        b"    : dashboardSessions.createDashboardSession(queryToken, options.token);\n",
        b"  if (parsed.searchParams.get('bootstrap')) return false;\n"
        b"  const sessionId = dashboardSessions.createDashboardSession(parsed.searchParams.get('token'), options.token);\n",
        1,
    )
    before, _, retired = sessions.partition(b"function createDashboardBootstrap(")
    _, retained, tail = retired.partition(b"function createDashboardSession(")
    sessions = (before + retained + tail).replace(b"const BOOTSTRAP_TTL_MS = 60 * 1000;\n", b"", 1).replace(
        b"const bootstraps = new LRUCache<string, SessionRecord>({ max: 512, ttl: BOOTSTRAP_TTL_MS });\n", b"", 1
    ).replace(b"  bootstraps.clear();\n", b"", 1).replace(
        b"  consumeDashboardBootstrap,\n  createDashboardBootstrap,\n", b"", 1)
    require(retained and not re.search(rb"BOOTSTRAP_TTL_MS|bootstraps|(?:create|consume)DashboardBootstrap", auth + sessions),
            "The selected native Debian payload retained an Electron dashboard bootstrap owner.")
    return {DEB_DASHBOARD_AUTH: auth, DEB_DASHBOARD_SESSIONS: sessions}


def verify_released_dashboard_bootstrap_payload(resources):
    rows = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    for relative, data in dashboard_bootstrap_release_modules().items():
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and 0 < info.st_size == len(data) <= 4096
                and file.read_bytes() == data and [row for row in rows if row["path"] == relative] == [
                    {"path": relative, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                     "executable": False}],
                "The release retained an Electron dashboard bootstrap or changed browser admission.")


DESKTOP_DISPATCH = "src/desktopManager.ts"
DESKTOP_STOCK_DISPATCH_SHA = "11191649582951b72f76bc12ac38edbde587886b19d8f03c2bab09a25c78e9fd"
DESKTOP_UNAVAILABLE = b"  if (!bridge) throw new Error('Structured desktop operations require the Rel.AI desktop launcher.');\n"


def desktop_dispatch_release_module():
    stock = (ROOT / DESKTOP_DISPATCH).read_bytes()
    require(hashlib.sha256(stock).hexdigest() == DESKTOP_STOCK_DISPATCH_SHA,
            "The selected Debian desktop dispatcher changed its verified stock inputs.")
    declarations, register, body = stock.partition(b"type NativeDesktopResult =")
    _, invoke, body = body.partition(b"async function runDesktopAction(")
    dispatch, deny, body = body.partition(DESKTOP_UNAVAILABLE)
    _, selector, body = body.partition(b"function resolveDesktopPath(")
    preflight, normalize, _ = body.partition(b"function normalizeClipboardText(")
    require(all((register, invoke, deny, selector, normalize))
            and dispatch.count(b"context, bridge") == 4,
            "The selected Debian desktop dispatcher has unexpected owner calls.")
    return (declarations.replace(b"import { assertDesktopClipboardSize } from './contracts/desktopValidation.js';\n", b"")
            + invoke + dispatch.replace(b"  const bridge = nativeDesktopBridge;\n", b"")
            .replace(b"context, bridge", b"context, null")
            + deny.replace(b"if (!bridge) ", b"") + b"}\n\n"
            + selector + preflight + b"export { runDesktopAction };\n")


def verify_released_desktop_dispatcher(resources):
    selected = desktop_dispatch_release_module()
    file = resources / DESKTOP_DISPATCH
    info = file.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and file.resolve(strict=True) == file and len(selected) == info.st_size
            and file.read_bytes() == selected, "The installed desktop dispatcher still has its Electron bridge.")
    receipt = json.loads((resources / "relai-service-runtime.json").read_bytes())
    sha = hashlib.sha256(selected).hexdigest()
    require([entry for entry in receipt["files"] if entry["path"] == DESKTOP_DISPATCH] == [
        {"path": DESKTOP_DISPATCH, "bytes": len(selected), "sha256": sha, "executable": False}
    ], "The installed desktop dispatcher does not match the packaged inventory.")
    return sha



SYSTEM_GIT_VERSION_MODULE = "src/core/diagnosticsGitVersionOwner.js"
SYSTEM_GIT_VERSION_ADAPTER = "src/core/systemGitVersionProbe.js"
SYSTEM_GIT_VERSION_DIAGNOSTICS = "src/core/diagnostics.ts"
SYSTEM_GIT_VERSION_HTTP = "src/http/types.ts"
SYSTEM_GIT_VERSION_CALLERS = (SYSTEM_GIT_VERSION_DIAGNOSTICS, SYSTEM_GIT_VERSION_HTTP)
SYSTEM_GIT_VERSION_CALLER_LIMIT = 32 * 1024
SYSTEM_GIT_PROBE_DIR = "bin/relai-native/linux-x64"
SYSTEM_GIT_PROBE_BINARY = f"{SYSTEM_GIT_PROBE_DIR}/relai-git-system-probe"
SYSTEM_GIT_PROBE_RECEIPT = f"{SYSTEM_GIT_PROBE_DIR}/git-system-probe.json"
DEB_SYSTEM_GIT_VERSION = (b"// Selected Linux Debian: only Rust checks the fixed system Git version.\n"
    b"import { createDesktopGitVersionProbe } from './systemGitVersionProbe.js';\n"
    b"\n"
    b"const native = createDesktopGitVersionProbe();\n"
    b"\n"
    b"export async function diagnosticsGitVersion(git, observeConfiguredGit) {\n"
    b"  if (git !== '/usr/bin/git') return observeConfiguredGit();\n"
    b"  const version = await native?.(git);\n"
    b"  if (typeof version !== 'string' || !version) throw new Error('Packaged system Git version check is unavailable.');\n"
    b"  return version;\n"
    b"}\n")


def released_deb_system_git_version_callers():
    # Only the omitted Electron utility supplied this callback. The selected
    # owner above still supports configured non-system Git via the old callback.
    option = b"  probeDesktopSystemGitVersion?: (selectedGit: string) => Promise<string | null>;\n"
    callers = {}
    for relative in SYSTEM_GIT_VERSION_CALLERS:
        stock = (ROOT / relative).read_bytes()
        replacements = [(option, b"")]
        if relative == SYSTEM_GIT_VERSION_DIAGNOSTICS:
            replacements.extend((
                (b"type DesktopGitVersionProbe = NonNullable<DiagnosticsRuntimeOptions['probeDesktopSystemGitVersion']>;\n"
                 b"const desktopRuntimeCheckCaches = new WeakMap<DesktopGitVersionProbe, typeof runtimeCheckCache>();\n"
                 b"function runtimeChecks(workspacePath = '', versionProbe?: DesktopGitVersionProbe): Promise<RuntimeCheck[]> {\n"
                 b"  let cache = runtimeCheckCache;\n"
                 b"  if (versionProbe) {\n"
                 b"    cache = desktopRuntimeCheckCaches.get(versionProbe) || new Map();\n"
                 b"    desktopRuntimeCheckCaches.set(versionProbe, cache);\n"
                 b"  }\n",
                 b"function runtimeChecks(workspacePath = ''): Promise<RuntimeCheck[]> {\n"
                 b"  const cache = runtimeCheckCache;\n"),
                (b"async () => (await execFileAsync(git, ['--version'], options)).stdout.trim(), versionProbe);",
                 b"async () => (await execFileAsync(git, ['--version'], options)).stdout.trim());"),
                (b"'', options.probeDesktopSystemGitVersion) : [];",
                 b"'') : [];"),
            ))
        selected = stock
        for original, replacement in replacements:
            require(selected.count(original) == 1, "Unexpected stock Electron Git version injection.")
            selected = selected.replace(original, replacement, 1)
        require(0 < len(selected) < len(stock) <= SYSTEM_GIT_VERSION_CALLER_LIMIT
                and not any(token in selected for token in (
                    b"probeDesktopSystemGitVersion", b"DesktopGitVersionProbe",
                    b"desktopRuntimeCheckCaches", b"versionProbe")),
                "The release retained Electron Git version injection.")
        callers[relative] = selected
    return callers


def verify_released_system_git_version_payload(resources, expected_binary=None, expected_manifest=None):
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not os.path.lexists(resources / ELECTRON_GIT_VERSION_BRIDGE)
            and all(row.get("path") != ELECTRON_GIT_VERSION_BRIDGE for row in inventory),
            "The release retained the retired Electron Git version bridge.")
    def sealed(relative, limit, executable):
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and file.resolve(strict=True) == file
                and stat.S_IMODE(info.st_mode) == (0o755 if executable else 0o644)
                and 0 < info.st_size <= limit, "The fixed Git version resource must be one regular measured file.")
        data = file.read_bytes()
        require(len(data) == info.st_size and [row for row in inventory if row.get("path") == relative] == [
            {"path": relative, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
             "executable": executable}], "The fixed Git version resource differs from its service inventory.")
        return data

    for relative, expected in released_deb_system_git_version_callers().items():
        require(sealed(relative, SYSTEM_GIT_VERSION_CALLER_LIMIT, False) == expected,
                "The release retained Electron Git version injection or changed a live diagnostics caller.")
    selected = sealed(SYSTEM_GIT_VERSION_MODULE, 4096, False)
    host = sealed(SYSTEM_GIT_VERSION_ADAPTER, 8192, False)
    binary = sealed(SYSTEM_GIT_PROBE_BINARY, 8 * 1024 * 1024, True)
    manifest = sealed(SYSTEM_GIT_PROBE_RECEIPT, 512, False)
    receipt = {"schemaVersion": 1, "platform": "linux", "arch": "x64", "binary": "relai-git-system-probe",
               "sha256": hashlib.sha256(binary).hexdigest(), "size": len(binary)}
    require(selected == DEB_SYSTEM_GIT_VERSION and host == (ROOT / ELECTRON_GIT_VERSION_BRIDGE).read_bytes()
            and binary.startswith(b"\x7fELF\x02\x01\x01") and json.loads(manifest) == receipt
            and (expected_binary is None or binary == expected_binary)
            and (expected_manifest is None or manifest == expected_manifest)
            and {item.name for item in (resources / SYSTEM_GIT_PROBE_DIR).iterdir()} ==
                {Path(SYSTEM_GIT_PROBE_BINARY).name, Path(SYSTEM_GIT_PROBE_RECEIPT).name},
            "The release must select only the sealed fixed system Git version owner.")
    return receipt


def stage_released_system_git_version(directory, resource_root, binary, receipt):
    root = Path(directory).resolve(strict=True)
    adapter = root / SYSTEM_GIT_VERSION_ADAPTER
    require(resource_root == release_contract()["resource_root"] and (root / READ_MODULE).read_bytes() == DEB_READ
            and not os.path.lexists(root / SYSTEM_GIT_PROBE_DIR) and not os.path.lexists(adapter),
            "System Git version ownership requires the selected Debian release and no prebuilt helper.")
    # Reuse the existing pinned fixed-effect build. No new Rust implementation,
    # caller-supplied paths, or alternative helper protocol.
    built = json.loads(run("node", ROOT / "scripts/build-system-git-probe.mjs", "--output-root", str(root)))
    inventory = root / "relai-service-runtime.json"
    initial = json.loads(inventory.read_bytes())
    require(not any(row["path"] in (SYSTEM_GIT_VERSION_ADAPTER, SYSTEM_GIT_PROBE_BINARY, SYSTEM_GIT_PROBE_RECEIPT)
                    for row in initial["files"]), "The common Debian payload cannot contain a fixed-version helper.")
    # Keep the exact shared native-probe adapter, not the Electron resource
    # path. The staging check matches the old file and its receipt before it
    # removes them. Other package roles still consume their original source.
    source = (ROOT / ELECTRON_GIT_VERSION_BRIDGE).read_bytes()
    require(0 < len(source) <= 8192, "The fixed Git version adapter input is not bounded.")
    apply_release_action_modules(directory, resource_root, binary, receipt,
                                 {SYSTEM_GIT_VERSION_MODULE: DEB_SYSTEM_GIT_VERSION, ELECTRON_GIT_VERSION_BRIDGE: None,
                                  **released_deb_system_git_version_callers()})
    with adapter.open("xb") as body:
        body.write(source)
    adapter.chmod(0o644)
    runtime = json.loads(inventory.read_bytes())
    for relative, limit, executable in ((SYSTEM_GIT_VERSION_ADAPTER, 8192, False),
                                        (SYSTEM_GIT_PROBE_BINARY, 8 * 1024 * 1024, True),
                                        (SYSTEM_GIT_PROBE_RECEIPT, 512, False)):
        asset = root / relative
        info = asset.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and asset.resolve(strict=True) == asset
                and 0 < info.st_size <= limit and stat.S_IMODE(info.st_mode) == (0o755 if executable else 0o644),
                "The fixed version builder did not provide the expected runtime input.")
        runtime["files"].append({"path": relative, "bytes": info.st_size, "sha256": sha256(asset),
                                 "executable": executable})
    runtime["files"].sort(key=lambda row: row["path"])
    inventory.write_text(json.dumps(runtime, indent=2) + "\n", encoding="utf-8")
    require(verify_released_system_git_version_payload(root) == built,
            "The installed fixed Git version payload differs from the locked Rust build.")


DEB_WINDOWS_PTY_JS = ("node_modules/node-pty/lib/windowsTerminal.js", "node_modules/node-pty/lib/windowsPtyAgent.js")


def verify_released_build_identity(resources):
    # Same standalone service snapshot as the signed Mac release. Reject
    # re-sealing the stock reader or adding a receipt it could have used.
    identity = "src/runtimeBuildIdentity.js"
    expected = "282c42548cab42e536762f2e467f2a71a3758c4eace4ea2a1541893450fb5b33"
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    file = resources / identity
    info = file.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
            and file.resolve(strict=True) == file and 0 < info.st_size <= 32 * 1024
            and sha256(file) == expected and [row for row in inventory if row["path"] == identity] == [
                {"path": identity, "bytes": info.st_size, "sha256": expected, "executable": False}],
            "The native Debian package changed its standalone runtime build identity.")
    for relative in ("src/buildProvenance.js", "build-provenance.json"):
        require(not os.path.lexists(resources / relative) and all(row["path"] != relative for row in inventory),
                "The native Debian package retained an Electron build reader or provenance receipt.")


def verify_released_desktop_bridges_absent(resources):
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())["files"]
    require(not any(os.path.lexists(resources / item) for item in ELECTRON_DESKTOP_BRIDGES)
            and all(row["path"] not in ELECTRON_DESKTOP_BRIDGES for row in inventory),
            "The native release archive retained an Electron desktop bridge or IPC contract.")
    require(not any(os.path.lexists(resources / item) for item in DEB_WINDOWS_COMPUTER_HELPERS)
            and all(row["path"] not in DEB_WINDOWS_COMPUTER_HELPERS for row in inventory),
            "The native Debian release retained a Windows-only Computer helper.")
    require(not any(os.path.lexists(resources / item) for item in DEB_WINDOWS_JOB_INPUTS)
            and all(row["path"] not in DEB_WINDOWS_JOB_INPUTS for row in inventory),
            "The native Debian release retained a Windows job controller input.")
    require(not any(os.path.lexists(resources / item) for item in DEB_WINDOWS_PTY_JS)
            and all(row["path"] not in DEB_WINDOWS_PTY_JS for row in inventory),
            "The native Debian release retained a Windows-only node-pty module.")
    selected = {**desktop_core_release_modules(),
                DESKTOP_PROJECT_HTTP_ACTIONS: desktop_project_http_release_module()}
    for relative, data in selected.items():
        if data is None:
            continue
        file = resources / relative
        info = file.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and not info.st_mode & 0o111
                and file.resolve(strict=True) == file and 0 < info.st_size == len(data) <= 4096
                and file.read_bytes() == data
                and [row for row in inventory if row["path"] == relative] == [
                    {"path": relative, "bytes": len(data), "sha256": hashlib.sha256(data).hexdigest(),
                     "executable": False}],
                "The installed project handlers retained Electron desktop callbacks or changed unrelated actions."
                if relative == DESKTOP_PROJECT_HTTP_ACTIONS
                else "The native core retained an Electron desktop registration or altered its runtime exports.")


RETIRED_GIT_ADMISSION = ("simple-git", "@kwsites/file-exists", "@kwsites/promise-deferred",
                         "@simple-git/args-pathspec", "@simple-git/argv-parser")
GIT_ADMISSION_MODULE = "src/repo/gitRepositoryOwner.js"
GIT_ADMISSION_LEGACY = "src/repo/gitClient.ts"
GIT_ADMISSION_FORBIDDEN = (GIT_ADMISSION_LEGACY, "src/repo/gitClient.runtime.js")
DEB_GIT_ADMISSION = (
    b"// Selected Debian uses only the four action-owned Rust worktree checks.\n"
    b"export async function checkGitRepository() {\n"
    b"  throw Object.assign(new Error('Legacy Git repository admission was removed.'),\n"
    b"    {code:'LEGACY_GIT_ADMISSION_REMOVED',retryable:false});\n"
    b"}\n"
)


def git_admission_release_modules():
    return {GIT_ADMISSION_MODULE: DEB_GIT_ADMISSION, GIT_ADMISSION_LEGACY: None}


def verify_released_git_admission_payload(resources):
    for verify in (verify_released_draft_pr_payload, verify_released_push_payload,
                   verify_released_commit_payload, verify_released_edit_payload):
        verify(resources)
    manifest = json.loads((ROOT / "package.json").read_bytes())
    del manifest["dependencies"]["simple-git"]
    manifest["bundleDependencies"].remove("simple-git")
    require(json.loads((resources / "package.json").read_bytes()) == manifest
            and (resources / "package-lock.json").read_bytes() == (ROOT / "package-lock.json").read_bytes(),
            "Selected Git admission requires the retired manifest and unmodified source lock.")
    inventory = json.loads((resources / "relai-service-runtime.json").read_bytes())
    rows = inventory["files"]
    paths = {row["path"] for row in rows}
    selected = resources / GIT_ADMISSION_MODULE
    require(selected.is_file() and not selected.is_symlink() and selected.read_bytes() == DEB_GIT_ADMISSION
            and [row for row in rows if row["path"] == GIT_ADMISSION_MODULE] == [
                {"path": GIT_ADMISSION_MODULE, "bytes": len(DEB_GIT_ADMISSION),
                 "sha256": hashlib.sha256(DEB_GIT_ADMISSION).hexdigest(), "executable": False}]
            and not any(os.path.lexists(resources / relative) or relative in paths for relative in GIT_ADMISSION_FORBIDDEN),
            "The Linux release retained the stock Git repository admission module.")
    debug = resources / "node_modules/debug/package.json"
    require("node_modules/debug/package.json" in paths and debug.is_file() and not debug.is_symlink()
            and not any(os.path.lexists(resources / "node_modules" / name)
                        or any(f"/node_modules/{name}/" in f"/{item}/" for item in paths)
                        for name in RETIRED_GIT_ADMISSION),
            "Selected Git admission dependency inventory is inconsistent.")


def omit_appimage_updater_bridge(directory):
    # AppImage Settings queries release metadata in Rust. Only the separate
    # Electron ASAR seals this adapter; do not select any DEB action here.
    root, inventory, runtime = _linux_service_inventory(directory)
    relative = ELECTRON_UPDATER_VERSION_BRIDGE
    bridge = root / relative
    stock = (ROOT / relative).read_bytes()
    require(bridge.is_file() and bridge.resolve(strict=True) == bridge
            and bridge.stat().st_nlink == 1 and not bridge.stat().st_mode & 0o111
            and stock.count(b"const WINDOWS_UPDATER_VERSION_SHA256 = null;") == 1
            and bridge.read_bytes() == stock, "Expected the unsealed AppImage updater bridge.")
    entry = _staged_service_row(runtime, relative, stock)
    bridge.unlink()
    runtime["files"].remove(entry)
    inventory.write_text(json.dumps(runtime, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")


def stage_service_resources(directory, resource_root, *, package_role,
                            canonical_binary=None, canonical_receipt=None):
    """The mounted AppImage and release DEB share a layout, not an action owner."""
    require(package_role in ("deb-release", "deb-candidate", "appimage"), "Unknown Linux service package role.")
    release_deb = package_role == "deb-release"
    expected = candidate_contract() if package_role == "deb-candidate" else release_contract()
    require(resource_root == expected["resource_root"], "The resource layout does not match its package role.")
    require((release_deb and canonical_binary is not None and canonical_receipt is not None)
            or (not release_deb and canonical_binary is None and canonical_receipt is None),
            "Only the release DEB requires the canonical executable and its seal.")
    # This is still private staging. Final release must seal and verify all
    # four canonical action registrations before using the projected graph.
    dependency_profile = ("--dependency-profile", "deb-release-native-git") if release_deb else ()
    run("node", RESOURCE_STAGE_SCRIPT, "--destination", directory,
        "--platform", "linux", "--arch", "x64", *dependency_profile)
    require(not os.path.lexists(Path(directory) / WORKSPACE_QUEUE_DIRECTORY),
            "The common stage cannot supply a prebuilt workspace queue owner.")
    require(not os.path.lexists(Path(directory) / LOCAL_BEARER_DIRECTORY)
            and (Path(directory) / LOCAL_BEARER_MODULE).read_bytes() == (ROOT / LOCAL_BEARER_MODULE).read_bytes(),
            "The common stage cannot supply a selected local Bearer owner.")
    require(not os.path.lexists(Path(directory) / PUBLIC_CATALOG_DIRECTORY)
            and not os.path.lexists((Path(directory) / DASHBOARD_CATALOG_WASM).parent)
            and all((Path(directory) / item).read_bytes() == (ROOT / item).read_bytes()
                    for item in (PUBLIC_CATALOG_MODULE, PUBLIC_CATALOG_RETIRED, DASHBOARD_CATALOG_MODULE)),
            "The common stage cannot supply a selected public catalog owner.")
    if package_role == "appimage":
        omit_appimage_updater_bridge(directory)
    if release_deb:
        # Read and Exec are sealed and selected together in this package.
        declare_installed_read_owner(directory, resource_root, "rust", canonical_binary, canonical_receipt)
        # Debian's native Tauri setup owns credential/config publication for
        # this product role. The package omits the private Node initializer.
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     {**released_deb_local_setup_modules(),
                                      DOCTOR_PRODUCT_UX: released_deb_product_ux(),
                                      **released_deb_connector_publish_modules(),
                                      **released_deb_node_stdio_modules()})
        root = Path(directory).resolve(strict=True)
        verify_released_local_setup_payload(root)
        verify_released_doctor_product_ux(root)
        verify_released_connector_publish_payload(root)
        verify_released_node_stdio_payload(root)
        stage_released_workspace_queue(directory, resource_root, canonical_binary, canonical_receipt)
        stage_released_mutation_health(directory, resource_root, canonical_binary, canonical_receipt)
        stage_released_system_git_version(directory, resource_root, canonical_binary, canonical_receipt)
        stage_released_local_bearer(directory, resource_root, canonical_binary, canonical_receipt)
        declare_installed_snapshot_owner(directory, resource_root, canonical_binary, canonical_receipt)
        declare_installed_process_owners(directory, resource_root, canonical_binary, canonical_receipt)
        declare_installed_replay_owner(directory, resource_root, canonical_binary, canonical_receipt)
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     history_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     {**goal_status_release_modules(), **goal_pause_release_modules(),
                                      **goal_stop_release_modules(),
                                      **goal_resume_release_modules(),
                                      **goal_update_release_modules()})
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     {DIAGNOSTICS_MODULE: DEB_DIAGNOSTICS, CHECKS_MODULE: DEB_CHECKS,
                                      **compose_release_modules(), **http_probe_release_modules(), **inspect_readiness_release_modules(),
                                      **ui_stop_release_modules(),
                                      **browser_status_release_modules(),
                                      **browser_tabs_release_modules(),
                                      **browser_open_tab_release_modules(),
                                      **browser_start_release_modules(), **browser_driver_release_modules(),
                                      **browser_close_tab_release_modules(),
                                      **browser_stop_release_modules(),
                                      **browser_handoff_release_modules(),
                                      **browser_interact_release_modules(),
                                      **browser_navigate_release_modules(),
                                      **browser_snapshot_release_modules(),
                                      **browser_resume_release_modules(),
                                      **browser_download_release_modules(),
                                      **browser_upload_release_modules(),
                                      **browser_screenshot_release_modules(),
                                      **computer_status_release_modules(), **computer_displays_release_modules(),
                                      **desktop_open_uri_release_modules(),
                                      **desktop_reveal_release_modules(),
                                      **desktop_open_path_release_modules(),
                                      **desktop_application_release_modules(),
                                      **draft_pr_release_modules(), **commit_release_modules(),
                                      **push_release_modules(),
                                      **restore_release_modules(), **edit_release_modules(),
                                      **git_admission_release_modules()})
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     result_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     work_status_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     work_begin_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     work_plan_release_modules())
        # Read and Snapshot have already retired their stock actions. Remove
        # shared Node skill discovery when their last caller, Work Context, goes.
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     {**work_context_release_modules(), SKILL_DISCOVERY: None})
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     work_stop_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     work_cancel_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     work_finish_release_modules())
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     selected_search_modules())
        # Tauri registers the native dashboard commands. Neither Electron
        # bridges nor Windows UIA scripts or job launchers run on this host.
        retired = (*ELECTRON_DESKTOP_BRIDGES, *DEB_WINDOWS_COMPUTER_HELPERS, *DEB_WINDOWS_JOB_INPUTS)
        apply_release_action_modules(directory, resource_root, canonical_binary, canonical_receipt,
                                     {**dict.fromkeys(retired),
                                      DEB_WINDOWS_UIA: deb_windows_uia_module(),
                                      **desktop_core_release_modules(),
                                      **dashboard_bootstrap_release_modules(),
                                      DESKTOP_DISPATCH: desktop_dispatch_release_module(),
                                      DESKTOP_PROJECT_HTTP_ACTIONS: desktop_project_http_release_module()})
        verify_released_desktop_bridges_absent(Path(directory).resolve(strict=True))
        verify_released_build_identity(Path(directory).resolve(strict=True))
        verify_released_windows_uia_payload(Path(directory).resolve(strict=True))
        verify_released_desktop_dispatcher(Path(directory).resolve(strict=True))
        verify_released_dashboard_bootstrap_payload(Path(directory).resolve(strict=True))
        verify_released_browser_driver_payload(Path(directory).resolve(strict=True))
        # Project both catalogs from the final registries. Dashboard metadata
        # and MCP schemas are separate: neither may substitute for the other.
        stage_released_public_catalog(directory, resource_root, canonical_binary, canonical_receipt)
        stage_released_public_catalog(directory, resource_root, canonical_binary, canonical_receipt, dashboard=True)
        verify_released_git_admission_payload(Path(directory))
    run("node", RESOURCE_VERIFY_SCRIPT, "--root", directory,
        "--platform", "linux", "--arch", "x64")
    files = {}
    for file in sorted(Path(directory).rglob("*")):
        if file.is_file():
            files[f"{resource_root}/{file.relative_to(directory).as_posix()}"] = file
    require(files and f"{resource_root}/relai-service-runtime.json" in files,
            "Native service resource staging produced no verified receipt.")
    return files



def canonical_action_receipt(directory, binary):
    # Seal the same headless relai-mcp DEB already installs. Do not add a
    # second executable under Node's resource closure.
    size = binary.stat().st_size
    require(0 < size <= 32 * 1024 * 1024, "Canonical action executable exceeds its custody limit.")
    receipt = directory / "installed-actions.json"
    with receipt.open("x", encoding="utf-8") as stream:
        stream.write(json.dumps({
            "schemaVersion": 1, "platform": "linux", "arch": "x64",
            "binary": "relai-mcp", "protocol": 2, "sha256": sha256(binary), "size": size,
        }, separators=(",", ":")) + "\n")
    return receipt

def build_config_doctor(target_dir):
    """Build only the locked, dependency-closed read-only config command."""
    manifest = DOCTOR_CRATE / "Cargo.toml"
    lock = DOCTOR_CRATE / "Cargo.lock"
    require(manifest.resolve(strict=True) == manifest and lock.resolve(strict=True) == lock,
            "Config Doctor must build from the canonical crate and adjacent lockfile.")
    manifest_stamp, lock_stamp = sha256(manifest), sha256(lock)
    rustc = run("rustc", "--version", "--verbose").splitlines()
    require("release: 1.95.0" in rustc and f"host: {DOCTOR_TARGET}" in rustc and
            run("cargo", "--version").split()[1] == "1.95.0",
            "Config Doctor requires the pinned native Rust 1.95.0 toolchain.")
    closure = json.loads(run(sys.executable, ROOT / "scripts/check-canonical-rust-closure.py", "--root", ROOT))
    require(closure["passed"] and "crates/relai-config-doctor" in closure["checkedCanonicalCrates"]
            and "crates/relai-config-domain" in closure["checkedCanonicalCrates"],
            "Config Doctor failed the canonical Rust dependency-closure check.")
    run("cargo", "build", "--locked", "--release", "--manifest-path", manifest, "--bin", DOCTOR_BINARY,
        "--target", DOCTOR_TARGET, "--target-dir", target_dir)
    require(sha256(manifest) == manifest_stamp and sha256(lock) == lock_stamp,
            "Config Doctor's canonical build inputs changed.")
    binary = target_dir / DOCTOR_TARGET / "release" / DOCTOR_BINARY
    require(binary.is_file() and not binary.is_symlink() and os.access(binary, os.X_OK),
            "The canonical build did not produce the Config Doctor executable.")
    return binary


def release_contract():
    """Keep the published Linux package and launcher identities."""
    identity = json.loads((ROOT / "release-linux-identity.json").read_text(encoding="utf-8"))
    require(set(identity) == {"debianPackage", "desktopId", "executable"}
            and all(isinstance(value, str) and re.fullmatch(r"[a-z][a-z0-9.-]+", value)
                    for value in identity.values()), "Invalid published Linux identity.")
    package, desktop, executable = (identity[key] for key in ("debianPackage", "desktopId", "executable"))
    require(desktop == APP_ID, "Published desktop identity does not match the application.")
    entry = {
        "Name": "Rel.AI MCP",
        "Comment": "Use ChatGPT Web with a local development harness for approved projects",
        "Categories": "Development;Utility;",
        "Keywords": "ChatGPT;harness;MCP;coding-agent;development;repository;agent;",
        "StartupWMClass": desktop,
        "Terminal": False,
        "Type": "Application",
    }
    return {
        "package": package,
        "binary": f"usr/bin/{executable}",
        "mcp_binary": f"usr/libexec/{package}/relai-mcp",
        "resource_root": f"usr/libexec/{package}/resources",
        "desktop": f"usr/share/applications/{desktop}.desktop",
        "icon": f"usr/share/icons/hicolor/192x192/apps/{desktop}.png",
        "desktop_exec": f"/usr/bin/{executable}",
        "icon_name": APP_ID,
        "description": "Rel.AI MCP native desktop",
        "release": True,
        "desktop_entry": entry,
    }


def candidate_contract():
    return {
        "package": PACKAGE,
        "binary": BINARY,
        "mcp_binary": MCP_BINARY,
        "resource_root": RESOURCE_ROOT,
        "desktop": f"usr/share/applications/{LAUNCHER}.desktop",
        "icon": "usr/share/icons/hicolor/192x192/apps/com.relai.mcp.Native.png",
        "desktop_exec": "/usr/bin/relai-desktop",
        "icon_name": "com.relai.mcp.Native",
        "description": "Rel.AI MCP native desktop development candidate",
        "release": False,
    }


def release_version(config):
    manifest = json.loads((ROOT / "release-manifest.json").read_text())
    version = manifest.get("applicationVersion")
    package = json.loads((ROOT / "package.json").read_text())
    require(isinstance(version, str) and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version) and
            version == package.get("version") == config.get("version"),
            "Shared release-manifest applicationVersion does not match all package identities.")
    return version


def write_release_desktop(directory, contract):
    entry = contract["desktop_entry"]
    lines = ["[Desktop Entry]"]
    for key in ("Type", "Name", "Comment", "Categories", "Keywords", "StartupWMClass", "Terminal"):
        if key in entry:
            value = entry[key]
            if isinstance(value, bool):
                value = "true" if value else "false"
            lines.append(f"{key}={value}")
    lines.extend((f"Exec={contract['desktop_exec']}", f"Icon={contract['icon_name']}"))
    file = Path(directory) / "com.relai.mcp.release.desktop"
    file.write_text("\n".join(lines) + "\n")
    return file


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--release", "--release-input", action="store_true",
                     help="build the native DEB with the published package and launcher identity")
    cli.add_argument("binary", type=Path, help="optimized executable built without desktop-smoke")
    cli.add_argument("mcp", type=Path, help="optimized canonical relai-mcp executable")
    cli.add_argument("output", type=Path, help="new .deb filename in an existing output directory")
    args = cli.parse_args()
    require(args.binary.is_file() and not args.binary.is_symlink(), "Supply the real Rust binary.")
    require(args.mcp.is_file() and not args.mcp.is_symlink() and args.mcp.name == "relai-mcp"
            and not args.mcp.samefile(args.binary), "Supply the separate canonical Rust MCP executable.")
    require(args.output.name.endswith(".deb") and not args.output.exists()
            and not args.output.is_symlink(), "Output must be a new .deb file.")
    epoch = os.environ.get("SOURCE_DATE_EPOCH", "")
    require(re.fullmatch(r"[0-9]{1,11}", epoch), "Set SOURCE_DATE_EPOCH from the source commit.")
    config = json.loads((APP / "tauri.conf.json").read_text())
    require(config["identifier"] == APP_ID and
            re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", config["version"]),
            "Canonical Rust product identity or version has changed.")
    contract = release_contract() if args.release else candidate_contract()
    version = release_version(config) if args.release else config["version"]
    artwork = ROOT / "public/assets"
    desktop_source = APP / "packaging/linux" / f"{LAUNCHER}.desktop"
    icon_source = artwork / "relai-logo-192.png"
    sources = {
        contract["binary"]: args.binary,
        contract["mcp_binary"]: args.mcp,
        contract["desktop"]: desktop_source,
        contract["icon"]: icon_source,
        f"usr/share/doc/{contract['package']}/copyright": ROOT / "LICENSE",
        f"usr/share/doc/{contract['package']}/NOTICE": ROOT / "NOTICE",
        f"usr/share/doc/{contract['package']}/geist-LICENSE.txt": artwork / "geist-LICENSE.txt",
        f"usr/share/doc/{contract['package']}/geist-mono-LICENSE.txt": artwork / "geist-mono-LICENSE.txt",
    }
    with tempfile.TemporaryDirectory(prefix=".relai-native-build-", dir=args.output.parent) as build_tmp:
        build_root = Path(build_tmp)
        service_tmp = build_root / "service"
        service_tmp.mkdir()
        if args.release:
            desktop_tmp = build_root / "desktop"
            desktop_tmp.mkdir()
            sources[contract["desktop"]] = write_release_desktop(desktop_tmp, contract)
        canonical_receipt = None
        if contract["release"]:
            sources[DOCTOR_COMMAND] = build_config_doctor(build_root / "doctor-target")
            owner_receipt = Path(contract["mcp_binary"]).with_name("installed-actions.json").as_posix()
            canonical_receipt = canonical_action_receipt(build_root, args.mcp)
            sources[owner_receipt] = canonical_receipt
        resource_sources = stage_service_resources(service_tmp, contract["resource_root"],
            package_role="deb-release" if contract["release"] else "deb-candidate",
            canonical_binary=args.mcp if contract["release"] else None,
            canonical_receipt=canonical_receipt)
        sources.update(resource_sources)
        _build_package(args, version, sources, epoch=epoch, contract=contract)


def desktop_role_dependencies(contract):
    # Only the release owns desktop associations and gtk-launch. Name the
    # executable's package explicitly, even on systems without recommends.
    return {"xdg-utils", "libgtk-3-bin"} if contract["release"] else set()


def _build_package(args, version, sources, *, epoch, contract):
    desktop_glibc, desktop_deps = dependencies(args.binary, desktop=True)
    mcp_glibc, mcp_deps = dependencies(args.mcp, desktop=False)
    resource_glibc, resource_deps = resource_elf_requirements(sources, contract["resource_root"])
    glibc_versions = [desktop_glibc, mcp_glibc, *([resource_glibc] if resource_glibc else [])]
    doctor_deps = set()
    if contract["release"]:
        doctor_glibc, doctor_deps = dependencies(sources[DOCTOR_COMMAND], desktop=False,
                                                headless_role="The read-only Config Doctor")
        glibc_versions.append(doctor_glibc)
    glibc = max(glibc_versions, key=lambda v: tuple(map(int, v.split("."))))
    depends = ", ".join([f"libc6 (>= {glibc})", *sorted(
        desktop_deps | mcp_deps | resource_deps | doctor_deps | desktop_role_dependencies(contract))])
    executables = {contract["binary"], contract["mcp_binary"]} | {
        relative for relative, source in sources.items()
        if relative.startswith(f"{contract['resource_root']}/") and stat.S_IMODE(source.stat().st_mode) & 0o111
    }
    if contract["release"]:
        executables.add(DOCTOR_COMMAND)
    installed_size = math.ceil(sum(file.stat().st_size for file in sources.values()) / 1024)
    package_version = version if contract["release"] else f"{version}~native2"
    control = (
        f"Package: {contract['package']}\nVersion: {package_version}\nArchitecture: amd64\n"
        "Section: devel\nPriority: optional\n"
        "Maintainer: Kyne <Kyne0328@users.noreply.github.com>\n"
        f"Depends: {depends}\nInstalled-Size: {installed_size}\n"
        f"Description: {contract['description']}\n"
        " A read-only WebKitGTK dashboard, an opt-in scoped stdio MCP executable,\n"
        " and a hash-receipted pinned Node service closure for the native host.\n"
        + ("" if contract["release"] else
           " This is a branch test artifact, not a replacement for a released installation.\n")
    )
    with tempfile.TemporaryDirectory(prefix=".relai-native-deb-", dir=args.output.parent) as tmp:
        temp = Path(tmp)
        stage = temp / "stage"
        for relative, source in sources.items():
            destination = stage / relative
            destination.parent.mkdir(parents=True, exist_ok=True, mode=0o755)
            shutil.copyfile(source, destination)
            destination.chmod(0o755 if relative in executables else 0o644)
        (stage / "DEBIAN").mkdir()
        (stage / "DEBIAN/control").write_text(control)
        for file in stage.rglob("*"):
            if file.is_dir():
                file.chmod(0o755)
            os.utime(file, (int(epoch), int(epoch)))
        os.utime(stage, (int(epoch), int(epoch)))
        candidate = temp / "package.deb"
        run("desktop-file-validate", stage / contract["desktop"])
        run("dpkg-deb", "--root-owner-group", "-Zxz", "--uniform-compression", "--threads-max=1",
            "--build", stage, candidate)
        extracted = temp / "verify"
        run("dpkg-deb", "--raw-extract", candidate, extracted)
        all_files = {}
        for file in extracted.rglob("*"):
            require(not file.is_symlink(), f"Archive contains a symlink: {file.name}")
            if file.is_file():
                all_files[file.relative_to(extracted).as_posix()] = file
            else:
                require(file.is_dir(), f"Archive contains an unsupported file: {file.name}")
        require(all_files.keys() == sources.keys() | {"DEBIAN/control"},
                "Package contains something besides the verified native payload.")
        require(all_files.pop("DEBIAN/control").read_text() == control,
                "Extracted package metadata does not match the verified inputs.")
        for relative, source in sources.items():
            file = all_files[relative]
            require(sha256(file) == sha256(source), f"Archive changed {relative}.")
            require(stat.S_IMODE(file.stat().st_mode) == (0o755 if relative in executables else 0o644),
                    f"Wrong package permissions: {relative}.")
        if contract["release"]:
            verify_released_read_payload(extracted / contract["resource_root"])
            verify_released_desktop_bridges_absent(extracted / contract["resource_root"])
            verify_released_build_identity(extracted / contract["resource_root"])
            verify_released_windows_uia_payload(extracted / contract["resource_root"])
            verify_released_desktop_dispatcher(extracted / contract["resource_root"])
            verify_released_dashboard_bootstrap_payload(extracted / contract["resource_root"])
            resource = contract["resource_root"]
            verify_released_local_setup_payload(extracted / resource)
            verify_released_doctor_product_ux(extracted / resource)
            verify_released_connector_publish_payload(extracted / resource)
            verify_released_node_stdio_payload(extracted / resource)
            verify_released_workspace_queue_payload(extracted / resource,
                sources[f"{resource}/{WORKSPACE_QUEUE_MODULE}"].read_bytes(),
                sources[f"{resource}/{WORKSPACE_QUEUE_ARTIFACT}"].read_bytes())
            verify_released_mutation_health_payload(extracted / resource,
                sources[f"{resource}/{MUTATION_HEALTH_MODULE}"].read_bytes(),
                sources[f"{resource}/{MUTATION_HEALTH_WASM}"].read_bytes())
            verify_released_system_git_version_payload(extracted / resource,
                sources[f"{resource}/{SYSTEM_GIT_PROBE_BINARY}"].read_bytes(),
                sources[f"{resource}/{SYSTEM_GIT_PROBE_RECEIPT}"].read_bytes())
            verify_released_local_bearer_payload(extracted / resource,
                sources[f"{resource}/{LOCAL_BEARER_WASM}"].read_bytes())
            verify_released_public_catalog_payload(extracted / resource,
                sources[f"{resource}/{PUBLIC_CATALOG_MODULE}"].read_bytes(),
                sources[f"{resource}/{PUBLIC_CATALOG_WASM}"].read_bytes())
            verify_released_public_catalog_payload(extracted / resource,
                sources[f"{resource}/{DASHBOARD_CATALOG_MODULE}"].read_bytes(),
                sources[f"{resource}/{DASHBOARD_CATALOG_WASM}"].read_bytes(), dashboard=True)
            verify_released_snapshot_payload(extracted / contract["resource_root"])
            verify_released_process_payload(extracted / contract["resource_root"])
            verify_released_history_payload(extracted / contract["resource_root"])
            verify_released_goal_status_payload(extracted / contract["resource_root"])
            verify_released_goal_pause_payload(extracted / contract["resource_root"])
            verify_released_goal_stop_payload(extracted / contract["resource_root"])
            verify_released_goal_resume_payload(extracted / contract["resource_root"])
            verify_released_goal_update_payload(extracted / contract["resource_root"])
            verify_released_checks_payload(extracted / contract["resource_root"])
            verify_released_http_probe_payload(extracted / contract["resource_root"])
            verify_released_git_admission_payload(extracted / contract["resource_root"])
            verify_released_restore_payload(extracted / contract["resource_root"])
            verify_released_ui_stop_payload(extracted / contract["resource_root"])
            verify_released_browser_start_payload(extracted / contract["resource_root"])
            verify_released_browser_driver_payload(extracted / contract["resource_root"])
            verify_released_browser_download_payload(extracted / contract["resource_root"])
            verify_released_browser_screenshot_payload(extracted / contract["resource_root"])
            verify_released_browser_status_payload(extracted / contract["resource_root"])
            verify_released_browser_tabs_payload(extracted / contract["resource_root"])
            verify_released_browser_open_tab_payload(extracted / contract["resource_root"])
            verify_released_browser_stop_payload(extracted / contract["resource_root"])
            verify_released_browser_close_tab_payload(extracted / contract["resource_root"])
            verify_released_browser_handoff_payload(extracted / contract["resource_root"])
            verify_released_browser_interact_payload(extracted / contract["resource_root"])
            verify_released_browser_navigate_payload(extracted / contract["resource_root"])
            verify_released_browser_snapshot_payload(extracted / contract["resource_root"])
            verify_released_browser_resume_payload(extracted / contract["resource_root"])
            verify_released_browser_upload_payload(extracted / contract["resource_root"])
            verify_released_computer_status_payload(extracted / contract["resource_root"])
            verify_released_computer_displays_payload(extracted / contract["resource_root"])
            verify_released_desktop_open_uri_payload(extracted / contract["resource_root"])
            verify_released_desktop_reveal_payload(extracted / contract["resource_root"])
            verify_released_desktop_open_path_payload(extracted / contract["resource_root"])
            verify_released_desktop_application_payload(extracted / contract["resource_root"])
            verify_released_compose_payload(extracted / contract["resource_root"])
            verify_released_inspect_readiness_payload(extracted / contract["resource_root"])
            verify_released_diagnostics_payload(extracted / contract["resource_root"])
            verify_released_result_payload(extracted / contract["resource_root"])
            verify_released_work_status_payload(extracted / contract["resource_root"])
            verify_released_work_begin_payload(extracted / contract["resource_root"])
            verify_released_work_plan_payload(extracted / contract["resource_root"])
            verify_released_work_context_payload(extracted / contract["resource_root"])
            verify_released_skill_discovery_payload(extracted / contract["resource_root"])
            verify_released_work_stop_payload(extracted / contract["resource_root"])
            verify_released_work_cancel_payload(extracted / contract["resource_root"])
            verify_released_work_finish_payload(extracted / contract["resource_root"])
            verify_released_search_payload(extracted / contract["resource_root"])
            verify_released_replay_payload(extracted / contract["resource_root"])
        os.link(candidate, args.output)  # atomic and never replaces an existing artifact
    print(f"SHA256 {sha256(args.binary)}  ./{contract['binary']}")
    print(f"SHA256 {sha256(args.mcp)}  ./{contract['mcp_binary']}")
    if contract["release"]:
        print(f"SHA256 {sha256(sources[DOCTOR_COMMAND])}  ./{DOCTOR_COMMAND}")
        print("RELAI_NATIVE_DEB_SEARCH_PAYLOAD=rust-text no-node-text-effect semantic-preserved "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_READ_PAYLOAD=rust-default no-node-read-effects no-read-selection "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_COMMIT_PAYLOAD=rust-default no-legacy-commit "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_TIDY_RUN_PAYLOAD=rust-default no-legacy-apply "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_TIDY_PLAN_PAYLOAD=rust-default no-legacy-planner "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_DIFF_PAYLOAD=rust-default no-legacy-public-diff "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_CHECKPOINT_PAYLOAD=rust-default no-legacy-issuer "
              f"artifact_sha256={sha256(args.output)}")
        print("RELAI_NATIVE_DEB_REPLAY_PAYLOAD=rust-default no-legacy-verifier no-review-replay-wasm "
              f"artifact_sha256={sha256(args.output)}")
    print(f"SHA256 {sha256(args.output)}  {args.output.name}")
    print(f"Verified native-only payload, pinned service resources, and explicit system dependencies: {depends}")


if __name__ == "__main__":
    main()

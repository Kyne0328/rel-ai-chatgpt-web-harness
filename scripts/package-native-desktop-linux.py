#!/usr/bin/env python3
"""Build and inspect a private amd64 Debian candidate; never install or publish it."""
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
import tempfile

ROOT = Path(__file__).resolve().parents[1]
APP = ROOT / "crates/relai-desktop"
PACKAGE = "relai-mcp-native-cutover"
APP_ID = "com.relai.mcp"
LAUNCHER = f"{APP_ID}.Native"
BINARY = "usr/bin/relai-desktop"
MCP_BINARY = f"usr/libexec/{PACKAGE}/relai-mcp"
HEADLESS_LIBS = {
    "ld-linux-x86-64.so.2", "libc.so.6", "libm.so.6", "libpthread.so.0",
    "libdl.so.2", "librt.so.1", "libgcc_s.so.1",
}
DOC = f"usr/share/doc/{PACKAGE}"
RESOURCE_ROOT = f"usr/libexec/{PACKAGE}/resources"
RESOURCE_STAGE_SCRIPT = ROOT / "scripts/stage-node-service-resources.mjs"
RESOURCE_VERIFY_SCRIPT = ROOT / "scripts/verify-node-service-resources.mjs"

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


def dependencies(binary, *, desktop):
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
        require(required <= HEADLESS_LIBS, "The canonical stdio executable must not link a GUI runtime.")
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


def resource_elf_requirements(sources):
    """Return the libc floor and Debian packages needed by bundled ELF resources."""
    resource_files = {
        source.name for relative, source in sources.items()
        if relative.startswith(f"{RESOURCE_ROOT}/")
    }
    packages = set()
    floors = []
    for relative, source in sources.items():
        if not relative.startswith(f"{RESOURCE_ROOT}/"):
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


def stage_service_resources(directory):
    """Stage the exact pinned Node + JS service closure used by the native host."""
    run("node", RESOURCE_STAGE_SCRIPT, "--destination", directory,
        "--platform", "linux", "--arch", "x64")
    run("node", RESOURCE_VERIFY_SCRIPT, "--root", directory,
        "--platform", "linux", "--arch", "x64")
    files = {}
    for file in sorted(Path(directory).rglob("*")):
        if file.is_file():
            files[f"{RESOURCE_ROOT}/{file.relative_to(directory).as_posix()}"] = file
    require(files and f"{RESOURCE_ROOT}/relai-service-runtime.json" in files,
            "Native service resource staging produced no verified receipt.")
    return files


def main():
    cli = argparse.ArgumentParser(description=__doc__)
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
    version = config["version"]
    require(config["identifier"] == APP_ID and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", version),
            "Canonical Rust product identity or version has changed.")
    artwork = ROOT / "public/assets"
    sources = {
        BINARY: args.binary,
        MCP_BINARY: args.mcp,
        f"usr/share/applications/{LAUNCHER}.desktop": APP / "packaging/linux" / f"{LAUNCHER}.desktop",
        f"usr/share/icons/hicolor/192x192/apps/{LAUNCHER}.png": artwork / "relai-logo-192.png",
        f"{DOC}/copyright": ROOT / "LICENSE",
        f"{DOC}/NOTICE": ROOT / "NOTICE",
        f"{DOC}/geist-LICENSE.txt": artwork / "geist-LICENSE.txt",
        f"{DOC}/geist-mono-LICENSE.txt": artwork / "geist-mono-LICENSE.txt",
    }
    with tempfile.TemporaryDirectory(prefix=".relai-native-service-", dir=args.output.parent) as service_tmp:
        resource_sources = stage_service_resources(service_tmp)
        sources.update(resource_sources)
        _build_package(args, version, sources, epoch=epoch)


def _build_package(args, version, sources, *, epoch):
    desktop_glibc, desktop_deps = dependencies(args.binary, desktop=True)
    mcp_glibc, mcp_deps = dependencies(args.mcp, desktop=False)
    resource_glibc, resource_deps = resource_elf_requirements(sources)
    glibc_versions = [desktop_glibc, mcp_glibc, *( [resource_glibc] if resource_glibc else [] )]
    glibc = max(glibc_versions, key=lambda v: tuple(map(int, v.split("."))))
    depends = ", ".join([f"libc6 (>= {glibc})", *sorted(desktop_deps | mcp_deps | resource_deps)])
    executables = {BINARY, MCP_BINARY} | {
        relative for relative, source in sources.items()
        if relative.startswith(f"{RESOURCE_ROOT}/") and stat.S_IMODE(source.stat().st_mode) & 0o111
    }
    installed_size = math.ceil(sum(file.stat().st_size for file in sources.values()) / 1024)
    control = (
        f"Package: {PACKAGE}\nVersion: {version}~native2\nArchitecture: amd64\n"
        "Section: devel\nPriority: optional\n"
        "Maintainer: Kyne <Kyne0328@users.noreply.github.com>\n"
        f"Depends: {depends}\nInstalled-Size: {installed_size}\n"
        "Description: Rel.AI MCP native desktop development candidate\n"
        " A read-only WebKitGTK dashboard, an opt-in scoped stdio MCP executable,\n"
        " and a hash-receipted pinned Node service closure for the native host.\n"
        " This is a branch test artifact, not a replacement for a released installation.\n"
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
        candidate = temp / "candidate.deb"
        run("desktop-file-validate", stage / f"usr/share/applications/{LAUNCHER}.desktop")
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
        os.link(candidate, args.output)  # atomic and never replaces an existing artifact
    print(f"SHA256 {sha256(args.binary)}  ./{BINARY}")
    print(f"SHA256 {sha256(args.mcp)}  ./{MCP_BINARY}")
    print(f"SHA256 {sha256(args.output)}  {args.output.name}")
    print(f"Verified native-only payload, pinned service resources, and explicit system dependencies: {depends}")


if __name__ == "__main__":
    main()

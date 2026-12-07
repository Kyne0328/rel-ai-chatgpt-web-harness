#!/usr/bin/env python3
"""Validate the pure relai-process-records crate on an existing local Rust toolchain."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

PACKAGE = "relai-process-records"
RUST = "1.95.0"
HOSTS = {"linux": "x86_64-unknown-linux-gnu", "win32": "x86_64-pc-windows-msvc"}
WASM = "wasm32-unknown-unknown"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def source_snapshot(crate):
    paths = [crate / "Cargo.toml", crate / "Cargo.lock", *sorted((crate / "src").rglob("*.rs"))]
    require(len(paths) > 2 and all(p.resolve(strict=True).is_relative_to(crate) for p in paths),
            "missing or escaped canonical crate inputs")
    return {p.relative_to(crate).as_posix(): digest(p) for p in paths}


def execute(args):
    require(sys.platform == args.expect, "actual native runner does not match --expect")
    host = HOSTS[sys.platform]
    root = args.root.resolve(strict=True)
    crate = (root / "crates" / PACKAGE).resolve(strict=True)
    require(crate == root / "crates" / PACKAGE, "crate is not at the canonical non-symlink path")
    manifest = crate / "Cargo.toml"

    bin_path = args.toolchain_bin.resolve(strict=True)
    exe = ".exe" if sys.platform == "win32" else ""
    rustc, cargo = (bin_path / (name + exe) for name in ("rustc", "cargo"))
    require(rustc.is_file() and cargo.is_file(), "existing real Rust toolchain bin directory required")
    keys = ("PATH", "SYSTEMROOT", "WINDIR", "COMSPEC", "INCLUDE", "LIB", "LIBPATH")
    env = {key: os.environ[key] for key in keys if key in os.environ}

    with tempfile.TemporaryDirectory(prefix="relai-pure-records-") as directory:
        scratch = Path(directory).resolve(strict=True)
        env.update({"RUSTC": str(rustc), "CARGO_HOME": str(scratch / "cargo"),
                    "CARGO_TARGET_DIR": str(scratch / "target"), "CARGO_INCREMENTAL": "0",
                    "CARGO_TERM_COLOR": "never", "LC_ALL": "C",
                    **{key: str(scratch) for key in ("HOME", "USERPROFILE", "TMP", "TEMP", "TMPDIR")}})

        def run(*command):
            result = subprocess.run(command, cwd=scratch, env=env, capture_output=True,
                                    text=True, encoding="utf-8", timeout=90, check=False)
            require(result.returncode == 0, f"{Path(command[0]).name}: {result.stderr.strip()[:2500]}")
            return result.stdout

        stamp = run(str(rustc), "--version", "--verbose").splitlines()
        require(f"release: {RUST}" in stamp and f"host: {host}" in stamp, "Rust toolchain or native host not pinned")
        inputs = source_snapshot(crate)
        common = ("--manifest-path", str(manifest), "--locked", "--offline")
        metadata = json.loads(run(str(cargo), "metadata", *common, "--no-deps", "--format-version", "1"))
        require(len(metadata["packages"]) == 1, "metadata is not the single canonical crate")
        package, = metadata["packages"]
        require(package["name"] == PACKAGE and package["edition"] == "2024"
                and package.get("publish") == [] and Path(package["manifest_path"]).resolve() == manifest,
                "wrong crate metadata")
        require(package["dependencies"] == [] and package["features"] == {},
                "pure crate gained dependencies or features")
        require(len(package["targets"]) == 1 and package["targets"][0]["kind"] == ["lib"]
                and package["targets"][0]["test"] is True,
                "crate gained a build script or a non-library target")
        library = Path(package["targets"][0]["src_path"]).resolve(strict=True)
        require(library == crate / "src" / "lib.rs", "unexpected canonical library path")
        source = library.read_text(encoding="utf-8")
        require("#![no_std]" in source.splitlines() and "#![forbid(unsafe_code)]" in source.splitlines(),
                "crate is missing its no_std or unsafe-code prohibition")

        tests = run(str(cargo), "test", *common, "--lib", "--target", host)
        match = re.search(r"^test result: ok\. (\d+) passed; 0 failed; 0 ignored; 0 measured; 0 filtered out;",
                          tests, re.MULTILINE)
        names = sorted(re.findall(r"^test (\S+) \.\.\. ok$", tests, re.MULTILINE))
        require(match is not None and len(names) == int(match[1]) and len(names) >= 13,
                "the required synthetic record checks did not all run")
        aux = None
        if args.check_wasm:
            lib_path = Path(run(str(rustc), "--print", "target-libdir", "--target", WASM).strip())
            require(any(lib_path.glob("libcore-*.rlib")), "the optional WASM Rust standard library is not installed")
            run(str(cargo), "check", *common, "--lib", "--target", WASM)
            aux = WASM
        require(source_snapshot(crate) == inputs, "canonical manifest, lock, or Rust source changed")

    return {"crate": PACKAGE, "nativeHost": host, "toolchain": RUST, "nativeSyntheticTestsPassed": len(names),
            "testNames": names, "sha256": inputs, "optionalCompileOnlyTarget": aux,
            "noDependenciesOrNonLibraryTargets": True,
            "windowsNativeTestsPassed": sys.platform == "win32",
            "liveProcessOrApplicationTested": False, "installerOrWorkflowRan": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--toolchain-bin", type=Path, required=True,
                        help="bin directory of a preexisting Rust 1.95.0 installation, not a rustup proxy")
    parser.add_argument("--expect", choices=HOSTS, required=True)
    parser.add_argument("--check-wasm", action="store_true", help="also compile for an already installed WASM target")
    try:
        print(json.dumps(execute(parser.parse_args()), sort_keys=True))
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        print(f"process-records platform gate failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

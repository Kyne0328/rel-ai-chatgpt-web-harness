#!/usr/bin/env python3
"""Build and smoke-test only the canonical, read-only Rel.AI Config Doctor."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import tomllib

BIN = "relai-mcp-config-doctor"
PACKAGE = "relai-config-doctor"
TOOLCHAIN = "1.95.0"
MANIFEST = Path("crates") / PACKAGE / "Cargo.toml"
TARGETS = {"linux": "x86_64-unknown-linux-gnu", "win32": "x86_64-pc-windows-msvc"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def snapshot(root):
    rows = {}
    for path in [root, *sorted(root.rglob("*"))]:
        meta = path.lstat()
        mode = meta.st_mode
        require(stat.S_ISREG(mode) or stat.S_ISDIR(mode), "unexpected fixture link or special file")
        rows[path.relative_to(root)] = (
            meta.st_size, meta.st_ino, meta.st_mtime_ns, meta.st_ctime_ns, mode,
            sha(path) if stat.S_ISREG(mode) else None,
        )
    return rows


def capture(command, *, env=None, cwd=None):
    output = subprocess.run(command, env=env, cwd=cwd, capture_output=True, timeout=15)
    require(len(output.stdout) + len(output.stderr) <= 64 * 1024, "unbounded diagnostic output")
    return output


def smoke(executable, root):
    env = {"PATH": "", "LC_ALL": "C"}
    # Windows's native loader can need SystemRoot; no profile, app, or
    # connector environment is inherited.
    if sys.platform == "win32" and "SystemRoot" in os.environ:
        env["SystemRoot"] = os.environ["SystemRoot"]
    for key in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TMPDIR",
                "TMP", "TEMP", "XDG_CONFIG_HOME", "XDG_DATA_HOME",
                "XDG_STATE_HOME", "XDG_CACHE_HOME"):
        folder = root / key.lower()
        folder.mkdir(mode=0o700)
        env[key] = str(folder)
    config, state, project = (root / k for k in ("isolated-config.json", "state", "project"))
    state.mkdir(mode=0o700)
    project.mkdir(mode=0o700)
    env.update({"REL_AI_MCP_CONFIG": str(config), "REL_AI_MCP_STATE_DIR": str(state)})
    cfg = {"version": 7, "stateDir": str(state),
           "workspaces": {"Synthetic Notes": {"path": str(project)}},
           "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""}}
    config.write_text(json.dumps(cfg) + "\n", encoding="utf-8")
    config.chmod(0o600)
    cases = []

    def observe(args):
        before = snapshot(root)
        answer = capture([str(executable), *args], env=env, cwd=root)
        require(snapshot(root) == before, "Doctor modified an isolated fixture")
        require(os.fsencode(root.parent.name) not in answer.stdout + answer.stderr and
                b"Synthetic Notes" not in answer.stdout + answer.stderr, "Doctor disclosed fixture identity")
        return answer

    for label, args in (("usage", ["--help"]), ("doctor-help", ["doctor", "--help"])):
        answer = observe(args)
        require(answer.returncode == 0 and not answer.stderr
                and b"Usage: relai-mcp-config doctor" in answer.stdout, "unexpected Doctor help")
        cases.append({"case": label, "exit": 0})

    def health_case(label, args, expected_exit, codes):
        answer = observe(args)
        require(answer.returncode == expected_exit and not answer.stderr,
                f"{label}: expected exit {expected_exit} without stderr; "
                f"got {answer.returncode}, stderr present={bool(answer.stderr)}")
        report = json.loads(answer.stdout.decode("utf-8"))
        require(report["scope"] == "local_configuration_and_directory_metadata_only", "Doctor scope changed")
        require(report["ok"] is (expected_exit == 0), f"unexpected health result: {label}")
        workspaces = [{"workspaceIndex": 1, "ok": True}] if expected_exit == 0 else []
        require(report["workspaces"] == workspaces, f"configured project metadata mismatch: {label}")
        require([row["code"] for row in report["findings"]] == codes, f"unexpected findings: {label}")
        require(re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{3}Z", report["generatedAt"]) is not None,
                "invalid health report clock")
        cases.append({"case": label, "exit": answer.returncode, "findings": codes})

    health_case("healthy-config", ["doctor"], 0, [])
    # A nonexistent optional argument confined to this synthetic profile stays inert.
    health_case("inert-workspace-argument", ["doctor", str(root / "not-configured")], 0, [])
    answer = observe(["doctor", "--fix"])
    require(answer.returncode == 1 and not answer.stdout
            and b"--fix is not available" in answer.stderr, "Doctor admitted --fix")
    cases.append({"case": "mutation-refused", "exit": 1})
    if sys.platform == "linux":
        for command in (["init"], ["setup"], ["state", "import"], ["workspace", "add"]):
            answer = observe(command)
            require(answer.returncode == 1 and not answer.stdout
                    and b"Usage: relai-mcp-config doctor" in answer.stderr,
                    "Native Doctor admitted a developer configuration command")
        cases.append({"case": "developer-mutations-refused", "exit": 1})
        # A saved legacy profile can be inspected in memory, not upgraded.
        # A valid backup must not be restored for a missing or malformed primary.
        backup = config.with_suffix(config.suffix + ".bak")
        backup.write_text(json.dumps(cfg) + "\n", encoding="utf-8")
        backup.chmod(0o600)
        original_backup = snapshot(root)[backup.relative_to(root)]
        config.write_text(json.dumps({**cfg, "version": 6}) + "\n", encoding="utf-8")
        health_case("legacy-config-with-backup", ["doctor"], 0, ["config_legacy"])
        config.write_text("not valid JSON: synthetic-private-input\n", encoding="utf-8")
        malformed = observe(["doctor"])
        require(malformed.returncode == 1 and not malformed.stdout and
                malformed.stderr == b"The primary Rel.AI configuration could not be checked.\n",
                "Malformed primary was recovered or exposed private diagnostics")
        cases.append({"case": "malformed-primary-with-backup-refused", "exit": 1})
    config.unlink()
    health_case("missing-config", ["doctor"], 2, ["config_missing"])
    if sys.platform == "linux":
        require(snapshot(root)[backup.relative_to(root)] == original_backup,
                "Doctor changed the saved backup during a fixture case")
    return cases


def build(repo, destination, offline):
    manifest = repo / MANIFEST
    observed = tomllib.loads(manifest.read_text(encoding="utf-8"))
    require(manifest.resolve(strict=True) == manifest and observed["package"]["name"] == PACKAGE,
            "not the canonical Config Doctor manifest")
    bins = [row for row in observed.get("bin", ()) if row["name"] == BIN]
    require(len(bins) == 1 and not bins[0].get("required-features"), "unexpected Config Doctor build role")
    source = manifest.parent / bins[0].get("path", "src/main.rs")
    require(source.resolve(strict=True).is_relative_to(manifest.parent), "Doctor source is outside its crate")
    lock = manifest.with_name("Cargo.lock")
    require(lock.resolve(strict=True) == lock and lock.is_file(), "canonical adjacent lockfile is missing")
    manifest_sha, lock_sha = sha(manifest), sha(lock)
    version = capture(["rustc", "--version", "--verbose"])
    require(version.returncode == 0, "Rust toolchain is unavailable")
    report = version.stdout.decode("utf-8").splitlines()
    target = TARGETS[sys.platform]
    require(f"release: {TOOLCHAIN}" in report and f"host: {target}" in report, "Rust version or host is not pinned")
    command = ["cargo", "build", "--locked", "--manifest-path", str(manifest),
               "--target", target, "--target-dir", str(destination), "--bin", BIN]
    if offline:
        command.append("--offline")
    subprocess.run(command, cwd=repo, check=True, timeout=900)
    require(sha(manifest) == manifest_sha and sha(lock) == lock_sha, "build modified canonical inputs")
    suffix = ".exe" if sys.platform == "win32" else ""
    return destination / target / "debug" / (BIN + suffix), {
        "manifestSha256": manifest_sha, "lockSha256": lock_sha, "target": target,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    parser.add_argument("--expect", choices=("linux", "win32"), required=True)
    parser.add_argument("--offline", action="store_true")
    parser.add_argument("--binary", type=Path, help="verify a pinned prior executable instead of building")
    parser.add_argument("--sha256", help="required with --binary")
    args = parser.parse_args()
    try:
        require(sys.platform == args.expect, "runner platform does not match")
        require(bool(args.binary) == bool(args.sha256), "--binary and --sha256 must be used together")
        if args.sha256:
            require(re.fullmatch(r"[a-f0-9]{64}", args.sha256) is not None, "invalid SHA-256")
        with tempfile.TemporaryDirectory(prefix="relai-config-doctor-platform-") as temp:
            root = Path(temp).resolve(strict=True)
            if args.binary:
                executable, inputs = args.binary, {}
            else:
                executable, inputs = build(args.root.resolve(strict=True), root / "target", args.offline)
            executable = executable.resolve(strict=True)
            before = sha(executable)
            if args.sha256:
                require(before == args.sha256, "expected Doctor SHA-256 does not match")
            if sys.platform == "win32":
                # CPython uses a protected OWNER RIGHTS ACL for 0o700 and for
                # TemporaryDirectory. Create the saved profile separately as a
                # fresh sibling so it inherits the test runner's explicit user ACL.
                fixture = root.with_name(f"{root.name}-fixture")
                fixture.mkdir()
            else:
                fixture = root / "fixture"
                fixture.mkdir(mode=0o700)
            try:
                cases = smoke(executable, fixture)
            finally:
                shutil.rmtree(fixture)
            require(sha(executable) == before, "Doctor executable changed")
            print(json.dumps({"platform": sys.platform, **inputs, "binarySha256": before,
                              "buildVerified": not bool(args.binary), "cases": cases,
                              "readOnlyDiagnosticRan": True,
                              "windowsFunctional": sys.platform == "win32", "windowsParity": False, "syntheticFixturesUnchanged": True,
                              "installerOrReleaseRan": False}, sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as error:
        print(f"Config Doctor platform gate failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

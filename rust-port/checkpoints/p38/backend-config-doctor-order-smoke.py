#!/usr/bin/env python3
"""Compare two pinned read-only Rel.AI configuration Doctor executables."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile

MATRIX = (
    ("absent-config-and-state", False, "absent", {}, ("config_missing", "stateDir_not_found"), True),
    ("absent-config-state-file", False, "file", {}, ("config_missing", "stateDir_not_directory"), True),
    ("workspace-error-before-state-warning", True, "absent", {"gamma": False, "alpha": True},
     ("workspace_unavailable", "stateDir_not_found"), True),
    ("workspace-indices-stay-in-configured-order", True, "absent", {"gamma": False, "alpha": False, "beta": True},
     ("workspace_unavailable", "workspace_unavailable", "stateDir_not_found"), True),
    ("only-warning", True, "absent", {"alpha": True}, ("stateDir_not_found",), False),
    ("healthy-no-findings", True, "present", {"alpha": True}, (), False),
    ("only-workspace-error", True, "present", {"alpha": False}, ("workspace_unavailable",), False),
    ("global-error-before-workspace-errors", True, "file", {"alpha": False, "gamma": False},
     ("stateDir_not_directory", "workspace_unavailable", "workspace_unavailable"), False),
)
CLOCK = re.compile(r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    hashed = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            hashed.update(block)
    return hashed.hexdigest()


def binary(path, expected):
    require(re.fullmatch(r"[a-f0-9]{64}", expected) is not None, "expected a lowercase SHA-256")
    path = path.resolve(strict=True)
    require(path.is_file() and os.access(path, os.X_OK), "expected an executable")
    require(digest(path) == expected, "executable digest mismatch")
    return path


def snapshot(root):
    items = {}
    for p in (root, *sorted(root.rglob("*"))):
        s = p.lstat()
        items[str(p.relative_to(root))] = (
            s.st_dev, s.st_ino, s.st_size, s.st_mtime_ns, s.st_ctime_ns, s.st_mode,
            digest(p) if stat.S_ISREG(s.st_mode) else None,
        )
    return items


def fixture(root, stored, kind, projects):
    root.mkdir(mode=0o700)
    env = {"LC_ALL": "C.UTF-8", "PATH": ""}
    for variable in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_STATE_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME"):
        p = root / variable.lower()
        p.mkdir(mode=0o700)
        env[variable] = str(p)
    config_dir = root / "fixtures"
    config_dir.mkdir(mode=0o700)
    config = config_dir / "fixture.json"
    state = root / "state"
    if kind == "present":
        state.mkdir(mode=0o700)
    elif kind == "file":
        state.write_text("not a directory\n", encoding="utf-8")
    workspaces = {}
    for label, present in projects.items():
        path = root / f"project-{label}"
        if present:
            path.mkdir(mode=0o700)
        workspaces[label] = {"path": str(path)}
    if stored:
        config.write_text(
            json.dumps({"version": 7, "workspaces": workspaces, "stateDir": str(state),
                        "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""}})
            + "\n",
            encoding="utf-8",
        )
        config.chmod(0o600)
    env.update({"REL_AI_MCP_CONFIG": str(config), "REL_AI_MCP_STATE_DIR": str(state)})
    return env


def call(executable, root, env):
    answer = subprocess.run([str(executable), "doctor"], cwd=root, env=env, capture_output=True, timeout=15)
    require(not answer.stderr and len(answer.stdout) <= 64 * 1024, "unexpected Doctor diagnostics")
    text = answer.stdout.decode("utf-8")
    report = json.loads(text)
    require(str(root) not in text and '"alias"' not in text, "a fixture path or alias was disclosed")
    now = report.get("generatedAt", "")
    require(CLOCK.fullmatch(now) is not None, "unexpected Doctor time format")
    require(report.get("scope") == "local_configuration_and_directory_metadata_only", "Doctor widened its scope")
    require(answer.returncode == (0 if report.get("ok") is True else 2), "unexpected Doctor exit code")
    return answer.returncode, report


def normalize(report):
    out = {key: value for key, value in report.items() if key != "generatedAt"}
    out["findings"] = sorted(json.dumps(row, sort_keys=True) for row in report["findings"])
    return out


def main():
    options = argparse.ArgumentParser(description=__doc__)
    options.add_argument("--prior", type=Path, required=True)
    options.add_argument("--prior-sha256", required=True)
    options.add_argument("--service", type=Path, required=True, help="candidate read-only Doctor executable")
    options.add_argument("--sha256", required=True, help="candidate executable SHA-256")
    args = options.parse_args()
    try:
        old = binary(args.prior, args.prior_sha256)
        new = binary(args.service, args.sha256)
        rows = []
        with tempfile.TemporaryDirectory(prefix="relai-doctor-order-smoke-") as tmp:
            root = Path(tmp)
            for label, saved, kind, projects, expected, changed in MATRIX:
                case = root / label
                env = fixture(case, saved, kind, projects)
                before = snapshot(case)
                old_exit, old_report = call(old, case, env)
                require(snapshot(case) == before, f"prior Doctor modified the fixture: {label}")
                new_exit, new_report = call(new, case, env)
                require(snapshot(case) == before, f"candidate Doctor modified the fixture: {label}")
                require(old_exit == new_exit and normalize(old_report) == normalize(new_report),
                        f"Doctor facts besides ordering changed: {label}")
                before_order = tuple(f["code"] for f in old_report["findings"])
                after_order = tuple(f["code"] for f in new_report["findings"])
                require(after_order == expected and (before_order != after_order) == changed,
                        f"unexpected Doctor priority: {label}")
                indices = [f["workspaceIndex"] for f in new_report["findings"] if "workspaceIndex" in f]
                require(indices == sorted(indices), f"workspace observation order changed: {label}")
                rows.append({"case": label, "exit": new_exit, "ordering_changed": changed,
                             "findings": after_order, "fixtures_unchanged": True})
        binary(old, args.prior_sha256)
        binary(new, args.sha256)
        print(json.dumps({"status": "pass", "prior_sha256": args.prior_sha256,
                          "service_sha256": args.sha256, "cases": rows}, sort_keys=True))
    except (OSError, TypeError, AttributeError, ValueError, subprocess.SubprocessError) as exc:
        print(f"Rel.AI configuration Doctor smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

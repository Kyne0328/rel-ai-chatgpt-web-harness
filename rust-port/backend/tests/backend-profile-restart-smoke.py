#!/usr/bin/env python3
"""Read an ordinary scoped MCP workspace profile across two clean stdio starts."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

ALIAS = "profile-restart-smoke"
MANIFEST = "pyproject.toml"
URI = f"relai://workspace/{ALIAS}/profile"
SELECTED_MARKER = "synthetic-selected-manifest-body"
UNSELECTED_MARKER = "synthetic-unselected JS package name"
EXPECTED = {
    "workspace": ALIAS,
    "manifests": [MANIFEST],
    "hints": ["Python project"],
    "coverage": "explicitFixedManifestGrant",
    "completeWorkspaceProfile": False,
    "hintScope": "observedGrantedManifestNames",
    "notInspected": ["workspaceTree", "ungrantedFiles", "manifestContents", "commands", "instructions"],
    "cache": {"ttlMs": 0, "cacheScope": "private"},
}


def config_identity(path):
    meta = path.lstat()
    return (meta.st_dev, meta.st_ino, meta.st_mode, meta.st_size, meta.st_mtime_ns, meta.st_ctime_ns)


def run(service, expected_sha, helper):
    check, digest, exchange, snapshot = (helper[key] for key in ("check", "digest", "exchange", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")

    with tempfile.TemporaryDirectory(prefix="relai-backend-profile-restart-") as directory:
        root = Path(directory).resolve()
        dirs = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, name in dirs.items():
            folder = root / name
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        project = root / "project"
        project.mkdir(mode=0o700)
        selected, neighbor = project / MANIFEST, project / "package.json"
        selected.write_text(f'[project]\nname = "{SELECTED_MARKER}"\nversion = "0.1.0"\n', encoding="utf-8")
        neighbor.write_text(json.dumps({"name": UNSELECTED_MARKER}) + "\n", encoding="utf-8")
        for p in (selected, neighbor):
            p.chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/scoped-profile"}},
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([MANIFEST]))
        files_before, config_before = snapshot(root), config_identity(config)

        def observe():
            # exchange() starts, closes stdin and fully reaps one ordinary
            # service. The next call starts fresh using the exact same fixture.
            response = exchange(service, config, root, env, [
                ("server/discover", {}),
                ("resources/list", {}),
                ("resources/read", {"uri": URI}),
            ])
            check(helper["PROTOCOL"] in response["server/discover"].get("supportedVersions", []),
                  "ordinary protocol changed")
            entries = response["resources/list"].get("resources", [])
            profiles = [entry for entry in entries if entry.get("uri") == URI]
            check(len(profiles) == 1 and profiles[0].get("name") == f"Workspace {ALIAS} Profile"
                  and profiles[0].get("mimeType") == "application/json",
                  "ordinary scoped profile is missing from the resource catalog")
            view = response["resources/read"].get("contents", [])
            check(len(view) == 1 and view[0].get("uri") == URI and view[0].get("mimeType") == "application/json"
                  and isinstance(view[0].get("text"), str),
                  "ordinary scoped profile resource reply changed")
            text = view[0]["text"]
            check(json.loads(text) == EXPECTED, "scoped profile metadata projection changed")
            check(all(marker not in text for marker in
                      (str(root), "package.json", SELECTED_MARKER, UNSELECTED_MARKER)),
                  "profile exposed raw manifest content, the unselected manifest or the fixture path")
            check(snapshot(root) == files_before and config_identity(config) == config_before,
                  "the disposable profile or config changed")
            return response, text

        first, first_text = observe()
        second, second_text = observe()
        check(first == second and first_text == second_text,
              "a fresh local stdio process changed the scoped profile projection")

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "service_starts": 2, "clean_eof_exits": 2, "positive_replies_per_start": 3,
        "same_disposable_profile": True, "profile_projection_identical": True,
        "profile_projection_sha256": hashlib.sha256(first_text.encode()).hexdigest(),
        "metadata_only": True, "fixture_unchanged": True, "config_identity_unchanged": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    args = parser.parse_args()
    try:
        if not sys.platform.startswith("linux"):
            raise ValueError("this smoke targets Linux")
        service = args.service.resolve(strict=True)
        if not service.is_file() or not os.access(service, os.X_OK):
            raise ValueError("service must be an executable file")
        if args.sha256 is not None and re.fullmatch(r"[a-f0-9]{64}", args.sha256) is None:
            raise ValueError("expected SHA-256 must be lowercase hex")
        helper = runpy.run_path(str(Path(__file__).resolve().with_name("backend-smoke.py")))
        print(json.dumps(run(service, args.sha256, helper), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend profile restart smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

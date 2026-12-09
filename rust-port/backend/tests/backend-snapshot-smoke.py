#!/usr/bin/env python3
"""Asset-free Linux smoke for the ordinary explicitly granted snapshot inventory."""
import argparse
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys
import tempfile

ALIAS = "snapshot-smoke"
CARGO = '[package]\nname = "snapshot-fixture"\nversion = "0.1.0"\n'
GO = "module example.invalid/snapshot\r\n\r\ngo 1.22\r\n"
GRANTS = ["go.mod", "notes/plan.txt", "Cargo.toml"]
NEIGHBORS = {
    "package.json": '{"name":"synthetic-ungranted-package"}\n',
    "notes/adjacent.txt": "SYNTHETIC_UNGRANTED_NEIGHBOR_BODY\n",
}
TEXT = "SYNTHETIC_GRANTED_TEXT_BODY_NOT_IN_THE_LABEL_LIST\n"


def verify_scope(service, config, root, env, helper):
    check, frame = helper["check"], helper["frame"]
    profile = json.loads(config.read_text())
    secondary = root / "secondary"
    secondary.mkdir(mode=0o700)
    (secondary / "only.txt").write_text("Synthetic unlisted secondary data.\n")
    project = profile["workspaces"][ALIAS]["path"]
    profile["workspaces"][ALIAS]["sourcePaths"] = [project, str(secondary)]
    config.write_text(json.dumps(profile) + "\n")
    plain = {k: v for k, v in env.items() if not k.startswith("REL_AI_MCP_READ_")}
    base = {**plain, "REL_AI_MCP_READ_WORKSPACE": ALIAS}
    secondary_only = {**base, "REL_AI_MCP_READ_PATHS": json.dumps(["source:2/only.txt"])}
    directory_only = {**base, "REL_AI_MCP_READ_DIRECTORIES": json.dumps(["notes"])}
    read_catalog = ["relai_read"]
    local_catalog = ["relai_snapshot", "relai_read", "relai_search"]
    request = {"workspace": ALIAS, "includeFiles": True}
    refused = "Snapshot denied or workspace unavailable."
    cases = [
        (plain, request, [], "No file read grant is configured."),
        (secondary_only, request, read_catalog, "Unknown tool."),
        (directory_only, request, read_catalog, "Unknown tool."),
        (env, {**request, "workspace": "synthetic-other-workspace"}, local_catalog, refused),
        (env, {**request, "workspace": project}, local_catalog, refused),
        (env, {**request, "paths": ["package.json"]}, local_catalog, refused),
        (env, {**request, "skill": "ungranted"}, local_catalog, refused),
    ]
    before = helper["snapshot"](root)
    for scoped, payload, expected_catalog, reason in cases:
        calls = frame(1, "tools/list", {}) + frame(2, "tools/call", {
            "name": "relai_snapshot", "arguments": payload,
        })
        child = subprocess.run([service, "--stdio", "--config", config], input=calls,
                               cwd=root, env=scoped, capture_output=True,
                               timeout=helper["TIMEOUT_S"], check=False)
        check(child.returncode == 0 and not child.stderr
              and len(child.stdout) <= helper["OUTPUT_LIMIT"], "Snapshot boundary session failed")
        frames = [json.loads(row) for row in child.stdout.splitlines()]
        check(len(frames) == 2 and frames[0].get("id") == 1
              and [row["name"] for row in frames[0]["result"]["tools"]] == expected_catalog,
              "Snapshot catalog changed outside its primary exact grants")
        check(frames[1] == {"jsonrpc": "2.0", "id": 2, "error": {"code": -32602, "message": reason}},
              "Snapshot boundary did not produce the exact typed refusal")
    check(helper["snapshot"](root) == before, "Snapshot refusal modified its fixture")
    return len(cases)


def run(service, expected_sha, helper, verify_canonical=False):
    check, digest, exchange, snapshot = (helper[key] for key in ("check", "digest", "exchange", "snapshot"))
    service_sha = digest(service)
    check(expected_sha is None or expected_sha == service_sha, "service SHA-256 mismatch")

    with tempfile.TemporaryDirectory(prefix="relai-backend-snapshot-") as directory:
        root = Path(directory).resolve()
        folders = {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config-dir",
                   "XDG_DATA_HOME": "data-dir", "XDG_CACHE_HOME": "cache-dir",
                   "XDG_STATE_HOME": "state-dir", "XDG_RUNTIME_DIR": "runtime"}
        env = {"PATH": "", "LC_ALL": "C"}
        for key, name in folders.items():
            folder = root / name
            folder.mkdir(mode=0o700)
            env[key] = str(folder)
        project, other = root / "project", root / "other"
        for folder in (project, project / "notes", other):
            folder.mkdir(mode=0o700)
        for label, text in {"Cargo.toml": CARGO, "go.mod": GO, "notes/plan.txt": TEXT, **NEIGHBORS}.items():
            p = project / label
            p.write_bytes(text.encode("utf-8"))
            p.chmod(0o600)
        (other / "out-of-scope.txt").write_bytes(b"SYNTHETIC_UNSELECTED_WORKSPACE_BODY\n")
        (other / "out-of-scope.txt").chmod(0o600)
        config = root / "config.json"
        config.write_text(json.dumps({
            "version": 7, "stateDir": str(root / "private-service-state"),
            "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
            "workspaces": {
                ALIAS: {"path": str(project), "repoSlug": "fixtures/ordinary-snapshot",
                        "context": {"snapshotMaxFiles": 1}},
                "synthetic-other-workspace": {"path": str(other), "context": {"snapshotMaxFiles": 9}},
            },
        }) + "\n", encoding="utf-8")
        config.chmod(0o600)
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps(GRANTS))
        before = snapshot(root)

        observations = {}
        cases = [("full", 8), ("bounded", 1)]
        if verify_canonical:
            cases.append(("configured", 1))
        for mode, limit in cases:
            messages = exchange(service, config, root, env, [
                ("server/discover", {}),
                ("tools/list", {}),
                ("tools/call", {"name": "relai_snapshot", "arguments": {
                    "workspace": ALIAS, "includeFiles": True,
                    **({} if mode == "configured" else {"maxEntries": limit}),
                }}),
            ])
            check(helper["PROTOCOL"] in messages["server/discover"].get("supportedVersions", []),
                  "ordinary protocol changed")
            catalog = messages["tools/list"].get("tools", [])
            items = [tool for tool in catalog if tool.get("name") == "relai_snapshot"]
            check(len(items) == 1 and items[0].get("annotations", {}).get("readOnlyHint") is True,
                  "ordinary read-only snapshot is missing from the catalog")

            result = messages["tools/call"]
            body = result.get("structuredContent", {})
            check(result.get("isError") is False and body.get("ok") is True
                  and body.get("workspace") == ALIAS and body.get("coverage") == "explicitFileGrant",
                  "ordinary snapshot did not return explicit-file scope")
            check(body.get("manifests") == ["Cargo.toml", "go.mod"]
                  and body.get("hints") == ["Rust project", "Go project"],
                  "granted manifests or project hints changed")
            check(body.get("grantedFiles") == 3 and body.get("effectiveMaxEntries") == limit
                  and body.get("skipped") == [] and body.get("unavailableFiles") == 0
                  and body.get("omittedGrantedPaths") == 0,
                  "snapshot file-grant counts changed")
            expected_files = ["Cargo.toml", "go.mod", "notes/plan.txt"] if mode == "full" else ["Cargo.toml"]
            expected_excerpts = {"Cargo.toml": CARGO, "go.mod": GO} if mode == "full" else {"Cargo.toml": CARGO}
            extra_checked = 0 if mode == "full" else 1
            check(body.get("files") == expected_files and body.get("truncated") is (mode != "full")
                  and body.get("checkedFiles") == body.get("fileCount") == len(expected_files)
                  and body.get("additionalManifestsChecked") == extra_checked,
                  "snapshot visible inventory or bounded observations changed")
            check(body.get("manifestContents") == expected_excerpts
                  and body.get("manifestContentCoverage") == "explicitViewedOrdinaryTopLevelManifests"
                  and body.get("manifestContentsComplete") is False
                  and {"workspaceTree", "workspaceSources", "git", "otherManifestContents"}
                      .issubset(body.get("notInspected", [])),
                  "snapshot disclosed whole-workspace evidence or changed manifest bytes")
            output = json.dumps(result)
            excluded = [*NEIGHBORS, *(v.strip() for v in NEIGHBORS.values()),
                        "synthetic-ungranted-package", "synthetic-other-workspace",
                        "out-of-scope.txt", "SYNTHETIC_UNSELECTED_WORKSPACE_BODY", TEXT.strip(), str(root)]
            check(not any(value in output for value in excluded),
                  "snapshot exposed a synthetic neighbor, unobserved scope or non-manifest body")
            observations[mode] = {
                "visible_files": len(expected_files), "truncated": body["truncated"],
                "manifest_names": len(body["manifests"]), "viewed_manifest_bodies": len(expected_excerpts),
                "extra_manifest_name_checks": extra_checked,
                "replies_before_stdin_close": 3, "clean_eof": True,
            }
        check(snapshot(root) == before, "the disposable workspace or config changed")
        scope_refusals = verify_scope(service, config, root, env, helper) if verify_canonical else 0

    check(digest(service) == service_sha, "service changed during the smoke")
    return {
        "status": "pass", "service_sha256": service_sha, "protocol": helper["PROTOCOL"],
        "granted_regular_files": len(GRANTS), "coverage": "explicitFileGrant",
        "only_granted_labels_and_permitted_manifest_bytes_reported": True,
        "fixture_unchanged": True, "observations": observations,
        **({"canonical_scope_refusals": scope_refusals} if verify_canonical else {}),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("service", type=Path, help="path to the compiled Linux relai-service")
    parser.add_argument("--sha256", help="optional expected SHA-256 of the service")
    parser.add_argument("--canonical-boundary", action="store_true",
                        help="also prove absence of Snapshot outside primary exact grants on canonical stdio")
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
        print(json.dumps(run(service, args.sha256, helper, args.canonical_boundary), sort_keys=True))
    except (ValueError, OSError, subprocess.SubprocessError, TypeError, AttributeError, KeyError) as exc:
        print(f"Linux backend snapshot smoke failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

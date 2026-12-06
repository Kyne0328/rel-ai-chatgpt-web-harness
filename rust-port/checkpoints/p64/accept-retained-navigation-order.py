#!/usr/bin/env python3
"""Positive navigation response ordering, exact tag vs local immutable Rust owner."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import subprocess
import sys
import tempfile

TAG = "d3fe775b8f61d858c6e205fba970bc4a21f43376"
PROTOCOL = "2026-07-28"
NODE_SHA = "8a22a371fd85aecf5411636574309f6380fbc42694aaf0651a089a8ef9c44e52"
HELPER_SHA = "7cda1d674805d687f61ad02ebb6b56e73d43504a853a879e5657aa57e130389f"
ALIAS = "ordered-fixture"
SIMPLE = [
    "b-notes.md", "Alpha/Second.md", "a_1.md", "a-1.md", "a.1.md",
    "A.md", "a.md", "a10.md", "a2.md", "B-notes.md", "Cargo.toml",
    "Alpha/first.md", "alpha/First.md", "docs/part-2.md", "docs/Part-2.md",
    "docs/part_1.md", "docs/part.1.md", "z.md",
]
FALLBACK = [*SIMPLE, "notes with spaces.md"]
TAG_ORDER = [
    "a_1.md", "a-1.md", "a.1.md", "a.md", "A.md", "a10.md", "a2.md",
    "alpha/First.md", "Alpha/first.md", "Alpha/Second.md", "b-notes.md",
    "B-notes.md", "Cargo.toml", "docs/part_1.md", "docs/part-2.md",
    "docs/Part-2.md", "docs/part.1.md", "z.md",
]


def check(yes, why):
    if not yes:
        raise ValueError(why)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def workspace(root, names):
    root.mkdir(mode=0o700)
    for label in names:
        p = root / label
        p.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
        if label == "Cargo.toml":
            p.write_text('[package]\nname = "ordered-fixture"\nversion = "0.1.0"\n', encoding="utf-8")
        else:
            p.write_text("Synthetic ordinary label.\n", encoding="utf-8")
        p.chmod(0o600)


def read_graph(argv, profile, project, frame, grants=None):
    profile.mkdir(mode=0o700)
    config = profile / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(profile / "state"),
        "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/navigation-order"}},
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
    }) + "\n")
    config.chmod(0o600)
    env = {"HOME": str(profile), "TMPDIR": str(profile), "XDG_CONFIG_HOME": str(profile / "xdg"),
           "PATH": "", "LC_ALL": "C.UTF-8", "NODE_NO_WARNINGS": "1",
           "REL_AI_MCP_CONFIG": str(config), "REL_AI_MCP_DISABLE_UPDATE_CHECK": "1",
           "REL_AI_MCP_ISOLATED": "1", "REL_AI_REDUCED_BACKGROUND_WORK": "1"}
    if grants is not None:
        env.update(REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps(grants))
        argv = [*argv, "--stdio", "--config", config]
    calls = [("server/discover", {}), ("resources/list", {})] + [
        ("resources/read", {"uri": f"relai://workspace/{ALIAS}/{name}"})
        for name in ["tree", "inspect", "profile"]
    ]
    commands = b"".join(frame(i, method, params) for i, (method, params) in enumerate(calls, 1))
    p = subprocess.run(argv, cwd=profile, env=env, input=commands, capture_output=True, timeout=20)
    check(p.returncode == 0 and len(p.stdout) < 512 * 1024, "navigation process did not return normally")
    wire = [json.loads(line) for line in p.stdout.splitlines()]
    check(len(wire) == len(calls) and all(w.get("id") == i and isinstance(w.get("result"), dict)
          for i, w in enumerate(wire, 1)), "navigation replies were not all ordinary positives")
    values = [w["result"] for w in wire]
    tree, inspect, profile_result = [json.loads(r["contents"][0]["text"]) for r in values[2:]]
    descriptors = [d for d in values[1]["resources"] if d["uri"].startswith(f"relai://workspace/{ALIAS}/")]
    check(tree["files"] == inspect["tree"]["files"], "tree and inspect disagree")
    check(tree["fileCount"] == len(tree["files"]), "tree inventory count disagrees")
    return {"tree": tree, "inspect": inspect, "profile": profile_result, "descriptors": descriptors}


def normalized_path(value, option, kind="file"):
    try:
        path = value.expanduser().resolve(strict=True)
        known = path.is_dir() if kind == "directory" else path.is_file()
        executable = kind != "executable" or os.access(path, os.X_OK)
    except OSError:
        raise ValueError(f"{option} does not identify an accessible {kind}") from None
    check(known and executable, f"{option} must identify an accessible {kind}")
    return path


def checked_digest(path, expected, option):
    check(isinstance(expected, str) and re.fullmatch(r"[a-f0-9]{64}", expected),
          f"{option} requires a lowercase SHA-256 digest")
    check(sha(path) == expected, f"{option} SHA-256 pin changed")


def order_digest(labels):
    return hashlib.sha256(json.dumps(labels, ensure_ascii=True, separators=(",", ":")).encode()).hexdigest()


def run(a):
    check((a.candidate is None) == (a.sha256 is None), "candidate and --sha256 must be provided together")
    for name in ("tag", "stock"):
        setattr(a, name, normalized_path(getattr(a, name), "--" + name, "directory"))
    for name in ("node", "prior"):
        setattr(a, name, normalized_path(getattr(a, name), "--" + name, "executable"))
    a.helper = normalized_path(a.helper, "--helper")
    checked_digest(a.helper, HELPER_SHA, "--helper")
    checked_digest(a.node, NODE_SHA, "--node")
    checked_digest(a.prior, a.prior_sha256, "--prior")
    check((a.stock / "node_modules").is_dir(), "--stock must be the prepared stock source (dependencies already present)")
    helper = runpy.run_path(str(a.helper))
    check(helper["PROTOCOL"] == PROTOCOL, "fixture helper protocol changed")
    binary = None
    if a.candidate is not None:
        binary = normalized_path(a.candidate, "candidate", "executable")
        checked_digest(binary, a.sha256, "candidate")

    git = shutil.which("git", path=os.defpath)
    check(git is not None, "local Git is needed for exact tag verification")
    git_env = {"PATH": os.defpath, "LC_ALL": "C", "GIT_OPTIONAL_LOCKS": "0",
               "GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull,
               "GIT_TERMINAL_PROMPT": "0", "GIT_NO_LAZY_FETCH": "1", "GIT_ALLOW_PROTOCOL": ""}

    def git_read(*args):
        p = subprocess.run([git, "-C", a.tag, *args], env=git_env, stdin=subprocess.DEVNULL,
                           capture_output=True, timeout=8)
        check(p.returncode == 0, "local tag object verification failed")
        return p.stdout

    check(git_read("rev-parse", "HEAD").decode().strip() == TAG, "tag provenance changed")
    for label in ["bin/rel-ai-mcp.js", "src/safety.js", "src/resources.js", "src/tools/status.js",
                  "src/mcpServer.ts", "src/server.js", "src/config.js", "package-lock.json"]:
        check(git_read("show", f"{TAG}:{label}") == (a.stock / label).read_bytes(),
              f"stock relevant source changed: {label}")

    with tempfile.TemporaryDirectory(prefix="relai-resource-order-") as d:
        root = Path(d)
        results = {}
        for mode, labels in (("simple", SIMPLE), ("fallback", FALLBACK)):
            project = root / (mode + "-project")
            workspace(project, labels)
            before = helper["snapshot"](project)
            tagged = read_graph([a.node, a.stock / "bin/rel-ai-mcp.js"], root / (mode + "-tag"),
                                project, helper["frame"])
            prior = read_graph([a.prior], root / (mode + "-prior"), project, helper["frame"], labels)
            stock_files, prior_files = tagged["tree"]["files"], prior["tree"]["files"]
            check(set(stock_files) == set(prior_files) == set(labels), "comparison changed inventory membership")
            stock_control = TAG_ORDER if mode == "simple" else [*TAG_ORDER[:-1], "notes with spaces.md", TAG_ORDER[-1]]
            check(stock_files == stock_control, "tagged locale/case fixture order changed")
            check(prior_files == sorted(labels) and prior_files != stock_files, "prior is not the known byte-order control")
            stock_keys = [sorted(x) for x in tagged["descriptors"]]
            prior_keys = [sorted(x) for x in prior["descriptors"]]
            check(prior["tree"]["coverage"] == "explicitFileGrantMetadata" and len(stock_keys) == 3
                  and stock_keys == prior_keys == [["description", "mimeType", "name", "uri"]] * 3,
                  "prior grant coverage or live descriptor contract changed")
            result = {
                "visible_labels": len(labels), "tag_order_sha256": order_digest(stock_files),
                "prior_order_sha256": order_digest(prior_files), "same_membership": True,
                "tag_case_and_nested_order_verified": True, "prior_byte_order_reproduced": True,
                "matching_descriptor_shapes": len(stock_keys),
            }
            if binary is not None:
                candidate = read_graph([binary], root / (mode + "-candidate"), project, helper["frame"], labels)
                # Interior ASCII spaces now use the same safe display sorter.
                want = stock_files
                check(candidate["tree"]["files"] == want, "candidate ordering differed")
                # The exact Tree and Inspect lists were compared by read_graph.
                # Allow only this list order to differ, including for fallback.
                candidate["tree"]["files"] = prior_files
                candidate["inspect"]["tree"]["files"] = prior["inspect"]["tree"]["files"]
                check(candidate == prior, "candidate changed output outside the list order")
                result.update(candidate_order_verified=True,
                              candidate_expected_order="tag",
                              candidate_non_order_fields_unchanged=True)
            check(helper["snapshot"](project) == before, "generated project changed")
            results[mode] = result
    checked_digest(a.prior, a.prior_sha256, "--prior")
    if binary is not None:
        checked_digest(binary, a.sha256, "candidate")
    return {"tag": TAG, "prior_service_sha256": a.prior_sha256, "candidate_sha256": a.sha256,
            "fixtures": results, "synthetic_project_unchanged": True}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--tag", required=True, type=Path, help="local Git checkout of exact released 1.3.0")
    p.add_argument("--stock", required=True, type=Path, help="prepared copy of tagged stock source and dependencies")
    p.add_argument("--node", required=True, type=Path, help="exact pinned local Node 26.8.2 binary")
    p.add_argument("--prior", required=True, type=Path, help="compiled local Rust byte-order control")
    p.add_argument("--prior-sha256", required=True, help="expected SHA-256 of the prior binary")
    p.add_argument("--helper", required=True, type=Path, help="pinned published backend-smoke.py")
    p.add_argument("candidate", type=Path, nargs="?", help="optional compiled local Rust candidate to verify")
    p.add_argument("--sha256", "--candidate-sha256", dest="sha256", help="expected SHA-256 of candidate")
    a = p.parse_args()
    try:
        print(json.dumps(run(a), sort_keys=True))
    except ValueError as err:
        print(f"Navigation comparison failed: {err}", file=sys.stderr)
        return 1
    except (OSError, subprocess.SubprocessError, TypeError, KeyError, AttributeError):
        print("Navigation comparison failed: an input or local fixture could not be validated.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

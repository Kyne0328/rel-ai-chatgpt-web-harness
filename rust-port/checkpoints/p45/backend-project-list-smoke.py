#!/usr/bin/env python3
"""Verify ordinary configured Projects list metadata on a pinned local service.

Uses only the standard library and a disposable profile with known local empty
folders. No user profile, directory traversal, Settings, or project commands.
"""
import argparse
import hashlib
from http.client import HTTPConnection
from http.cookies import SimpleCookie
import json
import os
from pathlib import Path
import re
import select
import stat
import subprocess
import tempfile
import time
from urllib.parse import quote

FIELDS = ("alias", "path", "sourcePaths", "repoSlug", "context")
DEFAULT_EXCLUDED = (
    ".git", "node_modules", "build", "dist", "coverage", ".next", ".nuxt",
    ".svelte-kit", ".dart_tool", ".gradle", "target", "obj", "vendor",
    ".venv", "venv", ".claude/skills", ".superpowers", ".rel-ai-mcp-state",
)
PROJECTS = ("main", "secondary", "café notes", "other", "last")


def card_fixture(path, roster):
    if not roster:
        return {}, []
    p, s, u, o, z = (str(path / leaf) for leaf in PROJECTS)
    source = {
        "alpha": {"path": p, "sourcePaths": [p + "/", s, u + "/", u],
                  "repoSlug": "fixture/alpha",
                  "context": {"snapshotMaxFiles": 12.8, "includeRoots": [" docs ", "lib"], "excludePaths": ["drafts"]}},
        "beta": {"sourcePaths": f" {o},\n{s}\n{o} ", "repoSlug": "fixture/beta",
                 "context": {"includeRoots": "src,\n tests", "excludePaths": [], "snapshotMaxFiles": 18}},
        "delta": {"path": s},
        "gamma": {"path": f" {z} ", "sourcePaths": [z + "/./", o, o + "/"],
                  "context": {"snapshotMaxFiles": 100005}},
    }

    def card(alias, primary, sources, slug="", cap=3000, include=(), exclude=DEFAULT_EXCLUDED):
        return {"alias": alias, "path": primary, "sourcePaths": list(sources), "repoSlug": slug,
                "context": {"snapshotMaxFiles": cap, "includeRoots": list(include), "excludePaths": list(exclude)}}

    return source, [
        card("alpha", p, (p, s, u + "/"), "fixture/alpha", 12, ("docs", "lib"), ("drafts",)),
        card("beta", o, (o, s), "fixture/beta", 18, ("src", "tests"), ()),
        card("delta", s, (s,)),
        card("gamma", z, (z, o), cap=100000),
    ]


MAX_WIRE = 1024 * 1024
TIMEOUT = 10


def require(condition, message):
    if not condition:
        raise ValueError(message)


def sha(path):
    digest = hashlib.sha256()
    with path.open("rb") as data:
        for block in iter(lambda: data.read(MAX_WIRE), b""):
            digest.update(block)
    return digest.hexdigest()


def snapshot(root):
    result = {}
    for p in (root, *sorted(root.rglob("*"))):
        st = p.lstat()
        result[p.relative_to(root)] = (
            st.st_dev, st.st_ino, st.st_mode, st.st_mtime_ns, st.st_ctime_ns,
            sha(p) if stat.S_ISREG(st.st_mode) else None,
        )
    return result


def request(port, route, cookie=None):
    headers = {"Connection": "close", "Accept-Encoding": "identity"}
    if cookie is not None:
        headers["Cookie"] = cookie
    conn = HTTPConnection("127.0.0.1", port, timeout=TIMEOUT)
    try:
        conn.request("GET", route, headers=headers)
        response = conn.getresponse()
        body = response.read(MAX_WIRE + 1)
        require(len(body) <= MAX_WIRE, "response exceeded the fixed smoke bound")
        return response.status, response.getheader("set-cookie"), body
    finally:
        conn.close()


def readiness(pipe):
    frame = bytearray()
    deadline = time.monotonic() + TIMEOUT
    while b"\n" not in frame:
        remaining = deadline - time.monotonic()
        require(remaining > 0 and select.select([pipe], [], [], remaining)[0], "local service readiness timeout")
        block = os.read(pipe.fileno(), 513 - len(frame))
        require(block and len(frame) + len(block) <= 512, "invalid readiness frame")
        frame.extend(block)
    require(frame.count(b"\n") == 1, "unexpected readiness frames")
    obj = json.loads(frame)
    port, bootstrap = obj.get("port"), obj.get("bootstrap")
    require(type(port) is int and 1 <= port <= 65535 and isinstance(bootstrap, str), "invalid readiness fields")
    return port, bootstrap


def fixture(root, roster):
    root.mkdir(mode=0o700)
    env = {"PATH": "", "LC_ALL": "C.UTF-8"}
    for key in ("HOME", "TMPDIR", "XDG_CONFIG_HOME", "XDG_DATA_HOME", "XDG_CACHE_HOME", "XDG_STATE_HOME", "XDG_RUNTIME_DIR"):
        directory = root / key.lower()
        directory.mkdir(mode=0o700)
        env[key] = str(directory)
    state = root / "state"
    state.mkdir(mode=0o700)
    workspaces, expected = card_fixture(root, roster)
    if roster:
        for label in PROJECTS:
            (root / label).mkdir(mode=0o700)
    config = root / "fixture-config.json"
    config.write_text(json.dumps({"version": 7, "stateDir": str(state), "workspaces": workspaces,
             "telemetry": {"diagnosticsEnabled": False, "usageReportingEnabled": False, "endpoint": ""}})
             + "\n", encoding="utf-8")
    config.chmod(0o600)
    env["REL_AI_MCP_CONFIG"] = str(config)
    return env, expected


def cards(data):
    return [{key: row[key] for key in FIELDS} for row in data["workspaces"]]


def observe(service, assets, root, roster):
    env, expected = fixture(root, roster)
    before = snapshot(root)
    with subprocess.Popen(
        [str(service), "--public", str(assets), "--port", "0", "--managed"],
        cwd=root, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
    ) as p:
        try:
            port, bootstrap = readiness(p.stdout)
            status, header, _ = request(port, "/dashboard?bootstrap=" + quote(bootstrap, safe=""))
            require(status == 200 and header, "ordinary fixture Dashboard startup failed")
            jar = SimpleCookie()
            jar.load(header)
            require(len(jar) == 1, "unexpected disposable Dashboard session")
            (name,) = jar.keys()
            cookie = f"{name}={jar[name].value}"
            for _ in range(2):
                status, _, raw = request(port, "/api/dashboard/v10?limit=100&requireHttpToken=0", cookie)
                require(status == 200, "ordinary Dashboard snapshot failed")
                payload = json.loads(raw)
                require(payload["ok"] is True and cards(payload["config"]) == expected,
                        "ordinary Projects list metadata differs from the pinned stock fixture")
                require(cards(payload["readiness"]["config"]) == expected, "internal project list copies disagree")
                require(
                    payload["counts"]["workspaces"] == len(expected)
                    and payload["health"]["counts"]["workspaces"] == len(expected),
                    "configured project list counts disagree",
                )
            p.stdin.close()
            require(p.wait(timeout=TIMEOUT) == 0, "managed service did not quit cleanly")
            require(p.stdout.read(1) == p.stderr.read(1) == b"", "unexpected managed service output")
        finally:
            if p.poll() is None:
                p.kill()
                p.wait(timeout=TIMEOUT)
    require(snapshot(root) == before, "read-only Projects snapshot changed its fixture")
    return {"configured_cards":len(expected), "dashboard_reads":2, "ordered_source_labels_match":True,
            "counts_match":True, "fixture_unchanged":True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--service", type=Path, required=True)
    parser.add_argument("--sha256", required=True)
    parser.add_argument("--assets", type=Path, required=True)
    args = parser.parse_args()
    try:
        service, assets = (p.resolve(strict=True) for p in (args.service, args.assets))
        require(re.fullmatch("[0-9a-f]{64}", args.sha256) is not None, "expected lowercase SHA-256")
        require(service.is_file() and os.access(service, os.X_OK) and sha(service) == args.sha256, "service digest mismatch")
        require(assets.is_dir(), "expected current public asset fixture")
        with tempfile.TemporaryDirectory(prefix="relai-project-list-smoke-") as tmp:
            root = Path(tmp)
            rows = [observe(service,assets,root/name,roster) for name,roster in
                    (("empty-profile",False),("configured-profile",True))]
        require(sha(service) == args.sha256, "service changed")
        print(json.dumps({"status":"pass","service_sha256":args.sha256,
                          "compared_card_fields":FIELDS,"cases":rows},sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as exc:
        raise SystemExit(f"Projects list metadata smoke failed: {exc}")


if __name__=="__main__":
    main()

#!/usr/bin/env python3
"""Document the ordinary Linux MCP Git display boundary on a disposable repo."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import selectors
import shutil
import stat
import subprocess
import sys
import tempfile
import time

ALIAS = "git-display-fixture"
LABEL = "note.txt"
BASE = b"ordinary git note\nseed version\n"
INDEX = b"ordinary git note\nindex version\n"
TREE = b"ordinary git note\nworktree version\n"
GIT = shutil.which("git")
LIMIT = 128 * 1024
TIMEOUT = 15
META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientInfo": {"name": "relai-git-display-gap", "version": "1.0.0"},
    "io.modelcontextprotocol/clientCapabilities": {},
}

def require(ok, note):
    if not ok:
        raise ValueError(note)


def digest(path):
    with path.open("rb") as fd:
        return hashlib.file_digest(fd, "sha256").hexdigest()


def snapshot(root):
    result = {}
    for target in root.rglob("*"):
        s = target.lstat()
        require(stat.S_ISREG(s.st_mode) or stat.S_ISDIR(s.st_mode), "unexpected fixture entry")
        result[target.relative_to(root).as_posix()] = (
            s.st_mode, s.st_ino, s.st_size, s.st_mtime_ns, digest(target) if target.is_file() else None,
        )
    return result


def setup(root):
    require(GIT is not None, "local Git executable required to seed a disposable fixture")
    env = {"PATH": "/usr/bin:/bin", "LC_ALL": "C", "GIT_CONFIG_NOSYSTEM": "1",
           "GIT_CONFIG_GLOBAL": "/dev/null", "GIT_OPTIONAL_LOCKS": "0", "GIT_TERMINAL_PROMPT": "0",
           "GIT_ALLOW_PROTOCOL": "", "GIT_AUTHOR_DATE": "2026-01-02T03:04:05Z",
           "GIT_COMMITTER_DATE": "2026-01-02T03:04:05Z"}
    for key, local in {"HOME": "home", "TMPDIR": "tmp", "XDG_CONFIG_HOME": "config",
                       "XDG_DATA_HOME": "data", "XDG_CACHE_HOME": "cache",
                       "XDG_STATE_HOME": "state", "XDG_RUNTIME_DIR": "runtime"}.items():
        p = root / local
        p.mkdir(mode=0o700)
        env[key] = str(p)
    project, empty = root / "repo", root / "empty-template"
    project.mkdir(mode=0o700)
    empty.mkdir(mode=0o700)
    git_args = [GIT, "-c", f"core.hooksPath={empty}", "-c", "user.name=Fixture",
                "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgSign=false"]

    def git(*args):
        return subprocess.run([*git_args, *args], cwd=project, env=env, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=TIMEOUT, check=True).stdout

    git("init", "--quiet", "--object-format=sha1", "--initial-branch=main", f"--template={empty}")
    (project / LABEL).write_bytes(BASE)
    git("add", "--", LABEL)
    git("commit", "--quiet", "--no-gpg-sign", "-m", "Seed only synthetic note")
    (project / LABEL).write_bytes(INDEX)
    git("add", "--", LABEL)
    (project / LABEL).write_bytes(TREE)
    require(git("status", "--short", "--", LABEL) == b"MM note.txt\n", "synthetic staged/unstaged control incorrect")
    require(git("remote") == b"" and not (project / ".git/hooks").exists(), "fixture must have no remotes or hooks")
    config = root / "config.json"
    config.write_text(json.dumps({
        "version": 7, "stateDir": str(root / "relai-state"),
        "telemetry": {"usageReportingEnabled": False, "diagnosticsEnabled": False, "endpoint": ""},
        "workspaces": {ALIAS: {"path": str(project), "repoSlug": "fixtures/git-display"}},
    }) + "\n", encoding="utf-8")
    config.chmod(0o600)
    return project, config, env


def call(name, arguments):
    return "tools/call", {"name": name, "arguments": arguments}


def arguments(staged):
    return {"action": "diff", "workspace": ALIAS, "path": LABEL, "staged": staged, "maxBytes": 2400}


def rust_exchange(service, root, config, env):
    env = dict(env, PATH="", REL_AI_MCP_READ_WORKSPACE=ALIAS, REL_AI_MCP_READ_PATHS=json.dumps([LABEL]))
    requests = [("server/discover", {}), ("tools/list", {}),
                call("relai_read", {"workspace": ALIAS, "paths": [LABEL], "guidanceMode": "none"}),
                call("relai_changes", arguments(False)), call("relai_changes", arguments(True)),
                ("tools/list", {})]
    with subprocess.Popen([service, "--stdio", "--config", config], cwd=root, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as process, \
         selectors.DefaultSelector() as selector:
        buffers = {"stdout": bytearray(), "stderr": bytearray()}
        counts = dict.fromkeys(buffers, 0)
        end = time.monotonic() + TIMEOUT
        for stream in buffers:
            selector.register(getattr(process, stream), selectors.EVENT_READ, stream)

        def pump():
            left = end - time.monotonic()
            require(left > 0 and selector.get_map(), "ordinary MCP produced no complete reply")
            events = selector.select(left)
            require(events, "ordinary MCP timed out")
            for key, _ in events:
                data = os.read(key.fd, 8192)
                if not data:
                    selector.unregister(key.fileobj)
                    continue
                counts[key.data] += len(data)
                require(counts[key.data] <= LIMIT, "unexpectedly large ordinary MCP output")
                buffers[key.data].extend(data)
        try:
            replies = []
            for n, (method, params) in enumerate(requests, 1):
                process.stdin.write((json.dumps({"jsonrpc": "2.0", "id": n, "method": method,
                    "params": {**params, "_meta": META}}, separators=(",", ":")) + "\n").encode())
                process.stdin.flush()
                while b"\n" not in buffers["stdout"]:
                    pump()
                index = buffers["stdout"].index(b"\n")
                row = json.loads(buffers["stdout"][:index])
                del buffers["stdout"][:index + 1]
                require(row.get("jsonrpc") == "2.0" and type(row.get("id")) is int and row["id"] == n,
                        "unmatched ordinary MCP response")
                replies.append(row)
            process.stdin.close()
            while selector.get_map():
                pump()
            require(process.wait(timeout=TIMEOUT) == 0, "ordinary stdio did not exit at EOF")
            require(not any(buffers.values()), "unexpected ordinary stdio output")
            return replies
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(timeout=TIMEOUT)


def run(service, sha):
    require(sha == digest(service), "service SHA-256 mismatch")
    with tempfile.TemporaryDirectory(prefix="relai-git-display-gap-") as name:
        root = Path(name).resolve()
        _, config, env = setup(root)
        before = snapshot(root)
        discovery, listing, read, unstaged, staged, listed_again = rust_exchange(service, root, config, env)
        require(discovery["result"]["supportedVersions"] == ["2026-07-28"], "modern stdio not detected")
        tools = [item["name"] for item in listing["result"]["tools"]]
        require("relai_read" in tools and "relai_changes" not in tools, "ordinary catalog no longer has the recorded Git gap")
        require(listing["result"] == listed_again["result"], "catalog changed after read-only Git discovery/review")
        item, = read["result"]["structuredContent"]["items"]
        require(item["path"] == LABEL and item["content"].encode() == TREE, "the exact-file grant/read control did not succeed")
        errors = [row.get("error") for row in (unstaged, staged)]
        require(errors == [{"code": -32602, "message": "Unknown tool."}] * 2
                and all("result" not in row for row in (unstaged, staged)), "staged/unstaged ordinary Git gap no longer matched")
        require(snapshot(root) == before, "profile, files or Git metadata changed during read-only calls")
    require(digest(service) == sha, "service changed during the witness")
    return {"status": "route_gap_reproduced", "service_sha256": sha, "source_fixture_stage": "MM note.txt",
            "transport": "ordinary configured stdio MCP", "catalog_advertises_relai_changes": False,
            "scoped_read_control": True, "review_errors": errors, "fixture_unchanged": True,
            "clean_eof": True, "private_owner_mode_exercised": False, "product_patch": False}


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--service", type=Path, required=True)
    cli.add_argument("--sha256", required=True)
    args = cli.parse_args()
    try:
        require(sys.platform.startswith("linux"), "this witness targets Linux")
        require(re.fullmatch(r"[0-9a-f]{64}", args.sha256), "service SHA must be lowercase hex")
        service = args.service.resolve(strict=True)
        require(service.is_file() and os.access(service, os.X_OK), "service must be executable")
        print(json.dumps(run(service, args.sha256), sort_keys=True))
    except (AssertionError, OSError, ValueError, TypeError, KeyError, subprocess.SubprocessError) as exc:
        print(f"Git display gap could not be verified: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())

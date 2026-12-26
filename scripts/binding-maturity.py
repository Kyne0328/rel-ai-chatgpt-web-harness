#!/usr/bin/env python3
"""Build a reproducible cutover ledger from pinned stock and observed Rust evidence."""
import argparse
from collections import Counter
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import subprocess
import sys

TAG = "d3fe775b8f61d858c6e205fba970bc4a21f43376"
REGISTRY_PATH = "src/tools/actionRegistry.js"
REGISTRY_BLOB = "9dc9019ca9bf2d1c369fea075d9b186f9cfd12f1"
REGISTRY_SHA = "c18062e03ad50d7988192ac68c99c732344111896423a5d89db2aeb3cac0f57f"
KEYSET_SHA = "88f8e8f1e921f8c3dfcabb8c2ec6c0f50749c017d33231c363c004ba7d89519e"
N = 101
FAMILIES = 16
LEVELS = (
    "Unimplemented",
    "Rust implementation exists",
    "Production route uses Rust",
    "Positive production-shaped smoke passes",
    "Differential parity passes",
    "Production-certified",
)
MILESTONE_KINDS = {
    0: "explicit-unimplemented",
    1: "compiled-rust-implementation",
    2: "canonical-production-rust-route",
    3: "positive-production-shaped-smoke",
    4: "differential-parity",
    5: "production-certification",
}
KEY = re.compile(r"relai_[a-z_]+:[a-z_]+")
GATE = re.compile(r"[a-z0-9][a-z0-9._-]*")
SHA = re.compile(r"[0-9a-f]{64}")
COMMIT = re.compile(r"[0-9a-f]{40}")

# The only tagged actions whose physical desktop effects are Windows-native.
# All 17 must pass the same installed hosted fixture; never count a subset.
WINDOWS_NATIVE_EFFECT_ACTIONS = (
    "activate", "click", "double_click", "drag", "hotkey", "key", "move",
    "observe", "right_click", "screenshot", "scroll", "set_value", "type",
    "wait_for_change", "wait_for_stable",
)
WINDOWS_NATIVE_BINDINGS = sorted(
    [f"relai_computer:{a}" for a in WINDOWS_NATIVE_EFFECT_ACTIONS]
    + ["relai_desktop:clipboard_read", "relai_desktop:clipboard_write"]
)
WINDOWS_NATIVE_MARKERS = [
    "RELAI_WINDOWS_INSTALLED_NATIVE_COMPUTER=all-15-verified actual-native-effects",
    "RELAI_WINDOWS_INSTALLED_NATIVE_EFFECT=clipboard_read+clipboard_write rust-owned child-bound pipe",
]
WINDOWS_EFFECT_SOURCE_PATHS = (
    "crates/relai-mcp/src/desktop_effect_pipe.rs",
    "crates/relai-mcp/src/desktop_native_effect.rs",
    "crates/relai-mcp/src/desktop_clipboard.rs",
    "crates/relai-mcp/src/computer_observe_windows/mod.rs",
    "src/computerManager.ts",
    "src/desktopManager.ts",
    "src/desktop/nativeEffectChannel.ts",
    "test/fixtures/native-owned-all-effects.mjs",
    "test/verify-native-installed-computer.mjs",
    "scripts/verify-installed-native-desktop-windows.ps1",
)

CANONICAL_CRATE = re.compile(r"crates/[a-z0-9][a-z0-9_-]*")


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    result = sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def unique(items):
    pairs = {}
    for key, value in items:
        require(key not in pairs, f"duplicate JSON key: {key}")
        pairs[key] = value
    return pairs


def load(path):
    return json.loads(path.read_bytes(), object_pairs_hook=unique)


def save(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def parse_registry(raw):
    require(sha256(raw).hexdigest() == REGISTRY_SHA, "not the exact tagged action registry")
    source = raw.decode("utf-8")
    literal = source.split("const PUBLIC_BINDINGS_BY_OPERATION = Object.freeze({\n", 1)[1]
    literal = literal.split("\n});\n\nconst OPERATION_REGISTRY", 1)[0]
    direct = re.findall(r"\bexpose\('([^']+)', '([^']+)'[,)]", literal)
    dynamic = "Object.entries(INSPECT_FIELDS).map(([action, publicContract]) =>\n    expose('relai_inspect', action,"
    require(literal.count(dynamic) == 1 and len(re.findall(r"\bexpose\(", literal)) == len(direct) + 1,
            "unexpected tagged exposure syntax")
    inspect = source.split("const INSPECT_FIELDS = Object.freeze({\n", 1)[1].split("\n});", 1)[0]
    dynamic_actions = re.findall(r"^  ([a-z_]+): contract\(", inspect, re.MULTILINE)
    require(len(dynamic_actions) == 11, "unexpected tagged dynamic Inspect bindings")
    keys = sorted(f"{tool}:{action}" for tool, action in direct + [("relai_inspect", a) for a in dynamic_actions])
    result = {"stockTagCommit": TAG, "registryPath": REGISTRY_PATH, "registryGitBlob": REGISTRY_BLOB,
              "registrySha256": REGISTRY_SHA, "bindings": keys}
    validate_inventory(result)
    return result


def stock_inventory(repo):
    argv = ["git", "--no-replace-objects", "-C", str(repo)]
    spec = f"{TAG}:{REGISTRY_PATH}"
    blob = subprocess.check_output([*argv, "rev-parse", spec], text=True).strip()
    require(blob == REGISTRY_BLOB, "tagged registry Git blob mismatch")
    raw = subprocess.check_output([*argv, "cat-file", "blob", blob])
    return parse_registry(raw)


def validate_keys(keys):
    require(len(keys) == N and len(set(keys)) == N and keys == sorted(keys)
            and all(KEY.fullmatch(k) for k in keys), "expected 101 distinct sorted public bindings")
    require(sha256(("\n".join(keys) + "\n").encode("ascii")).hexdigest() == KEYSET_SHA,
            "binding names differ from the tagged registry")
    require(len({k.split(":", 1)[0] for k in keys}) == FAMILIES, "expected 16 tagged public families")


def validate_inventory(data):
    require((data["stockTagCommit"], data["registryPath"], data["registryGitBlob"],
             data["registrySha256"]) == (TAG, REGISTRY_PATH, REGISTRY_BLOB, REGISTRY_SHA), "inventory provenance mismatch")
    validate_keys(data["bindings"])


def archive(scoped_path, verification_path, binary, candidate):
    require(bool(COMMIT.fullmatch(candidate)), "expected exact candidate Git commit")
    scoped, verification = load(scoped_path), load(verification_path)
    binary_sha = digest(binary)
    require(scoped["stockTagCommit"] == TAG, "scoped ledger stock tag mismatch")
    require(scoped["linuxServiceSha256"] == verification["linuxServiceSha256"] == binary_sha,
            "scoped ledger and verification must pin the same inspected Rust binary")
    gates = verification["passedGates"]
    require(len(gates) == len(set(gates)) == verification["requiredAndPassed"], "inconsistent linked verification")
    current, historical, all_keys = {}, [], set()
    for name, actions in scoped["bindings"].items():
        for action, row in actions.items():
            key = f"{name}:{action}"
            all_keys.add(key)
            match row["status"]:
                case "current_scoped_positive":
                    witnesses = row["linkedWitnessGates"]
                    require(bool(witnesses) and set(witnesses) <= set(gates), f"unverified compiled witness: {key}")
                    current[key] = sorted(set(witnesses))
                case "prior_only_scoped_positive":
                    historical.append(key)
                case "not_established":
                    pass
                case _:
                    raise ValueError(f"unknown scoped evidence status: {key}")
    validate_keys(sorted(all_keys))
    observed = Counter(current_scoped_positive=len(current), prior_only_scoped_positive=len(historical),
                       not_established=N - len(current) - len(historical))
    require(dict(observed) == scoped["countsByStatus"], "scoped ledger summary does not match its rows")
    return {"evidenceVersion": 1, "stockTagCommit": TAG, "candidateCommit": candidate,
            "linuxServiceSha256": binary_sha, "verifiedGateCount": len(gates),
            "sourceArtifactsSha256": {"boundedLedger": digest(scoped_path), "linkedVerification": digest(verification_path)},
            "boundedCurrentRustWitnesses": current, "boundedPriorOnlyWitnesses": sorted(historical)}


def git_output(repo, *args):
    env = {key: value for key, value in os.environ.items() if not key.startswith("GIT_")}
    return subprocess.check_output(
        ["git", "--no-optional-locks", "--no-replace-objects", "-C", str(repo), *args], env=env,
    )


def replay_closure(checkout, candidate):
    require(checkout is not None, "stage 2 requires a checkout of the verified candidate to replay dependency closure")
    require(head_verification(checkout, candidate)["currentHeadMatchesVerifiedCandidate"],
            "canonical closure checkout HEAD differs from the verified candidate")
    require(not git_output(checkout, "diff", "--no-ext-diff", "--no-textconv", "--name-only", candidate, "--", "crates/"),
            "canonical closure checkout has modified tracked crate files")
    guard = Path(__file__).with_name("check-canonical-rust-closure.py")
    output = subprocess.check_output([sys.executable, "-B", str(guard), "--root", str(checkout)])
    replay = json.loads(output, object_pairs_hook=unique)
    for name, pin in replay["inputsSha256"].items():
        require(sha256(git_output(checkout, "show", f"{candidate}:{name}")).hexdigest() == pin,
                f"canonical closure input differs from the verified commit: {name}")
    return replay


def canonical_closure(receipt, directory, dispatch, replay):
    pin = receipt.get("canonicalClosureSha256")
    crate = dispatch.get("implementationCrate")
    require(isinstance(pin, str) and SHA.fullmatch(pin) and isinstance(crate, str) and CANONICAL_CRATE.fullmatch(crate),
            "stage 2 requires a passing canonical dependency closure and a canonical implementation crate")
    path = directory / (pin + ".json")
    require(path.is_file() and digest(path) == pin, "missing or changed canonical dependency closure receipt")
    proof = load(path)
    require(proof.get("schemaVersion") == 1 and proof.get("guard") == "canonical-rust-dependency-closure"
            and proof.get("passed") is True and proof.get("violations") == []
            and crate in proof.get("checkedCanonicalCrates", [])
            and crate + "/Cargo.toml" in proof.get("inputsSha256", {}),
            f"canonical dependency closure does not pass for the installed binding implementation: {crate}")
    require(proof == replay(), "canonical dependency closure receipt does not match replay on the verified candidate")
    return {"implementationCrate": crate, "canonicalClosureSha256": pin}


def production_dispatch(receipt, binding, service_sha):
    dispatch = receipt.get("productionDispatch")
    require(isinstance(dispatch, dict), "stage 2 requires an observed installed MCP dispatch")
    require(dispatch.get("entrypoint") == "installed-production-default"
            and dispatch.get("method") == "tools/call"
            and dispatch.get("transport") in ("stdio", "streamable-http")
            and dispatch.get("routedBinding") == binding
            and dispatch.get("handler") == "rust"
            and dispatch.get("serviceSha256") == service_sha
            and dispatch.get("usedLegacyFallback") is False
            and isinstance(dispatch.get("releaseArtifactSha256"), str)
            and SHA.fullmatch(dispatch["releaseArtifactSha256"]),
            f"stage 2 requires the exact binding to reach Rust without fallback through the installed production default: {binding}")
    return {field: dispatch[field] for field in ("entrypoint", "method", "transport", "routedBinding", "handler",
                                                 "serviceSha256", "usedLegacyFallback", "releaseArtifactSha256",
                                                 "implementationCrate") if field in dispatch}


def load_milestones(index, inventory, build, closure_checkout):
    if index is None:
        return {}
    data = load(index)
    require(data["evidenceVersion"] == 1, "unknown milestone evidence format")
    require((data["stockTagCommit"], data["candidateCommit"], data["linuxServiceSha256"]) ==
            (TAG, build["candidateCommit"], build["linuxServiceSha256"]), "milestones are from a different candidate")
    proof = {}
    closure_replay = None

    def guard_result():
        nonlocal closure_replay
        if closure_replay is None:
            closure_replay = replay_closure(closure_checkout, build["candidateCommit"])
        return closure_replay

    for item in data["bindingMilestones"]:
        key, stage = item["binding"], item["stage"]
        require(key in inventory and type(stage) is int and stage in MILESTONE_KINDS, "unknown binding or stage")
        require(item["kind"] == MILESTONE_KINDS[stage] and bool(GATE.fullmatch(item["gate"]))
                and bool(SHA.fullmatch(item["receiptSha256"])), f"invalid milestone receipt: {key} stage {stage}")
        receipt_path = index.parent / "receipts" / (item["receiptSha256"] + ".json")
        require(receipt_path.is_file() and digest(receipt_path) == item["receiptSha256"],
                f"missing or changed milestone receipt: {key} stage {stage}")
        receipt = load(receipt_path)
        require(receipt.get("passed") is True
                and all(receipt.get(field) == data[field] for field in
                        ("stockTagCommit", "candidateCommit", "linuxServiceSha256"))
                and all(receipt.get(field) == item[field] for field in ("binding", "stage", "kind", "gate")),
                f"receipt does not prove the requested milestone: {key} stage {stage}")
        per_binding = proof.setdefault(key, {})
        require(stage not in per_binding and item["gate"] not in {w["gate"] for w in per_binding.values()},
                f"duplicate milestone proof: {key}")
        per_binding[stage] = {field: item[field] for field in ("kind", "gate", "receiptSha256")}
        if stage == 2:
            dispatch = production_dispatch(receipt, key, build["linuxServiceSha256"])
            per_binding[stage]["canonicalClosure"] = canonical_closure(receipt, index.parent / "receipts", dispatch, guard_result)
            per_binding[stage]["productionDispatch"] = dispatch
    return proof



def windows_native_effect_milestones(index, inventory, checkout, current_linux=None):
    """Require one real hosted installed-Windows result for the exact 17.

    This is NOT a Linux installed-action dispatch. Its native Windows Rust
    effect pipe is a different owner boundary; the JavaScript admission layer
    and policy checks remain disclosed in the resulting milestone.
    """
    if index is None:
        return {}, None
    metadata = load(index)
    require(metadata.get("evidenceVersion") == 1
            and metadata.get("stockTagCommit") == TAG
            and set(metadata.get("bindings", [])) == set(WINDOWS_NATIVE_BINDINGS)
            and len(metadata["bindings"]) == len(WINDOWS_NATIVE_BINDINGS)
            and set(WINDOWS_NATIVE_BINDINGS) <= set(inventory),
            "Windows evidence must cover exactly the 17 tagged native desktop effects")
    candidate = metadata.get("candidateCommit", "")
    pin = metadata.get("receiptSha256", "")
    require(COMMIT.fullmatch(candidate) and isinstance(pin, str) and SHA.fullmatch(pin),
            "Windows evidence must pin an exact candidate and immutable receipt")
    receipt_path = index.parent / "receipts" / (pin + ".json")
    require(receipt_path.is_file() and digest(receipt_path) == pin,
            "Windows native-effect receipt is absent or changed")
    receipt = load(receipt_path)
    keys = ("candidateCommit", "stockTagCommit", "bindings", "evidenceVersion")
    require(receipt.get("passed") is True
            and all(receipt.get(k) == metadata[k] for k in keys)
            and receipt.get("platform") == "windows-x64-installed-nsis"
            and receipt.get("jobConclusion") == "success"
            and receipt.get("nativeEffectMarkers") == WINDOWS_NATIVE_MARKERS,
            "Windows receipt does not establish all 17 installed native effects")
    job = receipt.get("jobUrl", "")
    require(isinstance(job, str) and re.fullmatch(
        r"https://github[.]com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/[0-9]+/job/[0-9]+", job),
        "Windows evidence needs the hosted installer job URL")
    linux = receipt.get("sameCandidateLinuxContinuity")
    require(isinstance(linux, dict)
            and linux.get("candidateCommit") == candidate
            and linux.get("jobConclusion") == "success"
            and linux.get("freshDispatchCount") == len(current_linux or [])
            and linux.get("upgradeDispatchCount") == len(current_linux or [])
            and set(linux.get("verifiedBindings", [])) == set(current_linux or [])
            and len(linux["verifiedBindings"]) == len(current_linux or [])
            and isinstance(linux.get("jobUrl"), str)
            and re.fullmatch(r"https://github[.]com/Kyne0328/rel-ai-chatgpt-web-harness/actions/runs/[0-9]+/job/[0-9]+", linux["jobUrl"]),
            "The 84 Linux bindings must be freshly reverified on the Windows source candidate")
    for field in ("linuxServiceSha256", "linuxReleaseArtifactSha256"):
        require(isinstance(linux.get(field), str) and SHA.fullmatch(linux[field]),
                f"Same-candidate Linux release evidence missing: {field}")
    for field in ("nativeDesktopSha256", "nativeMcpSha256", "releaseArtifactSha256"):
        require(isinstance(receipt.get(field), str) and SHA.fullmatch(receipt[field])
                and metadata.get(field) == receipt[field],
                f"Windows native-effect binary provenance missing: {field}")
    closure_pin = receipt.get("canonicalClosureSha256", "")
    require(isinstance(closure_pin, str) and SHA.fullmatch(closure_pin), "Windows closure digest absent")
    closure_path = index.parent / "receipts" / (closure_pin + ".json")
    require(closure_path.is_file() and digest(closure_path) == closure_pin,
            "Windows canonical Rust source-closure receipt is missing")
    closure = load(closure_path)
    require(closure.get("passed") is True and closure.get("violations") == []
            and "crates/relai-mcp" in closure.get("checkedCanonicalCrates", [])
            and "crates/relai-desktop" in closure.get("checkedCanonicalCrates", []),
            "Windows native effect does not have a verified canonical Rust source closure")
    require(checkout is not None
            and head_verification(checkout, candidate)["currentHeadMatchesVerifiedCandidate"],
            "Windows closure replay requires the exact installed Windows candidate checkout")
    require(not git_output(checkout, "diff", "--no-ext-diff", "--no-textconv", "--name-only",
                           candidate, "--", "crates/", "src/", "test/fixtures/"),
            "Windows native effect closure checkout has modified production sources")
    require(closure == replay_closure(checkout, candidate),
            "Windows native-effect closure differs from the pinned installed candidate")
    source_pins = receipt.get("sourceFilesSha256")
    require(isinstance(source_pins, dict)
            and set(source_pins) == set(WINDOWS_EFFECT_SOURCE_PATHS),
            "Windows evidence must pin every production effect and acceptance source")
    source_bytes = {}
    for path in WINDOWS_EFFECT_SOURCE_PATHS:
        body = git_output(checkout, "show", f"{candidate}:{path}")
        source_bytes[path] = body
        require(sha256(body).hexdigest() == source_pins[path],
                f"Windows effect source differs from the installed candidate: {path}")
    selector = source_bytes["crates/relai-mcp/src/desktop_effect_pipe.rs"].decode("utf-8")
    for action in WINDOWS_NATIVE_EFFECT_ACTIONS + ("clipboard_read", "clipboard_write"):
        require(f'"{action}" =>' in selector,
                f"Rust native pipe has no exact selector for Windows action: {action}")
    js = source_bytes["test/fixtures/native-owned-all-effects.mjs"].decode("utf-8")
    match = re.search(r"const EFFECTS = \[([^\]]*)\];", js, re.S)
    require(match is not None and sorted(re.findall(r"'([a-z_]+)'", match.group(1)))
            == sorted(WINDOWS_NATIVE_EFFECT_ACTIONS),
            "Windows installed computer fixture did not exercise exactly all 15 actions")
    computer = source_bytes["src/computerManager.ts"]
    require(b"REL_AI_MCP_PARENT_CONTROL" in computer
            and b"!hasNativeWindowsEffectOwner()" in computer
            and b"NATIVE_DESKTOP_TURN_UNAVAILABLE" in computer,
            "The installed Windows computer handler must refuse any legacy physical fallback")
    require(b"GetNamedPipeClientProcessId" in source_bytes["crates/relai-mcp/src/desktop_effect_pipe.rs"]
            and b"PIPE_REJECT_REMOTE_CLIENTS" in source_bytes["crates/relai-mcp/src/desktop_effect_pipe.rs"],
            "Native Windows effects require the same attested child-bound Rust pipe")
    proof = {}
    for binding in WINDOWS_NATIVE_BINDINGS:
        action = binding.partition(":")[2]
        proof[binding] = {
            1: {"kind": "bounded-linked-rust-implementation",
                "gates": [f"installed-windows-native-effect-{action}"]},
            2: {"kind": MILESTONE_KINDS[2],
                "gate": f"installed-windows-native-effect-{action}",
                "receiptSha256": pin,
                "canonicalClosure": {"implementationCrate": "crates/relai-mcp",
                                     "canonicalClosureSha256": closure_pin},
                "productionDispatch": {
                    "entrypoint": "installed-windows-native-effect-pipe",
                    "handler": "rust-native-effect",
                    "implementationCrate": "crates/relai-mcp",
                    "method": "tools/call",
                    "routedBinding": binding,
                    "serviceSha256": receipt["nativeDesktopSha256"],
                    "releaseArtifactSha256": receipt["releaseArtifactSha256"],
                    "transport": "streamable-http",
                    "usedLegacyFallback": False,
                    "publicAdmissionLayer": "node"
                }}
        }
    platform = {
        "candidateCommit": candidate, "jobUrl": job,
        "nativeDesktopSha256": receipt["nativeDesktopSha256"],
        "nativeMcpSha256": receipt["nativeMcpSha256"],
        "releaseArtifactSha256": receipt["releaseArtifactSha256"],
        "nativeEffectCount": len(proof),
        "sameCandidateLinuxContinuity": {
            "jobUrl": linux["jobUrl"],
            "linuxServiceSha256": linux["linuxServiceSha256"],
            "linuxReleaseArtifactSha256": linux["linuxReleaseArtifactSha256"],
            "reverifiedBindings": len(linux["verifiedBindings"]),
        },
        "sourceRole": "hosted Windows installed native Rust effect pipe; Node remains public admission layer",
    }
    return proof, platform

def report(inventory, build, milestone_receipts=None, closure_checkout=None,
           windows_index=None, windows_checkout=None):
    validate_inventory(inventory)
    require(build["evidenceVersion"] == 1 and build["stockTagCommit"] == TAG
            and bool(COMMIT.fullmatch(build["candidateCommit"]))
            and bool(SHA.fullmatch(build["linuxServiceSha256"])), "invalid build provenance")
    require(type(build["verifiedGateCount"]) is int and build["verifiedGateCount"] > 0
            and set(build["sourceArtifactsSha256"]) == {"boundedLedger", "linkedVerification"}
            and all(SHA.fullmatch(v) for v in build["sourceArtifactsSha256"].values()), "invalid archive proofs")
    keys = set(inventory["bindings"])
    current = build["boundedCurrentRustWitnesses"]
    historical = build["boundedPriorOnlyWitnesses"]
    require(set(current) <= keys and set(historical) <= keys and len(historical) == len(set(historical))
            and not set(current) & set(historical), "scoped receipts do not match the tagged inventory")
    require(all(gates and gates == sorted(set(gates)) and all(GATE.fullmatch(g) for g in gates)
                for gates in current.values()), "invalid linked Rust witness names")
    proof = load_milestones(milestone_receipts, keys, build, closure_checkout)
    windows, windows_platform = windows_native_effect_milestones(windows_index, keys, windows_checkout, set(current))
    require(not set(proof) & set(windows) and not set(current) & set(windows)
            and not set(historical) & set(windows),
            "Windows evidence overlaps an established Linux binding")
    proof.update(windows)
    rows = {}
    for key in sorted(keys):
        witnesses = dict(proof.get(key, {}))
        scoped = "prior_only" if key in historical else "not_established"
        if key in windows:
            scoped = "windows_current"
        if key in current:
            scoped = "current"
            witnesses.setdefault(1, {"kind": "bounded-linked-rust-implementation", "gates": current[key]})
        if 0 in witnesses:
            require(len(witnesses) == 1, f"contradictory unimplemented and positive evidence: {key}")
        elif witnesses:
            require(set(witnesses) == set(range(1, max(witnesses) + 1)), f"missing prerequisite milestones: {key}")
        stage = max(witnesses, default=None)
        rows[key] = {"stage": stage, "state": "unverified" if stage is None else LEVELS[stage],
                     "scopedEvidence": scoped, "milestones": witnesses}
    exact = Counter(row["stage"] for row in rows.values())
    result = {"schemaVersion": 1, "stockTagCommit": TAG,
            "sourceCandidateCommit": build["candidateCommit"], "linuxServiceSha256": build["linuxServiceSha256"],
            "publicBindings": N, "publicFamilies": FAMILIES, "verifiedBoundedGateCount": build["verifiedGateCount"],
            "levels": dict(enumerate(LEVELS)), "exactlyAtStage": {k: exact[k] for k in range(6)},
            "cumulativeConfirmedAtLeast": {k: sum(exact[i] for i in range(k, 6)) for k in range(6)},
            "unverifiedStageBindings": exact[None],
            "scopedEvidenceCounts": dict(sorted(Counter(row["scopedEvidence"] for row in rows.values()).items())),
            "bindings": rows}
    if windows_platform:
        result["windowsNativeEffectEvidence"] = windows_platform
    return result


def head_verification(repo, verified):
    # This reads the selected checkout's commit ref, not caller-provided
    # commit text, another repository named in the environment, or worktree edits.
    head = git_output(repo, "rev-parse", "--verify", "HEAD^{commit}").decode("ascii").strip()
    require(bool(COMMIT.fullmatch(head)), "current Git HEAD is not an exact commit")
    matches = head == verified
    return {
        "currentHeadCommit": head,
        "latestVerifiedCandidateCommit": verified,
        "maturityCountsApplyToCommit": verified,
        "currentHeadMatchesVerifiedCandidate": matches,
        "status": "current_head_matches_verified_candidate" if matches else "current_head_not_reverified",
        "scope": "Git commit only; does not assess uncommitted changes",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    p = commands.add_parser("inventory")
    p.add_argument("tag_checkout", type=Path)
    p.add_argument("output", type=Path)
    p = commands.add_parser("archive-linked")
    p.add_argument("scoped_ledger", type=Path)
    p.add_argument("verification", type=Path)
    p.add_argument("rust_binary", type=Path)
    p.add_argument("candidate_commit")
    p.add_argument("output", type=Path)
    p = commands.add_parser("report")
    p.add_argument("inventory", type=Path)
    p.add_argument("archive", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--milestone-index", type=Path, help="digest-verified CI milestone evidence index")
    p.add_argument("--closure-checkout", type=Path, metavar="CHECKOUT",
                   help="replay any Stage 2 closure receipts at the exact verified candidate (defaults to --head)")
    p.add_argument("--windows-index", type=Path,
                   help="digest-verified all-17 installed Windows native Rust effect proof")
    p.add_argument("--windows-closure-checkout", type=Path, metavar="CHECKOUT",
                   help="exact Windows candidate checkout for Rust source and fixture replay")
    p.add_argument("--head", type=Path, metavar="CHECKOUT",
                   help="distinguish the live Git HEAD from the pinned verified candidate")
    args = parser.parse_args()
    if args.command == "inventory":
        result = stock_inventory(args.tag_checkout)
    elif args.command == "archive-linked":
        result = archive(args.scoped_ledger, args.verification, args.rust_binary, args.candidate_commit)
    else:
        result = report(load(args.inventory), load(args.archive), args.milestone_index,
                        args.closure_checkout or args.head, args.windows_index, args.windows_closure_checkout)
        if args.head is not None:
            result["headVerification"] = head_verification(args.head,
                result.get("windowsNativeEffectEvidence", {}).get("candidateCommit", result["sourceCandidateCommit"]))
    save(args.output, result)


if __name__ == "__main__":
    main()

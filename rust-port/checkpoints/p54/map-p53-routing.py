"""Print the audited P53 routing crosswalk as CSV. Takes a P53 source tree.
No app execution, build, provider, network, credentials, or workspace needed.
"""
import argparse, csv, hashlib, json, re, sys
from collections import Counter
from pathlib import Path

P53 = "6eeb83723f99ecf9e0ec4016432e34f88cd23bc4"
TAG = "d3fe775b8f61d858c6e205fba970bc4a21f43376"
BASE = "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness/blob/"
SRC = "rust-port/backend/stage/app-service/src/"
REG = "src/tools/actionRegistry.js"
LED = "rust-port/checkpoints/p53/p53-binding-ledger.json"
# SHA-256 of each source inspected for this static mapping. Fail on drift
# rather than extrapolating a P53 judgement to a changed dispatcher.
PINS = {
    "rust-port/backend/stage/app-service/Cargo.toml": "2798da6ffa963e47553cee65b0fbfadbed3100f69bf94c003050920a263d33ac",
    "rust-port/backend/stage/app-service/src/bin/relai-service.rs": "6d74bd8805af0b5d2ee82e666fb032efa8be55b8b4142d7b560dd68f7487eed6",
    "rust-port/backend/stage/app-service/src/mcp.rs": "61320b24e652799342c6b1b46b8788260c9b056b528f0571a4733ddf07582504",
    "rust-port/backend/stage/app-service/src/owned_edit_stdio.rs": "da1346ffe94d320e7c0ce02f09c4e3fec6f3ebaf2f3e3cdf835d2f2a70273adb",
    "rust-port/backend/stage/app-service/src/owned_review_replay_stdio.rs": "5e1643d42d7493000ff7b07a3e0cb71a615cdce19f7a49ff2992fb27445d84b3",
    "rust-port/backend/stage/app-service/src/owner_restore_admission.rs": "5cbb302d4a640f748995c347c3ad9401960f71753f3504e365168f7bf0e0f5bb",
    "rust-port/backend/stage/app-service/src/owner_review_admission.rs": "ca1e8abe4671597a88f15bfda9685e43b53242df5c57d69bc69892064f9d3fca",
    "rust-port/backend/stage/app-service/src/release_dashboard/stdio.rs": "1dab5ddcc31cba20c225adb5201c74d6bb4b71e6a908b4d2ebfcc010ce365935",
    "rust-port/backend/stage/app-service/src/released_architecture.rs": "edf81da5529a3e6c53845785201def842549a6bd0988037f6517735176f8b10a",
    "rust-port/backend/stage/app-service/src/released_grant_review.rs": "ca7043c3f1328906e2270721d5015806ae4062f8df3cec5cdb8c99e91eb282c1",
    "rust-port/backend/stage/app-service/src/released_import_impact.rs": "ac44201b0743663af378cef4a937775f98e7cbe82a203a91aeff7b5262d796e3",
    "rust-port/backend/stage/app-service/src/released_qualified_rust.rs": "3dd5d9d5490646e82eda5b5622fb81e83a1e525fe47ce06cd1bb85a4b105938d",
    "rust-port/backend/stage/app-service/src/released_read.rs": "8b3f052d139f7c55dcfea3ad3a813a099618269887aa1d4f40c06ff1e3c00be7",
    "rust-port/backend/stage/app-service/src/released_references.rs": "ab0d35e1b4d8f9f952b2fec5786f83d1fe0c6e44d2b0083f063a7ffe4a3ce3e2",
    "rust-port/backend/stage/app-service/src/released_related_export.rs": "0f6a986e0a02719ce76531b4bdf093e10a5d5803cd0bfad8d56ebf21da49636b",
    "rust-port/backend/stage/app-service/src/released_search.rs": "dacc3c4c3a018bd7966c054e124e8cc4bc66fdd984cd89ee3c602b168dc28f05",
    "rust-port/backend/stage/app-service/src/released_snapshot.rs": "868c2a56e20f6f5d67228d5b4189e1536736ab4a2e749a8d266161054f7da249",
    "rust-port/backend/stage/app-service/src/released_symbol.rs": "33bac24a999d87d3f87228b883524a3e574ff4f60d039acd33b819a68d2f3984",
    "rust-port/backend/stage/app-service/src/released_symbol_search.rs": "a5a4d5f9d0772e54d5cef100ef07489a113248055bd86cb6816a08bcec6c70ae",
    "rust-port/backend/stage/app-service/src/released_work_session.rs": "0ef0780ee0b42f4367a130d0052428f282d02ed9f1008b41a156a58ae5c97411",
    "rust-port/backend/stage/app-service/src/repo_read.rs": "c17aad87a94cb7df5e3bbcffa6e23f7566e28f11fd5a1c501f70e62710b87421",
    "rust-port/backend/stage/app-service/src/stdio_file_resources.rs": "deb261b3b02e1bfe471dfe8623ce9417549026f9f9c87fc05ee14e5c5d15f932",
    "rust-port/checkpoints/p53/p53-binding-ledger.json": "3d530eec2c0070c5333e1f49cc94d06a9a09b1e82c2309e760428c55ee0d9dac",
    "src/tools/actionRegistry.js": "c18062e03ad50d7988192ac68c99c732344111896423a5d89db2aeb3cac0f57f",
}
def read(root, path):
    raw = (root / path).read_bytes()
    if hashlib.sha256(raw).hexdigest() != PINS[path]:
        raise SystemExit("Not the audited P53 source: " + path)
    return raw.decode("utf-8")
def link(f, r):
    return BASE + P53 + "/" + SRC + f + "#L" + r.replace("-", "-L")
# These entries are the audited route branches; the historical evidence ledger
# is joined *after* classification, never used to infer whether a route exists.
ORD = {
    "relai_snapshot:default": ("released_snapshot.rs", "144-180"),
    "relai_read:default": ("released_read.rs", "548-582"),
    "relai_search:text": ("released_search.rs", "67-103"),
    "relai_search:semantic": ("repo_read.rs", "301-315"),
    "relai_inspect:symbol": ("repo_read.rs", "657-669"),
    "relai_inspect:references": ("released_symbol.rs", "397-410"),
    "relai_inspect:definition": ("repo_read.rs", "682-697"),
    "relai_inspect:hover": ("repo_read.rs", "682-697"),
    "relai_inspect:trace": ("repo_read.rs", "670-681"),
    "relai_inspect:related": ("mcp.rs", "386-394"),
    "relai_inspect:impact": ("mcp.rs", "395-403"),
    "relai_inspect:architecture": ("mcp.rs", "404-412"),
    "relai_inspect:audit": ("released_grant_review.rs", "27-38"),
}
OTHER = {
    "relai_edit:default": ("owned_edit_stdio.rs", "139-151"),
    "relai_changes:diff": ("owner_review_admission.rs", "252-280"),
    "relai_changes:replay": ("owned_review_replay_stdio.rs", "96-115"),
    "relai_changes:restore": ("owner_restore_admission.rs", "174-193"),
}
for act in ["begin", "context", "plan", "status", "finish", "complete", "cancel"]:
    OTHER["relai_work:" + act] = ("released_work_session.rs",
        "452-477" if act=="begin" else "519-575")

def map_rows(root, registry_root=None):
    src = {p:read(registry_root if p == REG and registry_root else root,p) for p in PINS}
    reg = src[REG]
    start = reg.index("const PUBLIC_BINDINGS_BY_OPERATION =")
    end = reg.index("const OPERATION_REGISTRY =",start)
    pairs = {}
    def add(f,a,offset):
        key = (f, a)
        assert key not in pairs
        pairs[key] = reg.count("\n",0,offset) + 1
    for m in re.finditer(r"expose\('(relai_\w+)', '(\w+)'",reg[start:end]):
        add(m[1],m[2],start + m.start())
    start = reg.index("const INSPECT_FIELDS =")
    end = reg.index("\n});", start)
    assert "expose('relai_inspect', action," in reg
    for m in re.finditer(r"(?m)^  (\w+): contract\(",reg[start:end]):
        add("relai_inspect",m[1],start + m.start())
    evidence = json.loads(src[LED])["bindings"]
    assert len({f for f,a in pairs}) == 16 and len(pairs) == 101
    assert pairs.keys() == {(f,a) for f,acts in evidence.items() for a in acts}
    rows = []
    for (f,a),line in pairs.items():
        key = f + ":" + a
        if key in ORD:
            status = "ordinary_scoped_handler"
            proof = ORD[key]
        elif key in OTHER:
            status = "separate_restricted_handler"
            proof = OTHER[key]
        else:
            status = "not_routed_at_ordinary_entry"
            proof = (("repo_read.rs", "657-704") if f == "relai_inspect"
                     else ("mcp.rs", "363-427"))
        rows.append([f,a,status,evidence[f][a]["status"],BASE+TAG+"/"+REG+f"#L{line}",link(*proof)])
    assert Counter(row[2] for row in rows) == {
        "ordinary_scoped_handler":13,"separate_restricted_handler":11,"not_routed_at_ordinary_entry":77}
    return sorted(rows)

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="root of pinned P53 checkout")
    parser.add_argument('--registry-root', type=Path, help='optional tagged checkout for sparse P53 trees')
    args = parser.parse_args()
    rows = map_rows(args.root,args.registry_root)
    w = csv.writer(sys.stdout, lineterminator="\n")
    w.writerow(["family","action","p53_linux_stdio_routing","p53_verification_class",
                "stock_contract_source","rust_route_source"])
    w.writerows(rows)

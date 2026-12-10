#!/usr/bin/env python3
"""Reject legacy Rust dependencies and borrowed source in canonical crates."""
import argparse
import hashlib
import json
import os
from pathlib import Path, PureWindowsPath
import re
import sys
import tomllib

DEP_TABLES = ("dependencies", "build-dependencies", "dev-dependencies")
STAGING = {"rust-port", "stage", "staging"}
AUXILIARY = {"target", "tests", "examples", "benches", ".git"}
# Eat source strings and comments as units so documentation demonstrating an
# attribute is not mistaken for a real one. Rust nested comments are handled
# separately below. Text token offsets are retained for diagnostics.
TOKEN = re.compile(
    r'\s+|//[^\n]*|/\*|(?P<raw>r(?P<hashes>\#*)"(?s:.*?)"(?P=hashes))'
    r'|(?P<text>"(?:[^"\\]|\\(?s:.))*")'
    r"|(?P<char>'(?:[^'\\\n]|\\.)')|[A-Za-z_][A-Za-z_0-9]*|.",
    re.DOTALL,
)
COMMENT = re.compile(r"/\*|\*/")
ESCAPE = re.compile(r"""\\(x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|[nrt0"'\\]|\n[\s]*)""")
ESCAPES = {"n": "\n", "r": "\r", "t": "\t", "0": "\0", '"': '"', "'": "'", "\\": "\\"}


def rust_tokens(text):
    offset = 0
    while offset < len(text):
        match = TOKEN.match(text, offset)
        offset = match.end()
        value = match[0]
        if value == "/*":
            depth = 1
            while depth and (end := COMMENT.search(text, offset)) is not None:
                offset = end.end()
                depth += 1 if end[0] == "/*" else -1
            if depth:
                return
        elif not value.isspace() and not value.startswith("//"):
            yield value, match.start(), match.lastgroup


def rust_path_literal(token, kind):
    if kind == "raw":
        return token[token.index('"') + 1 : token.rindex('"')]
    if kind != "text":
        return None
    text = token[1:-1]

    def escaped(match):
        part = match[1]
        if part.startswith("x"):
            return chr(int(part[1:], 16))
        if part.startswith("u"):
            return chr(int(part[2:-1].replace("_", ""), 16))
        return ESCAPES.get(part, "")

    return ESCAPE.sub(escaped, text)


def source_imports(text):
    tokens = list(rust_tokens(text))
    for i, (symbol, offset, _) in enumerate(tokens):
        if symbol in ("include", "include_str", "include_bytes") and i + 3 < len(tokens):
            if tuple(token[0] for token in tokens[i + 1:i + 3]) in {
                ("!", "("), ("!", "["), ("!", "{")
            }:
                item, _, kind = tokens[i + 3]
                literal = rust_path_literal(item, kind)
                line = text.count("\n", 0, offset) + 1
                yield line, literal, symbol
        if i + 4 >= len(tokens):
            continue
        if tuple(token[0] for token in tokens[i:i + 2]) != ("#", "["):
            continue
        attr = tokens[i + 2][0]
        if attr not in ("path", "cfg_attr"):
            continue
        level = 1
        for j in range(i + 2, len(tokens) - 2):
            word, offset, _ = tokens[j]
            if word == "[":
                level += 1
            if word == "]":
                level -= 1
                if level == 0:
                    break
            if word == "path" and tokens[j + 1][0] == "=":
                token, _, kind = tokens[j + 2]
                literal = rust_path_literal(token, kind)
                if literal is not None:
                    yield text.count("\n", 0, offset) + 1, literal, "path"


def inspect(root):
    manifests = sorted((root / "crates").glob("*/Cargo.toml"))
    if not manifests:
        raise ValueError("no canonical crates found at crates/*/Cargo.toml")
    inputs, violations, documents = {}, [], {}
    root = root.resolve(strict=True)

    def label(path):
        return Path(os.path.relpath(path, root)).as_posix()

    def record(path):
        data = path.read_bytes()
        inputs[label(path)] = hashlib.sha256(data).hexdigest()
        return data

    def read(path):
        return record(path).decode("utf-8")

    def manifest(path):
        if path not in documents:
            documents[path] = tomllib.loads(read(path))
        return documents[path]

    def workspace_dependency(crate, doc, name):
        declared = doc.get("package", {}).get("workspace")
        if isinstance(declared, str):
            options = [(crate / declared).resolve() / "Cargo.toml"]
        else:
            options = [folder / "Cargo.toml" for folder in (crate, *crate.parents)
                       if folder.is_relative_to(root) and (folder / "Cargo.toml").is_file()]
        for candidate in options:
            workspace = manifest(candidate).get("workspace")
            if workspace is not None:
                resolved = workspace.get("dependencies", {}).get(name)
                if resolved is not None:
                    return candidate, resolved
                break
        raise ValueError(f"{label(crate)}: unresolved inherited dependency {name}")

    def resolved(base, value):
        # Cargo and Rust can receive Windows paths even when CI is running
        # on Unix. Normalize separators before checking traversal on either OS.
        if PureWindowsPath(value).is_absolute() and not Path(value).is_absolute():
            return None
        return (base / value.replace("\\", "/")).resolve()

    def is_legacy(path):
        return any(part.lower() in STAGING for part in Path(label(path)).parts)

    def add(kind, source, dest, detail):
        violations.append({"kind": kind, "source": label(source),
                           "target": label(dest) if isinstance(dest, Path) else dest,
                           "detail": detail})

    def dependency_tables(doc):
        yield doc
        yield from doc.get("target", {}).values()

    canonical = {cargo.parent for cargo in manifests
                 if cargo.resolve() == cargo and cargo.parent.resolve() == cargo.parent}
    for cargo in manifests:
        crate = cargo.parent
        if crate not in canonical:
            add("cross-crate-path-import", cargo, cargo.resolve(), "canonical crate uses a symlink")
            continue
        doc = manifest(cargo)
        for section in dependency_tables(doc):
            for kind in DEP_TABLES:
                for name, configured in section.get(kind, {}).items():
                    origin, dependency = cargo, configured
                    if isinstance(configured, dict) and configured.get("workspace") is True:
                        origin, dependency = workspace_dependency(crate, doc, name)
                    if isinstance(dependency, dict) and isinstance(raw := dependency.get("path"), str):
                        path = resolved(origin.parent, raw)
                        lexical = Path(os.path.abspath(origin.parent / raw.replace("\\", "/")))
                        if path is None or is_legacy(path) or is_legacy(lexical):
                            dest = path if path and is_legacy(path) else lexical if is_legacy(lexical) else raw
                            add("legacy-path-dependency", origin, dest, f"{label(cargo)} {kind}.{name}")
                        elif path not in canonical or lexical not in canonical:
                            add("noncanonical-path-dependency", origin, path,
                                f"{label(cargo)} {kind}.{name}")
        production = set((crate / "src").rglob("*.rs"))
        package = doc.get("package", {})
        build = package.get("build", "build.rs")
        if crate == root / "crates/relai-mcp" and (crate / "build.rs").is_file():
            # This fixed repository data input is read by the build script.
            # It is not an exception for outside-crate Rust imports.
            release_manifest = root / "release-manifest.json"
            if release_manifest.is_symlink() or not release_manifest.is_file():
                add("missing-release-metadata", cargo, release_manifest,
                    "relai-mcp requires the canonical repository release-manifest.json")
            else:
                record(release_manifest)
        declared = [doc.get("lib", {}), *doc.get("bin", [])]
        if isinstance(build, str) and ("build" in package or (crate / build).is_file()):
            declared.append({"path": build})
        for target in declared:
            if not isinstance(raw := target.get("path"), str):
                continue
            entry = resolved(crate, raw)
            if entry is None or not entry.is_relative_to(crate):
                add("cross-crate-path-import", cargo, entry or raw, "production target path")
            elif entry.is_file() and not entry.is_relative_to(crate / "src"):
                production.add(entry)
                production.update(path for path in entry.parent.rglob("*.rs")
                                  if not AUXILIARY.intersection(path.relative_to(crate).parts))
        pending, seen = sorted(production), set()
        while pending:
            source = pending.pop()
            if source in seen:
                continue
            seen.add(source)
            if not source.resolve().is_relative_to(crate):
                add("cross-crate-path-import", source, source.resolve(), "production source outside crate")
                continue
            for line, raw, form in source_imports(read(source)):
                if raw is None:
                    add("unresolved-source-include", source, "", f"line {line} ({form}!)")
                    continue
                path = resolved(source.parent, raw)
                if path is None or not path.is_relative_to(crate):
                    add("cross-crate-path-import", source, path or raw, f"line {line} ({form})")
                elif path.is_file():
                    if form in ("include_str", "include_bytes"):
                        record(path)
                    else:
                        pending.append(path)

    return {"schemaVersion": 1, "guard": "canonical-rust-dependency-closure", "passed": not violations,
            "checkedCanonicalCrates": [label(path.parent) for path in manifests],
            "inputsSha256": inputs, "violations": sorted(
                violations, key=lambda item: (item["source"], item["target"], item["detail"], item["kind"]))}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path.cwd())
    args = parser.parse_args()
    try:
        out = inspect(args.root.resolve(strict=True))
        print(json.dumps(out, sort_keys=True))
        return 0 if out["passed"] else 1
    except (OSError, ValueError, RuntimeError, TypeError) as error:
        print(f"canonical Rust closure check failed: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())

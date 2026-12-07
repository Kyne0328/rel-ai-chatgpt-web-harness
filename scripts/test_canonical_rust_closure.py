#!/usr/bin/env python3
"""Local synthetic tests; writes only temporary fixtures and executes no Rust."""
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().with_name("check-canonical-rust-closure.py")


class Closure(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        self.crate("one")
        self.crate("two")

    def put(self, path, text):
        file = self.root / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")

    def crate(self, name, extra=""):
        self.put(f"crates/{name}/Cargo.toml", f'[package]\nname = "{name}"\nversion = "0.1.0"\n{extra}')
        self.put(f"crates/{name}/src/lib.rs", "pub const VALUE: u8 = 0;\n")

    def check(self, code):
        proc = subprocess.run([sys.executable, "-B", SCRIPT, "--root", self.root],
                              capture_output=True, check=False, timeout=10, text=True)
        self.assertEqual(proc.returncode, code, proc.stderr or proc.stdout)
        return json.loads(proc.stdout)

    def test_allows_local_dependency_and_internal_non_default_module_path(self):
        self.crate("one", '[dependencies]\ntwo = { path = "../two" }\n')
        self.put("crates/one/src/lib.rs", '''
// #[path = "../../../rust-port/foo.rs"]
const SAMPLE: &str = r##" #[path = "../../two/src/lib.rs"] "##;
/* nested /* #[path = "../../two/src/lib.rs"] */ comment */
#[path = "folder/a.rs"]
mod renamed;
#[cfg_attr(unix, path = r#"folder/b.rs"#)]
mod conditional;
const ASSET: &str = include_str!("folder/example.txt");
''')
        self.put("crates/one/src/folder/a.rs", "pub const VALUE: i32 = 0;\n")
        self.put("crates/one/src/folder/b.rs", "pub const VALUE: i32 = 0;\n")
        self.put("crates/one/src/folder/example.txt", "synthetic asset\n")
        self.put("crates/one/tests/fixture.rs", '#[path = "../../two/src/lib.rs"]\nmod test_only;\n')
        report = self.check(0)
        self.assertTrue(report["passed"])
        self.assertEqual(report["checkedCanonicalCrates"], ["crates/one", "crates/two"])
        self.assertIn("crates/one/src/folder/a.rs", report["inputsSha256"])
        self.assertIn("crates/one/src/folder/example.txt", report["inputsSha256"])

    def test_rejects_legacy_paths_and_source_borrow_from_another_canonical_crate(self):
        self.crate("one", '''
[target.'cfg(unix)'.dependencies]
old = { path = "../../rust-port/backend/stage/app-service" }
[build-dependencies]
shared = { path = "../../staging/bridge" }
''')
        self.put("crates/one/src/lib.rs", '''
#[path = r#"../../two/src/lib.rs"#]
mod raw;
#[cfg_attr(
  unix,
  path = "../../../rust-port/backend/stage/legacy.rs"
)]
mod conditional;
#[doc = r#"#[path = "../../two/src/unrelated.rs"]"#]
fn docs() {}
''')
        report = self.check(1)
        self.assertEqual(
            {(row["kind"], row["target"]) for row in report["violations"]},
            {("legacy-path-dependency", "rust-port/backend/stage/app-service"),
             ("legacy-path-dependency", "staging/bridge"),
             ("cross-crate-path-import", "crates/two/src/lib.rs"),
             ("cross-crate-path-import", "rust-port/backend/stage/legacy.rs")},
        )

    def test_local_path_edges_cannot_delegate_to_unchecked_helpers_or_dynamic_includes(self):
        self.crate("one", '[dependencies]\nwrapper = { path = "../../helpers/shortcut" }\n')
        self.put("helpers/shortcut/Cargo.toml", '[package]\nname = "shortcut"\nversion = "0.1.0"\n')
        self.put("crates/one/src/lib.rs", '''
include!(r"../../two/src/lib.rs");
const DATA: &str = include_str!(concat!(env!("OUT_DIR"), "/fixture.txt"));
''')
        report = self.check(1)
        self.assertEqual({(row["kind"], row["target"]) for row in report["violations"]},
                         {("noncanonical-path-dependency", "helpers/shortcut"),
                          ("cross-crate-path-import", "crates/two/src/lib.rs"),
                          ("unresolved-source-include", "")})

    def test_checks_workspace_inheritance_and_unusual_target_location(self):
        self.put("Cargo.toml", '''
[workspace]
members = ["crates/one", "crates/two"]
[workspace.dependencies]
legacy = { path = "rust-port/stage/library" }
''')
        self.crate("one", '''
[dependencies]
legacy.workspace = true
[[bin]]
name = "one"
path = "../two/src/lib.rs"
''')
        report = self.check(1)
        self.assertIn("Cargo.toml", report["inputsSha256"])
        self.assertTrue(any(row["source"] == "Cargo.toml" and row["target"] == "rust-port/stage/library"
                            for row in report["violations"]))
        self.assertTrue(any(row["detail"] == "production target path" for row in report["violations"]))


if __name__ == "__main__":
    unittest.main()

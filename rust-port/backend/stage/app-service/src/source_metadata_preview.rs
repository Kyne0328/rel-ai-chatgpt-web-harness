//! Release 1.3.0 language descriptors and inventory-only JS/TS import hints.
//! Inputs are logical names and typed specifiers, not source code or workspace
//! paths. No files, dependency manifests, parser assets, or commands are opened.

use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

pub const MAX_FRAME: usize = 64 * 1024;
const MAX_OUTPUT: usize = 48 * 1024;
const MAX_PATHS: usize = 48;
const MAX_IMPORTS: usize = 32;
const MAX_NAME: usize = 240;
const PARSER_VERSION_1_3_0: u32 = 29;

struct Profile {
    language: &'static str,
    wasm: &'static str,
    extensions: &'static [&'static str],
    basenames: &'static [&'static str],
    resolver: Option<&'static str>,
}

// Provenance: Rel.AI MCP tag 1.3.0, pinned language registry
// (repository/intelligence/languages.js). These describe that release, not
// parsers or execution capabilities enabled in the Rust preview.
#[rustfmt::skip]
const PROFILES: &[Profile] = &[
    Profile { language: "ada", wasm: "tree-sitter-ada.wasm", extensions: &[".adb", ".ads", ".ada"], basenames: &[], resolver: None },
    Profile { language: "arduino", wasm: "tree-sitter-arduino.wasm", extensions: &[".ino"], basenames: &[], resolver: None },
    Profile { language: "astro", wasm: "tree-sitter-astro.wasm", extensions: &[".astro"], basenames: &[], resolver: None },
    Profile { language: "bash", wasm: "tree-sitter-bash.wasm", extensions: &[".sh", ".bash", ".zsh"], basenames: &[".bashrc", ".zshrc"], resolver: None },
    Profile { language: "c", wasm: "tree-sitter-c.wasm", extensions: &[".c", ".h"], basenames: &[], resolver: Some("c-family") },
    Profile { language: "csharp", wasm: "tree-sitter-c_sharp.wasm", extensions: &[".cs"], basenames: &[], resolver: Some("csharp") },
    Profile { language: "cpp", wasm: "tree-sitter-cpp.wasm", extensions: &[".cpp", ".cc", ".cxx", ".hpp", ".hh", ".hxx", ".ipp", ".tpp"], basenames: &[], resolver: Some("c-family") },
    Profile { language: "css", wasm: "tree-sitter-css.wasm", extensions: &[".css"], basenames: &[], resolver: None },
    Profile { language: "dart", wasm: "tree-sitter-dart.wasm", extensions: &[".dart"], basenames: &[], resolver: None },
    Profile { language: "elisp", wasm: "tree-sitter-elisp.wasm", extensions: &[".el"], basenames: &[], resolver: None },
    Profile { language: "elixir", wasm: "tree-sitter-elixir.wasm", extensions: &[".ex", ".exs"], basenames: &[], resolver: None },
    Profile { language: "elm", wasm: "tree-sitter-elm.wasm", extensions: &[".elm"], basenames: &[], resolver: None },
    Profile { language: "embedded_template", wasm: "tree-sitter-embedded_template.wasm", extensions: &[".erb"], basenames: &[], resolver: None },
    Profile { language: "go", wasm: "tree-sitter-go.wasm", extensions: &[".go"], basenames: &[], resolver: Some("go") },
    Profile { language: "html", wasm: "tree-sitter-html.wasm", extensions: &[".html", ".htm"], basenames: &[], resolver: None },
    Profile { language: "hcl", wasm: "tree-sitter-hcl.wasm", extensions: &[".hcl"], basenames: &[], resolver: None },
    Profile { language: "java", wasm: "tree-sitter-java.wasm", extensions: &[".java"], basenames: &[], resolver: Some("java") },
    Profile { language: "javascript", wasm: "tree-sitter-javascript.wasm", extensions: &[".js", ".jsx", ".mjs", ".cjs"], basenames: &[], resolver: Some("javascript-typescript") },
    Profile { language: "json", wasm: "tree-sitter-json.wasm", extensions: &[".json"], basenames: &[], resolver: None },
    Profile { language: "kotlin", wasm: "tree-sitter-kotlin.wasm", extensions: &[".kt", ".kts"], basenames: &[], resolver: Some("kotlin") },
    Profile { language: "lua", wasm: "tree-sitter-lua.wasm", extensions: &[".lua"], basenames: &[], resolver: None },
    Profile { language: "objc", wasm: "tree-sitter-objc.wasm", extensions: &[".m", ".mm"], basenames: &[], resolver: None },
    Profile { language: "ocaml", wasm: "tree-sitter-ocaml.wasm", extensions: &[".ml", ".mli"], basenames: &[], resolver: None },
    Profile { language: "php", wasm: "tree-sitter-php.wasm", extensions: &[".php", ".phtml"], basenames: &[], resolver: Some("php") },
    Profile { language: "python", wasm: "tree-sitter-python.wasm", extensions: &[".py", ".pyi"], basenames: &[], resolver: Some("python") },
    Profile { language: "ql", wasm: "tree-sitter-ql.wasm", extensions: &[".ql", ".qll"], basenames: &[], resolver: None },
    Profile { language: "rescript", wasm: "tree-sitter-rescript.wasm", extensions: &[".res", ".resi"], basenames: &[], resolver: None },
    Profile { language: "ruby", wasm: "tree-sitter-ruby.wasm", extensions: &[".rb", ".rake", ".gemspec"], basenames: &["gemfile", "rakefile"], resolver: Some("ruby") },
    Profile { language: "rust", wasm: "tree-sitter-rust.wasm", extensions: &[".rs"], basenames: &[], resolver: Some("rust") },
    Profile { language: "scala", wasm: "tree-sitter-scala.wasm", extensions: &[".scala", ".sc"], basenames: &[], resolver: None },
    Profile { language: "solidity", wasm: "tree-sitter-solidity.wasm", extensions: &[".sol"], basenames: &[], resolver: None },
    Profile { language: "swift", wasm: "tree-sitter-swift.wasm", extensions: &[".swift"], basenames: &[], resolver: None },
    Profile { language: "terraform", wasm: "tree-sitter-terraform.wasm", extensions: &[".tf", ".tfvars"], basenames: &[], resolver: None },
    Profile { language: "systemrdl", wasm: "tree-sitter-systemrdl.wasm", extensions: &[".rdl"], basenames: &[], resolver: None },
    Profile { language: "tlaplus", wasm: "tree-sitter-tlaplus.wasm", extensions: &[".tla"], basenames: &[], resolver: None },
    Profile { language: "toml", wasm: "tree-sitter-toml.wasm", extensions: &[".toml"], basenames: &[], resolver: None },
    Profile { language: "tsx", wasm: "tree-sitter-tsx.wasm", extensions: &[".tsx"], basenames: &[], resolver: Some("javascript-typescript") },
    Profile { language: "typescript", wasm: "tree-sitter-typescript.wasm", extensions: &[".ts", ".mts", ".cts"], basenames: &[], resolver: Some("javascript-typescript") },
    Profile { language: "vue", wasm: "tree-sitter-vue.wasm", extensions: &[".vue"], basenames: &[], resolver: None },
    Profile { language: "yaml", wasm: "tree-sitter-yaml.wasm", extensions: &[".yaml", ".yml"], basenames: &[], resolver: None },
    Profile { language: "sql", wasm: "tree-sitter-sql.wasm", extensions: &[".sql"], basenames: &[], resolver: None },
    Profile { language: "powershell", wasm: "tree-sitter-powershell.wasm", extensions: &[".ps1", ".psm1", ".psd1"], basenames: &[], resolver: None },
    Profile { language: "markdown", wasm: "tree-sitter-markdown.wasm", extensions: &[".md", ".markdown", ".mdx"], basenames: &[], resolver: None },
    Profile { language: "dockerfile", wasm: "tree-sitter-dockerfile.wasm", extensions: &[".dockerfile"], basenames: &["dockerfile"], resolver: None },
    Profile { language: "graphql", wasm: "tree-sitter-graphql.wasm", extensions: &[".graphql", ".gql"], basenames: &[], resolver: None },
    Profile { language: "protobuf", wasm: "tree-sitter-proto.wasm", extensions: &[".proto"], basenames: &[], resolver: None },
    Profile { language: "r", wasm: "tree-sitter-r.wasm", extensions: &[".r"], basenames: &[], resolver: None },
    Profile { language: "assembly", wasm: "tree-sitter-asm.wasm", extensions: &[".asm", ".s"], basenames: &[], resolver: None },
    Profile { language: "gdscript", wasm: "tree-sitter-gdscript.wasm", extensions: &[".gd"], basenames: &[], resolver: None },
    Profile { language: "nix", wasm: "tree-sitter-nix.wasm", extensions: &[".nix"], basenames: &[], resolver: None },
    Profile { language: "haskell", wasm: "tree-sitter-haskell.wasm", extensions: &[".hs", ".lhs"], basenames: &[], resolver: None },
    Profile { language: "julia", wasm: "tree-sitter-julia.wasm", extensions: &[".jl"], basenames: &[], resolver: None },
    Profile { language: "clojure", wasm: "tree-sitter-clojure.wasm", extensions: &[".clj", ".cljs", ".cljc", ".edn"], basenames: &[], resolver: None },
    Profile { language: "cmake", wasm: "tree-sitter-cmake.wasm", extensions: &[".cmake"], basenames: &["cmakelists.txt"], resolver: None },
    Profile { language: "commonlisp", wasm: "tree-sitter-commonlisp.wasm", extensions: &[".lisp", ".lsp", ".cl"], basenames: &[], resolver: None },
    Profile { language: "cuda", wasm: "tree-sitter-cuda.wasm", extensions: &[".cu", ".cuh"], basenames: &[], resolver: None },
    Profile { language: "d", wasm: "tree-sitter-d.wasm", extensions: &[".d"], basenames: &[], resolver: None },
    Profile { language: "erlang", wasm: "tree-sitter-erlang.wasm", extensions: &[".erl", ".hrl"], basenames: &[], resolver: None },
    Profile { language: "fortran", wasm: "tree-sitter-fortran.wasm", extensions: &[".f", ".for", ".f77", ".f90", ".f95", ".f03", ".f08"], basenames: &[], resolver: None },
    Profile { language: "gleam", wasm: "tree-sitter-gleam.wasm", extensions: &[".gleam"], basenames: &[], resolver: None },
    Profile { language: "glsl", wasm: "tree-sitter-glsl.wasm", extensions: &[".glsl", ".vert", ".frag", ".geom", ".tesc", ".tese", ".comp"], basenames: &[], resolver: None },
    Profile { language: "groovy", wasm: "tree-sitter-groovy.wasm", extensions: &[".groovy", ".gradle"], basenames: &[], resolver: None },
    Profile { language: "latex", wasm: "tree-sitter-latex.wasm", extensions: &[".tex", ".sty", ".cls"], basenames: &[], resolver: None },
    Profile { language: "make", wasm: "tree-sitter-make.wasm", extensions: &[".mk"], basenames: &["makefile", "gnumakefile"], resolver: None },
    Profile { language: "nginx", wasm: "tree-sitter-nginx.wasm", extensions: &[], basenames: &["nginx.conf"], resolver: None },
    Profile { language: "nim", wasm: "tree-sitter-nim.wasm", extensions: &[".nim", ".nims"], basenames: &[], resolver: None },
    Profile { language: "perl", wasm: "tree-sitter-perl.wasm", extensions: &[".pl", ".pm", ".t"], basenames: &[], resolver: None },
    Profile { language: "prisma", wasm: "tree-sitter-prisma.wasm", extensions: &[".prisma"], basenames: &[], resolver: None },
    Profile { language: "qmljs", wasm: "tree-sitter-qmljs.wasm", extensions: &[".qml"], basenames: &[], resolver: None },
    Profile { language: "racket", wasm: "tree-sitter-racket.wasm", extensions: &[".rkt", ".rktl"], basenames: &[], resolver: None },
    Profile { language: "razor", wasm: "tree-sitter-razor.wasm", extensions: &[".razor", ".cshtml"], basenames: &[], resolver: None },
    Profile { language: "scheme", wasm: "tree-sitter-scheme.wasm", extensions: &[".scm", ".ss"], basenames: &[], resolver: None },
    Profile { language: "svelte", wasm: "tree-sitter-svelte.wasm", extensions: &[".svelte"], basenames: &[], resolver: None },
    Profile { language: "templ", wasm: "tree-sitter-templ.wasm", extensions: &[".templ"], basenames: &[], resolver: None },
    Profile { language: "typst", wasm: "tree-sitter-typst.wasm", extensions: &[".typ"], basenames: &[], resolver: None },
    Profile { language: "vim", wasm: "tree-sitter-vim.wasm", extensions: &[".vim"], basenames: &[".vimrc", "vimrc"], resolver: None },
    Profile { language: "xml", wasm: "tree-sitter-xml.wasm", extensions: &[".xml", ".xsd", ".xsl", ".xslt"], basenames: &[], resolver: None },
    Profile { language: "zig", wasm: "tree-sitter-zig.wasm", extensions: &[".zig"], basenames: &[], resolver: None },
];

fn extname(leaf: &str) -> &str {
    // Input paths have already excluded "." and "..". A single leading dot
    // is a dotfile, not an extension, matching the released POSIX basename.
    match leaf.rfind('.') {
        Some(i) if i > 0 => &leaf[i..],
        _ => "",
    }
}

fn profile_for(path: &str) -> Option<&'static Profile> {
    let lower = path.to_lowercase();
    let leaf = lower.rsplit('/').next().unwrap_or_default();
    PROFILES
        .iter()
        .find(|item| item.basenames.contains(&leaf))
        .or_else(|| {
            PROFILES
                .iter()
                .find(|item| item.extensions.contains(&extname(leaf)))
        })
}

fn is_test_path(path: &str) -> bool {
    let lower = path.to_lowercase();
    let mut parts = lower.rsplit('/');
    let leaf = parts.next().unwrap_or_default();
    parts.any(|part| matches!(part, "test" | "tests" | "__tests__"))
        || leaf
            .split(['.', '_', '-'])
            .any(|word| matches!(word, "test" | "spec"))
}

fn logical_name(value: &Value) -> Result<String, &'static str> {
    let raw = value
        .as_str()
        .filter(|path| {
            !path.is_empty()
                && path.len() <= MAX_NAME
                && !path.contains(':')
                && !path.chars().any(char::is_control)
        })
        .ok_or("Expected a bounded logical path.")?;
    let path = raw.replace('\\', "/");
    if path.split('/').any(|part| {
        part.is_empty() || matches!(part, "." | "..") || part.eq_ignore_ascii_case(".git")
    }) {
        return Err("Expected a relative logical path without traversal.");
    }
    Ok(path)
}

fn variant(name: &str) -> Value {
    let profile = profile_for(name);
    let language = profile.map_or("text", |p| p.language);
    let resolver = profile.and_then(|p| p.resolver);
    let parser = profile.map(|p| p.wasm);
    let asset = profile.map(|p| {
        json!({"path":format!("vendor/tree-sitter/{}/{}",p.language,p.wasm),
        "provider":"vendored-tree-sitter-wasm"})
    });
    json!({
        "path":name,"language":language,"test":is_test_path(name),
        "releaseCapabilities":{
            "language":language,"structural":profile.is_some(),"parser":parser,"resolver":resolver,
            "resolution":if resolver.is_some(){"enhanced"}else if profile.is_some(){"structural"}else{"lexical"},
        },
        "releaseParserAsset":asset,
    })
}

const TARGET_EXTENSIONS: &[&str] = &[
    ".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".py", ".go", ".rs", ".java", ".kt", ".cs", ".c",
    ".cpp", ".cc", ".cxx", ".h", ".hpp", ".hh", ".rb", ".php", ".vue", ".json",
];

fn strip_known_ext(path: &str) -> &str {
    let Some(index) = path.rfind('.') else {
        return path;
    };
    if TARGET_EXTENSIONS
        .iter()
        .any(|ext| ext.eq_ignore_ascii_case(&path[index..]))
    {
        &path[..index]
    } else {
        path
    }
}

fn remember<'a>(index: &mut HashMap<String, Option<&'a str>>, key: String, value: &'a str) {
    if key.is_empty() {
        return;
    }
    index
        .entry(key)
        .and_modify(|current| {
            if current.is_some_and(|previous| previous != value) {
                *current = None
            }
        })
        .or_insert(Some(value));
}

struct Inventory<'a> {
    direct: HashSet<&'a str>,
    suffix: HashMap<String, Option<&'a str>>,
    directory: HashMap<String, Option<&'a str>>,
}

impl<'a> Inventory<'a> {
    fn new(paths: &'a [String]) -> Self {
        let mut set = Self {
            direct: HashSet::new(),
            suffix: HashMap::new(),
            directory: HashMap::new(),
        };
        for name in paths {
            let path = name.as_str();
            set.direct.insert(path);
            if let Some((dir, _)) = path.rsplit_once('/') {
                remember(&mut set.directory, dir.into(), path);
            }
            let no_ext = strip_known_ext(path);
            remember(&mut set.suffix, path.into(), path);
            remember(&mut set.suffix, no_ext.into(), path);
            let parts: Vec<_> = no_ext.split('/').filter(|s| !s.is_empty()).collect();
            if parts.last() == Some(&"index") && parts.len() > 1 {
                remember(&mut set.suffix, parts[..parts.len() - 1].join("/"), path);
            }
            for i in 0..parts.len() {
                remember(&mut set.suffix, parts[i..].join("/"), path);
            }
        }
        set
    }

    fn candidate(&self, base: &str) -> Option<&'a str> {
        self.direct
            .get(base)
            .copied()
            .or_else(|| self.suffix.get(base).copied().flatten())
    }

    fn target(&self, base: &str) -> Option<&'a str> {
        if base.is_empty() {
            return None;
        }
        let short = strip_known_ext(base);
        self.candidate(base)
            .or_else(|| self.candidate(short))
            .or_else(|| {
                TARGET_EXTENSIONS
                    .iter()
                    .find_map(|ext| self.candidate(&format!("{short}{ext}")))
            })
            .or_else(|| {
                TARGET_EXTENSIONS
                    .iter()
                    .find_map(|ext| self.candidate(&join(short, &format!("index{ext}"))))
            })
            .or_else(|| self.candidate(&join(short, "__init__.py")))
            .or_else(|| self.directory.get(short).copied().flatten())
    }
}

fn join(dir: &str, leaf: &str) -> String {
    if dir == "." || dir.is_empty() {
        leaf.to_owned()
    } else {
        format!("{dir}/{leaf}")
    }
}

fn import_name(input: &Value) -> Result<String, &'static str> {
    let value = input
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= MAX_NAME)
        .ok_or("Expected a bounded typed import specifier.")?;
    let clean = value.replace('\\', "/");
    if clean.starts_with('/')
        || !clean
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || b"_.-/@#+".contains(&ch))
    {
        return Err("Expected a local relative or bare package specifier.");
    }
    Ok(clean)
}

fn relative_base(source: &str, specifier: &str) -> Result<String, &'static str> {
    let mut stack: Vec<_> = source
        .rsplit_once('/')
        .map(|(dir, _)| dir.split('/').collect())
        .unwrap_or_default();
    for part in specifier.split('/') {
        match part {
            "" | "." => (),
            ".." => {
                if stack.pop().is_none() {
                    return Err("Relative import exits the supplied logical path root.");
                }
            }
            rest if rest.eq_ignore_ascii_case(".git") => {
                return Err("Git metadata is not part of the logical inventory.");
            }
            rest => stack.push(rest),
        }
    }
    Ok(if stack.is_empty() {
        // POSIX join preserves a trailing slash at the logical root. The
        // release removes the resulting "./" completely, but "." can select
        // a top-level index file.
        if specifier.ends_with('/') {
            String::new()
        } else {
            ".".into()
        }
    } else {
        stack.join("/")
    })
}

pub fn preview(input: &Value) -> Result<Value, &'static str> {
    let fields = input
        .as_object()
        .filter(|m| {
            m.keys()
                .all(|key| matches!(key.as_str(), "paths" | "imports"))
        })
        .ok_or("Only logical path and import metadata is accepted.")?;
    let paths = fields
        .get("paths")
        .and_then(Value::as_array)
        .filter(|p| (1..=MAX_PATHS).contains(&p.len()))
        .ok_or("Expected one to 48 logical paths.")?
        .iter()
        .map(logical_name)
        .collect::<Result<Vec<_>, _>>()?;
    if paths.iter().collect::<HashSet<_>>().len() != paths.len() {
        return Err("Duplicate logical path.");
    }
    let inventory = Inventory::new(&paths);
    let mut links = vec![];
    if let Some(imports) = fields.get("imports") {
        let imports = imports
            .as_array()
            .filter(|l| l.len() <= MAX_IMPORTS)
            .ok_or("Expected at most 32 typed import records.")?;
        let mut seen = HashSet::new();
        for entry in imports {
            let row = entry
                .as_object()
                .filter(|m| m.len() == 2)
                .ok_or("Expected source and specifier only.")?;
            let source = logical_name(row.get("source").ok_or("Expected an import source.")?)?;
            if !inventory.direct.contains(source.as_str()) {
                return Err("Import source is not in the supplied logical inventory.");
            }
            if !profile_for(&source)
                .is_some_and(|p| matches!(p.language, "javascript" | "typescript" | "tsx"))
            {
                return Err("Import hints are scoped to JavaScript, TypeScript and TSX sources.");
            }
            let specifier = import_name(
                row.get("specifier")
                    .ok_or("Expected an import specifier.")?,
            )?;
            if !seen.insert((source.clone(), specifier.clone())) {
                return Err("Duplicate import metadata.");
            }
            let target = if specifier.starts_with('.') {
                inventory.target(&relative_base(&source, &specifier)?)
            } else {
                // The released JS/TS/TSX resolver does not treat bare package
                // or alias specifiers as workspace paths.
                None
            };
            links.push(json!({"source":source,"specifier":specifier,"targetPath":target}));
        }
    }
    let result = json!({
        "ok":true,"scope":"providedLogicalMetadata","releaseParserVersion":PARSER_VERSION_1_3_0,
        "parsedSource":false,"installedParsersVerified":false,"completeRepositoryEvidence":false,
        "importTargetPolicy":"releaseLocalRelativeHints","runtimeModuleResolution":false,
        "classifications":paths.iter().map(|path|variant(path)).collect::<Vec<_>>(),"importTargets":links,
    });
    if serde_json::to_vec(&result)
        .map_err(|_| "Metadata could not be encoded.")?
        .len()
        > MAX_OUTPUT
    {
        return Err("Metadata response exceeds 48 KiB.");
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_hints_require_complete_bounded_input_without_traversal() {
        for value in [
            json!({"paths":["src/main.ts"],"imports":[{"source":"src/main.ts","specifier":"../../outside"}]}),
            json!({"paths":["src/main.ts"],"imports":[{"source":"src/main.ts","specifier":"./.git/config"}]}),
            json!({"paths":["src/main.ts"],"imports":[{"source":"src/unknown.ts","specifier":"./main"}]}),
            json!({"paths":["src/main.py"],"imports":[{"source":"src/main.py","specifier":"./main"}]}),
            json!({"paths":["src/main.ts"],"source":"private body"}),
        ] {
            assert!(preview(&value).is_err());
        }
    }

    #[test]
    fn classification_and_target_precedence_do_not_claim_parsing_or_resolution() {
        let value=preview(&json!({"paths":["src/main.ts","src/target.js","src/target.ts",".BASHRC","TESTS/tracks.PY","src/.rs"],
            "imports":[{"source":"src/main.ts","specifier":"./target"},{"source":"src/main.ts","specifier":"./target.ts"}]})).unwrap();
        assert_eq!(value["importTargets"][0]["targetPath"], "src/target.js");
        assert_eq!(value["importTargets"][1]["targetPath"], "src/target.ts");
        assert_eq!(value["classifications"][3]["language"], "bash");
        assert_eq!(value["classifications"][4]["test"], true);
        assert_eq!(value["classifications"][5]["language"], "text");
        assert_eq!(value["parsedSource"], false);
        assert_eq!(value["runtimeModuleResolution"], false);
    }
}

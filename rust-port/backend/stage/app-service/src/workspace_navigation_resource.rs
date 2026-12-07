//! The released Tree and Inspect resource names, scoped to immutable exact
//! file-grant observations. No directory observations, source reads, or lookups.
//! Profile retains its previous wire payload and its fixed-manifest authority.
use super::{eligible_alias, profile, profile_payload, resource_body, tool};
use crate::released_read::{MAX_TEXT_PER_CALL, ordinary_navigation_label};
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::{BTreeMap, BTreeSet}};

const MAX_GRANT: usize = 100;
const EXACT_READ_CAP: u64 = MAX_TEXT_PER_CALL as u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Resource {
    Inspect,
    Profile,
    Tree,
}

impl Resource {
    fn suffix(self) -> &'static str {
        match self {
            Self::Inspect => "inspect",
            Self::Profile => "profile",
            Self::Tree => "tree",
        }
    }

    fn uri(self, alias: &str) -> String {
        format!(
            "relai://workspace/{}/{}",
            alias.replace(' ', "%20"),
            self.suffix()
        )
    }

    pub(crate) fn unexpected_arguments(self) -> &'static str {
        if self == Self::Profile {
            "Unexpected workspace profile arguments."
        } else {
            "Unexpected workspace navigation resource arguments."
        }
    }

    pub(crate) fn unavailable(self) -> &'static str {
        if self == Self::Profile {
            "Selected workspace manifest metadata unavailable."
        } else {
            "Selected workspace navigation metadata unavailable."
        }
    }

    fn descriptor(self, alias: &str, paths: &BTreeSet<String>) -> Option<Value> {
        if self == Self::Profile {
            return tool(alias, paths);
        }
        let (label, description) = match self {
            Self::Inspect => (
                "Inspect",
                "Combined granted manifest profile and stable ordinary file labels. Not a complete workspace inspection.",
            ),
            Self::Tree => (
                "Tree",
                "Stable ordinary file labels in the explicit grant only. No directory scan, source reads, or complete workspace inventory.",
            ),
            Self::Profile => unreachable!("uses existing profile descriptor"),
        };
        Some(
            json!({"uri":self.uri(alias),"name":format!("Workspace {alias} {label}"),
            "description":description,"mimeType":"application/json"}),
        )
    }
}

// The release walks sorted siblings depth-first with its default en-US
// collator. Sorting is display-only, after observing each eligible exact
// label; never use these ranks to grant, locate or open files.
fn sort_release_tree_labels(files: &mut [&String]) {
    if !files.iter().all(|path| {
        path.bytes().all(|byte| byte == b' ' || byte.is_ascii_graphic())
            && path.split('/').all(|part| !part.starts_with(' ') && !part.ends_with(' '))
    }) {
        return;
    }

    // Pinned release English primary weights on printable ASCII. Punctuation
    // is significant and precedes digits/letters. Some bytes in the table
    // cannot be admitted by the existing label policy; this does not change it.
    const RANK: [u8; 128] = {
        let mut ranks = [0; 128];
        let mut byte = 0;
        while byte < ranks.len() {
            ranks[byte] = (byte as u8).to_ascii_lowercase();
            byte += 1;
        }
        let punctuation = br###" _-,;:!?.'"()[]{}@*/\&#%`^+<=>|~$"###;
        let mut index = 0;
        while index < punctuation.len() {
            ranks[punctuation[index] as usize] = index as u8;
            index += 1;
        }
        ranks
    };
    let primary = |byte: u8| RANK[byte as usize];

    files.sort_by(|left, right| {
        let (mut left, mut right) = (left.split('/'), right.split('/'));
        loop {
            match (left.next(), right.next()) {
                (Some(left), Some(right)) => {
                    let order = left.bytes().map(primary).cmp(right.bytes().map(primary))
                        // For case-only ties on one directory component the
                        // stock walker traverses the lower-case entry first.
                        .then_with(|| right.cmp(left));
                    if order != Ordering::Equal {
                        break order;
                    }
                }
                (None, Some(_)) => break Ordering::Less,
                (Some(_), None) => break Ordering::Greater,
                (None, None) => break Ordering::Equal,
            }
        }
    });
}

// Catalog names and read admission share the exact same eligibility checks.
fn available(alias: &str, paths: &BTreeSet<String>) -> Vec<Resource> {
    if !eligible_alias(alias) || !(1..=MAX_GRANT).contains(&paths.len()) {
        return Vec::new();
    }
    let mut modes = Vec::new();
    if super::uri(alias, paths).is_some() {
        modes.extend([Resource::Inspect, Resource::Profile]);
    }
    if paths.iter().any(|p| ordinary_navigation_label(p)) {
        modes.push(Resource::Tree);
    }
    modes
}

// Only descriptor fields used by the released resources/list wire. The
// surrounding result still has the existing cache policy.
pub(crate) fn catalog(alias: &str, paths: &BTreeSet<String>) -> Vec<Value> {
    available(alias, paths)
        .into_iter()
        .filter_map(|mode| mode.descriptor(alias, paths))
        .collect()
}

pub(crate) fn resource_for_uri(
    alias: &str,
    paths: &BTreeSet<String>,
    requested: &str,
) -> Option<Resource> {
    available(alias, paths)
        .into_iter()
        .find(|mode| mode.uri(alias) == requested)
}

pub(crate) fn read(
    alias: &str,
    paths: &BTreeSet<String>,
    requested: &str,
    mut observe: impl FnMut(&str) -> Option<u64>,
) -> Option<Value> {
    let mode = resource_for_uri(alias, paths, requested)?;
    if mode == Resource::Profile {
        return profile(alias, paths, requested, |p| observe(p).is_some());
    }
    // In combined Inspect, each exact file descriptor is observed at most once.
    // Memoization records absence, too; no raw errors, hashes or sizes are exposed.
    let mut seen = BTreeMap::<String, Option<u64>>::new();
    let mut stable_length = |p: &str| -> Option<u64> {
        if !paths.contains(p) || !ordinary_navigation_label(p) {
            return None;
        }
        *seen.entry(p.to_owned()).or_insert_with(|| observe(p))
    };
    let nested_profile = if mode == Resource::Inspect {
        profile_payload(alias, paths, |p| stable_length(p).is_some())
    } else {
        None
    };
    let mut unavailable = 0;
    let mut files = Vec::new();
    for path in paths.iter().filter(|p| ordinary_navigation_label(p)) {
        match stable_length(path) {
            Some(bytes) if bytes <= EXACT_READ_CAP => files.push(path),
            _ => unavailable += 1,
        }
    }
    sort_release_tree_labels(&mut files);
    // Tagged Tree uses an 800-entry request budget. The existing grant has
    // at most 100 exact files, and no second source; the resource cannot reach
    // the stock cap. Unknown or excluded rows are not truncation or completion.
    let tree = json!({
        "fileCount":files.len(),"files":files,"skipped":[],"truncated":false,
        "unavailableFiles":unavailable,"coverage":"explicitFileGrantMetadata",
        "complete":false,"notInspected":["directoryContents","fileContents","textEncoding","workspaceCollectionPolicy"],
        "cache":{"ttlMs":0,"cacheScope":"private"}
    });
    let payload = if mode == Resource::Inspect {
        if nested_profile.is_none() && files.is_empty() {
            return None;
        }
        // A stale manifest cannot withhold already-observed Tree labels.
        // Preserve the partial profile shape without asserting absence.
        let profile = nested_profile.unwrap_or_else(|| json!({
            "workspace":alias,"manifests":[],"hints":[],
            "availability":"unavailable","coverage":"explicitFixedManifestGrant",
            "completeWorkspaceProfile":false,"hintScope":"observedGrantedManifestNames",
            "notInspected":["workspaceTree","ungrantedFiles","manifestContents","commands","instructions"],
            "cache":{"ttlMs":0,"cacheScope":"private"}
        }));
        json!({"ok":true,"workspace":alias,"profile":profile,"tree":tree,
            "coverage":"explicitFileGrantMetadata","complete":false,
            "notInspected":["repositoryRoot","projectInstructions","requiredFlow","operationJournal","commandDiscovery"],
            "cache":{"ttlMs":0,"cacheScope":"private"}})
    } else {
        let mut tree = tree;
        tree["workspace"] = json!(alias);
        tree
    };
    resource_body(requested, payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(values: &[&str]) -> BTreeSet<String> {
        values.iter().map(|p| (*p).to_owned()).collect()
    }
    fn decode(reply: &Value) -> Value {
        serde_json::from_str(reply["contents"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn catalog_and_exact_uri_share_the_grant() {
        let paths = fixture(&["Cargo.toml", "docs/readme.md", ".env", "src/.relai/private"]);
        let alias = "Local Notes";
        let catalog = catalog(alias, &paths);
        let mut names = Vec::new();
        for kind in [Resource::Inspect, Resource::Profile, Resource::Tree] {
            let uri = kind.uri(alias);
            names.push(uri.clone());
            assert_eq!(resource_for_uri(alias, &paths, &uri), Some(kind));
        }
        assert_eq!(
            names,
            [
                "relai://workspace/Local%20Notes/inspect",
                "relai://workspace/Local%20Notes/profile",
                "relai://workspace/Local%20Notes/tree"
            ],
        );
        assert_eq!(
            catalog
                .iter()
                .map(|v| v["uri"].as_str().unwrap())
                .collect::<Vec<_>>(),
            names
        );
        for bad in [
            "relai://workspace/Other/tree",
            "relai://workspace/%4cocal%20Notes/tree",
            "relai://workspace/Local Notes/tree",
            "relai://workspace/Local%20Notes//tree",
            "relai://workspace/Local%20Notes/tree/",
            "relai://workspace/Local%20Notes/tree?root=off",
            "relai://workspace/Local%20Notes/tree#fragment",
            "relai://workspace/Local%20Notes/%2etree",
            "file:///etc/passwd",
        ] {
            assert!(read(alias, &paths, bad, |_| panic!("foreign URI was observed")).is_none());
        }
    }

    #[test]
    fn catalog_uses_the_released_descriptor_keys_for_each_scoped_row() {
        let keys = ["description", "mimeType", "name", "uri"];
        for (labels, count) in [
            (&["package.json", "README.md"][..], 3),
            (&["README.md"][..], 1),
            (&[][..], 0),
        ] {
            let rows = catalog("alpha-demo", &fixture(labels));
            assert_eq!(rows.len(), count);
            for row in rows {
                let names: Vec<_> = row
                    .as_object()
                    .unwrap()
                    .keys()
                    .map(String::as_str)
                    .collect();
                assert_eq!(names, keys);
                assert_eq!(row["mimeType"], "application/json");
            }
        }
    }

    #[test]
    fn one_scoped_observation_per_eligible_member_and_matching_nested_views() {
        let alias = "demo";
        let paths = fixture(&[
            "Cargo.toml",
            "README.md",
            "docs/missing.md",
            "docs/large.md",
            "docs/.codex/private.txt",
            "docs/.aws/profile",
            "src/.env",
        ]);
        let mut observed = Vec::new();
        let mut confirm = |p: &str| {
            observed.push(p.to_owned());
            match p {
                "Cargo.toml" | "README.md" => Some(64),
                "docs/missing.md" => None,
                "docs/large.md" => Some(EXACT_READ_CAP + 1),
                _ => panic!("protected or ungranted label was observed"),
            }
        };
        let tree = decode(&read(alias, &paths, &Resource::Tree.uri(alias), &mut confirm).unwrap());
        let profile =
            decode(&read(alias, &paths, &Resource::Profile.uri(alias), &mut confirm).unwrap());
        observed.clear();
        let mut confirm = |p: &str| {
            observed.push(p.to_owned());
            match p {
                "Cargo.toml" | "README.md" => Some(64),
                "docs/missing.md" => None,
                "docs/large.md" => Some(EXACT_READ_CAP + 1),
                _ => panic!("protected or ungranted label was observed"),
            }
        };
        let inspect_uri = Resource::Inspect.uri(alias);
        let wire = read(alias, &paths, &inspect_uri, &mut confirm).unwrap();
        assert_eq!(
            observed,
            [
                "Cargo.toml",
                "README.md",
                "docs/large.md",
                "docs/missing.md"
            ]
        );
        assert_eq!(wire["contents"][0]["uri"], inspect_uri);
        assert_eq!(wire["contents"][0]["mimeType"], "application/json");
        let inspect = decode(&wire);
        let mut nested = inspect["tree"].clone();
        nested["workspace"] = json!(alias);
        assert_eq!(nested, tree);
        assert_eq!(inspect["profile"], profile);
        assert_eq!(inspect["tree"]["files"], json!(["Cargo.toml", "README.md"]));
        assert_eq!(inspect["tree"]["unavailableFiles"], 2);
        assert_eq!(inspect["tree"]["truncated"], false);
        assert_eq!(inspect["tree"]["complete"], false);
        assert_eq!(inspect["complete"], false);
        assert_eq!(inspect["profile"]["hints"], json!(["Rust project"]));
        for removed in [
            "root",
            "projectInstructions",
            "requiredFlow",
            "operationJournal",
            "discoveredCommands",
        ] {
            assert!(inspect.get(removed).is_none());
        }
        for removed in [
            "docs/.codex",
            "docs/.aws",
            "src/.env",
            "docs/missing.md",
            "docs/large.md",
        ] {
            assert!(!wire.to_string().contains(removed));
        }
    }

    #[test]
    fn tree_and_inspect_sort_only_observed_labels_in_vetted_release_order() {
        let labels = fixture(&[
            "b-notes.md", "Alpha/Second.md", "a_1.md", "a-1.md", "a.1.md",
            "A.md", "a.md", "a10.md", "a2.md", "B-notes.md", "Cargo.toml",
            "Alpha/first.md", "alpha/First.md", "docs/part-2.md", "docs/Part-2.md",
            "docs/part_1.md", "docs/part.1.md", "z.md",
        ]);
        let expected = json!([
            "a_1.md", "a-1.md", "a.1.md", "a.md", "A.md", "a10.md", "a2.md",
            "alpha/First.md", "Alpha/first.md", "Alpha/Second.md", "b-notes.md",
            "B-notes.md", "Cargo.toml", "docs/part_1.md", "docs/part-2.md",
            "docs/Part-2.md", "docs/part.1.md", "z.md",
        ]);
        let mut observations = Vec::new();
        let tree = decode(&read("demo", &labels, &Resource::Tree.uri("demo"), |label| {
            observations.push(label.to_owned());
            Some(32)
        }).unwrap());
        assert_eq!(observations, labels.iter().cloned().collect::<Vec<_>>());
        let inspect = decode(&read("demo", &labels, &Resource::Inspect.uri("demo"), |_| Some(32)).unwrap());
        assert_eq!(tree["files"], expected);
        assert_eq!(inspect["tree"]["files"], expected);
        assert_eq!(tree["coverage"], "explicitFileGrantMetadata");

        let fallback = labels.into_iter().chain(["notes café.md".into()]).collect::<BTreeSet<_>>();
        let tree = decode(&read("demo", &fallback, &Resource::Tree.uri("demo"), |_| Some(32)).unwrap());
        assert_eq!(tree["files"], json!(fallback.into_iter().collect::<Vec<_>>()));
    }

    #[test]
    fn both_resources_order_interior_spaces_without_reobserving_labels() {
        let alias = "demo";
        let labels = fixture(&["Cargo.toml", "docs/a heading.md", "docs/B heading.md",
            "docs/ref guide/a-1.md", "docs/ref guide/a_1.md", "docs/.env"]);
        for mode in [Resource::Tree, Resource::Inspect] {
            let mut observed = Vec::new();
            let wire = read(alias, &labels, &mode.uri(alias), |path| {
                observed.push(path.to_owned());
                Some(32)
            }).unwrap();
            let outer = decode(&wire);
            let tree = if mode == Resource::Tree { &outer } else { &outer["tree"] };
            assert_eq!(tree["files"], json!(["Cargo.toml", "docs/a heading.md", "docs/B heading.md",
                "docs/ref guide/a_1.md", "docs/ref guide/a-1.md"]));
            assert_eq!(tree["complete"], false);
            assert_eq!(observed, ["Cargo.toml", "docs/B heading.md", "docs/a heading.md",
                "docs/ref guide/a-1.md", "docs/ref guide/a_1.md"]);
        }
    }

    #[test]
    fn apostrophes_and_parentheses_sort_only_after_existing_observation() {
        let order = [
            "docs/a 1.md", "docs/a_1.md", "docs/a-1.md", "docs/a.1.md",
            "docs/a'1.md", "docs/a(1).md", "docs/a)1.md", "docs/a1.md",
        ];
        let granted = fixture(&order);
        let mut observed = Vec::new();
        let wire = read("demo", &granted, &Resource::Tree.uri("demo"), |path| {
            observed.push(path.to_owned());
            Some(32)
        })
        .unwrap();
        let tree = decode(&wire);
        assert_eq!(tree["files"], json!(order));
        assert_eq!(observed, granted.into_iter().collect::<Vec<_>>());
        assert_eq!(tree["complete"], false);
    }

    #[test]
    fn comma_ampersand_and_plus_affect_only_existing_display_order() {
        let order = [
            "docs/a-1.md", "docs/a,1.md", "docs/a.1.md", "docs/a)1.md",
            "docs/a&1.md", "docs/a+1.md", "docs/a1.md",
            "docs/c& guide/AA.md", "docs/C++ guide/aa.md", "pyproject.toml",
        ];
        let granted = fixture(&order);
        for mode in [Resource::Tree, Resource::Inspect] {
            let mut observed = Vec::new();
            let wire = read("demo", &granted, &mode.uri("demo"), |path| {
                observed.push(path.to_owned());
                Some(32)
            }).unwrap();
            let view = decode(&wire);
            let tree = if mode == Resource::Tree { &view } else { &view["tree"] };
            assert_eq!(tree["files"], json!(order));
            assert_eq!(tree["complete"], false);
            assert_eq!(observed.len(), granted.len());
            assert_eq!(observed.into_iter().collect::<BTreeSet<_>>(), granted);
        }
    }

    #[test]
    fn scoped_packages_and_ascii_symbols_do_not_disable_order_for_unrelated_rows() {
        let paths = fixture(&[
            "@scope/UI/reference.md", "@scope/ui/API.md", "Docs/0.md", "docs/1.md",
            "guide/C# notes.md", "guide/a!b.md", "guide/a_b.md", "guide/a~b.md",
            "guide/.env.synthetic", "pyproject.toml",
        ]);
        let expected = json!([
            "@scope/ui/API.md", "@scope/UI/reference.md", "docs/1.md", "Docs/0.md",
            "guide/a_b.md", "guide/a!b.md", "guide/a~b.md", "guide/C# notes.md", "pyproject.toml"
        ]);
        for mode in [Resource::Tree, Resource::Inspect] {
            let mut observed = BTreeSet::new();
            let wire = read("demo", &paths, &mode.uri("demo"), |path| {
                assert_eq!(observed.insert(path.to_owned()), true);
                assert_ne!(path, "guide/.env.synthetic");
                Some(12)
            }).unwrap();
            let view = decode(&wire);
            let tree = if mode == Resource::Tree { &view } else { &view["tree"] };
            assert_eq!(tree["files"], expected);
            assert_eq!(tree["complete"], false);
        }
    }

    #[test]
    fn inspect_recovers_verified_tree_without_asserting_a_missing_profile() {
        let alias = "demo";
        let paths = fixture(&["Cargo.toml", "docs/guide.md", ".env.synthetic"]);
        let mut observed = Vec::new();
        let output = read(alias, &paths, &Resource::Inspect.uri(alias), |p| {
            observed.push(p.to_owned());
            match p {
                "Cargo.toml" => None,
                "docs/guide.md" => Some(32),
                _ => panic!("not an ordinary exact grant"),
            }
        })
        .unwrap();
        assert_eq!(observed, ["Cargo.toml", "docs/guide.md"]);
        let body = decode(&output);
        assert_eq!(body["profile"]["availability"], "unavailable");
        assert_eq!(body["profile"]["manifests"], json!([]));
        assert_eq!(body["profile"]["completeWorkspaceProfile"], false);
        assert_eq!(body["tree"]["files"], json!(["docs/guide.md"]));
        assert_eq!(body["tree"]["unavailableFiles"], 1);
        assert_eq!(body["complete"], false);
        assert!(read(alias, &paths, &Resource::Profile.uri(alias), |_| None).is_none());
    }

    #[test]
    fn only_tree_without_manifest_and_fail_closed_if_an_advertised_manifest_vanishes() {
        let alias = "demo";
        let paths = fixture(&["src/a.rs", "src/.agents/task.json"]);
        assert_eq!(
            catalog(alias, &paths),
            [Resource::Tree.descriptor(alias, &paths).unwrap()]
        );
        assert!(
            read(alias, &paths, &Resource::Inspect.uri(alias), |_| panic!(
                "not advertised"
            ))
            .is_none()
        );
        let no_current_file =
            decode(&read(alias, &paths, &Resource::Tree.uri(alias), |_| None).unwrap());
        assert_eq!(no_current_file["fileCount"], 0);
        assert_eq!(no_current_file["unavailableFiles"], 1);
        assert_eq!(no_current_file["complete"], false);
        assert!(catalog(alias, &fixture(&[".env", "nested/.relai/private.txt"])).is_empty());
        let with_manifest = fixture(&["Cargo.toml", "src/a.rs"]);
        assert!(
            read(alias, &with_manifest, &Resource::Inspect.uri(alias), |_| None).is_none()
        );
        assert!(catalog("../demo", &with_manifest).is_empty());
        assert!(catalog(alias, &BTreeSet::new()).is_empty());
    }
}

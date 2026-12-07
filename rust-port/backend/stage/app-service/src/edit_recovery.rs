//! Opt-in, metadata-only recovery for a single exact edit preview. Scope and the
//! stable file snapshot come from the existing startup read grant, never here.
use relai_exact_replace::find_exact;
use serde_json::{Value, json};

const MAX_FILE_BYTES: usize = 96 * 1024;
const MAX_REPLACEMENT_BYTES: usize = 50_000;
const MAX_MATCH_LOCATIONS: usize = 8;
const MAX_PATH_BYTES: usize = 240;
const INVALID: &str = "Edit recovery requires exactly one valid exact replacement.";

// Bound only this additional preview and exclude the same sensitive path-name
// classes as the other opt-in read tools. No content-based exceptions or claims
// about secrets embedded in an ordinary path. Exact grant checks still apply.
pub(crate) fn eligible_path(path: &str) -> bool {
    if path.is_empty()
        || path.len() > MAX_PATH_BYTES
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
    {
        return false;
    }
    let name = path.to_ascii_lowercase();
    let leaf = name.rsplit('/').next().unwrap_or_default();
    !name.split('/').any(|part| {
        matches!(
            part,
            "" | "."
                | ".."
                | ".git"
                | ".ssh"
                | ".aws"
                | ".azure"
                | ".kube"
                | "secret"
                | "secrets"
                | "credential"
                | "credentials"
        )
    }) && !name.contains("gcloud/credentials")
        && !matches!(
            leaf,
            ".env" | "id_rsa" | "id_ed25519" | ".npmrc" | ".pypirc" | ".netrc" | "kubeconfig"
        )
        && ![
            ".env.",
            ".env-",
            "secret.",
            "secrets.",
            "credential.",
            "credentials.",
        ]
        .iter()
        .any(|prefix| leaf.starts_with(prefix))
        && ![".pem", ".key", ".p12", ".pfx"]
            .iter()
            .any(|suffix| leaf.ends_with(suffix))
        && !(leaf.ends_with(".json")
            && (leaf.starts_with("firebase-adminsdk") || leaf.starts_with("service-account")))
}

pub(crate) struct RecoveryRequest<'a> {
    replacements: &'a Value,
    needle: &'a str,
    occurrence: Option<u64>,
}

impl<'a> RecoveryRequest<'a> {
    pub(crate) fn parse(replacements: &'a Value) -> Result<Self, &'static str> {
        let [only] = replacements.as_array().ok_or(INVALID)?.as_slice() else {
            return Err(INVALID);
        };
        let fields = only.as_object().ok_or(INVALID)?;
        if !fields
            .keys()
            .all(|key| matches!(key.as_str(), "oldText" | "newText" | "occurrence"))
        {
            return Err(INVALID);
        }
        fn bounded_text(value: &Value) -> Option<&str> {
            value
                .as_str()
                .filter(|s| s.len() <= MAX_REPLACEMENT_BYTES && !s.contains('\0'))
        }
        let needle = bounded_text(&only["oldText"])
            .filter(|s| !s.is_empty())
            .ok_or(INVALID)?;
        bounded_text(&only["newText"]).ok_or(INVALID)?;
        let occurrence = fields
            .get("occurrence")
            .map(|value| {
                value
                    .as_u64()
                    .filter(|&n| n > 0 && usize::try_from(n).is_ok())
                    .ok_or(INVALID)
            })
            .transpose()?;
        Ok(Self {
            replacements,
            needle,
            occurrence,
        })
    }

    pub(crate) fn complete(
        &self,
        text: &str,
        wanted: &str,
        workspace: &str,
        path: &str,
    ) -> Result<Value, &'static str> {
        if text.len() > MAX_FILE_BYTES || text.contains('\0') {
            return Err("Preview requires bounded UTF-8 text.");
        }
        let input =
            json!({"content":text,"expectedSha256":wanted,"replacements":self.replacements});
        match crate::edit_plan::plan(&input) {
            Ok((mut receipt, _)) => {
                receipt["path"] = json!(path);
                receipt["workspace"] = json!(workspace);
                Ok(json!({
                    "content":[{"type":"text","text":"Replacement preview only. No file changed."}],
                    "structuredContent":receipt,"isError":false
                }))
            }
            // Only these errors occur after the planner has checked the exact
            // SHA on this single snapshot. Unrecognized errors never disclose
            // a hash, a count, or any location. Never match on caller text.
            Err(
                error @ ("No exact match."
                | "More than one exact match. Specify occurrence."
                | "Requested occurrence does not exist."),
            ) => {
                let (count, locations) = match_locations(text, self.needle).ok_or(error)?;
                let (reason, guidance) = match (error, count, self.occurrence) {
                    ("No exact match.", 0, _) => (
                        "noExactMatch",
                        "No exact match. Read the selected file before changing the preview.",
                    ),
                    ("More than one exact match. Specify occurrence.", count, None)
                        if count > 1 =>
                    {
                        (
                            "ambiguous",
                            "More than one exact match. Review the listed lines or use a unique block.",
                        )
                    }
                    ("Requested occurrence does not exist.", count, Some(n))
                        if count > 0 && n > count as u64 =>
                    {
                        (
                            "occurrenceOutOfRange",
                            "That occurrence is not present. Review the listed lines before changing the preview.",
                        )
                    }
                    _ => return Err(error),
                };
                Ok(json!({
                    "content":[{"type":"text","text":guidance}],"isError":true,
                    "structuredContent":{
                        "ok":false,"dryRun":true,"operation":"exactReplace",
                        "mutationEffect":"none","changedFiles":[],"workspace":workspace,"path":path,
                        "errorDetails":{
                            "code":"EDIT_CONTEXT_MISMATCH","reason":reason,"retryable":true,
                            "candidateCount":count,"matchLines":locations,
                            "omittedMatchLocations":count-locations.len(),"currentSha256":wanted
                        }
                    }
                }))
            }
            Err(error) => Err(error),
        }
    }
}

fn match_locations(text: &str, needle: &str) -> Option<(usize, Vec<usize>)> {
    let bytes = text.as_bytes();
    let found = find_exact(needle.as_bytes(), bytes, 1).ok()?;
    let count = usize::try_from(found.count).ok()?;
    let mut line = 1;
    let mut previous = 0;
    let mut locations = Vec::with_capacity(MAX_MATCH_LOCATIONS);
    // As in 1.3.0: non-overlapping occurrences, first eight in order,
    // counting LF as the line separator; same-line repeats are retained.
    for span in found.first_matches().iter().take(MAX_MATCH_LOCATIONS) {
        let start = usize::try_from(span.start).ok()?;
        line += bytes
            .get(previous..start)?
            .iter()
            .filter(|&&b| b == b'\n')
            .count();
        previous = start;
        locations.push(line);
    }
    Some((count, locations))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn sha(s: &str) -> String {
        format!("{:x}", Sha256::digest(s.as_bytes()))
    }

    #[test]
    fn protected_path_classes_are_never_eligible_for_recovery() {
        assert!(eligible_path("notes/credentials-guide.md"));
        assert!(eligible_path("src/lang-雪.rs"));
        for denied in [
            "src/../src/file.rs",
            "./src/file.rs",
            "secret.txt",
            "root/CrEdEnTiAlS/path",
            "nested/.aWs/config",
            "path/.ENV",
            "path/.env.example",
            "prog.PEM",
            ".npmrc",
            "notes/Service-Account-Demo.json",
            ".git/config",
            "notes/",
        ] {
            assert!(!eligible_path(denied), "{denied}");
        }
        assert!(!eligible_path(&"a".repeat(241)));
    }

    #[test]
    fn locations_preserve_order_duplicates_multiline_offsets_and_cap() {
        assert_eq!(
            match_locations("雪 aa aa\r\naa\raaaa\n", "aa"),
            Some((5, vec![1, 1, 2, 2, 2]))
        );
        assert_eq!(
            match_locations("a\n a\n a\n", "a\n"),
            Some((3, vec![1, 2, 3]))
        );
        assert_eq!(
            match_locations(&"aa\n".repeat(25), "aa"),
            Some((25, (1..=8).collect()))
        );
        assert_eq!(match_locations("aaaaa", "aa"), Some((2, vec![1, 1])));
    }

    #[test]
    fn a_stale_or_invalid_revision_never_receives_recovery_facts() {
        let op = json!([{"oldText":"needle","newText":"updated"}]);
        let request = RecoveryRequest::parse(&op).unwrap();
        assert_eq!(
            request.complete("needle needle", &sha("needle"), "w", "f"),
            Err("Content changed. Read it again before planning an edit.")
        );
        assert!(request.complete("needle needle", "x", "w", "f").is_err());
        assert!(
            request
                .complete("needle\0needle", &sha("needle\0needle"), "w", "f")
                .is_err()
        );
    }

    #[test]
    fn exact_success_and_noop_keep_the_existing_preview_receipt() {
        for (new, changed) in [("green", true), ("yellow", false), ("", true)] {
            let op = json!([{"oldText":"yellow","newText":new}]);
            let request = RecoveryRequest::parse(&op).unwrap();
            let text = "yellow 🦀\r\n";
            let expected = sha(text);
            let result = request.complete(text, &expected, "w", "f").unwrap();
            let (mut previous, _) = crate::edit_plan::plan(
                &json!({"content":text,"expectedSha256":expected,"replacements":op}),
            )
            .unwrap();
            previous["workspace"] = json!("w");
            previous["path"] = json!("f");
            assert_eq!(result["isError"], false);
            assert_eq!(result["structuredContent"], previous);
            assert_eq!(previous["changed"], changed);
        }
    }

    #[test]
    fn conflict_has_numerical_locations_and_no_raw_inputs_or_context() {
        let op = json!([{"oldText":"LOOKED_FOR","newText":"PROPOSED_BYTES"}]);
        let request = RecoveryRequest::parse(&op).unwrap();
        let text = "NEARBY_SECRET\nLOOKED_FOR LOOKED_FOR\n";
        let expected = sha(text);
        let result = request.complete(text, &expected, "w", "f").unwrap();
        assert_eq!(result["isError"], true);
        let recovery = &result["structuredContent"]["errorDetails"];
        assert_eq!(
            recovery,
            &json!({"code":"EDIT_CONTEXT_MISMATCH","reason":"ambiguous","retryable":true,
            "candidateCount":2,"matchLines":[2,2],"omittedMatchLocations":0,"currentSha256":expected})
        );
        for marker in [
            "NEARBY_SECRET",
            "LOOKED_FOR",
            "PROPOSED_BYTES",
            "candidateContexts",
        ] {
            assert!(!result.to_string().contains(marker));
        }
        for invalid in [
            json!([]),
            json!([op[0], op[0]]),
            json!([{"oldText":"a","newText":"b","occurrence":null}]),
            json!([{"oldText":"a","newText":"b","content":"hidden"}]),
        ] {
            assert!(RecoveryRequest::parse(&invalid).is_err());
        }
    }
}

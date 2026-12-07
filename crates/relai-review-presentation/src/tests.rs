use super::*;

fn budget(remaining: usize) -> UntrackedBudget {
    match next_untracked(remaining) {
        Some(UntrackedStep::Read(budget)) => budget,
        other => panic!("expected read budget, got {other:?}"),
    }
}

fn captured<'a>(label: &'a str, bytes: &'a [u8], incomplete: bool) -> Untracked<'a> {
    Untracked::Captured {
        label: DisplayLabel::new(label).unwrap(),
        bytes,
        incomplete,
    }
}

fn stock(budget: usize, source: Untracked<'_>) -> (String, Rendered) {
    // Small synthetic reference mirrors stock buffer decoding and line
    // splitting. Production uses a fixed-size scratch and no line vector.
    let (mut section, incomplete, read_omitted) = match source {
        Untracked::Unavailable => (OMITTED.into(), false, true),
        Untracked::Captured {
            label,
            bytes,
            incomplete,
        } => {
            let name = label.0;
            let mut out = format!("\ndiff --git a/{name} b/{name}\nnew file mode 100644\n");
            if bytes.iter().take(8000).any(|b| *b == 0) {
                out += &format!("Binary files /dev/null and b/{name} differ\n");
            } else {
                let normalized = String::from_utf8_lossy(bytes)
                    .trim_end_matches(REPLACEMENT)
                    .replace("\r\n", "\n");
                let selected: Vec<_> = if normalized.is_empty() {
                    vec![]
                } else {
                    normalized
                        .strip_suffix('\n')
                        .unwrap_or(&normalized)
                        .split('\n')
                        .collect()
                };
                out += &format!(
                    "--- /dev/null\n+++ b/{name}\n@@ -0,0 +1,{} @@",
                    selected.len()
                );
                out.push('\n');
                for line in selected {
                    out.push('+');
                    out.push_str(line);
                    out.push('\n');
                }
            }
            if incomplete {
                out.push_str(PREFIX_ONLY);
            }
            (out, incomplete, false)
        }
    };
    let truncated = section.len() > budget;
    if truncated {
        section = format!(
            "{}\n[rel-ai-mcp diff truncated at {budget} bytes]",
            String::from_utf8_lossy(&section.as_bytes()[..budget]).trim_end_matches(REPLACEMENT)
        );
    }
    let report = Rendered {
        bytes: section.len(),
        truncated: truncated || incomplete,
        read_omitted,
    };
    (section, report)
}

#[test]
fn budget_is_checked_before_open_and_again_before_emission() {
    let label = DisplayLabel::new("a[b] 雪.txt").unwrap();
    assert_eq!(next_untracked(MAX_DIFF_BYTES + 1), None);
    assert_eq!(next_untracked(0), Some(UntrackedStep::Exhausted));
    assert_eq!(next_untracked(255), Some(UntrackedStep::Exhausted));
    assert_eq!(budget(256).prefix_ceiling(label), 0);
    assert_eq!(
        BUDGET_EXHAUSTED,
        "\n[rel-ai-mcp untracked diff truncated: output budget exhausted]\n"
    );
    let cap = budget(1000).prefix_ceiling(label);
    assert_eq!(
        cap,
        (1000 - format!("\ndiff --git a/{0} b/{0}\nnew file mode 100644\n", label.0).len() - 256)
            / 2
    );
    assert!(
        budget(1000)
            .render(captured(label.0, &vec![b'x'; cap + 1], false), |_| panic!(
                "invalid frame emitted output"
            ))
            .is_none()
    );
    assert!(DisplayLabel::new("").is_none());
    assert!(DisplayLabel::new("a\0b").is_none());
    assert!(DisplayLabel::new(&"雪".repeat(512)).is_some());
    assert!(DisplayLabel::new(&"🐱".repeat(256)).is_some());
    assert!(DisplayLabel::new(&"🐱".repeat(257)).is_none());
}

#[test]
fn final_bound_borrows_utf8_prefix_and_keeps_exact_decimal_marker() {
    let cap = ReviewLimit::decimal(1000, "1000.125").unwrap();
    let text = "z".repeat(996) + "\u{fffd}🐱";
    let result = clip_text(&text, cap);
    assert_eq!(result.prefix, &text[..996]);
    assert_eq!(result.prefix.as_ptr(), text.as_ptr());
    assert_eq!(
        result.marker.unwrap().to_string(),
        "\n[rel-ai-mcp diff truncated at 1000.125 bytes]"
    );
    let uncut = clip_text("ok\u{fffd}", ReviewLimit::integer(5).unwrap());
    assert_eq!(uncut.prefix, "ok\u{fffd}");
    assert!(uncut.marker.is_none());
    assert!(ReviewLimit::decimal(1000, "1001.1").is_none());
    assert!(ReviewLimit::decimal(1000, "01000.1").is_none());
    assert!(ReviewLimit::decimal(1000, "1000.1\nbody").is_none());
    assert!(ReviewLimit::decimal(1000, "1e3").is_none());
    assert!(ReviewLimit::decimal(MAX_DIFF_BYTES, "5242880.1").is_none());
}

#[test]
fn empty_hunks_keep_the_shared_stock_and_staged_line_feed() {
    let file = captured("empty", b"", false);
    let mut output = String::new();
    assert!(
        !budget(1000)
            .render(file, |s| output.push_str(s))
            .unwrap()
            .truncated
    );
    assert!(output.ends_with("@@ -0,0 +1,0 @@\n"));
    assert_eq!(output, stock(1000, file).0);
}

#[test]
fn marker_overflow_and_omission_change_different_flags() {
    let mut omitted = String::new();
    let report = budget(256)
        .render(Untracked::Unavailable, |s| omitted.push_str(s))
        .unwrap();
    assert_eq!(
        report,
        Rendered {
            bytes: OMITTED.len(),
            truncated: false,
            read_omitted: true
        }
    );
    assert_eq!(omitted, OMITTED);
    let label = "雪".repeat(240);
    let source = captured(&label, b"", true);
    let mut clipped = String::new();
    let report = budget(256).render(source, |s| clipped.push_str(s)).unwrap();
    assert_eq!((clipped.clone(), report), stock(256, source));
    assert!(clipped.len() > 256);
    assert!(report.truncated && !report.read_omitted);
}

#[test]
fn arbitrary_byte_decoding_binary_boundary_and_text_line_shapes() {
    let mut before = vec![b'a'; 8012];
    before[7999] = 0;
    let mut after = vec![b'a'; 8012];
    after[8000] = 0;
    let long_line = vec![b'b'; 4096];
    let long_unicode_line = "猫".repeat(1365);
    let lossy = vec![0xff; 39000];
    for bytes in [
        b"".as_slice(),
        b"\n",
        b"\n\n",
        b"\r\n",
        b"\r",
        b"first\r\n\r\nlast\r",
        "a\r\n\u{fffd}".as_bytes(),
        b"a\xffb\xc2\x00",
        b"a\xed\xa0\x80",
        b"\xef\xbf\xbd\xff",
        &before,
        &after,
        &long_line,
        long_unicode_line.as_bytes(),
        &lossy,
    ] {
        for incomplete in [true, false] {
            let source = captured("a[b] 雪.txt", bytes, incomplete);
            let mut out = String::new();
            let report = budget(82000).render(source, |s| out.push_str(s)).unwrap();
            assert_eq!((out, report), stock(82000, source));
        }
    }
}

#[test]
fn maximum_budget_does_not_allocate_a_normalized_patch_or_line_vector() {
    let label = DisplayLabel::new("many").unwrap();
    let cap = budget(MAX_DIFF_BYTES).prefix_ceiling(label);
    // The host already owns this captured buffer. The sink checks lengths
    // without collecting the resulting patch, which has over 2 million lines.
    let bytes = vec![b'\n'; cap];
    let mut observed_bytes = 0;
    let mut max_chunk = 0;
    let report = budget(MAX_DIFF_BYTES)
        .render(captured(label.0, &bytes, true), |chunk| {
            max_chunk = max_chunk.max(chunk.len());
            observed_bytes += chunk.len();
        })
        .unwrap();
    assert_eq!(report.bytes, observed_bytes);
    assert!((5_000_000..=MAX_DIFF_BYTES).contains(&observed_bytes));
    assert!(max_chunk <= 4096);
    assert!(report.truncated && !report.read_omitted);
}

#[test]
fn witnessed_clip_distinguishes_transport_prefix_from_complete_text() {
    let cap = ReviewLimit::integer(5).unwrap();
    let prefix = "ab\u{fffd}";
    assert!(clip_text(prefix, cap).marker.is_none());
    assert_eq!(clip_prefix(prefix, cap).unwrap().prefix, "ab");
    assert_eq!(
        clip_prefix(prefix, cap)
            .unwrap()
            .marker
            .unwrap()
            .to_string(),
        "\n[rel-ai-mcp diff truncated at 5 bytes]"
    );
    assert!(clip_prefix("a", cap).is_none());
    assert!(clip_prefix("toolong", cap).is_none());
    assert_eq!(clip_prefix("ab", cap).unwrap().prefix, "ab");
}

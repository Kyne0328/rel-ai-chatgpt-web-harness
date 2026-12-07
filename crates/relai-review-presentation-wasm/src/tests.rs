use super::*;

fn run(op: u32, cap: usize, a: &[u8], b: &[u8], f: u32) -> Option<(ResultValue, String)> {
    let mut buffer = vec![0; OUTPUT_CAP];
    let mut out = Output {
        buf: &mut buffer,
        written: 0,
    };
    let result = render_run(op, cap, (a, b), f, &mut out)?;
    Some((result, str::from_utf8(&out.buf[..out.written]).ok()?.into()))
}

#[test]
fn all_operations_are_pure_and_bounded() {
    assert_eq!(run(0, 256, b"a", b"", 0).unwrap().0.value, 0);
    let label = "café.txt".as_bytes();
    let text = b"one\r\ntwo\n";
    let allowance = run(0, 1000, label, b"", 0).unwrap().0.value;
    assert!(allowance > text.len());
    let (result, receipt) = run(1, 1000, label, text, 1).unwrap();
    assert!(receipt.contains("+++ b/café.txt\n@@ -0,0 +1,2 @@\n+one\n+two\n"));
    assert!(receipt.ends_with("[rel-ai-mcp untracked diff truncated: bounded file prefix only]\n"));
    assert!(result.truncated);
    assert_eq!(result.value, receipt.len());
    assert!(!run(2, 256, b"", b"", 0).unwrap().0.truncated);
    assert_eq!(
        run(3, 255, b"", b"", 0),
        Some((
            ResultValue {
                value: BUDGET_EXHAUSTED.len(),
                truncated: true
            },
            BUDGET_EXHAUSTED.into()
        )),
    );
    assert_eq!(
        run(4, 8, "a\u{fffd}".as_bytes(), b"8.75", 0).unwrap().1,
        "a\u{fffd}"
    );
    assert_eq!(
        run(4, 6, "a\u{fffd}".as_bytes(), b"6.25", 1).unwrap().1,
        "a\n[rel-ai-mcp diff truncated at 6.25 bytes]",
    );
}

#[test]
fn bad_arguments_fail_closed() {
    assert!(run(0, 256, b"a", b"not-single", 0).is_none());
    assert!(run(0, 256, b"a", b"", 1).is_none());
    assert!(run(1, 256, b"a", b"excess", 0).is_none());
    assert!(run(1, 4096, &[0xff], b"", 0).is_none());
    assert!(run(1, 4096, b"a", b"", 2).is_none());
    assert!(run(2, 255, b"", b"", 0).is_none());
    assert!(run(3, 256, b"", b"", 0).is_none());
    assert!(run(3, 255, b"unexpected", b"", 0).is_none());
    assert!(run(4, 10, b"", b"10", 1).is_none());
    assert!(run(4, 10, b"", b"1", 0).is_none());
    assert!(run(4, 4, b"excess", b"4", 0).is_none());
    assert!(run(4, MAX_DIFF_BYTES + 1, b"", b"5242881", 0).is_none());
    assert!(run(5, 1000, b"", b"", 0).is_none());
}

#[test]
fn largest_supported_frame_writes_only_bounded_prefix_and_marker() {
    let text = vec![b'x'; MAX_DIFF_BYTES];
    let (result, receipt) = run(4, MAX_DIFF_BYTES, &text, b"5242880", 1).unwrap();
    assert!(result.truncated);
    assert_eq!(result.value, receipt.len());
    assert!(receipt.len() < OUTPUT_CAP);
    assert!(receipt.as_bytes().starts_with(&text));
    assert!(receipt.ends_with("\n[rel-ai-mcp diff truncated at 5242880 bytes]"));
}

use super::*;

fn u16s(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn reference<U: Unit>(needle: &[U], subject: &[U], nth: u64) -> (u64, Option<Span>, Vec<Span>) {
    let mut cursor = 0;
    let mut count = 0_u64;
    let mut choose = None;
    let mut first = Vec::new();
    while let Some(relative) = subject[cursor..]
        .windows(needle.len())
        .position(|u| u == needle)
    {
        let start = cursor + relative;
        cursor = start + needle.len();
        count += 1;
        let span = Span {
            start: start as u64,
            end: cursor as u64,
        };
        if count == nth {
            choose = Some(span);
        }
        if first.len() < MAX_FIRST_MATCHES {
            first.push(span);
        }
    }
    (count, choose, first)
}

#[test]
fn nonoverlap_and_one_based_selection_are_literal() {
    let split = find_exact(b"aa", b"aaaaa", 2).unwrap();
    assert_eq!(split.count, 2);
    assert_eq!(split.selected, Some(Span { start: 2, end: 4 }));
    assert_eq!(
        split.first_matches(),
        [Span { start: 0, end: 2 }, Span { start: 2, end: 4 }]
    );
    assert_eq!(find_exact(b"aa", b"aaa", 2).unwrap().selected, None);
    assert_eq!(
        find_exact(b"a+", b"aa a+ a+", 1).unwrap().selected,
        Some(Span { start: 3, end: 5 })
    );
    assert_eq!(find_exact(b"x", b"", 1).unwrap().count, 0);
}

#[test]
fn first_eight_does_not_cap_count_or_explicit_occurrence() {
    let source = b"x\n".repeat(1000);
    let mut matcher = ByteMatcher::new(b"x", 890).unwrap();
    for chunk in source.chunks(137) {
        matcher.feed(chunk).unwrap();
        matcher.feed(&[]).unwrap();
    }
    assert_eq!(matcher.units_processed(), 2000);
    let output = matcher.finish();
    assert_eq!(output.count, 1000);
    assert_eq!(output.first_matches().len(), 8);
    assert_eq!(output.first_matches()[7], Span { start: 14, end: 15 });
    assert_eq!(
        output.selected,
        Some(Span {
            start: 1778,
            end: 1779
        })
    );
}

#[test]
fn byte_and_utf16_offsets_are_not_interchangeable() {
    let text = "雪🐱\r\nA𐐷B A𐐷B";
    let needle = "A𐐷B";
    let native = find_exact(needle.as_bytes(), text.as_bytes(), 2).unwrap();
    let source = u16s(text);
    let mut js = Utf16Matcher::new(&u16s(needle), 2).unwrap();
    for unit in source.chunks(1) {
        js.feed(unit).unwrap();
    }
    let js = js.finish();
    assert_eq!(native.count, js.count);
    assert_eq!(native.selected, Some(Span { start: 16, end: 22 }));
    assert_eq!(js.selected, Some(Span { start: 10, end: 14 }));
    assert_eq!(&source[10..14], u16s(needle));
}

#[test]
fn lone_and_half_pair_surrogates_keep_stock_js_literal_equality() {
    let source: [u16; 5] = [0xD83D, 0xDC31, 0xD800, 0xDC31, 0xFFFD];
    let observation = find_exact(&[0xDC31], &source, 2).unwrap();
    assert_eq!(observation.count, 2);
    assert_eq!(observation.selected, Some(Span { start: 3, end: 4 }));
    assert_eq!(
        find_exact(&[0xD800], &source, 1).unwrap().first_matches(),
        [Span { start: 2, end: 3 }]
    );
    assert_eq!(
        find_exact(&[0xD83D], &source, 1).unwrap().first_matches(),
        [Span { start: 0, end: 1 }]
    );
}

#[test]
fn cross_chunk_fallback_matches_literal_reference_for_overlapping_patterns() {
    const TOKENS: [u16; 3] = [0x61, 0xD800, 0xDC31];
    for (mut text_seed, text_len) in
        (0usize..81).flat_map(|seed| (0..=4).map(move |len| (seed, len)))
    {
        let mut source = vec![0; text_len];
        for unit in &mut source {
            *unit = TOKENS[text_seed % 3];
            text_seed /= 3;
        }
        for (mut needle_seed, needle_len) in
            (0usize..27).flat_map(|seed| (1..=3).map(move |len| (seed, len)))
        {
            let mut needle = vec![0; needle_len];
            for unit in &mut needle {
                *unit = TOKENS[needle_seed % 3];
                needle_seed /= 3;
            }
            for chunk_size in 1..=4 {
                let mut matcher = Utf16Matcher::new(&needle, 2).unwrap();
                for chunk in source.chunks(chunk_size) {
                    matcher.feed(chunk).unwrap();
                }
                let actual = matcher.finish();
                let expected = reference(&needle, &source, 2);
                assert_eq!(
                    (actual.count, actual.selected, actual.first_matches()),
                    (expected.0, expected.1, &expected.2[..])
                );
            }
        }
    }
}

#[test]
fn empty_needle_zero_occurrence_and_overflow_fail_without_partial_progress() {
    assert!(matches!(
        ByteMatcher::new(&[], 1),
        Err(MatchError::EmptyNeedle)
    ));
    assert!(matches!(
        Utf16Matcher::new(&[1], 0),
        Err(MatchError::InvalidOccurrence)
    ));
    let mut m = ByteMatcher::new(b"ab", 1).unwrap();
    m.feed(b"a").unwrap();
    let last = m.processed;
    // No actual huge input. Exercise the arithmetic guard directly.
    m.processed = u64::MAX;
    assert_eq!(m.feed(b"b"), Err(MatchError::PositionOverflow));
    assert_eq!(m.units_processed(), u64::MAX);
    m.processed = last;
    m.feed(b"b").unwrap();
    assert_eq!(m.finish().selected, Some(Span { start: 0, end: 2 }));
}

#[test]
fn subject_can_exceed_staged_admission_limits_without_changing_memory_contract() {
    let chunk = vec![b'Z'; 4096];
    let mut m = ByteMatcher::new(b"ZZY", 1).unwrap();
    for _ in 0..510 {
        m.feed(&chunk).unwrap();
    }
    m.feed(b"Y").unwrap();
    let end = 510 * 4096 + 1;
    assert_eq!(m.units_processed(), end);
    let result = m.finish();
    assert_eq!(result.count, 1);
    assert_eq!(
        result.selected,
        Some(Span {
            start: end - 3,
            end
        })
    );
}

#[test]
fn unchanged_replacement_still_selects_and_extreme_occurrence_stays_absent() {
    let original = b"left alpha right";
    let needle = b"alpha";
    let observation = find_exact(needle, original, 1).unwrap();
    let span = observation.selected.unwrap();
    let next = [
        &original[..span.start as usize],
        needle.as_slice(),
        &original[span.end as usize..],
    ]
    .concat();
    assert_eq!(next, original);
    assert_eq!(observation.count, 1);

    let distant = find_exact(needle, original, u64::MAX).unwrap();
    assert_eq!(distant.count, 1);
    assert_eq!(distant.selected, None);
    assert_eq!(distant.first_matches(), [span]);
}

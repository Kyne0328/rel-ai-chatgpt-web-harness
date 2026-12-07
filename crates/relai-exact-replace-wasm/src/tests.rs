use super::*;

#[test]
fn bounded_stream_preserves_nonoverlapping_cross_fragment_spans() {
    let mut state = State::default();
    let token = state.begin(&[97, 97], 2);
    assert!(token > 0);
    assert_eq!(state.feed(token, &[97]), 0);
    assert_eq!(state.feed(token, &[97, 97]), 0);
    assert_eq!(state.feed(token, &[97, 97]), 0);
    let out = state.finish(token).unwrap();
    assert_eq!(
        &out[..16],
        &[2, 0, 1, 2, 0, 4, 0, 2, 0, 0, 2, 0, 2, 0, 4, 0]
    );
    assert!(out[16..].iter().all(|&word| word == 0));
    assert!(state.finish(token).is_none());
}

#[test]
fn lifecycle_and_range_reject_incomplete_or_stale_admission() {
    let mut state = State::default();
    assert_eq!(state.begin(&[], 1), DENIED);
    assert_eq!(state.begin(&[0], 0), DENIED);
    assert_eq!(state.begin(&[0], SAFE_INDEX + 1), DENIED);
    assert_eq!(state.begin(&[0; NEEDLE_UNITS + 1], 1), DENIED);
    let first = state.begin(&[0xd800], SAFE_INDEX);
    assert!(first > 0);
    assert_eq!(state.begin(&[0xd800], 1), DENIED);
    assert_eq!(state.feed(first, &[0; CHUNK_UNITS + 1]), DENIED);
    state.reset();
    let second = state.begin(&[0xd800], 2);
    assert!(second > first);
    assert_eq!(state.feed(first, &[0xd800]), DENIED);
    assert!(state.finish(first).is_none());
    assert_eq!(state.feed(second, &[0xd800]), 0);
    let out = state.finish(second).unwrap();
    assert_eq!(&out[..12], &[1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0]);
    state.last_token = i32::MAX;
    assert_eq!(state.begin(&[0], 1), DENIED);
}

#[test]
fn safe_js_offsets_including_high_words_checked_without_truncation() {
    assert!(admissible_chunk(SAFE_INDEX, 0));
    assert!(admissible_chunk(
        SAFE_INDEX - CHUNK_UNITS as u64,
        CHUNK_UNITS
    ));
    assert!(!admissible_chunk(
        SAFE_INDEX - CHUNK_UNITS as u64 + 1,
        CHUNK_UNITS
    ));
    assert!(!admissible_chunk(u64::MAX, 1));
    let high = 1u64 << 40;
    let mut out = [0; 4];
    put(
        Span {
            start: high + 128,
            end: high + 200,
        },
        &mut out,
    );
    assert_eq!(out, [128, 256, 200, 256]);
    assert_eq!(words(SAFE_INDEX), [u32::MAX, 0x1fffff]);
}

#[test]
fn count_and_selected_occurrence_independent_of_first_eight() {
    let mut state = State::default();
    let token = state.begin(&[7], 10_000);
    for _ in 0..4 {
        assert_eq!(state.feed(token, &[7; CHUNK_UNITS]), 0);
    }
    let out = state.finish(token).unwrap();
    assert_eq!(&out[..8], &[16384, 0, 1, 9999, 0, 10000, 0, 8]);
    for (idx, chunk) in out[8..].chunks_exact(4).enumerate() {
        assert_eq!(chunk, &[idx as u32, 0, idx as u32 + 1, 0]);
    }
}

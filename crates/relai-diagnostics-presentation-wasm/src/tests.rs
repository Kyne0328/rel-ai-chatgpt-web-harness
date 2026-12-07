use super::*;

fn hint(number: u32, units: u64) -> KeyHint {
    let mut fingerprint = [0; 32];
    fingerprint[..4].copy_from_slice(&number.to_le_bytes());
    KeyHint { fingerprint, units }
}

#[test]
fn compares_exact_multichunk_units_and_does_not_reuse_tickets() {
    let mut state = State::default();
    assert!(state.begin(3));
    assert!(!state.begin(2));
    let row = hint(5, 4_099);
    assert_eq!(state.offer(row), SELECTED);
    assert_eq!(state.offer(row), COMPARE);
    let (a, first) = state.pending.unwrap();
    assert_eq!(
        (first.earlier, first.incoming, first.offset, first.units),
        (0, 1, 0, 2048)
    );
    assert!(state.finish(2).is_none());
    assert_eq!(state.offer(row), REFUSED);
    assert_eq!(state.compare(a + 1, &[0; 2048], &[0; 2048]), REFUSED);
    assert_eq!(state.compare(a, &[0; 2047], &[0; 2047]), REFUSED);
    assert_eq!(state.compare(a, &[0; 2048], &[0; 2048]), COMPARE);
    let (b, middle) = state.pending.unwrap();
    assert_eq!((middle.offset, middle.units), (2048, 2048));
    assert_ne!(b, a);
    assert_eq!(state.compare(a, &[0; 2048], &[0; 2048]), REFUSED);
    assert_eq!(state.compare(b, &[0; 2048], &[0; 2048]), COMPARE);
    let (c, last) = state.pending.unwrap();
    assert_eq!((last.offset, last.units), (4096, 3));
    assert_eq!(
        state.compare(c, &[0xd800, 0xfffd, 0], &[0xd800, 0xfffd, 0]),
        DUPLICATE
    );
    let receipt = state.finish(2).unwrap();
    assert_eq!(receipt.positions, [0]);
    assert!(receipt.truncated);
    state.clear();
    assert!(state.begin(3));
    assert_eq!(state.offer(row), SELECTED);
    assert_eq!(state.offer(row), COMPARE);
    assert!(state.pending.unwrap().0 > c);
    assert_eq!(state.compare(c, &[0; 2048], &[0; 2048]), REFUSED);
}

#[test]
fn fingerprint_collision_never_promotes_equality() {
    let mut state = State::default();
    assert!(state.begin(2));
    let row = hint(0, 4);
    assert_eq!(state.offer(row), SELECTED);
    assert_eq!(state.offer(row), COMPARE);
    let ticket = state.pending.unwrap().0;
    assert_eq!(
        state.compare(ticket, &[0, 1, 2, 3], &[0, 1, 2, 0]),
        SELECTED
    );
    assert_eq!(state.offer(row), FULL);
    let receipt = state.finish(2).unwrap();
    assert_eq!(receipt.positions, [0, 1]);
    assert!(!receipt.truncated);
}

#[test]
fn limits_and_full_receipt_protect_the_exact_public_count() {
    let mut state = State::default();
    assert!(!state.begin(0));
    assert!(!state.begin(5001));
    assert_eq!(state.offer(hint(0, 4)), REFUSED);
    assert!(state.begin(5000));
    assert_eq!(state.offer(hint(0, 3)), REFUSED);
    for i in 0..5000 {
        assert_eq!(state.offer(hint(i, 4)), SELECTED);
    }
    assert_eq!(state.offer(hint(5, 4)), FULL);
    assert!(state.finish(4999).is_none());
    assert!(state.truncated.is_none());
    assert!(state.begin(1));
    assert_eq!(state.offer(hint(7, 4)), SELECTED);
    let receipt = state.finish(u32::MAX).unwrap();
    assert_eq!(receipt.positions, [0]);
    assert!(receipt.truncated);
    assert_eq!(receipt.diagnostic_count, u32::MAX);
}

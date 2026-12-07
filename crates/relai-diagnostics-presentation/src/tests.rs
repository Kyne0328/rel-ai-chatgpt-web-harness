use super::*;

fn utf16(value: &str) -> Vec<u16> {
    value.encode_utf16().collect()
}

fn hint(units: &[u16], digest: u8) -> KeyHint {
    KeyHint {
        fingerprint: [digest; 32],
        units: units.len() as u64,
    }
}

fn choose(selector: &mut Selector, rows: &[Vec<u16>], ordinal: usize, digest: u8) -> Decision {
    let mut decision = selector.offer(hint(&rows[ordinal], digest)).unwrap();
    while let Decision::Compare(request) = decision {
        let start = request.offset as usize;
        let end = start + request.units as usize;
        decision = selector
            .compare(
                request,
                &rows[request.earlier as usize][start..end],
                &rows[request.incoming as usize][start..end],
            )
            .unwrap();
    }
    decision
}

#[test]
fn stable_first_wins_and_duplicates_alone_mark_truncated() {
    let rows = [
        "src/a:1:7:W19:Check",
        "src/b:1:9::Fix",
        "src/a:1:7:W19:Check",
        "src/c:4:8::Next",
        "src/b:1:9::Fix",
    ]
    .map(utf16);
    let mut selector = Selector::new(500).unwrap();
    for (i, digest) in [1, 2, 1, 3, 2].into_iter().enumerate() {
        assert_eq!(
            choose(&mut selector, &rows, i, digest),
            match i {
                2 => Decision::Duplicate {
                    incoming: 2,
                    earlier: 0
                },
                4 => Decision::Duplicate {
                    incoming: 4,
                    earlier: 1
                },
                _ => Decision::Selected(i as u32),
            }
        );
    }
    assert_eq!(
        selector.finish(5),
        Some(Projection {
            positions: vec![0, 1, 3],
            diagnostic_count: 5,
            truncated: true
        })
    );
}

#[test]
fn forced_equal_length_collisions_require_chunkwise_exact_keys() {
    let mut a = vec![u16::from(b'x'); MAX_COMPARE_UNITS * 4 + 123];
    let mut b = a.clone();
    let last = a.len() - 1;
    a[last] = 0xd800;
    b[last] = 0xd801;
    let rows = [a.clone(), b.clone(), a, b];
    let mut selector = Selector::new(4).unwrap();
    for (ordinal, expected) in [
        Decision::Selected(0),
        Decision::Selected(1),
        Decision::Duplicate {
            incoming: 2,
            earlier: 0,
        },
        Decision::Duplicate {
            incoming: 3,
            earlier: 1,
        },
    ]
    .into_iter()
    .enumerate()
    {
        assert_eq!(choose(&mut selector, &rows, ordinal, 0), expected);
    }
    assert_eq!(selector.finish(4).unwrap().positions, [0, 1]);
}

#[test]
fn legacy_separator_and_utf16_are_equality_semantics_not_tuple_encoding() {
    let left = ["src/file", "1", "2", "3", "W7:message"].map(utf16);
    let right = ["src/file:1", "2", "3", "W7", "message"].map(utf16);
    let left: Vec<_> = joined_key_units(left.each_ref().map(Vec::as_slice)).collect();
    let right: Vec<_> = joined_key_units(right.each_ref().map(Vec::as_slice)).collect();
    assert_eq!(left, right);
    assert_eq!(
        joined_key_units([&[], &[], &[], &[], &[]]).collect::<Vec<_>>(),
        utf16("::::")
    );
    let rows = [left, right];
    let mut selector = Selector::new(2).unwrap();
    assert_eq!(choose(&mut selector, &rows, 0, 8), Decision::Selected(0));
    assert_eq!(
        choose(&mut selector, &rows, 1, 8),
        Decision::Duplicate {
            incoming: 1,
            earlier: 0
        }
    );
}

#[test]
fn full_cap_preserves_observed_total_without_scanning_unneeded_keys() {
    let rows = ["src/a:1:7:W19:One", "src/a:1:7:W19:One", "src/b:1:7::Two"].map(utf16);
    let mut selector = Selector::new(2).unwrap();
    assert_eq!(choose(&mut selector, &rows, 0, 1), Decision::Selected(0));
    assert_eq!(
        choose(&mut selector, &rows, 1, 1),
        Decision::Duplicate {
            incoming: 1,
            earlier: 0
        }
    );
    assert_eq!(choose(&mut selector, &rows, 2, 2), Decision::Selected(2));
    assert_eq!(selector.offer(hint(&rows[0], 1)), Some(Decision::Full));
    assert_eq!(
        selector.finish(8),
        Some(Projection {
            positions: vec![0, 2],
            diagnostic_count: 8,
            truncated: true
        })
    );
    assert!(Selector::new(0).is_none());
    assert!(Selector::new(MAX_RESULTS + 1).is_none());
    assert!(Selector::new(1).unwrap().finish(1).is_none());
    assert_eq!(Selector::new(1).unwrap().finish(0).unwrap().positions, []);
}

#[test]
fn stale_and_partial_verifications_do_not_advance_state() {
    let fields = utf16("src/a:1:2:W1:Check");
    let hint = hint(&fields, 1);
    let mut selector = Selector::new(2).unwrap();
    assert_eq!(selector.offer(hint), Some(Decision::Selected(0)));
    let Some(Decision::Compare(request)) = selector.offer(hint) else {
        panic!()
    };
    assert!(selector.offer(hint).is_none());
    assert!(
        selector
            .compare(
                Compare {
                    offset: request.offset + 1,
                    ..request
                },
                &fields,
                &fields
            )
            .is_none()
    );
    assert!(selector.compare(request, &fields[1..], &fields).is_none());
    assert_eq!(
        selector.compare(request, &fields, &fields),
        Some(Decision::Duplicate {
            incoming: 1,
            earlier: 0
        })
    );
    assert!(selector.finish(1).is_none());
}

#[test]
fn different_length_is_not_a_collision_and_maximum_metadata_is_bounded() {
    let mut selector = Selector::new(MAX_RESULTS).unwrap();
    for i in 0..MAX_RESULTS {
        let key = KeyHint {
            fingerprint: [0; 32],
            units: (i as u64) + 4,
        };
        assert_eq!(selector.offer(key), Some(Decision::Selected(i as u32)));
    }
    assert_eq!(
        selector.offer(KeyHint {
            fingerprint: [0; 32],
            units: u64::MAX
        }),
        Some(Decision::Full)
    );
    let page = selector.finish(MAX_RESULTS as u32).unwrap();
    assert_eq!(page.positions.len(), MAX_RESULTS);
    assert!(!page.truncated);
}

#[test]
fn verification_offsets_count_utf16_units_even_across_a_surrogate_pair() {
    let mut key = vec![u16::from(b':'); MAX_COMPARE_UNITS - 1];
    key.extend(utf16("🐱é"));
    assert_eq!(key.len(), MAX_COMPARE_UNITS + 2);
    assert_eq!(key[MAX_COMPARE_UNITS - 1], 0xd83d);
    assert_eq!(key[MAX_COMPARE_UNITS], 0xdc31);
    let hint = hint(&key, 3);
    let mut selector = Selector::new(4).unwrap();
    assert_eq!(selector.offer(hint), Some(Decision::Selected(0)));
    let first = Compare {
        earlier: 0,
        incoming: 1,
        offset: 0,
        units: MAX_COMPARE_UNITS as u32,
    };
    assert_eq!(selector.offer(hint), Some(Decision::Compare(first)));
    assert!(
        selector
            .compare(
                Compare {
                    offset: MAX_COMPARE_UNITS as u64,
                    ..first
                },
                &key[..MAX_COMPARE_UNITS],
                &key[..MAX_COMPARE_UNITS]
            )
            .is_none()
    );
    let last = Compare {
        earlier: 0,
        incoming: 1,
        offset: MAX_COMPARE_UNITS as u64,
        units: 2,
    };
    assert_eq!(
        selector.compare(first, &key[..MAX_COMPARE_UNITS], &key[..MAX_COMPARE_UNITS]),
        Some(Decision::Compare(last))
    );
    // UTF-16 code units are neither UTF-8 byte positions nor scalar positions.
    assert!(
        selector
            .compare(
                Compare { units: 5, ..last },
                &key[MAX_COMPARE_UNITS..],
                &key[MAX_COMPARE_UNITS..]
            )
            .is_none()
    );
    assert!(
        selector
            .compare(first, &key[..MAX_COMPARE_UNITS], &key[..MAX_COMPARE_UNITS])
            .is_none()
    );
    assert_eq!(
        selector.compare(last, &key[MAX_COMPARE_UNITS..], &key[MAX_COMPARE_UNITS..]),
        Some(Decision::Duplicate {
            incoming: 1,
            earlier: 0
        })
    );
    assert_eq!(selector.finish(2).unwrap().positions, [0]);
}

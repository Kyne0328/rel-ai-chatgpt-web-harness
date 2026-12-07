use super::*;

fn frame(fields: &[&[u16]]) -> Vec<u16> {
    let mut bytes = Vec::new();
    for field in fields {
        bytes.push(u16::try_from(field.len()).unwrap());
        bytes.extend_from_slice(field);
    }
    bytes
}

#[test]
fn both_receipts_preserve_order_and_use_field_specific_caps() {
    let mut out = [0; MAX_WORDS];
    let id = &[65, 0xd800, 0xfffd];
    let long_title = vec![0x61; TITLE + 1];
    let long_summary = vec![0x62; SUMMARY + 1];
    for (kind, fields, expected) in [
        (
            TASK,
            frame(&[id, &long_title, &[3], &[4], &[5], &[6]]),
            frame(&[id, &long_title[..TITLE], &[3], &[4], &[5], &[6]]),
        ),
        (
            ACTIVITY,
            frame(&[id, &[2], &[3], &[4], &[5], &[6], &long_summary, &[8]]),
            frame(&[
                id,
                &[2],
                &[3],
                &[4],
                &[5],
                &[6],
                &long_summary[..SUMMARY],
                &[8],
            ]),
        ),
    ] {
        let len = project_row(kind, &fields, &mut out).unwrap();
        assert_eq!(&out[..len], expected);
    }
}

#[test]
fn invalid_kind_frame_shape_and_lengths_are_denied() {
    let mut out = [0; MAX_WORDS];
    for (kind, input) in [
        (TASK, vec![]),
        (TASK, vec![0; 7]),
        (ACTIVITY, vec![0; 7]),
        (TASK, vec![1, 0, 0, 0, 0, 1]),
        (TASK, vec![u16::MAX]),
        (TASK, vec![0; MAX_WORDS + 1]),
        (2, vec![0; 6]),
    ] {
        assert_eq!(project_row(kind, &input, &mut out), None);
    }
    let over_cap = vec![0; SHORT + 2];
    assert_eq!(
        project_row(
            TASK,
            &frame(&[&over_cap, &[], &[], &[], &[], &[]]),
            &mut out
        ),
        None
    );
    assert_eq!(project_row(TASK, &[0; 6], &mut out), Some(6));
    assert_eq!(project_row(ACTIVITY, &[0; 8], &mut out), Some(8));
}

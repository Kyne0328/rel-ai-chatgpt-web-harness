use super::*;

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

// Independently model stock Buffer.from(original).subarray(0, cap)
// .toString('utf8').replace(/\uFFFD+$/u, '') and exercise the bounded DTO.
fn stock(original: &[u16], cap: usize) -> Vec<u16> {
    let utf8 = String::from_utf16_lossy(original);
    if utf8.len() <= cap {
        return original.to_vec();
    }
    units(String::from_utf8_lossy(&utf8.as_bytes()[..cap]).trim_end_matches('\u{fffd}'))
}

fn task<'a>(id: &'a [u16], title: &'a [u16]) -> TaskRow<&'a [u16]> {
    TaskRow {
        work_id: id,
        title,
        status: &[b'o' as u16, b'k' as u16],
        updated_at: &[],
        started_at: &[],
        ended_at: &[],
    }
}

fn activity<'a>(id: &'a [u16], summary: &'a [u16]) -> ActivityRow<&'a [u16]> {
    ActivityRow {
        event_id: id,
        operation_id: &[],
        work_id: &[],
        timestamp: &[],
        tool: &[],
        status: &[],
        summary,
        error_code: &[],
    }
}

#[test]
fn task_receipt_roundtrips_the_six_selected_fields() {
    let id = units("review-task");
    let title = units(&format!("Review: {}", "🐱".repeat(160)));
    let status = units("completed");
    let updated = units("2026-12-06T02:00:00Z");
    let started = units("2026-12-06T01:00:00Z");
    let ended = units("2026-12-06T01:50:00Z");
    let input = TaskRow {
        work_id: &id[..],
        title: &title[..],
        status: &status[..],
        updated_at: &updated[..],
        started_at: &started[..],
        ended_at: &ended[..],
    };
    assert_eq!(
        project_tasks(&[input]),
        Some(vec![TaskRow {
            work_id: id,
            title: stock(&title, 400),
            status,
            updated_at: updated,
            started_at: started,
            ended_at: ended,
        }])
    );
}

#[test]
fn activity_receipt_roundtrips_all_eight_selected_fields() {
    let event_id = units("event-1");
    let operation_id = units("operation-2");
    let work_id = units("review-task");
    let summary = units(&"雨".repeat(250));
    let tool = units("relai_changes");
    let status = units("succeeded");
    let timestamp = units("");
    let error_code = units("");
    let input = ActivityRow {
        event_id: &event_id[..],
        operation_id: &operation_id[..],
        work_id: &work_id[..],
        timestamp: &timestamp[..],
        tool: &tool[..],
        status: &status[..],
        summary: &summary[..],
        error_code: &error_code[..],
    };
    assert_eq!(
        project_activities(&[input]),
        Some(vec![ActivityRow {
            event_id,
            operation_id,
            work_id,
            timestamp,
            tool,
            status,
            summary: stock(&summary, 600),
            error_code,
        }])
    );
}

#[test]
fn projection_distinguishes_uncut_surrogates_from_clipped_replacements() {
    let uncut = [0xd800, b'a' as u16, 0xdc00, 0xfffd];
    assert_eq!(head(&uncut, 10), Some(uncut.to_vec()));
    let original = [0xd800, b'a' as u16, 0xfffd, 0xd83d, 0xdc31, b'!' as u16];
    // The interior unpaired surrogate is replaced on the clipped branch; the
    // literal U+FFFD and the partial next scalar are both removed at the tail.
    assert_eq!(head(&original, 8), Some(vec![0xfffd, b'a' as u16]));
    // A literal replacement can disappear even if the cut is on a boundary.
    assert_eq!(head(&original, 7), Some(vec![0xfffd, b'a' as u16]));
}

#[test]
fn bounded_prefix_matches_stock_for_utf8_boundaries_and_lone_surrogates() {
    const ALPHABET: [u16; 10] = [
        0, 0x41, 0x7f, 0x80, 0x800, 0xd800, 0xd83d, 0xdc31, 0xfeff, 0xfffd,
    ];
    for mut pattern in 0..ALPHABET.len().pow(4) {
        let mut source = [0; 4];
        for unit in &mut source {
            *unit = ALPHABET[pattern % ALPHABET.len()];
            pattern /= ALPHABET.len();
        }
        for cap in 0..=12 {
            let prefix = &source[..source.len().min(cap + 1)];
            assert_eq!(head(prefix, cap), Some(stock(&source, cap)));
        }
    }
}

#[test]
fn page_limits_and_field_limits_fail_closed_without_partial_rows() {
    let ok = units("1");
    let max_short: Vec<_> = "z".repeat(10000).encode_utf16().collect();
    let clipped = task(&max_short[..SHORT_UTF8_CAP + 1], &[]);
    assert_eq!(
        project_task(&clipped).unwrap().work_id,
        units(&"z".repeat(200))
    );
    let bad = task(&max_short[..SHORT_UTF8_CAP + 2], &[]);
    assert!(project_tasks(&[task(&ok, &[]), bad]).is_none());
    let long_title = vec![0x61; TASK_TITLE_UTF8_CAP + 2];
    assert!(project_tasks(&[task(&ok, &long_title)]).is_none());
    let long_summary = vec![0x61; ACTIVITY_SUMMARY_UTF8_CAP + 2];
    assert!(project_activities(&[activity(&ok, &[]), activity(&ok, &long_summary)]).is_none());
    assert!(project_tasks(&vec![task(&ok, &[]); MAX_ROWS + 1]).is_none());
    assert!(project_activities(&vec![activity(&ok, &[]); MAX_ROWS + 1]).is_none());
    assert_eq!(project_activities(&[]), Some(vec![]));
    assert_eq!(project_tasks(&[]), Some(vec![]));
}

#[test]
fn projection_preserves_order_and_exact_maximum_page() {
    let late = units("later");
    let early = units("earlier");
    let input: Vec<_> = (0..MAX_ROWS)
        .map(|i| {
            if i % 2 == 0 {
                task(&late, &[])
            } else {
                task(&early, &[])
            }
        })
        .collect();
    let actual = project_tasks(&input).unwrap();
    assert_eq!(actual.len(), MAX_ROWS);
    for (i, row) in actual.iter().enumerate() {
        assert_eq!(row.work_id, if i % 2 == 0 { &late[..] } else { &early[..] });
        assert!(row.title.is_empty());
    }
    assert_eq!(
        project_activities(&vec![activity(&late, &[]); MAX_ROWS])
            .unwrap()
            .len(),
        MAX_ROWS
    );
}

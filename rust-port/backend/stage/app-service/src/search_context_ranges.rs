//! Common bounded range geometry and byte fitting; no filesystem or authorization.
use serde_json::{Value, json};
use std::collections::BTreeSet;
#[derive(Debug)]
pub(crate) struct Window {
    start: usize,
    end: usize,
    hits: Vec<usize>,
}
pub(crate) fn windows(
    hits: &[usize],
    last: usize,
    before: usize,
    after: usize,
    range_lines: usize,
    merge: bool,
) -> Vec<Window> {
    let mut out: Vec<Window> = Vec::new();
    for &line in hits {
        let mut start = line.saturating_sub(before);
        let mut end = (line + after).min(last);
        if end - start + 1 > range_lines {
            let before = (line - start).min((range_lines - 1) / 2);
            start = line - before;
            end = (start + range_lines - 1).min(last);
            start = start.min((end + 1).saturating_sub(range_lines));
        }
        if merge && let Some(previous) = out.last_mut() {
            let merged_end = previous.end.max(end);
            if start <= previous.end + 1 && merged_end - previous.start < range_lines {
                previous.end = merged_end;
                previous.hits.push(line);
                continue;
            }
        }
        out.push(Window {
            start,
            end,
            hits: vec![line],
        });
    }
    out
}

pub(crate) fn fit(
    lines: &[&str],
    window: &Window,
    budget: usize,
) -> (Value, usize, BTreeSet<usize>, bool) {
    let mut start = window.start;
    let mut end = window.end;
    let first_hit = window.hits[0];
    let last_hit = window.hits[window.hits.len() - 1];
    let mut size = lines[start..=end]
        .iter()
        .map(|line| line.len())
        .sum::<usize>()
        + end
        - start;
    while size > budget && (start < first_hit || end > last_hit) {
        if end - last_hit >= first_hit - start && end > last_hit {
            size -= lines[end].len() + 1;
            end -= 1;
        } else if start < first_hit {
            size -= lines[start].len() + 1;
            start += 1;
        }
    }
    let shortened = size > budget;
    let context = if shortened {
        start = first_hit;
        end = first_hit;
        let line = lines[first_hit];
        let mut boundary = budget.min(line.len());
        while !line.is_char_boundary(boundary) {
            boundary -= 1;
        }
        line[..boundary].trim_end_matches('\u{fffd}').to_owned()
    } else {
        lines[start..=end].join("\n")
    };
    let returned = context.len();
    let hits = window
        .hits
        .iter()
        .copied()
        .filter(|line| (start..=end).contains(line))
        .map(|n| n + 1)
        .collect::<BTreeSet<_>>();
    let trimmed = shortened || start != window.start || end != window.end;
    let mut receipt = json!({"startLine":start+1,"endLine":end+1,"matchLines":hits,
        "content":context,"returnedBytes":returned});
    if trimmed {
        receipt["contentTruncated"] = json!(true);
        receipt["requestedStartLine"] = json!(window.start + 1);
        receipt["requestedEndLine"] = json!(window.end + 1);
    }
    (receipt, returned, hits, trimmed)
}

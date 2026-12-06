use relai_analytics_closed_export::{Meta, OwnedSource, produce};
use rustix::fs::{Mode, OFlags, openat};
use serde_json::{Value, json};
use std::{env, fs, fs::File, path::Path};

// ECMAScript JSON has a single Number type. Only the tested safe-range
// Rust counters and finite ratios reach this comparison. Number-kind
// spelling (0 versus 0.0) alone must not count as a difference; everything
// else, including array order and exact binary64 value, is strict.
fn equivalent(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x == y || x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| x == y)
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|u| equivalent(v, u)))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(v, u)| equivalent(v, u))
        }
        _ => a == b,
    }
}

#[test]
fn isolated_capture() {
    let stage = Path::new(env!("CARGO_MANIFEST_DIR"))
        .canonicalize()
        .unwrap();
    let base = fs::canonicalize(env::var_os("CAPTURE_FIXTURE").unwrap()).unwrap();
    assert_eq!(base.parent(), Some(stage.as_path()));
    assert!(
        base.file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("generated-")
    );
    let c: Value = serde_json::from_slice(&fs::read(base.join("case.json")).unwrap()).unwrap();
    let label = c["label"].as_str().unwrap();
    let loc = c["dir"].as_str().unwrap();
    assert!(
        label
            .bytes()
            .chain(loc.bytes())
            .all(|b| b.is_ascii_alphanumeric())
    );
    let folder = base.join(loc);
    let r = File::open(&folder).unwrap();
    let m = openat(
        &r,
        "durable-state.sqlite",
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
        Mode::empty(),
    );
    let s = m
        .ok()
        .and_then(|f| OwnedSource::from_owner(r, f.into()).ok());
    if label == "rotation" {
        // Adversarial fixture only, never change producer originals. A new file
        // with identical bytes/inode substitution must be withheld after admission.
        let src = folder.join("durable-state.sqlite-wal");
        let prior = folder.join("rotated");
        fs::rename(&src, &prior).unwrap();
        fs::copy(prior, src).unwrap();
    }
    let result = s.and_then(|s| produce(&s).ok());
    let writing = base.join("result.json");
    match result {
        None => {
            assert!(
                c["snapshot"].is_null(),
                "{label} expected release data but was unavailable"
            );
            fs::write(writing, "{\"state\":\"unavailable\"}").unwrap();
        }
        Some(result) => {
            assert!(!c["snapshot"].is_null(), "{label} expected refusal");
            if label == "unrecognizedTool" {
                let scalar = result.read_month("2026-11").unwrap();
                assert_eq!(
                    scalar.projection["totals"]["toolCalls"],
                    c["snapshot"]["totals"]["toolCalls"]
                );
                assert!(
                    relai_analytics_summary::read_breakdowns(result.closed_export(), "2026-11")
                        .is_err()
                );
                fs::write(
                    writing,
                    "{\"state\":\"expandedUnavailable\",\"scalarAvailable\":true}",
                )
                .unwrap();
                return;
            }
            let projected =
                relai_analytics_summary::read_breakdowns(result.closed_export(), "2026-11")
                    .unwrap();
            assert_eq!(
                projected.projection, c["snapshot"],
                "actual release comparison {label}"
            );
            let pipeline = c["windows"].as_array().expect("admitted golden windows");
            assert_eq!(pipeline.len(), 6);
            for (index, window) in pipeline.iter().enumerate() {
                let want = &window["view"];
                let filter = relai_analytics_range_pipeline::Filter {
                    range: window["range"].as_str().unwrap(),
                    now_ms: window["now"].as_i64().unwrap(),
                    custom_start: window["customStart"].as_str().unwrap(),
                    custom_end: window["customEnd"].as_str().unwrap(),
                };
                let view = relai_analytics_range_pipeline::assemble(result.closed_export(), filter)
                    .unwrap();
                let observed = relai_analytics_summary::read_many_breakdowns(
                    result.closed_export(),
                    &view.months,
                )
                .unwrap();
                assert_eq!(
                    Value::Array(
                        observed
                            .into_iter()
                            .map(|snapshot| snapshot.projection)
                            .collect()
                    ),
                    window["expandedMonths"],
                    "{label} expanded source months for window {index}"
                );
                let actual = serde_json::to_value(view).unwrap();
                assert!(
                    equivalent(&actual, want),
                    "{label} main/WAL → Work types/headlines/charts {index}"
                );
            }
            let o = match result.source {
                Meta::Wal { frames, pages } => {
                    json!({"state":"verified","mode":"wal","frames":frames,"pages":pages,"pipelineWindows":pipeline.len()})
                }
                Meta::Rollback { pages } => {
                    json!({"state":"verified","mode":"rollback","pages":pages,"pipelineWindows":pipeline.len()})
                }
            };
            fs::write(writing, serde_json::to_vec(&o).unwrap()).unwrap();
            if label == "walNative" {
                fs::write(
                    stage.join("receipts/rust-wal-summary.json"),
                    serde_json::to_vec_pretty(&projected.projection).unwrap(),
                )
                .unwrap();
            }
        }
    }
}

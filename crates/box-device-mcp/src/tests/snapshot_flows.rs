//! `box_ui_snapshot` delta protocol tests and payload benchmark.

use super::*;
use crate::snapshot_delta::{diff, reconstruct, snapshot_reply};
use box_proto::UiNodeBin;
use serde_json::Value;

fn tree(count: usize) -> Vec<UiNodeBin> {
    (0..count)
        .map(|i| {
            bin_node(
                &format!("com.test:id/row_{i}"),
                &format!("Row {i}"),
                if i % 4 == 0 { "card" } else { "" },
                i % 3 == 0,
                [0, i as i32, 1000, i as i32 + 40],
            )
        })
        .collect()
}

fn reply_bytes(value: &Value) -> usize {
    serde_json::to_string(value).unwrap().len()
}

#[test]
fn snapshot_delta_round_trips_prefix_and_suffix() {
    let old = tree(6);
    let mut middle_changed = old.clone();
    middle_changed[2].text = "changed".to_owned();
    middle_changed[3].bounds = [7, 7, 70, 70];

    for new in [
        old.clone(),                                   // unchanged
        middle_changed,                                // two changed in the middle
        old[..2].to_vec(),                              // shortened
        [old.clone(), tree(2)].concat(),                // appended
        [tree(2), old.clone()].concat(),                // prepended
        tree(6).into_iter().rev().collect::<Vec<_>>(),   // fully reordered
    ] {
        let delta = diff(&old, &new);
        assert_eq!(reconstruct(&old, &delta), new, "delta must splice back exactly");
        assert_eq!(delta.old_count, old.len());
        assert_eq!(delta.new_count, new.len());
    }
}

#[test]
fn snapshot_reply_returns_unchanged_then_only_the_changed_middle() {
    // Unique serial so the process-wide history cannot collide with other tests.
    let serial = "TEST-SNAPSHOT-DELTA-A";
    let base = tree(300);

    let first = snapshot_reply(serial, base.clone(), Some("pkg".into()), "fast_socket", false, true, None);
    assert_eq!(first["nodes"].as_array().unwrap().len(), 300);
    assert!(first.get("unchanged").is_none());
    let seq1 = first["seq"].as_u64().unwrap();

    let repeat = snapshot_reply(serial, base.clone(), Some("pkg".into()), "fast_socket", false, true, Some(seq1));
    assert_eq!(repeat["unchanged"], true);
    assert_eq!(repeat["node_count"], 300);
    assert!(repeat.get("nodes").is_none());
    let seq2 = repeat["seq"].as_u64().unwrap();

    let mut edited = base.clone();
    edited[42].text = "Edited".to_owned();
    let edit = snapshot_reply(serial, edited, Some("pkg".into()), "fast_socket", false, true, Some(seq2));
    assert_eq!(edit["delta"]["prefix"], 42);
    assert_eq!(edit["delta"]["suffix"], 300 - 43);
    assert_eq!(edit["delta"]["old_count"], 300);
    assert_eq!(edit["delta"]["new_count"], 300);
    assert_eq!(edit["nodes"].as_array().unwrap().len(), 1);

    // A stale `since` never applies a delta to the wrong base.
    let stale = snapshot_reply(serial, base, Some("pkg".into()), "fast_socket", false, true, Some(1));
    assert_eq!(stale["since_mismatch"], true);
    assert_eq!(stale["nodes"].as_array().unwrap().len(), 300);
}

#[test]
fn snapshot_delta_benchmark_measures_the_repeat_short_circuit() {
    let base = tree(300);
    let full = snapshot_reply("TEST-BENCH-FULL", base.clone(), Some("pkg".into()), "fast_socket", false, false, None);
    let full_bytes = reply_bytes(&full);

    let first = snapshot_reply("TEST-BENCH-DELTA", base.clone(), Some("pkg".into()), "fast_socket", false, true, None);
    let unchanged = snapshot_reply(
        "TEST-BENCH-DELTA",
        base.clone(),
        Some("pkg".into()),
        "fast_socket",
        false,
        true,
        first["seq"].as_u64(),
    );
    let unchanged_bytes = reply_bytes(&unchanged);

    let mut edited = base;
    edited[100].text = "Edited".to_owned();
    let one_change = snapshot_reply(
        "TEST-BENCH-DELTA",
        edited,
        Some("pkg".into()),
        "fast_socket",
        false,
        true,
        unchanged["seq"].as_u64(),
    );
    let one_change_bytes = reply_bytes(&one_change);

    println!(
        "300-node snapshot: full {full_bytes} B, unchanged {unchanged_bytes} B ({:.0}x), one change {one_change_bytes} B ({:.0}x)",
        full_bytes as f64 / unchanged_bytes as f64,
        full_bytes as f64 / one_change_bytes as f64,
    );
    assert!(
        full_bytes / unchanged_bytes >= 100,
        "unchanged reply must be at least 100x smaller: {full_bytes} vs {unchanged_bytes}"
    );
    assert!(full_bytes / one_change_bytes >= 100, "one-change reply must be at least 100x smaller");
}

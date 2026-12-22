//! Repeat-snapshot short-circuit: prefix/suffix deltas for `box_ui_snapshot`.
//!
//! The on-device agent already caches the encoded tree while the screen is
//! unchanged, so a repeat snapshot ships identical bytes over the socket. This
//! module stops re-sending the same tree to the agent: the caller opts in with
//! `delta: true` and gets either `unchanged` or only the changed middle of the
//! node list, splices described by `{prefix, suffix, old_count, new_count}`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use box_proto::UiNodeBin;
use serde_json::{Value, json};

use crate::delta::interesting;
use crate::validate::snapshot_nodes;

/// Last filtered node list and sequence number per device serial.
static HISTORY: Mutex<BTreeMap<String, (u64, Vec<UiNodeBin>)>> = Mutex::new(BTreeMap::new());

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Delta {
    pub prefix: usize,
    pub suffix: usize,
    pub old_count: usize,
    pub new_count: usize,
    pub nodes: Vec<UiNodeBin>,
}

pub(crate) fn diff(old: &[UiNodeBin], new: &[UiNodeBin]) -> Delta {
    let shortest = old.len().min(new.len());
    let mut prefix = 0;
    while prefix < shortest && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < shortest - prefix
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }
    Delta {
        prefix,
        suffix,
        old_count: old.len(),
        new_count: new.len(),
        nodes: new[prefix..new.len() - suffix].to_vec(),
    }
}

/// Rebuild the new list from the old one and a delta (test helper; the agent
/// performs the same splice on its side).
#[cfg(test)]
pub(crate) fn reconstruct(old: &[UiNodeBin], delta: &Delta) -> Vec<UiNodeBin> {
    let mut out = Vec::with_capacity(delta.new_count);
    out.extend_from_slice(&old[..delta.prefix]);
    out.extend_from_slice(&delta.nodes);
    out.extend_from_slice(&old[old.len() - delta.suffix..]);
    out
}

/// Build the `box_ui_snapshot` reply and advance the per-serial history.
pub(crate) fn snapshot_reply(
    serial: &str,
    nodes: Vec<UiNodeBin>,
    active_package: Option<String>,
    transport: &str,
    refresh_applied: bool,
    want_delta: bool,
    since: Option<u64>,
) -> Value {
    let visible: Vec<UiNodeBin> = nodes.into_iter().filter(interesting).collect();
    let mut history = HISTORY
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (last_seq, previous) = history.get(serial).cloned().unwrap_or((0, Vec::new()));
    let seq = last_seq + 1;
    let base = since.unwrap_or(last_seq);

    let mut out = json!({
        "seq": seq,
        "active_package": active_package,
        "transport": transport,
        "refresh_applied": refresh_applied,
    });
    if want_delta && !previous.is_empty() && base == last_seq {
        out["base_seq"] = json!(base);
        if previous == visible {
            out["unchanged"] = json!(true);
            out["node_count"] = json!(visible.len());
        } else {
            let delta = diff(&previous, &visible);
            out["delta"] = json!({
                "prefix": delta.prefix,
                "suffix": delta.suffix,
                "old_count": delta.old_count,
                "new_count": delta.new_count,
            });
            out["nodes"] = json!(snapshot_nodes(delta.nodes));
        }
    } else {
        if want_delta && base != last_seq {
            out["since_mismatch"] = json!(true);
        }
        out["nodes"] = json!(snapshot_nodes(visible.clone()));
    }
    history.insert(serial.to_owned(), (seq, visible));
    out
}

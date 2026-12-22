//! Compact UI-tree diff summaries for MCP tool replies.
//!
//! Nodes are identified by `(id, text, desc)` so a layout-only move is reported
//! as `moved` instead of a remove+add pair. Empty fields are omitted from the
//! summaries to keep agent-facing payloads small.

use std::collections::BTreeMap;

use box_proto::UiNodeBin;
use box_ui::Rect;
use serde_json::{Map, Value, json};

type NodeKey = (String, String, String);

/// A node is worth reporting when it can be seen or acted on.
pub(crate) fn interesting(node: &UiNodeBin) -> bool {
    node.clickable || !node.text.is_empty() || !node.desc.is_empty()
}

fn node_key(node: &UiNodeBin) -> NodeKey {
    (node.id.clone(), node.text.clone(), node.desc.clone())
}

fn center(node: &UiNodeBin) -> (i32, i32) {
    let [left, top, right, bottom] = node.bounds;
    Rect {
        left,
        top,
        right,
        bottom,
    }
    .center()
}

/// One node as `{id?, text?, desc?, clickable?, center}` with empty fields dropped.
pub(crate) fn node_summary(node: &UiNodeBin) -> Value {
    let mut out = Map::new();
    if !node.id.is_empty() {
        out.insert("id".into(), json!(node.id));
    }
    if !node.text.is_empty() {
        out.insert("text".into(), json!(node.text));
    }
    if !node.desc.is_empty() {
        out.insert("desc".into(), json!(node.desc));
    }
    if node.clickable {
        out.insert("clickable".into(), Value::Bool(true));
    }
    let (x, y) = center(node);
    out.insert("center".into(), json!([x, y]));
    Value::Object(out)
}

fn index(nodes: &[UiNodeBin]) -> BTreeMap<NodeKey, &UiNodeBin> {
    nodes
        .iter()
        .filter(|node| interesting(node))
        .map(|node| (node_key(node), node))
        .collect()
}

fn capped(items: Vec<Value>, limit: usize) -> Value {
    let total = items.len();
    let shown: Vec<Value> = items.into_iter().take(limit).collect();
    json!({ "total": total, "items": shown })
}

/// Diff two UI trees into `{counts, added, removed, moved}` (each list capped at `limit`).
pub(crate) fn node_delta(before: &[UiNodeBin], after: &[UiNodeBin], limit: usize) -> Value {
    let before_index = index(before);
    let after_index = index(after);

    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut moved = Vec::new();

    for (key, node) in &after_index {
        match before_index.get(key) {
            None => added.push(node_summary(node)),
            Some(old) if center(old) != center(node) => {
                let mut summary = node_summary(node);
                if let Some(map) = summary.as_object_mut() {
                    map.insert("from".into(), json!(center(old)));
                }
                moved.push(summary);
            }
            Some(_) => {}
        }
    }
    for (key, node) in &before_index {
        if !after_index.contains_key(key) {
            removed.push(node_summary(node));
        }
    }

    let counts = json!({
        "added": added.len(),
        "removed": removed.len(),
        "moved": moved.len(),
    });
    json!({
        "counts": counts,
        "added": capped(added, limit),
        "removed": capped(removed, limit),
        "moved": capped(moved, limit),
    })
}

/// True when the two trees differ in any node the agent can see.
pub(crate) fn changed(before: &[UiNodeBin], after: &[UiNodeBin]) -> bool {
    !before
        .iter()
        .filter(|node| interesting(node))
        .eq(after.iter().filter(|node| interesting(node)))
}

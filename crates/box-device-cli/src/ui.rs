//! UI tree helpers: binary nodes to UiNode and fast/adb fallback.

use box_adb::AdbClient;
use box_ui::{Rect, UiNode, dump_ui_via_adb};

use crate::agent::connect_remote;
use crate::record;

fn to_ui_nodes(nodes: Vec<box_proto::UiNodeBin>) -> Vec<UiNode> {
    nodes
        .into_iter()
        .map(|n| UiNode {
            resource_id: n.id,
            text: n.text,
            content_desc: n.desc,
            class_name: String::new(),
            clickable: n.clickable,
            enabled: true,
            bounds: Some(Rect {
                left: n.bounds[0],
                top: n.bounds[1],
                right: n.bounds[2],
                bottom: n.bounds[3],
            }),
        })
        .collect()
}

pub(crate) fn fast_or_adb_ui_nodes(adb: &AdbClient, serial: &str) -> Result<Vec<UiNode>, String> {
    if let Ok((mut remote, _lease)) = connect_remote(adb, serial) {
        let bin_nodes = remote
            .get_ui_snapshot(false)
            .map(|snap| snap.nodes)
            .or_else(|_| remote.get_ui_tree_bin());
        if let Ok(nodes) = bin_nodes {
            return Ok(to_ui_nodes(nodes));
        }
    }
    dump_ui_via_adb(adb, serial).map_err(|e| e.to_string())
}


pub(crate) fn note_pointer_target(adb: &AdbClient, serial: &str, x: i32, y: i32) {
    if !record::is_active() {
        return;
    }
    if let Ok(nodes) = fast_or_adb_ui_nodes(adb, serial)
        && let Some(target) = record::target_at(&nodes, x, y)
    {
        record::note_target(target);
    }
}

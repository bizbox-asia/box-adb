//! UI tree helpers: binary nodes to UiNode and fast/adb fallback.

use box_adb::AdbClient;
use box_client::RemoteClient;
use box_proto::{UiNodeV2, UiSnapshotV2};
use box_ui::{Rect, UiNode, dump_ui_via_adb};

use crate::agent::connect_remote;
use crate::record;

fn to_ui_node(node: UiNodeV2) -> UiNode {
    let bounds = node.bounds;
    let text = node.display_text().to_owned();
    UiNode {
        resource_id: node.id,
        text,
        content_desc: node.desc,
        class_name: node.class,
        clickable: node.clickable,
        enabled: node.enabled,
        bounds: Some(Rect {
            left: bounds[0],
            top: bounds[1],
            right: bounds[2],
            bottom: bounds[3],
        }),
    }
}

pub(crate) fn to_ui_nodes(nodes: Vec<UiNodeV2>) -> Vec<UiNode> {
    nodes.into_iter().map(to_ui_node).collect()
}

fn from_ui_node(node: UiNode) -> UiNodeV2 {
    let bounds = node.bounds.unwrap_or(Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    });
    UiNodeV2 {
        id: node.resource_id,
        text: node.text,
        desc: node.content_desc,
        class: node.class_name,
        clickable: node.clickable,
        enabled: node.enabled,
        visible: true,
        bounds: [bounds.left, bounds.top, bounds.right, bounds.bottom],
        ..UiNodeV2::default()
    }
}

/// Envelope v2 snapshot from the agent (windows + hierarchy + attributes),
/// falling back to the uiautomator XML dump.
pub(crate) fn fast_or_adb_ui_snapshot(
    adb: &AdbClient,
    serial: &str,
    refresh: bool,
) -> Result<UiSnapshotV2, String> {
    if let Ok((mut remote, _lease)) = connect_remote(adb, serial) {
        let snapshot = remote
            .get_ui_snapshot_v2(refresh)
            .or_else(|_| remote.get_ui_tree_bin_v2());
        if let Ok(snapshot) = snapshot {
            return Ok(snapshot);
        }
    }
    let nodes = dump_ui_via_adb(adb, serial).map_err(|e| e.to_string())?;
    Ok(UiSnapshotV2 {
        nodes: nodes.into_iter().map(from_ui_node).collect(),
        ..UiSnapshotV2::default()
    })
}

pub(crate) fn fast_or_adb_ui_nodes(
    adb: &AdbClient,
    serial: &str,
    refresh: bool,
) -> Result<Vec<UiNode>, String> {
    fast_or_adb_ui_snapshot(adb, serial, refresh).map(|snapshot| to_ui_nodes(snapshot.nodes))
}

/// Human-readable `dump-ui` lines shared by the live CLI and the daemon.
pub(crate) fn dump_lines(snapshot: &UiSnapshotV2) -> Vec<String> {
    let mut lines = Vec::new();
    for window in &snapshot.windows {
        lines.push(format!(
            "window id={} type={} layer={} active={} focused={} bounds={:?} title={:?}",
            window.id,
            window.kind_name(),
            window.layer,
            window.active,
            window.focused,
            window.bounds,
            window.title
        ));
    }
    for n in snapshot.nodes.iter().filter(|n| {
        n.clickable
            || !n.text.is_empty()
            || !n.desc.is_empty()
            || n.scrollable
            || n.editable
            || n.checkable
    }) {
        let pt = (
            (n.bounds[0] + n.bounds[2]) / 2,
            (n.bounds[1] + n.bounds[3]) / 2,
        );
        lines.push(format!(
            "clickable={} center={:?} id={} desc={:?} text={:?} class={} enabled={} scrollable={} checked={} hint={:?} actions={:?} window={} path={}",
            n.clickable,
            pt,
            n.id,
            n.desc,
            n.display_text(),
            n.class,
            n.enabled,
            n.scrollable,
            n.checked,
            n.display_hint(),
            box_proto::ui_action_names(n.actions),
            n.window_id,
            n.path
        ));
    }
    lines
}


pub(crate) fn note_pointer_target(adb: &AdbClient, serial: &str, x: i32, y: i32) {
    if !record::is_active() {
        return;
    }
    if let Ok(nodes) = fast_or_adb_ui_nodes(adb, serial, false)
        && let Some(target) = record::target_at(&nodes, x, y)
    {
        record::note_target(target);
    }
}

/// Same as [`note_pointer_target`], but reuses an already-open agent socket.
pub(crate) fn note_pointer_target_on(remote: &mut RemoteClient, x: i32, y: i32) {
    if !record::is_active() {
        return;
    }
    let nodes = remote
        .get_ui_snapshot_v2(false)
        .map(|snap| to_ui_nodes(snap.nodes))
        .or_else(|_| remote.get_ui_tree_bin_v2().map(|snap| to_ui_nodes(snap.nodes)));
    if let Ok(nodes) = nodes
        && let Some(target) = record::target_at(&nodes, x, y)
    {
        record::note_target(target);
    }
}

/// A node returned by the on-device `findUiNodeJson` search (live tree).
#[derive(Debug, PartialEq)]
pub(crate) struct FoundNode {
    pub id: String,
    pub text: String,
    pub desc: String,
    pub clickable: bool,
    pub bounds: Rect,
}

pub(crate) fn parse_found_node(raw: &str) -> Option<FoundNode> {
    let value: serde_json::Value = serde_json::from_str(raw).ok()?;
    let node = value.as_array()?.first()?;
    let bounds = node.get("bounds")?.as_array()?;
    if bounds.len() != 4 {
        return None;
    }
    let mut values = [0i32; 4];
    for (slot, raw) in values.iter_mut().zip(bounds) {
        *slot = raw.as_i64()?.try_into().ok()?;
    }
    Some(FoundNode {
        id: node.get("id").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
        text: node.get("text").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
        desc: node.get("desc").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
        clickable: node.get("clickable").and_then(|v| v.as_bool()).unwrap_or(false),
        bounds: Rect {
            left: values[0],
            top: values[1],
            right: values[2],
            bottom: values[3],
        },
    })
}

pub(crate) fn found_label(node: &FoundNode) -> String {
    for (key, value) in [("text", &node.text), ("desc", &node.desc), ("id", &node.id)] {
        if !value.is_empty() {
            return format!("{key}={value:?}");
        }
    }
    "-".to_owned()
}

/// Search the live accessibility tree on-device (no cached snapshot).
pub(crate) fn find_node_fast(
    remote: &mut RemoteClient,
    query: &str,
) -> Result<Option<FoundNode>, String> {
    let raw = remote.find_ui_node(query).map_err(|e| format!("{e:?}"))?;
    Ok(parse_found_node(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_live_found_node_json() {
        let raw = r#"[{"id":"com.instagram.barcelona:id/row","text":"AI phim","desc":"","clickable":true,"bounds":[10,20,110,220]}]"#;
        let node = parse_found_node(raw).unwrap();
        assert_eq!(node.text, "AI phim");
        assert!(node.clickable);
        assert_eq!(node.bounds.center(), (60, 120));
        assert!(parse_found_node("[]").is_none());
        assert!(parse_found_node("not json").is_none());
    }

    #[test]
    fn v2_nodes_keep_class_enabled_and_redact_passwords() {
        let node = UiNodeV2 {
            id: "pkg:id/field".to_owned(),
            text: "secret".to_owned(),
            class: "android.widget.EditText".to_owned(),
            enabled: false,
            password: true,
            bounds: [1, 2, 3, 4],
            ..UiNodeV2::default()
        };
        let ui = to_ui_node(node);
        assert_eq!(ui.text, "<password>");
        assert_eq!(ui.class_name, "android.widget.EditText");
        assert!(!ui.enabled);
        assert_eq!(ui.bounds.unwrap().center(), (2, 3));
    }

    #[test]
    fn xml_fallback_nodes_roundtrip_into_v2() {
        let ui = UiNode {
            resource_id: "pkg:id/button".to_owned(),
            text: "Send".to_owned(),
            content_desc: "send".to_owned(),
            class_name: "android.widget.Button".to_owned(),
            clickable: true,
            enabled: true,
            bounds: Some(Rect {
                left: 1,
                top: 2,
                right: 3,
                bottom: 4,
            }),
        };
        let v2 = from_ui_node(ui.clone());
        assert_eq!(v2.class, "android.widget.Button");
        assert_eq!(v2.bounds, [1, 2, 3, 4]);
        assert_eq!(to_ui_node(v2), ui);

        let no_bounds = UiNode { bounds: None, ..ui };
        assert_eq!(from_ui_node(no_bounds).bounds, [0, 0, 0, 0]);
    }
}

//! UI tree helpers: binary nodes to UiNode and fast/adb fallback.

use box_adb::AdbClient;
use box_client::RemoteClient;
use box_proto::{BoxLensNode, BoxLensSnapshot};
use box_ui::flow::{
    ScrollDirection, ScrollToFindDriver, ScrollToFindOptions, ScrollToFindResult, content_bounds,
    largest_scrollable_bounds, scroll_to_find,
};
use box_ui::{Rect, UiNode, dump_ui_via_adb};

use crate::agent::connect_remote;
use crate::record;

fn to_ui_node(node: BoxLensNode) -> UiNode {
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

pub(crate) fn to_ui_nodes(nodes: Vec<BoxLensNode>) -> Vec<UiNode> {
    nodes.into_iter().map(to_ui_node).collect()
}

fn from_ui_node(node: UiNode) -> BoxLensNode {
    let bounds = node.bounds.unwrap_or(Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    });
    BoxLensNode {
        id: node.resource_id,
        text: node.text,
        desc: node.content_desc,
        class: node.class_name,
        clickable: node.clickable,
        enabled: node.enabled,
        visible: true,
        bounds: [bounds.left, bounds.top, bounds.right, bounds.bottom],
        ..BoxLensNode::default()
    }
}

/// BoxLens snapshot from the agent (windows + hierarchy + attributes),
/// falling back to the uiautomator XML dump when no agent is available.
pub(crate) fn fast_or_adb_ui_snapshot(
    adb: &AdbClient,
    serial: &str,
    refresh: bool,
) -> Result<BoxLensSnapshot, String> {
    let mut agent_error = None;
    if let Ok((mut remote, _lease)) = connect_remote(adb, serial) {
        let snapshot = remote
            .get_box_lens_snapshot(refresh)
            .or_else(|_| remote.get_box_lens_tree());
        match snapshot {
            Ok(snapshot) => return Ok(snapshot),
            Err(error) => agent_error = Some(format!("box-agent: {error:?}")),
        }
    }
    match dump_ui_via_adb(adb, serial) {
        Ok(nodes) => Ok(BoxLensSnapshot {
            nodes: nodes.into_iter().map(from_ui_node).collect(),
            ..BoxLensSnapshot::default()
        }),
        Err(adb_error) => Err(match agent_error {
            Some(agent_error) => format!("{agent_error}; adb fallback: {adb_error}"),
            None => adb_error.to_string(),
        }),
    }
}

pub(crate) fn fast_or_adb_ui_nodes(
    adb: &AdbClient,
    serial: &str,
    refresh: bool,
) -> Result<Vec<UiNode>, String> {
    fast_or_adb_ui_snapshot(adb, serial, refresh).map(|snapshot| to_ui_nodes(snapshot.nodes))
}

/// Human-readable `dump-ui` lines shared by the live CLI and the daemon.
pub(crate) fn dump_lines(snapshot: &BoxLensSnapshot) -> Vec<String> {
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
        .get_box_lens_snapshot(false)
        .map(|snap| to_ui_nodes(snap.nodes))
        .or_else(|_| remote.get_box_lens_tree().map(|snap| to_ui_nodes(snap.nodes)));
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

/// Parsed `scroll-to-find` arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ScrollToFindArgs {
    pub(crate) query: String,
    pub(crate) serial: Option<String>,
    pub(crate) options: ScrollToFindOptions,
}

pub(crate) fn parse_scroll_to_find_args(args: &[String]) -> Result<ScrollToFindArgs, String> {
    let usage = "usage: box-adb device scroll-to-find <selector> [--max-swipes N] [--direction up|down|left|right] [--duration MS] [--settle-ms MS] [serial_or_alias]";
    let mut options = ScrollToFindOptions::default();
    let mut query: Option<String> = None;
    let mut serial: Option<String> = None;
    let mut index = 1;
    while index < args.len() {
        let arg = args[index].as_str();
        let (flag, inline_value) = match arg.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value)),
            _ => (arg, None),
        };
        match flag {
            "--max-swipes" | "--direction" | "--duration" | "--settle-ms" => {
                let value = match inline_value {
                    Some(value) => value,
                    None => {
                        index += 1;
                        args.get(index)
                            .map(String::as_str)
                            .ok_or_else(|| format!("missing value for {flag}"))?
                    }
                };
                match flag {
                    "--max-swipes" => {
                        options.max_swipes = value
                            .parse::<usize>()
                            .ok()
                            .filter(|value| *value <= 1_000)
                            .ok_or_else(|| format!("invalid value for --max-swipes: {value}"))?;
                    }
                    "--direction" => {
                        options.direction = ScrollDirection::parse(value).map_err(|error| {
                            format!("invalid value for --direction: {value} ({error})")
                        })?;
                    }
                    "--duration" => {
                        options.duration_ms = value
                            .parse::<u64>()
                            .ok()
                            .filter(|value| *value > 0 && *value <= 10_000)
                            .ok_or_else(|| format!("invalid value for --duration: {value}"))?;
                    }
                    "--settle-ms" => {
                        options.settle_ms = value
                            .parse::<u64>()
                            .ok()
                            .filter(|value| *value <= 10_000)
                            .ok_or_else(|| format!("invalid value for --settle-ms: {value}"))?;
                    }
                    _ => unreachable!(),
                }
            }
            _ if arg.starts_with('-') => {
                return Err(format!("unknown option for scroll-to-find: {arg}"));
            }
            _ => {
                if query.is_none() {
                    query = Some(arg.to_owned());
                } else if serial.is_none() {
                    serial = Some(arg.to_owned());
                } else {
                    return Err(format!("unexpected argument: {arg}"));
                }
            }
        }
        index += 1;
    }
    let query = query.ok_or_else(|| usage.to_owned())?;
    Ok(ScrollToFindArgs {
        query,
        serial,
        options,
    })
}

struct RemoteScrollDriver<'a> {
    remote: &'a mut RemoteClient,
    selector: &'a str,
    duration_ms: u64,
}

impl ScrollToFindDriver for RemoteScrollDriver<'_> {
    type Found = FoundNode;
    type Snapshot = Vec<BoxLensNode>;

    fn find(&mut self) -> Result<Option<FoundNode>, String> {
        find_node_fast(self.remote, self.selector)
    }

    fn snapshot(&mut self) -> Result<Self::Snapshot, String> {
        self.remote
            .get_box_lens_snapshot(true)
            .map(|snapshot| snapshot.nodes)
            .map_err(|error| format!("{error:?}"))
    }

    fn scroll(
        &mut self,
        snapshot: &Self::Snapshot,
        direction: ScrollDirection,
    ) -> Result<(), String> {
        let bounds = largest_scrollable_bounds(snapshot)
            .or_else(|| content_bounds(snapshot))
            .unwrap_or(Rect {
                left: 0,
                top: 0,
                right: 1080,
                bottom: 2340,
            });
        let (from, to) = direction.swipe(bounds);
        self.remote
            .timed_swipe(
                from,
                to,
                std::time::Duration::from_millis(self.duration_ms.max(1)),
            )
            .map_err(|error| format!("{error:?}"))
    }
}

/// Scroll until the selector matches and return the found node plus swipe count.
pub(crate) fn scroll_to_find_on_remote(
    remote: &mut RemoteClient,
    query: &str,
    options: &ScrollToFindOptions,
) -> Result<ScrollToFindResult<FoundNode>, String> {
    let mut driver = RemoteScrollDriver {
        remote,
        selector: query,
        duration_ms: options.duration_ms,
    };
    scroll_to_find(&mut driver, options)
}

/// Format a scroll-to-find result the same way `find-text` prints a match.
pub(crate) fn scroll_to_find_line(
    query: &str,
    result: &ScrollToFindResult<FoundNode>,
) -> Result<String, String> {
    match &result.found {
        Some(node) => {
            let (x, y) = node.bounds.center();
            Ok(format!(
                "tap=({x}, {y}) id={:?} desc={:?} text={:?} clickable={} swipes={}",
                node.id, node.desc, node.text, node.clickable, result.swipes
            ))
        }
        None if result.reached_end => Err(format!(
            "no UI node matches {query:?} (reached end after {} swipe(s))",
            result.swipes
        )),
        None => Err(format!(
            "no UI node matches {query:?} after {} swipe(s)",
            result.swipes
        )),
    }
}

/// Parse `act-text <query> <action> [text] [serial]`: the text argument is
/// only consumed by `set-text`, otherwise the 4th argument is the serial.
pub(crate) fn parse_act_args(args: &[String]) -> Result<(&str, u32, &str, Option<&str>), String> {
    let usage = "usage: act-text <query> <action> [text] [serial_or_alias]";
    let query = args.get(1).map(String::as_str).ok_or(usage)?;
    let name = args.get(2).map(String::as_str).ok_or(usage)?;
    let action = box_proto::parse_ui_action(name).ok_or_else(|| {
        format!("unknown UI action {name:?} (try click, long-click, set-text, scroll-forward, ...)")
    })?;
    let extra = args.get(3).map(String::as_str);
    if action == box_proto::UI_ACTION_SET_TEXT {
        Ok((query, action, extra.unwrap_or(""), args.get(4).map(String::as_str)))
    } else {
        Ok((query, action, "", extra))
    }
}

/// Perform a semantic action on the first matching node and format the result.
pub(crate) fn act_on_node(
    remote: &mut RemoteClient,
    query: &str,
    action: u32,
    text: &str,
) -> Result<String, String> {
    let (ok, node) = remote
        .perform_ui_node(query, action, text)
        .map_err(|e| format!("{e:?}"))?;
    let label = parse_found_node(&node)
        .map(|found| found_label(&found))
        .unwrap_or_else(|| "-".to_owned());
    let name = box_proto::ui_action_names(action)
        .first()
        .copied()
        .unwrap_or("action");
    Ok(format!("{name} ok={ok} node={label}"))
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
    fn parses_act_text_arguments() {
        let args = |parts: &[&str]| parts.iter().map(|part| part.to_string()).collect::<Vec<_>>();
        assert_eq!(
            parse_act_args(&args(&["act-text", "id=save", "click"])),
            Ok(("id=save", box_proto::UI_ACTION_CLICK, "", None))
        );
        assert_eq!(
            parse_act_args(&args(&["act-text", "id=save", "click", "SERIAL"])),
            Ok(("id=save", box_proto::UI_ACTION_CLICK, "", Some("SERIAL")))
        );
        assert_eq!(
            parse_act_args(&args(&["act-text", "id=field", "set-text", "hello", "SERIAL"])),
            Ok(("id=field", box_proto::UI_ACTION_SET_TEXT, "hello", Some("SERIAL")))
        );
        assert!(parse_act_args(&args(&["act-text", "id=field", "boom"])).is_err());
        assert!(parse_act_args(&args(&["act-text"])).is_err());
    }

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
    fn box_lens_nodes_keep_class_enabled_and_redact_passwords() {
        let node = BoxLensNode {
            id: "pkg:id/field".to_owned(),
            text: "secret".to_owned(),
            class: "android.widget.EditText".to_owned(),
            enabled: false,
            password: true,
            bounds: [1, 2, 3, 4],
            ..BoxLensNode::default()
        };
        let ui = to_ui_node(node);
        assert_eq!(ui.text, "<password>");
        assert_eq!(ui.class_name, "android.widget.EditText");
        assert!(!ui.enabled);
        assert_eq!(ui.bounds.unwrap().center(), (2, 3));
    }

    #[test]
    fn xml_fallback_nodes_roundtrip_into_box_lens() {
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
        let snapshot = from_ui_node(ui.clone());
        assert_eq!(snapshot.class, "android.widget.Button");
        assert_eq!(snapshot.bounds, [1, 2, 3, 4]);
        assert_eq!(to_ui_node(snapshot), ui);

        let no_bounds = UiNode { bounds: None, ..ui };
        assert_eq!(from_ui_node(no_bounds).bounds, [0, 0, 0, 0]);
    }
}

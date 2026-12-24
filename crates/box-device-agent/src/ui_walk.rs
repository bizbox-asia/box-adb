//! Rust-owned UI tree walk over the minimal Java facade.
//!
//! Java only exposes raw nodes (`windows`, `root`, `children`, `props`,
//! `perform`); every decision lives here: window/node caps, visibility
//! pruning, inclusion rules, parent/depth/path bookkeeping and the final
//! [`BoxLensSnapshot`] construction.

use box_proto::{
    BOX_LENS_MAX_NODES, BOX_LENS_MAX_WINDOWS, BoxLensNode, BoxLensSnapshot, BoxLensWindow,
    UI_WINDOW_APPLICATION,
};

// Node flag bits, mirrored from the Java facade (`UI_FLAG_*` in Server.java).
pub const UI_FLAG_CLICKABLE: u32 = 1 << 0;
pub const UI_FLAG_LONG_CLICKABLE: u32 = 1 << 1;
pub const UI_FLAG_ENABLED: u32 = 1 << 2;
pub const UI_FLAG_FOCUSABLE: u32 = 1 << 3;
pub const UI_FLAG_FOCUSED: u32 = 1 << 4;
pub const UI_FLAG_SELECTED: u32 = 1 << 5;
pub const UI_FLAG_CHECKABLE: u32 = 1 << 6;
pub const UI_FLAG_CHECKED: u32 = 1 << 7;
pub const UI_FLAG_SCROLLABLE: u32 = 1 << 8;
pub const UI_FLAG_EDITABLE: u32 = 1 << 9;
pub const UI_FLAG_PASSWORD: u32 = 1 << 10;
pub const UI_FLAG_VISIBLE: u32 = 1 << 11;

// Action bits, mirrored from the Java facade (`UI_ACTION_*` in Server.java).
pub const UI_ACTION_CLICK: u32 = 1;
pub const UI_ACTION_LONG_CLICK: u32 = 1 << 1;
pub const UI_ACTION_SET_TEXT: u32 = 1 << 2;
pub const UI_ACTION_SCROLL_FORWARD: u32 = 1 << 3;
pub const UI_ACTION_SCROLL_BACKWARD: u32 = 1 << 4;
pub const UI_ACTION_SHOW_ON_SCREEN: u32 = 1 << 5;
pub const UI_ACTION_EXPAND: u32 = 1 << 6;
pub const UI_ACTION_COLLAPSE: u32 = 1 << 7;
pub const UI_ACTION_DISMISS: u32 = 1 << 8;
pub const UI_ACTION_SELECT: u32 = 1 << 11;
pub const UI_ACTION_FOCUS: u32 = 1 << 12;
pub const UI_ACTION_COPY: u32 = 1 << 13;
pub const UI_ACTION_PASTE: u32 = 1 << 14;
pub const UI_ACTION_CUT: u32 = 1 << 15;

/// Raw node properties as published by the Java facade.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RawNodeProps {
    pub window_id: i32,
    pub bounds: [i32; 4],
    pub actions: u32,
    pub flags: u32,
    pub id: String,
    pub text: String,
    pub desc: String,
    pub hint: String,
    pub state_desc: String,
    pub class: String,
    pub package: String,
}

impl RawNodeProps {
    fn has(&self, flag: u32) -> bool {
        self.flags & flag != 0
    }

    pub fn visible(&self) -> bool {
        self.has(UI_FLAG_VISIBLE)
    }

    /// Same inclusion rule as the legacy Java walker: interactive or
    /// informative nodes only, so the payload stays small.
    pub fn include(&self) -> bool {
        self.has(UI_FLAG_CLICKABLE)
            || self.has(UI_FLAG_LONG_CLICKABLE)
            || self.has(UI_FLAG_SCROLLABLE)
            || self.has(UI_FLAG_EDITABLE)
            || self.has(UI_FLAG_CHECKABLE)
            || self.has(UI_FLAG_FOCUSABLE)
            || self.has(UI_FLAG_FOCUSED)
            || self.has(UI_FLAG_SELECTED)
            || !self.text.is_empty()
            || !self.desc.is_empty()
            || !self.hint.is_empty()
            || !self.state_desc.is_empty()
            || self.actions != 0
    }
}

/// The minimal surface Rust needs from Java. Handles are opaque node ids that
/// stay valid until the next [`UiFacade::reset`].
pub trait UiFacade {
    fn reset(&mut self) -> Result<(), String>;
    fn window_count(&mut self) -> Result<usize, String>;
    fn window_props(&mut self, index: usize) -> Result<BoxLensWindow, String>;
    fn window_root(&mut self, index: usize) -> Result<u64, String>;
    fn children(&mut self, handle: u64) -> Result<Vec<u64>, String>;
    fn node_props(&mut self, handle: u64) -> Result<RawNodeProps, String>;
    fn perform(&mut self, handle: u64, action: u32, text: &str) -> Result<bool, String>;
}

struct WalkItem {
    handle: u64,
    parent: usize,
    depth: usize,
    path: String,
    props: Option<RawNodeProps>,
}

/// Walk every window and build the BoxLens snapshot. Mirrors the legacy Java
/// walker (window cap 32, node cap 400, invisible subtrees pruned).
pub fn walk_ui_tree(facade: &mut impl UiFacade) -> Result<BoxLensSnapshot, String> {
    facade.reset()?;
    let window_count = facade.window_count()?.min(BOX_LENS_MAX_WINDOWS);
    let mut windows = Vec::new();
    let mut nodes: Vec<BoxLensNode> = Vec::new();
    let mut active_package: Option<String> = None;

    for index in 0..window_count {
        let window = match facade.window_props(index) {
            Ok(window) => window,
            Err(_) => continue,
        };
        let root = match facade.window_root(index) {
            Ok(root) if root != 0 => root,
            _ => continue,
        };
        let root_props = match facade.node_props(root) {
            Ok(props) => props,
            Err(_) => continue,
        };
        if active_package.is_none()
            && window.kind == UI_WINDOW_APPLICATION
            && window.active
            && window.focused
            && !root_props.package.is_empty()
        {
            active_package = Some(root_props.package.clone());
        }
        windows.push(window);

        let mut stack = vec![WalkItem {
            handle: root,
            parent: usize::MAX,
            depth: 0,
            path: "0".to_owned(),
            props: Some(root_props),
        }];
        while let Some(item) = stack.pop() {
            if nodes.len() >= BOX_LENS_MAX_NODES {
                break;
            }
            let props = match item.props {
                Some(props) => props,
                None => match facade.node_props(item.handle) {
                    Ok(props) => props,
                    Err(_) => continue,
                },
            };
            if !props.visible() {
                continue;
            }

            let mut self_index = item.parent;
            if props.include() {
                self_index = nodes.len();
                let parent = if item.parent == usize::MAX {
                    u16::MAX
                } else {
                    item.parent as u16
                };
                nodes.push(BoxLensNode {
                    id: props.id.clone(),
                    text: props.text.clone(),
                    desc: props.desc.clone(),
                    hint: props.hint.clone(),
                    state_desc: props.state_desc.clone(),
                    class: props.class.clone(),
                    package: props.package.clone(),
                    path: item.path.clone(),
                    window_id: props.window_id,
                    parent,
                    depth: item.depth as u16,
                    actions: props.actions,
                    bounds: props.bounds,
                    clickable: props.has(UI_FLAG_CLICKABLE),
                    long_clickable: props.has(UI_FLAG_LONG_CLICKABLE),
                    enabled: props.has(UI_FLAG_ENABLED),
                    focusable: props.has(UI_FLAG_FOCUSABLE),
                    focused: props.has(UI_FLAG_FOCUSED),
                    selected: props.has(UI_FLAG_SELECTED),
                    checkable: props.has(UI_FLAG_CHECKABLE),
                    checked: props.has(UI_FLAG_CHECKED),
                    scrollable: props.has(UI_FLAG_SCROLLABLE),
                    editable: props.has(UI_FLAG_EDITABLE),
                    password: props.has(UI_FLAG_PASSWORD),
                    visible: true,
                });
            }

            let children = match facade.children(item.handle) {
                Ok(children) => children,
                Err(_) => continue,
            };
            for (child_index, child) in children.into_iter().enumerate().rev() {
                if child == 0 {
                    continue;
                }
                stack.push(WalkItem {
                    handle: child,
                    parent: self_index,
                    depth: item.depth + 1,
                    path: format!("{}/{child_index}", item.path),
                    props: None,
                });
            }
        }
    }

    Ok(BoxLensSnapshot {
        active_package,
        activity: None,
        windows,
        nodes,
    })
}

/// Parsed `find-text` query: either a plain substring or `key=value` clauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    clauses: Vec<(String, String)>,
    plain: Option<String>,
}

impl Selector {
    pub fn parse(query: &str) -> Self {
        let clauses: Vec<(String, String)> = query
            .split(';')
            .filter_map(|part| {
                let (key, value) = part.split_once('=')?;
                let (key, value) = (key.trim(), value.trim());
                (!key.is_empty()).then(|| (key.to_owned(), value.to_owned()))
            })
            .collect();
        let plain = clauses.is_empty().then(|| query.to_lowercase());
        Selector { clauses, plain }
    }

    pub fn matches(&self, props: &RawNodeProps) -> bool {
        if let Some(plain) = &self.plain {
            return props.text.to_lowercase().contains(plain)
                || props.desc.to_lowercase().contains(plain)
                || props.id.to_lowercase().contains(plain);
        }
        self.clauses.iter().all(|(key, value)| match key.as_str() {
            "id_suffix" => props.id.ends_with(value),
            "id_contains" => props.id.contains(value),
            "text" => props.text == *value,
            "text_contains" => props.text.to_lowercase().contains(&value.to_lowercase()),
            "desc_contains" => props.desc.to_lowercase().contains(&value.to_lowercase()),
            "class_contains" => props.class.contains(value),
            "enabled" => props.has(UI_FLAG_ENABLED) == value.eq_ignore_ascii_case("true"),
            "clickable" => props.has(UI_FLAG_CLICKABLE) == value.eq_ignore_ascii_case("true"),
            "scrollable" => props.has(UI_FLAG_SCROLLABLE) == value.eq_ignore_ascii_case("true"),
            "checked" => props.has(UI_FLAG_CHECKED) == value.eq_ignore_ascii_case("true"),
            "editable" => props.has(UI_FLAG_EDITABLE) == value.eq_ignore_ascii_case("true"),
            "password" => props.has(UI_FLAG_PASSWORD) == value.eq_ignore_ascii_case("true"),
            _ => false,
        })
    }
}

/// First visible node matching a selector, with its window path and the
/// facade handle so callers can act on it before the next reset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundNode {
    pub props: RawNodeProps,
    pub path: String,
    pub handle: u64,
}

/// Early-exit selector walk: returns as soon as one node matches.
pub fn find_ui_node(
    facade: &mut impl UiFacade,
    selector: &Selector,
) -> Result<Option<FoundNode>, String> {
    facade.reset()?;
    let window_count = facade.window_count()?.min(BOX_LENS_MAX_WINDOWS);
    for index in 0..window_count {
        let root = match facade.window_root(index) {
            Ok(root) if root != 0 => root,
            _ => continue,
        };
        let mut stack = vec![(root, "0".to_owned())];
        while let Some((handle, path)) = stack.pop() {
            let props = match facade.node_props(handle) {
                Ok(props) => props,
                Err(_) => continue,
            };
            // Like the legacy finder, invisible nodes are not matched but
            // their subtree is still searched.
            if props.visible() && selector.matches(&props) {
                return Ok(Some(FoundNode {
                    props,
                    path,
                    handle,
                }));
            }
            let children = match facade.children(handle) {
                Ok(children) => children,
                Err(_) => continue,
            };
            for (child_index, child) in children.into_iter().enumerate().rev() {
                if child != 0 {
                    stack.push((child, format!("{path}/{child_index}")));
                }
            }
        }
    }
    Ok(None)
}

/// Legacy `GetUiTree` JSON: the same flat array the Java walker produced,
/// but built from the BoxLens snapshot (multi-window included).
pub fn legacy_json(snapshot: &BoxLensSnapshot) -> String {
    let mut out = String::from("[");
    let mut first = true;
    for node in snapshot
        .nodes
        .iter()
        .filter(|node| node.clickable || !node.text.is_empty() || !node.desc.is_empty())
        .take(BOX_LENS_MAX_NODES)
    {
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str(&format!(
            "{{\"id\":\"{}\",\"text\":\"{}\",\"desc\":\"{}\",\"clickable\":{},\"bounds\":[{},{},{},{}]}}",
            json_escape(&node.id),
            json_escape(&node.text),
            json_escape(&node.desc),
            node.clickable,
            node.bounds[0],
            node.bounds[1],
            node.bounds[2],
            node.bounds[3]
        ));
    }
    out.push(']');
    out
}

fn json_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c >= ' ' => out.push(c),
            _ => {}
        }
    }
    out
}

/// Wire-compatible with the legacy `findUiNodeJson` output consumed by the CLI.
pub fn found_node_json(found: &FoundNode) -> String {
    let props = &found.props;
    format!(
        "[{{\"id\":\"{}\",\"text\":\"{}\",\"desc\":\"{}\",\"class\":\"{}\",\
\"clickable\":{},\"enabled\":{},\"scrollable\":{},\"checked\":{},\"editable\":{},\
\"password\":{},\"actions\":{},\"path\":\"{}\",\"bounds\":[{},{},{},{}]}}]",
        json_escape(&props.id),
        json_escape(&props.text),
        json_escape(&props.desc),
        json_escape(&props.class),
        props.has(UI_FLAG_CLICKABLE),
        props.has(UI_FLAG_ENABLED),
        props.has(UI_FLAG_SCROLLABLE),
        props.has(UI_FLAG_CHECKED),
        props.has(UI_FLAG_EDITABLE),
        props.has(UI_FLAG_PASSWORD),
        props.actions,
        json_escape(&found.path),
        props.bounds[0],
        props.bounds[1],
        props.bounds[2],
        props.bounds[3]
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use box_proto::UI_WINDOW_SYSTEM;

    #[derive(Default)]
    struct MockFacade {
        windows: Vec<(BoxLensWindow, u64)>,
        nodes: std::collections::HashMap<u64, (RawNodeProps, Vec<u64>)>,
        resets: usize,
    }

    impl UiFacade for MockFacade {
        fn reset(&mut self) -> Result<(), String> {
            self.resets += 1;
            Ok(())
        }
        fn window_count(&mut self) -> Result<usize, String> {
            Ok(self.windows.len())
        }
        fn window_props(&mut self, index: usize) -> Result<BoxLensWindow, String> {
            Ok(self.windows[index].0.clone())
        }
        fn window_root(&mut self, index: usize) -> Result<u64, String> {
            Ok(self.windows[index].1)
        }
        fn children(&mut self, handle: u64) -> Result<Vec<u64>, String> {
            Ok(self
                .nodes
                .get(&handle)
                .map(|node| node.1.clone())
                .unwrap_or_default())
        }
        fn node_props(&mut self, handle: u64) -> Result<RawNodeProps, String> {
            self.nodes
                .get(&handle)
                .map(|node| node.0.clone())
                .ok_or_else(|| "unknown handle".to_owned())
        }
        fn perform(&mut self, _handle: u64, _action: u32, _text: &str) -> Result<bool, String> {
            Ok(true)
        }
    }

    fn window(kind: u8, active: bool, focused: bool) -> BoxLensWindow {
        BoxLensWindow {
            id: 7,
            kind,
            layer: 1,
            active,
            focused,
            bounds: [0, 0, 1080, 2340],
            title: String::new(),
        }
    }

    fn props(package: &str, text: &str, flags: u32) -> RawNodeProps {
        RawNodeProps {
            window_id: 7,
            bounds: [0, 0, 10, 10],
            package: package.to_owned(),
            text: text.to_owned(),
            flags: flags | UI_FLAG_VISIBLE,
            ..RawNodeProps::default()
        }
    }

    #[test]
    fn walks_windows_and_keeps_nearest_included_ancestor() {
        let mut facade = MockFacade {
            windows: vec![(window(UI_WINDOW_APPLICATION, true, true), 1)],
            ..MockFacade::default()
        };
        facade
            .nodes
            .insert(1, (props("com.test", "", UI_FLAG_FOCUSABLE), vec![2, 3]));
        facade
            .nodes
            .insert(2, (props("com.test", "Hello", UI_FLAG_CLICKABLE), vec![]));
        // Not included, but its child is: the child keeps node 1 as parent.
        facade.nodes.insert(3, (props("com.test", "", 0), vec![4]));
        facade
            .nodes
            .insert(4, (props("com.test", "Deep", 0), vec![]));

        let snapshot = walk_ui_tree(&mut facade).unwrap();
        assert_eq!(facade.resets, 1);
        assert_eq!(snapshot.active_package.as_deref(), Some("com.test"));
        assert_eq!(snapshot.windows.len(), 1);
        let paths: Vec<_> = snapshot
            .nodes
            .iter()
            .map(|node| {
                (
                    node.path.as_str(),
                    node.parent,
                    node.depth,
                    node.text.as_str(),
                )
            })
            .collect();
        assert_eq!(
            paths,
            [
                ("0", u16::MAX, 0, ""),
                ("0/0", 0, 1, "Hello"),
                ("0/1/0", 0, 2, "Deep"),
            ]
        );
    }

    #[test]
    fn prunes_invisible_subtrees() {
        let mut facade = MockFacade {
            windows: vec![(window(UI_WINDOW_APPLICATION, true, true), 1)],
            ..MockFacade::default()
        };
        facade
            .nodes
            .insert(1, (props("com.test", "Root", 0), vec![2]));
        facade
            .nodes
            .insert(2, (props("com.test", "Hidden", 0), vec![3]));
        facade
            .nodes
            .insert(3, (props("com.test", "Under hidden", 0), vec![]));
        // Node 2 is invisible: neither it nor its child 3 may appear.
        facade.nodes.get_mut(&2).unwrap().0.flags &= !UI_FLAG_VISIBLE;

        let snapshot = walk_ui_tree(&mut facade).unwrap();
        assert_eq!(snapshot.nodes.len(), 1);
        assert_eq!(snapshot.nodes[0].text, "Root");
    }

    #[test]
    fn caps_nodes_like_the_wire_format() {
        let mut facade = MockFacade {
            windows: vec![(window(UI_WINDOW_APPLICATION, true, true), 1)],
            ..MockFacade::default()
        };
        let children: Vec<u64> = (2..=(BOX_LENS_MAX_NODES as u64 + 50)).collect();
        facade
            .nodes
            .insert(1, (props("com.test", "Root", 0), children.clone()));
        for child in children {
            facade
                .nodes
                .insert(child, (props("com.test", "Child", 0), vec![]));
        }

        let snapshot = walk_ui_tree(&mut facade).unwrap();
        assert_eq!(snapshot.nodes.len(), BOX_LENS_MAX_NODES);
    }

    #[test]
    fn caps_windows_like_the_wire_format() {
        let mut facade = MockFacade::default();
        for index in 0..(BOX_LENS_MAX_WINDOWS + 5) {
            facade
                .windows
                .push((window(UI_WINDOW_SYSTEM, false, false), 1 + index as u64));
            facade
                .nodes
                .insert(1 + index as u64, (props("com.test", "N", 0), vec![]));
        }
        let snapshot = walk_ui_tree(&mut facade).unwrap();
        assert_eq!(snapshot.windows.len(), BOX_LENS_MAX_WINDOWS);
        assert_eq!(snapshot.nodes.len(), BOX_LENS_MAX_WINDOWS);
    }

    fn finder_facade() -> MockFacade {
        let mut facade = MockFacade {
            windows: vec![(window(UI_WINDOW_APPLICATION, true, true), 1)],
            ..MockFacade::default()
        };
        facade
            .nodes
            .insert(1, (props("com.test", "", UI_FLAG_FOCUSABLE), vec![2, 3]));
        facade.nodes.insert(
            2,
            (props("com.test", "Hello world", UI_FLAG_CLICKABLE), vec![]),
        );
        let mut button = props("com.test", "Save", UI_FLAG_CLICKABLE);
        button.id = "com.test:id/save".to_owned();
        button.class = "android.widget.Button".to_owned();
        facade.nodes.insert(3, (button, vec![4]));
        let mut field = props("com.test", "", UI_FLAG_EDITABLE);
        field.class = "android.widget.EditText".to_owned();
        facade.nodes.insert(4, (field, vec![]));
        facade
    }

    #[test]
    fn selector_matches_like_the_legacy_finder() {
        let mut facade = finder_facade();
        let selector = Selector::parse("clickable=true;id_suffix=save");
        let found = find_ui_node(&mut facade, &selector).unwrap().unwrap();
        assert_eq!(found.props.text, "Save");
        assert_eq!(found.path, "0/1");

        let mut facade = finder_facade();
        let found = find_ui_node(&mut facade, &Selector::parse("editable=true"))
            .unwrap()
            .unwrap();
        assert_eq!(found.props.class, "android.widget.EditText");
        assert_eq!(found.path, "0/1/0");

        let mut facade = finder_facade();
        assert!(
            find_ui_node(&mut facade, &Selector::parse("zzz_no_such_node"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn plain_queries_stay_substring_searches() {
        let mut facade = finder_facade();
        let found = find_ui_node(&mut facade, &Selector::parse("hello"))
            .unwrap()
            .unwrap();
        assert_eq!(found.props.text, "Hello world");

        let mut facade = finder_facade();
        let found = find_ui_node(&mut facade, &Selector::parse("SAVE"))
            .unwrap()
            .unwrap();
        assert_eq!(found.props.text, "Save");
    }

    #[test]
    fn legacy_json_is_the_flat_cli_array() {
        let snapshot = BoxLensSnapshot {
            nodes: vec![
                BoxLensNode {
                    id: "pkg:id/row".to_owned(),
                    text: "Hello \"world\"".to_owned(),
                    clickable: true,
                    bounds: [1, 2, 3, 4],
                    ..BoxLensNode::default()
                },
                // No clickable/text/desc: the legacy encoder skipped it.
                BoxLensNode::default(),
            ],
            ..BoxLensSnapshot::default()
        };
        let json = legacy_json(&snapshot);
        assert_eq!(
            json,
            r#"[{"id":"pkg:id/row","text":"Hello \"world\"","desc":"","clickable":true,"bounds":[1,2,3,4]}]"#
        );
    }

    #[test]
    fn found_node_json_keeps_the_cli_contract() {
        let mut facade = finder_facade();
        let found = find_ui_node(&mut facade, &Selector::parse("id_suffix=save"))
            .unwrap()
            .unwrap();
        let json = found_node_json(&found);
        assert!(json.starts_with("[{\"id\":\"com.test:id/save\""));
        assert!(json.contains("\"text\":\"Save\""));
        assert!(json.contains("\"clickable\":true"));
        assert!(json.contains("\"path\":\"0/1\""));
        assert!(json.contains("\"bounds\":[0,0,10,10]"));
        assert!(json.ends_with("}]"));
    }
}

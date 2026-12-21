//! Matching UI nodes to recorded targets and rewriting pointer argv.

use box_ui::{Rect, UiNode};

use crate::record::ui_target::UiTarget;

pub fn target_at(nodes: &[UiNode], x: i32, y: i32) -> Option<UiTarget> {
    let mut best: Option<(&UiNode, Rect, (i64, u8))> = None;
    for node in nodes {
        let Some(bounds) = node.bounds else {
            continue;
        };
        if x < bounds.left || x > bounds.right || y < bounds.top || y > bounds.bottom {
            continue;
        }
        let area = i64::from((bounds.right - bounds.left).max(0))
            * i64::from((bounds.bottom - bounds.top).max(0));
        let rank = (area, if node.clickable { 0 } else { 1 });
        if best.as_ref().is_none_or(|(_, _, best_rank)| rank < *best_rank) {
            best = Some((node, bounds, rank));
        }
    }
    best.map(|(node, bounds, _)| UiTarget {
        id: node.resource_id.clone(),
        text: node.text.clone(),
        desc: node.content_desc.clone(),
        bounds: [bounds.left, bounds.top, bounds.right, bounds.bottom],
    })
}

/// Find a recorded target again in a fresh UI tree, preferring id, then
/// content description, then text. Returns the element center.
pub fn find_target(nodes: &[UiNode], target: &UiTarget) -> Option<(i32, i32)> {
    let matchers: [fn(&UiNode, &UiTarget) -> bool; 3] = [
        |node, target| !target.id.is_empty() && node.resource_id == target.id,
        |node, target| !target.desc.is_empty() && node.content_desc == target.desc,
        |node, target| !target.text.is_empty() && node.text == target.text,
    ];
    for matches in matchers {
        if let Some(bounds) = nodes
            .iter()
            .find(|node| node.bounds.is_some() && matches(node, target))
            .and_then(|node| node.bounds)
        {
            return Some(bounds.center());
        }
    }
    None
}

/// Replace the coordinates of a recorded `tap`/`long-press` step.
pub fn rewrite_pointer(argv: &mut [String], x: i32, y: i32) -> bool {
    let Some(index) = argv
        .iter()
        .position(|arg| matches!(arg.as_str(), "tap" | "long-press"))
    else {
        return false;
    };
    if argv.len() <= index + 2 {
        return false;
    }
    argv[index + 1] = x.to_string();
    argv[index + 2] = y.to_string();
    true
}

/// Leading `-s <target>` / `--serial=<target>` value of a recorded step.
pub fn explicit_target(argv: &[String]) -> Option<String> {
    let mut index = 0;
    while index < argv.len() {
        let arg = argv[index].as_str();
        match arg {
            "-s" | "--serial" => return argv.get(index + 1).cloned(),
            _ if arg.starts_with("--serial=") => return Some(arg["--serial=".len()..].to_owned()),
            _ if arg.starts_with("-s") && arg.len() > 2 => return Some(arg[2..].to_owned()),
            _ if arg.starts_with('-') => index += 1,
            _ => break,
        }
    }
    None
}
